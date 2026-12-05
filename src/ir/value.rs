use super::*;
use crate::operators::{BinaryOp, UnaryOp};
use crate::types::ParameterType;

#[derive(Clone)]
pub(crate) struct IrMatchCase {
    pub(crate) pattern: IrMatchPattern,
    pub(crate) guard: Option<IrValue>,
    pub(crate) body: Vec<IrOp>,
    // Source location of the case arm.
    pub(crate) loc: IrSourceLoc,
}
#[derive(Clone)]
pub(crate) enum IrMatchPattern {
    Else,
    Value(IrValue),
    OneOf(Vec<IrValue>),
}

#[derive(Clone)]
pub(crate) enum IrValue {
    Const {
        type_: ParameterType,
        value: String,
    },
    Local(String),
    Global(String),
    /// The *address* of a local binding's slot (a reference to the slot itself, not
    /// a read of its value). Used to capture a `MUT` binding into a non-escaping
    /// callback's environment so the callback observes and updates the live
    /// binding through the slot.
    LocalRef {
        name: String,
        type_: ParameterType,
    },
    FunctionRef {
        name: String,
        type_: ParameterType,
    },
    Closure {
        name: String,
        type_: ParameterType,
        captures: Vec<IrValue>,
    },
    Capture {
        /// The closure environment slot this capture reads. `u32` is the width
        /// the package format encodes, so the in-memory value cannot silently
        /// disagree with its serialization.
        index: u32,
        type_: ParameterType,
        /// When set, the env slot at `index` holds a pointer to the parent
        /// binding's slot (a non-escaping `MUT` by-ref capture), so the capture binds a
        /// *reference* local: reads and writes deref through the slot pointer.
        /// Otherwise it is an ordinary by-value capture.
        by_ref: bool,
    },
    Call {
        target: String,
        args: Vec<IrValue>,
        // Result type of the call (the callee's return type; plan-20-B).
        type_: ParameterType,
        // Source location of the call expression (origin for helper-generated errors).
        loc: IrSourceLoc,
    },
    CallResult {
        target: String,
        args: Vec<IrValue>,
        // Success type of the fallible call (the `T` of `Result OF T`; plan-20-B).
        type_: ParameterType,
        // Source location of the call expression (origin for helper-generated errors).
        loc: IrSourceLoc,
    },
    /// Evaluate `value` with its domain-error exits **captured**, yielding a
    /// `Result OF <type_>` instead of propagating (bug-471).
    ///
    /// `CallResult` is the same idea for a *call*: it turns one callee's error
    /// return into a `Result` the caller checks. `Checked` generalizes it to an
    /// expression that raises without being a call — a division by zero, an
    /// arithmetic overflow, a `Float` that overflows to infinity — which
    /// `ir::lower`'s inline-`TRAP` desugar lifts out of the trapped expression
    /// exactly as it lifts a fallible call. Codegen lowers it by running
    /// `value`'s normal lowering under a `raw_result_capture`, so every error
    /// `emit_error_register_return` emits inside it joins the capture point
    /// rather than the function's error exit.
    ///
    /// `type_` is the **success** type (the `T` of `Result OF T`), matching
    /// `CallResult`'s annotation convention.
    ///
    /// `value` must contain no `Call`/`CallResult`: a call auto-propagates from
    /// its own site through a seam the capture does not cover, so the desugar
    /// lifts every call out *before* wrapping what is left (`ir::verify` rejects
    /// a nested call here).
    Checked {
        type_: ParameterType,
        value: Box<IrValue>,
        /// Whether the capture also checks a `Float` result's finiteness: TRUE
        /// where the captured value meets an observation boundary, FALSE for a
        /// `MOD`/`^` lifted from inside an operator tree for its domain error
        /// only (bug-798). Meaningless for a non-`Float` value.
        observe: bool,
    },
    Constructor {
        type_: ParameterType,
        args: Vec<IrValue>,
        /// The indices into `args` of the fields a by-field constructor leaves out
        /// (bug-1021): lowering fills each such slot with a call to a synthesized
        /// function returning the field type's default. The verifier asks the
        /// defaultability rule about each of these fields at the constructor, and
        /// keeps the compiler's own default binding out of the user-binding rules
        /// (bug-1108). Empty for every other constructor.
        omitted: Vec<u32>,
    },
    UnionWrap {
        union_type: ParameterType,
        member_type: ParameterType,
        value: Box<IrValue>,
    },
    UnionExtract {
        type_: ParameterType,
        value: Box<IrValue>,
    },
    ResultIsOk {
        value: Box<IrValue>,
    },
    ResultValue {
        // Success type extracted from the `Result` (plan-20-B).
        type_: ParameterType,
        value: Box<IrValue>,
    },
    ResultError {
        value: Box<IrValue>,
    },
    WithUpdate {
        type_: ParameterType,
        target: Box<IrValue>,
        updates: Vec<IrRecordUpdate>,
    },
    ListLiteral {
        type_: ParameterType,
        values: Vec<IrValue>,
    },
    /// `Set OF T { … }` (plan-63): the elements build a deduplicated set. `type_`
    /// is the full `Set OF T` string; `values` are the element expressions in
    /// source order (duplicates collapse at build time).
    SetLiteral {
        type_: ParameterType,
        values: Vec<IrValue>,
    },
    MapLiteral {
        type_: ParameterType,
        entries: Vec<(IrValue, IrValue)>,
        // Source location of the literal (origin for the run-time duplicate-key
        // error, bug-847/bug-1135).
        loc: IrSourceLoc,
    },
    MemberAccess {
        target: Box<IrValue>,
        member: String,
        // Type of the accessed field/member (plan-20-B).
        type_: ParameterType,
    },
    Binary {
        op: BinaryOp,
        left: Box<IrValue>,
        right: Box<IrValue>,
        // Result type of the operation (plan-20-B).
        type_: ParameterType,
        // Source location of the operator (origin for arithmetic-generated errors).
        loc: IrSourceLoc,
    },
    Unary {
        op: UnaryOp,
        operand: Box<IrValue>,
        // Result type of the operation (plan-20-B).
        type_: ParameterType,
        // Source location of the operator (origin for arithmetic-generated errors).
        loc: IrSourceLoc,
    },
}

impl IrValue {
    /// Where this node starts, for the nodes that carry a source location.
    pub(crate) fn loc(&self) -> Option<IrSourceLoc> {
        match self {
            IrValue::Call { loc, .. }
            | IrValue::CallResult { loc, .. }
            | IrValue::Binary { loc, .. }
            | IrValue::Unary { loc, .. }
            | IrValue::MapLiteral { loc, .. } => Some(*loc),
            IrValue::Const { .. }
            | IrValue::Local(_)
            | IrValue::Global(_)
            | IrValue::LocalRef { .. }
            | IrValue::FunctionRef { .. }
            | IrValue::Closure { .. }
            | IrValue::Capture { .. }
            | IrValue::Checked { .. }
            | IrValue::Constructor { .. }
            | IrValue::UnionWrap { .. }
            | IrValue::UnionExtract { .. }
            | IrValue::ResultIsOk { .. }
            | IrValue::ResultValue { .. }
            | IrValue::ResultError { .. }
            | IrValue::WithUpdate { .. }
            | IrValue::ListLiteral { .. }
            | IrValue::SetLiteral { .. }
            | IrValue::MemberAccess { .. } => None,
        }
    }

    /// This node as a map-literal key, for `ir::map_keys` (bug-847): a `Const`
    /// is a literal, a `Negate` of a `Const` a negated literal, anything else
    /// computed.
    pub(crate) fn map_key_form(&self) -> crate::ir::map_keys::MapKeyForm<'_> {
        use crate::ir::map_keys::MapKeyForm;
        match self {
            IrValue::Const { type_, value } => MapKeyForm::Literal {
                type_,
                text: value.as_str().into(),
            },
            IrValue::Unary {
                op: UnaryOp::Negate,
                operand,
                ..
            } => match operand.as_ref() {
                IrValue::Const { type_, value } => MapKeyForm::NegatedLiteral {
                    type_,
                    text: value.as_str().into(),
                },
                _ => MapKeyForm::Computed,
            },
            _ => MapKeyForm::Computed,
        }
    }

    /// The node's result type, when it is annotated on the node itself, as a
    /// [`ParameterType`]. `None` for a `Local`/`Global` (resolved through the
    /// binding environment instead — master plan §4.1). The synthesized
    /// `ResultIsOk`/`ResultError` results are `Boolean`/`Error`.
    ///
    /// plan-106-B deleted the rendering twin `annotated_type`: with `ir::verify`
    /// typed, every consumer wants the type, and the last string caller was gone.
    pub(crate) fn annotated_parameter_type(&self) -> Option<ParameterType> {
        match self {
            IrValue::Const { type_, .. }
            | IrValue::LocalRef { type_, .. }
            | IrValue::FunctionRef { type_, .. }
            | IrValue::Closure { type_, .. }
            | IrValue::Capture { type_, .. }
            | IrValue::Call { type_, .. }
            | IrValue::CallResult { type_, .. }
            | IrValue::Checked { type_, .. }
            | IrValue::Constructor { type_, .. }
            | IrValue::UnionExtract { type_, .. }
            | IrValue::ResultValue { type_, .. }
            | IrValue::WithUpdate { type_, .. }
            | IrValue::ListLiteral { type_, .. }
            | IrValue::SetLiteral { type_, .. }
            | IrValue::MapLiteral { type_, .. }
            | IrValue::MemberAccess { type_, .. }
            | IrValue::Binary { type_, .. }
            | IrValue::Unary { type_, .. } => Some(type_.clone()),
            IrValue::UnionWrap { union_type, .. } => Some(union_type.clone()),
            IrValue::ResultIsOk { .. } => Some(ParameterType::Boolean),
            IrValue::ResultError { .. } => Some(ParameterType::named("Error")),
            IrValue::Local(_) | IrValue::Global(_) => None,
        }
    }
}

/// Maximum expression-nesting depth [`visit_value`] descends before it stops.
///
/// This mirrors the IR verifier's `MAX_DEPTH` (`ir/verify/mod.rs`): the read-only
/// value walkers there were bounded so a pathologically deep value expression
/// cannot overflow the stack, and the shared seam must keep that cutoff rather
/// than silently unbound it (bug-328). Kept numerically equal to that constant.
pub(crate) const VALUE_VISIT_MAX_DEPTH: usize = 256;

/// The single read-only traversal over an [`IrValue`] tree (bug-328).
///
/// Calls `f` on `value` and then, pre-order, on every descendant value, bounded
/// to [`VALUE_VISIT_MAX_DEPTH`] levels — past that a subtree is left unvisited,
/// exactly as the hand-written `collect_*_depth` walkers in `ir/verify` did. An
/// analysis matches inside `f` on the variants it cares about and inherits the
/// complete, depth-safe recursion for free.
pub(crate) fn visit_value(value: &IrValue, f: &mut impl FnMut(&IrValue)) {
    visit_value_depth(value, 0, f);
}

fn visit_value_depth<F: FnMut(&IrValue)>(value: &IrValue, depth: usize, f: &mut F) {
    if depth > VALUE_VISIT_MAX_DEPTH {
        return;
    }
    f(value);
    let next = depth + 1;
    match value {
        IrValue::Const { .. }
        | IrValue::Local(_)
        | IrValue::Global(_)
        | IrValue::LocalRef { .. }
        | IrValue::FunctionRef { .. }
        | IrValue::Capture { .. } => {}
        IrValue::Closure { captures, .. } => {
            for capture in captures {
                visit_value_depth(capture, next, f);
            }
        }
        IrValue::Call { args, .. }
        | IrValue::CallResult { args, .. }
        | IrValue::Constructor { args, .. } => {
            for arg in args {
                visit_value_depth(arg, next, f);
            }
        }
        IrValue::UnionWrap { value, .. }
        | IrValue::UnionExtract { value, .. }
        | IrValue::ResultIsOk { value }
        | IrValue::ResultValue { value, .. }
        | IrValue::ResultError { value }
        | IrValue::Checked { value, .. }
        | IrValue::Unary { operand: value, .. }
        | IrValue::MemberAccess { target: value, .. } => visit_value_depth(value, next, f),
        IrValue::WithUpdate {
            target, updates, ..
        } => {
            visit_value_depth(target, next, f);
            for update in updates {
                visit_value_depth(&update.value, next, f);
            }
        }
        IrValue::ListLiteral { values, .. } | IrValue::SetLiteral { values, .. } => {
            for value in values {
                visit_value_depth(value, next, f);
            }
        }
        IrValue::MapLiteral { entries, .. } => {
            for (key, value) in entries {
                visit_value_depth(key, next, f);
                visit_value_depth(value, next, f);
            }
        }
        IrValue::Binary { left, right, .. } => {
            visit_value_depth(left, next, f);
            visit_value_depth(right, next, f);
        }
    }
}

/// The single in-place mutating traversal over an [`IrValue`] tree (bug-328).
///
/// Calls `f` on `value` and then, pre-order, on every descendant. Unlike
/// [`visit_value`] this carries **no** depth cap: its sole caller,
/// `ir/package.rs`'s `visit_value_targets_mut`, never bounded its recursion, so
/// bounding it here would change behavior on a deep tree. The traversal is
/// otherwise identical to the read-only seam.
pub(crate) fn visit_value_mut(value: &mut IrValue, f: &mut impl FnMut(&mut IrValue)) {
    visit_value_mut_inner(value, f);
}

fn visit_value_mut_inner<F: FnMut(&mut IrValue)>(value: &mut IrValue, f: &mut F) {
    f(value);
    match value {
        IrValue::Const { .. }
        | IrValue::Local(_)
        | IrValue::Global(_)
        | IrValue::LocalRef { .. }
        | IrValue::FunctionRef { .. }
        | IrValue::Capture { .. } => {}
        IrValue::Closure { captures, .. } => {
            for capture in captures {
                visit_value_mut_inner(capture, f);
            }
        }
        IrValue::Call { args, .. }
        | IrValue::CallResult { args, .. }
        | IrValue::Constructor { args, .. } => {
            for arg in args {
                visit_value_mut_inner(arg, f);
            }
        }
        IrValue::UnionWrap { value, .. }
        | IrValue::UnionExtract { value, .. }
        | IrValue::ResultIsOk { value }
        | IrValue::ResultValue { value, .. }
        | IrValue::ResultError { value }
        | IrValue::Checked { value, .. }
        | IrValue::Unary { operand: value, .. }
        | IrValue::MemberAccess { target: value, .. } => visit_value_mut_inner(value, f),
        IrValue::WithUpdate {
            target, updates, ..
        } => {
            visit_value_mut_inner(target, f);
            for update in updates {
                visit_value_mut_inner(&mut update.value, f);
            }
        }
        IrValue::ListLiteral { values, .. } | IrValue::SetLiteral { values, .. } => {
            for value in values {
                visit_value_mut_inner(value, f);
            }
        }
        IrValue::MapLiteral { entries, .. } => {
            for (key, value) in entries {
                visit_value_mut_inner(key, f);
                visit_value_mut_inner(value, f);
            }
        }
        IrValue::Binary { left, right, .. } => {
            visit_value_mut_inner(left, f);
            visit_value_mut_inner(right, f);
        }
    }
}

#[cfg(test)]
mod visit_tests {
    use super::*;

    fn loc() -> IrSourceLoc {
        IrSourceLoc::default()
    }

    fn unary(operand: IrValue) -> IrValue {
        IrValue::Unary {
            op: UnaryOp::Negate,
            operand: Box::new(operand),
            type_: crate::types::ParameterType::parse("Integer"),
            loc: loc(),
        }
    }

    #[test]
    fn visit_value_reaches_nested_children_pre_order() {
        // Binary(left=Local"a", right=Unary(Local"b")) — every node visited.
        let value = IrValue::Binary {
            op: BinaryOp::Add,
            left: Box::new(IrValue::Local("a".to_string())),
            right: Box::new(unary(IrValue::Local("b".to_string()))),
            type_: crate::types::ParameterType::parse("Integer"),
            loc: loc(),
        };
        let mut locals = Vec::new();
        visit_value(&value, &mut |v| {
            if let IrValue::Local(name) = v {
                locals.push(name.clone());
            }
        });
        assert_eq!(locals, vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn visit_value_stops_past_max_depth() {
        // A Unary chain deeper than the cap, with a sentinel Local at the very
        // bottom that must NOT be reached.
        let mut value = IrValue::Local("sentinel".to_string());
        for _ in 0..(VALUE_VISIT_MAX_DEPTH + 5) {
            value = unary(value);
        }
        let mut saw_sentinel = false;
        let mut visited = 0usize;
        visit_value(&value, &mut |v| {
            visited += 1;
            if matches!(v, IrValue::Local(name) if name == "sentinel") {
                saw_sentinel = true;
            }
        });
        assert!(
            !saw_sentinel,
            "visit_value descended past VALUE_VISIT_MAX_DEPTH to the sentinel"
        );
        // Nodes at depth 0..=MAX_DEPTH are visited: that is MAX_DEPTH + 1 nodes.
        assert_eq!(visited, VALUE_VISIT_MAX_DEPTH + 1);
    }

    #[test]
    fn visit_value_mut_rewrites_every_node_uncapped() {
        // The mutable seam has no depth cap: a chain deeper than the read cap is
        // still fully rewritten (matches visit_value_targets_mut).
        let mut value = IrValue::Global("g".to_string());
        for _ in 0..(VALUE_VISIT_MAX_DEPTH + 5) {
            value = unary(value);
        }
        visit_value_mut(&mut value, &mut |v| {
            if let IrValue::Global(name) = v {
                *name = format!("pkg.{name}");
            }
        });
        // Peel back to the bottom and confirm the deep Global was rewritten.
        let mut cursor = &value;
        while let IrValue::Unary { operand, .. } = cursor {
            cursor = operand;
        }
        assert!(matches!(cursor, IrValue::Global(name) if name == "pkg.g"));
    }
}
