use super::*;

use super::super::nir::constfold::{
    native_constant_value, native_static_graphemes_value, native_static_string_value,
};
use super::super::nir::visit::{walk_op, walk_ops, walk_value, NirVisitor};

pub(crate) fn validate_capabilities(
    module: &NirModule,
    capabilities: &BackendCapabilities,
) -> Result<(), String> {
    let mut runtime_calls = Vec::new();
    for function in &module.functions {
        collect_runtime_calls_from_ops(&function.body, &mut runtime_calls);
    }
    for call in &runtime_calls {
        if runtime::is_native_direct_call(call) {
            continue;
        }
        if !capabilities.runtime_calls.contains(&call.as_str()) {
            return Err(format!(
                "native backend does not support runtime call '{call}'"
            ));
        }
    }
    for helper in &module.runtime_helpers {
        let helper_used_by_emitted_call = runtime_calls
            .iter()
            .any(|call| runtime::helper_for_call(call) == Some(*helper));
        if !helper_used_by_emitted_call {
            continue;
        }
        // A family is implemented when at least one catalogued spec exists for
        // it with a non-empty `returns`. The former `params`/`clobbers`
        // conditions went away with the fields themselves (bug-329): they were
        // unread transcriptions, and because this is an `any()` over the whole
        // family, a single sibling spec satisfied them anyway — they could
        // never detect an under-described helper. `catalog_is_consistent`
        // asserts every catalogued spec has a non-empty `returns`.
        let helper_supported = runtime::supported_helper_specs()
            .iter()
            .any(|spec| spec.helper == *helper && !spec.abi.returns.is_empty());
        if !helper_supported {
            return Err(format!(
                "native backend does not implement runtime helper '{}'",
                helper.name()
            ));
        }
    }
    Ok(())
}

/// Collect the type strings of every `Bind` op (recursively) so resource-union
/// binds can be matched against union type definitions. Descends through the
/// shared NIR seam (bug-328).
pub(super) fn collect_bind_types(ops: &[NirOp], types: &mut HashSet<String>) {
    use super::super::nir::visit::{walk_op, NirVisitor};
    struct Collector<'a> {
        types: &'a mut HashSet<String>,
    }
    impl NirVisitor for Collector<'_> {
        fn visit_op(&mut self, op: &NirOp) {
            if let NirOp::Bind { type_, .. } = op {
                // Strip any `STATE T` suffix (plan-74): a stateful resource-union
                // bind (`Stream STATE Cursor`) names the same union as its bare
                // form, and the union used-helper check below matches against the
                // bare union type name — so its variants' close helpers must be
                // recognized as used, or a valid stateful union bind trips the
                // "declares unused runtime helper" guard.
                self.types.insert(type_.without_state().name().into_owned());
            }
            walk_op(self, op);
        }
    }
    Collector { types }.visit_ops(ops);
}

/// Collect the declared type of every `Bind` that **owns** the resource it
/// binds — i.e. every bind whose scope exit emits the registered close op.
///
/// bug-535: a plain built-in resource `Bind` drops through a codegen-emitted
/// close, never through an NIR call, so `validate_nir`'s `used_helpers` set
/// could not see it and a module whose only reference to a package was such a
/// bind (`RES s AS tcp::Socket = thread::accept(t, 1000)` in a worker) was
/// rejected with "NIR declares unused runtime helper". This is the collector
/// for the arm that fixes it, and it is deliberately the twin of
/// `runtime::usage::push_op_helpers`, the code that DECLARES those helpers:
/// the two sets are compared against each other, so any divergence turns one
/// arm of that comparison into a false error.
///
/// Hence the aliasing gate, mirroring `runtime::usage::value_aliases_live_resource`
/// (bug-375, §15.6): a bind whose initializer only names an already-live
/// resource emits no close, the declarer adds no helper for it, and counting one
/// as used here would trip the opposite arm, "NIR runtime call requires
/// undeclared helper".
pub(super) fn collect_owning_resource_bind_types(ops: &[NirOp], types: &mut Vec<ParameterType>) {
    use super::super::nir::visit::{walk_op, NirVisitor};
    struct Collector<'a> {
        types: &'a mut Vec<ParameterType>,
    }
    impl NirVisitor for Collector<'_> {
        fn visit_op(&mut self, op: &NirOp) {
            if let NirOp::Bind { type_, value, .. } = op {
                if !value.as_ref().is_some_and(value_aliases_live_resource)
                    && !self.types.contains(type_)
                {
                    self.types.push(type_.clone());
                }
            }
            walk_op(self, op);
        }
    }
    Collector { types }.visit_ops(ops);
}

/// The NIR twin of `runtime::usage::value_aliases_live_resource`: whether a
/// `RES` bind's initializer merely names an already-live resource instead of
/// producing one (bug-375).
///
/// Kept deliberately identical to the IR-level rule the helper DECLARER uses,
/// rather than to `CodeBuilder::value_aliases_live_resource`, which recognizes
/// three further shapes. Validation compares the used set against the declared
/// one; matching the declarer means this arm can only ever add a helper the
/// declarer also added, so it can never manufacture an "undeclared helper"
/// error. Recognizing MORE shapes than the declarer would.
fn value_aliases_live_resource(value: &NirValue) -> bool {
    match value {
        NirValue::Local(_) => true,
        NirValue::Call { target, .. } | NirValue::CallResult { target, .. } => matches!(
            crate::codegen::registry::native_bare_target(target),
            Some("get" | "getOr")
        ),
        _ => false,
    }
}

pub(super) fn collect_runtime_calls_from_ops(ops: &[NirOp], calls: &mut Vec<String>) {
    let mut constants = HashMap::new();
    collect_runtime_calls_from_ops_with_constants(ops, calls, &mut constants);
}

/// The constant environment a loop body is analyzed under (bug-300 E12).
///
/// Empty, mirroring codegen: `builder_control` calls `clear_local_constants()`
/// before every loop body, because a local can be reassigned inside the body and a
/// loop-entry value therefore says nothing about later iterations. This pass used
/// to clone the enclosing constants instead and never invalidate anything, so a
/// call like `strings.upper(s)` folded away here while codegen emitted it for
/// real -- validate could clear a capability gate for a call the binary actually
/// makes. Clearing outright is exactly what codegen does, so the two now agree by
/// construction rather than by a second, parallel invalidation rule that could
/// drift.
pub(super) fn loop_body_constants() -> HashMap<String, NirValue> {
    HashMap::new()
}

/// The runtime calls in `ops` (`pkg.member` targets), with `constants` the native constants
/// known on entry (updated by the top-level ops).
///
/// A [`NirVisitor`] that keeps the constant-tracking scope policy and nothing else, so every
/// value a statement evaluates is reached by the one traversal ([`walk_op`]) and never by a
/// list kept here (bug-1508: this walk once skipped a `CASE` value, so a backend-gated call
/// written only there escaped capability validation).
pub(super) fn collect_runtime_calls_from_ops_with_constants(
    ops: &[NirOp],
    calls: &mut Vec<String>,
    constants: &mut HashMap<String, NirValue>,
) {
    walk_ops(
        &mut RuntimeCallScan {
            calls,
            constants,
            next_block_empty: false,
        },
        ops,
    );
}

struct RuntimeCallScan<'a> {
    calls: &'a mut Vec<String>,
    constants: &'a mut HashMap<String, NirValue>,
    /// Set by a loop op for the one block it owns, its body: a loop body starts from no
    /// constants (see [`loop_body_constants`]).
    next_block_empty: bool,
}

impl RuntimeCallScan<'_> {
    /// Record what the binding `name` now holds, when it is a native constant.
    fn track(&mut self, name: &str, value: &NirValue) {
        match native_constant_value(value, self.constants) {
            Some(constant) => {
                self.constants.insert(name.to_string(), constant);
            }
            None => {
                self.constants.remove(name);
            }
        }
    }
}

impl NirVisitor for RuntimeCallScan<'_> {
    /// A nested block runs in its own scope: the constants it learns do not escape it.
    fn visit_ops(&mut self, ops: &[NirOp]) {
        let scoped = if std::mem::take(&mut self.next_block_empty) {
            loop_body_constants()
        } else {
            self.constants.clone()
        };
        let outer = std::mem::replace(self.constants, scoped);
        walk_ops(self, ops);
        *self.constants = outer;
    }

    fn visit_op(&mut self, op: &NirOp) {
        match op {
            NirOp::Bind { name, value, .. } => match value {
                Some(value) => {
                    self.visit_value(value);
                    self.track(name, value);
                }
                None => {
                    self.constants.remove(name);
                }
            },
            NirOp::Assign { name, value } => {
                self.visit_value(value);
                self.track(name, value);
            }
            NirOp::While { .. }
            | NirOp::For { .. }
            | NirOp::DoUntil { .. }
            | NirOp::ForEach { .. } => {
                self.next_block_empty = true;
                walk_op(self, op);
                self.next_block_empty = false;
            }
            _ => walk_op(self, op),
        }
    }

    fn visit_value(&mut self, value: &NirValue) {
        match value {
            NirValue::RuntimeCall { target, args, .. } => {
                if target != "typeName"
                    && native_static_string_value(value, self.constants).is_none()
                    && native_static_graphemes_value(target, args, self.constants).is_none()
                    && !self.calls.contains(target)
                {
                    self.calls.push(target.clone());
                }
            }
            // A **trapped** fallible runtime call is a `CallResult`, not a
            // `RuntimeCall`: `canvas::present(x) TRAP(e)` desugars to
            // `bind $trap_res0 = callResult{target: "canvas.present"}`. Walking only the
            // args therefore let every trapped call skip capability validation
            // entirely - the same call built fine wrapped in a TRAP and was correctly
            // rejected without one. Since a program almost always traps a fallible
            // call, that is the common case, not the rare one.
            //
            // `helper_for_call` is the predicate the sibling pass
            // (`runtime::usage::push_value_helpers`) already uses to tell a runtime
            // target from a user function, so the two agree by construction; a user
            // `FUNC` returning a `Result` does not name a helper family and is not
            // collected.
            //
            // Only a **package-qualified** target can be capability-gated: every
            // entry in a backend's `runtime_calls` is `pkg.member`. The bare-named
            // `general` family (`toString`, `toInteger`, ...) also answers to
            // `helper_for_call`, but it is unconditionally available and appears in
            // no `runtime_calls` list - collecting it made every program that traps
            // a conversion fail validation. `NirValue::Call` needs no arm at all:
            // an untrapped runtime call arrives as `RuntimeCall`, so a `Call` is
            // either a user function or a bare general builtin.
            NirValue::CallResult { target, .. } => {
                if target.contains('.')
                    && crate::target::shared::runtime::helper_for_call(target).is_some()
                    && !self.calls.contains(target)
                {
                    self.calls.push(target.clone());
                }
            }
            _ => {}
        }
        walk_value(self, value);
    }
}
