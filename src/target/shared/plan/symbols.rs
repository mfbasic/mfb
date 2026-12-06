use super::*;

use std::collections::{HashMap, HashSet};

use super::nir::constfold::native_constant_value;
use super::nir::visit::NirVisitor;
use crate::types::ParameterType;

/// Whether the module uses `enableMouse`/`pollMouse` from either package.
///
/// Keyed on the member-symbol suffix rather than a package prefix for the reason
/// `uses_mouse` is everywhere else (plan-94-A Corrections C2): `_mfb_rt_term_` is
/// already true of any `term::` program, so a prefix test would make a program
/// that only draws a box pay for the mouse handlers.
pub(super) fn module_uses_mouse(module: &NirModule) -> bool {
    runtime_symbols(module).iter().any(|symbol| {
        symbol.ends_with("_enableMouse")
            || symbol.ends_with("_pollMouse")
            || symbol.ends_with("_pollMouseRaw")
    })
}

/// bug-1786: whether the entry installs the terminal's stop and continue handlers —
/// a console program with `term::` state — so each POSIX platform adds the libc
/// calls they make (`signal` is an entry import already).
pub(crate) fn installs_term_job_control(module: &NirModule) -> bool {
    !module.build_mode.is_app()
        && runtime_symbols(module)
            .iter()
            .any(|symbol| symbol.starts_with("_mfb_rt_term_"))
}

/// The runtime calls the app toolkit code of `module` branches to by symbol, which the
/// plan emits although no NIR call names them.
fn app_toolkit_calls(module: &NirModule) -> &'static [&'static str] {
    if module.build_mode.is_app()
        && crate::codegen::engine::analysis::module_analysis::module_uses_canvas(module)
    {
        crate::codegen::runtime::canvas::APP_TOOLKIT_CALLS
    } else {
        &[]
    }
}

pub(super) fn runtime_symbols(module: &NirModule) -> Vec<String> {
    let mut symbols = Vec::new();
    for function in &module.functions {
        collect_runtime_symbols_from_ops(&function.body, &mut symbols);
    }
    // plan-146-D / bug-2500: `s = os::appResourcePath(s)` lowers in place, and the arm
    // asks the copying helper for the resource base once per call through
    // `os.appResourcePath("")` — a runtime call no NIR op names, so it would otherwise
    // not be emitted.
    if crate::codegen::collection::assign::self_update::module_self_updates_with(
        module,
        "appResourcePath",
    ) {
        if let Some(spec) = runtime::spec_for_call("os.appResourcePath") {
            push_unique(
                &mut symbols,
                runtime::symbol_for_call(spec.helper, spec.call),
            );
        }
    }
    // plan-157-B: `s = os::appDataPath(s)` (and its host-path siblings) lowers in
    // place, and the arm reads the base through the member's internal
    // `<member>Base` helper — a runtime call no NIR op names.
    for member in crate::codegen::collection::assign::string_self_update::HOST_PATH_ARM_MEMBERS {
        let bare = member.trim_start_matches("os.");
        if crate::codegen::collection::assign::self_update::module_self_updates_with(module, bare) {
            if let Some(spec) = runtime::spec_for_call(&format!("{member}Base")) {
                push_unique(
                    &mut symbols,
                    runtime::symbol_for_call(spec.helper, spec.call),
                );
            }
        }
    }
    if module_has_thread_owner(module) {
        push_unique(
            &mut symbols,
            runtime::symbol_for_call(runtime::RuntimeHelper::Thread, "thread.drop"),
        );
    }
    // bug-842: a resource a call produces and nothing binds is closed by codegen at
    // its statement's end (or at a discarding `Eval`), so its close is defined
    // whether or not the program binds that resource type anywhere.
    for close in produced_resource_closes(module) {
        if let Some(helper) = runtime::helper_for_call(close) {
            push_unique(&mut symbols, runtime::symbol_for_call(helper, close));
        }
    }
    // A resource-union bind drops by dispatching to each variant's close op
    // (codegen-emitted on scope exit), so pull in every variant's close helper.
    for close in resource_union_variant_closes(module) {
        if let Some(helper) = runtime::helper_for_call(close) {
            push_unique(&mut symbols, runtime::symbol_for_call(helper, close));
        }
    }
    // The term:: auto-restore-on-exit (plan-01-term.md §6.5) emits `term::off`
    // even when the program never calls it explicitly, so the object plan must
    // define that code unit whenever any `term::` helper is used. `term::off` in
    // turn presents the final frame through the `term::sync` helper and the
    // shutdown teardown frees the grid (plan-35-C), so the present helper must
    // also be defined whenever `term::` is used even if the program never calls
    // `sync`. Mirrors the code layer's unconditional `term::off`/`term::sync`
    // emission in `target::shared::code`.
    if symbols
        .iter()
        .any(|symbol| symbol.starts_with("_mfb_rt_term_"))
    {
        for call in ["term.off", "term.sync"] {
            if let Some(spec) = runtime::spec_for_call(call) {
                push_unique(
                    &mut symbols,
                    runtime::symbol_for_call(spec.helper, spec.call),
                );
            }
        }
    }
    // bug-1729: and the runtime calls a canvas app's toolkit code branches to.
    for call in app_toolkit_calls(module) {
        if let Some(spec) = runtime::spec_for_call(call) {
            push_unique(
                &mut symbols,
                runtime::symbol_for_call(spec.helper, spec.call),
            );
        }
    }
    // plan-130: a `--debug` report section that branches to a spec-dispatched
    // runtime helper does so from code, invisible to the NIR scan above, so its
    // helper symbols are forced in here. `_mfb_debug_shutdown` itself is NOT a
    // runtime-helper symbol: the code layer pushes it directly, the way it pushes
    // `_mfb_shutdown`, and a symbol with no spec here would fail
    // `lower_runtime_helper`.
    for feature in crate::codegen::debug::active_features(module) {
        for call in feature.runtime_calls() {
            if let Some(spec) = runtime::spec_for_call(call) {
                push_unique(
                    &mut symbols,
                    runtime::symbol_for_call(spec.helper, spec.call),
                );
            }
        }
    }
    symbols
}

/// Every type name a resource-union drop can be asked to dispatch on: a `Bind`'s
/// type (a scope-exit drop), a record field's type (the owner's drop reaches the
/// union), and the leaves of what a call returns (a union produced and never
/// bound is dropped at its statement's end - `append(xs, openStream())`, or a
/// discarded `openStream()`). In every case the drop calls each variant's close
/// op, so the variants' close helpers must be defined; with only the `Bind`
/// scan a program that never binds the union referenced `_mfb_rt_tcp_tcp_close`
/// from a drop and nothing emitted it.
pub(super) fn resource_union_names_in_use(module: &NirModule) -> std::collections::HashSet<String> {
    use super::nir::visit::{walk_value, NirVisitor};
    /// The type name a (possibly `RES` / collection / `Result` wrapped) type reaches.
    fn leaf_names(type_: &ParameterType, out: &mut std::collections::HashSet<String>) {
        match type_ {
            ParameterType::Res(inner) | ParameterType::ResultOf(inner) => leaf_names(inner, out),
            ParameterType::ListOf(element) | ParameterType::SetOf(element) => {
                leaf_names(element, out)
            }
            ParameterType::MapOf(_, value) => leaf_names(value, out),
            other => {
                out.insert(other.without_state().name().into_owned());
            }
        }
    }
    struct Calls<'m> {
        returns: HashMap<&'m str, &'m ParameterType>,
        names: std::collections::HashSet<String>,
    }
    impl NirVisitor for Calls<'_> {
        fn visit_value(&mut self, value: &NirValue) {
            if let NirValue::Call { target, .. }
            | NirValue::CallResult { target, .. }
            | NirValue::RuntimeCall { target, .. } = value
            {
                let returned = match self.returns.get(target.as_str()) {
                    Some(type_) => Some((*type_).clone()),
                    None => crate::codegen::builtins::call_return_type(target),
                };
                if let Some(returned) = returned {
                    leaf_names(&returned, &mut self.names);
                }
            }
            walk_value(self, value);
        }
    }
    let mut names = std::collections::HashSet::new();
    for function in &module.functions {
        collect_bind_type_names(&function.body, &mut names);
    }
    for type_ in &module.types {
        if type_.kind == "type" || type_.kind == "record" {
            for field in &type_.fields {
                leaf_names(&field.type_, &mut names);
            }
        }
    }
    let mut calls = Calls {
        returns: module
            .functions
            .iter()
            .map(|function| (function.name.as_str(), &function.returns))
            .collect(),
        names,
    };
    for function in &module.functions {
        calls.visit_ops(&function.body);
    }
    calls.names
}

pub(super) fn collect_bind_type_names(
    ops: &[NirOp],
    types: &mut std::collections::HashSet<String>,
) {
    use nir::visit::{walk_op, NirVisitor};
    struct Collector<'a> {
        types: &'a mut std::collections::HashSet<String>,
    }
    impl NirVisitor for Collector<'_> {
        fn visit_op(&mut self, op: &NirOp) {
            if let NirOp::Bind { type_, .. } = op {
                // Strip any `STATE T` suffix (plan-74): a stateful resource-union
                // bind (`Stream STATE Cursor`) names the same union as its bare
                // form, and the union close-symbol loop matches against the bare
                // union type name — so the base must be recorded or the stateful
                // bind's tag-dispatched close symbol is never defined.
                self.types.insert(type_.without_state().name().into_owned());
            }
            walk_op(self, op);
        }
    }
    Collector { types }.visit_ops(ops);
}

pub(super) fn platform_imports(
    module: &NirModule,
    platform: &dyn NativePlanPlatform,
) -> Vec<PlatformImport> {
    let mut imports = Vec::new();
    for import in platform.entry_imports(module) {
        push_platform_import(&mut imports, import);
    }
    for import in platform.entry_error_imports(module) {
        push_platform_import(&mut imports, import);
    }
    for function in &module.functions {
        collect_platform_imports_from_ops(
            platform,
            &nir::function_symbol(&function.name),
            &function.body,
            &mut imports,
        );
    }
    // bug-842: the closes `produced_resource_closes` adds to the runtime symbols.
    for close in produced_resource_closes(module) {
        for import in platform_imports_for_runtime_call(platform, close) {
            push_platform_import(&mut imports, import);
        }
    }
    if module_has_thread_owner(module) {
        for import in platform_imports_for_runtime_call(platform, "thread.drop") {
            push_platform_import(&mut imports, import);
        }
    }
    // A resource-union bind drops by dispatching to each variant's close op
    // (codegen-emitted on scope exit), so pull in every variant's close *imports* —
    // mirroring the `runtime_symbols` union block, which adds the close symbols.
    // The `NirOp::Bind` scan above only resolves `resource_close_function(type_)`,
    // which is `None` for the union itself (its variants are the resources), so
    // without this a scope-dropped resource union whose variant close needs a
    // unique import (e.g. audio's `_munmap`) fails the emitter's
    // `platform_imports.get("_X")` lookup on valid source (bug-209).
    for close in resource_union_variant_closes(module) {
        for import in platform_imports_for_runtime_call(platform, close) {
            push_platform_import(&mut imports, import);
        }
    }
    // The term:: auto-restore-on-exit (plan-01-term.md §6.5) emits `term::off`
    // even when the program never calls it explicitly. `term::off` now drives a
    // `tcsetattr` to restore the saved cooked line discipline (bug-149) and
    // presents the final frame through the `term::sync` helper, which re-reads the
    // terminal size via the TIOCGWINSZ `ioctl` (plan-35-C). Neither import is
    // visible to the function-body scan above (the body has no `term.off`/
    // `term.sync` call), so pull both helper import sets in whenever the module
    // uses any `term::` helper, mirroring the code layer's unconditional
    // `term::off`/`term::sync` emission.
    if runtime_symbols(module)
        .iter()
        .any(|symbol| symbol.starts_with("_mfb_rt_term_"))
    {
        for call in ["term.off", "term.sync"] {
            for import in platform_imports_for_runtime_call(platform, call) {
                push_platform_import(&mut imports, import);
            }
        }
    }
    for call in app_toolkit_calls(module) {
        for import in platform_imports_for_runtime_call(platform, call) {
            push_platform_import(&mut imports, import);
        }
    }
    // plan-130: imports a `--debug` report section's code needs. The report's own
    // stderr writes need none: every entry module already imports its platform's
    // write seam (`entry_error_imports`).
    for feature in crate::codegen::debug::active_features(module) {
        for call in feature.import_calls() {
            for import in platform_imports_for_runtime_call(platform, call) {
                push_platform_import(&mut imports, import);
            }
        }
    }
    // plan-130-D: OS calls a `--debug` report section makes directly (the `process`
    // section's `getrusage` / `K32GetProcessMemoryInfo`). Attributed to the program
    // entry for the same reason as the lock imports below.
    if let Some(entry) = platform
        .entry_imports(module)
        .first()
        .map(|import| import.required_by.clone())
    {
        for feature in crate::codegen::debug::active_features(module) {
            for import in feature.os_imports(platform, &entry) {
                push_platform_import(&mut imports, import);
            }
        }
    }
    // plan-130-C: a `--debug` report helper that takes a process-global lock (the arena
    // registry's register helper) calls the platform mutex through the thread seam, so
    // the program needs the lock/unlock imports (matching the Win32 SRW names as well as
    // the pthread ones). They are attributed to the program ENTRY, not the helper: every
    // native object plan turns an import's `required_by` into a relocation source and
    // accepts only plan-defined symbols (entry, functions, runtime and link symbols,
    // data), and a code-layer debug helper is none of those — the report's own `_write`
    // rides the entry's attribution the same way.
    // plan-179-C: the arena memory cap's map lock, taken by `_mfb_arena_alloc` and
    // `_mfb_arena_destroy` (code-layer helpers, so attributed to the entry like the
    // debug registry's lock below).
    if crate::codegen::runtime::arena_cap::arena_cap_enabled(module) {
        if let Some(entry) = platform
            .entry_imports(module)
            .first()
            .map(|import| import.required_by.clone())
        {
            for import in arena_lock_imports(platform) {
                push_platform_import(
                    &mut imports,
                    PlatformImport {
                        library: import.library,
                        symbol: import.symbol,
                        required_by: entry.clone(),
                    },
                );
            }
        }
    }
    for feature in crate::codegen::debug::active_features(module) {
        if feature.lock_helpers().is_empty() {
            continue;
        }
        let Some(entry) = platform
            .entry_imports(module)
            .first()
            .map(|import| import.required_by.clone())
        else {
            continue;
        };
        let lock_imports = arena_lock_imports(platform);
        for import in &lock_imports {
            push_platform_import(
                &mut imports,
                PlatformImport {
                    library: import.library.clone(),
                    symbol: import.symbol.clone(),
                    required_by: entry.clone(),
                },
            );
        }
    }
    // The `os::` env/pwd helpers serialize their libc-global access behind a
    // process-global mutex (bug-64), so a concurrent `os::setEnv` from another
    // MFBASIC thread cannot free/relocate the memory a reader is copying. Pull in
    // the same `pthread_mutex_lock`/`unlock` the thread runtime uses — reusing the
    // `thread.drop` import set gives the platform-correct symbol name and library
    // (`_pthread_mutex_*`/libSystem on macOS, libpthread/libc on Linux) without the
    // rest of the pthread surface. Each import is attributed to every env/pwd helper
    // the module actually emits (mirroring how `getenv` is imported once per using
    // helper), so the object-plan model records the call against a defined runtime
    // code unit. The mutex storage itself is a statically initialized writable
    // global emitted during code lowering.
    let env_lock_helpers = os_env_lock_helper_symbols(module);
    if !env_lock_helpers.is_empty() {
        let mutex_imports: Vec<PlatformImport> =
            platform_imports_for_runtime_call(platform, "thread.drop")
                .into_iter()
                .filter(|import| {
                    import.symbol.contains("pthread_mutex_lock")
                        || import.symbol.contains("pthread_mutex_unlock")
                })
                .collect();
        for helper in &env_lock_helpers {
            for import in &mutex_imports {
                push_platform_import(
                    &mut imports,
                    PlatformImport {
                        library: import.library.clone(),
                        symbol: import.symbol.clone(),
                        required_by: helper.clone(),
                    },
                );
            }
        }
    }
    if !module.link_functions.is_empty() {
        for import in platform.link_imports(nir::LINK_INIT_SYMBOL) {
            push_platform_import(&mut imports, import);
        }
    }
    if module.build_mode.is_app() {
        // App mode binds the toolkit the `_main` bootstrap drives: the Obj-C
        // runtime/AppKit/Foundation on macOS (plan-04-macos-app.md §6.5) or
        // GTK4/GObject/GLib/GIO on Linux (plan-05-linux-app.md §6.4). The platform
        // chooses; shared lowering just pulls in whatever it declares.
        for import in platform.app_mode_imports(
            module_uses_mouse(module),
            crate::codegen::engine::analysis::module_analysis::module_uses_canvas(module),
        ) {
            push_platform_import(&mut imports, import);
        }
        if module.debug.enabled {
            for import in platform.debug_app_mode_imports(
                crate::codegen::engine::analysis::module_analysis::module_uses_canvas(module),
            ) {
                push_platform_import(&mut imports, import);
            }
        }
        if crate::codegen::builtins::app::module_uses_app_window(module) {
            for import in platform.app_window_imports() {
                push_platform_import(&mut imports, import);
            }
        }
    }
    imports
}

/// The calls whose lowering takes the process-global env/pwd lock (bug-64,
/// bug-1608). The code layer's list, reused so the two cannot drift (plan-157-B
/// replaced a hand-synced copy here).
use crate::codegen::builtins::os::env_lock_calls;

/// The runtime helper symbols for the env/pwd helpers `module` actually emits, so
/// the pthread mutex imports can be attributed to each real caller (the object-plan
/// model records an import against the runtime code unit named by `required_by`).
fn os_env_lock_helper_symbols(module: &NirModule) -> Vec<String> {
    let symbols = runtime_symbols(module);
    env_lock_calls(&module.target)
        .filter_map(|call| {
            runtime::spec_for_call(call)
                .map(|spec| runtime::symbol_for_call(spec.helper, spec.call))
        })
        .filter(|helper| symbols.iter().any(|symbol| symbol == helper))
        .collect()
}

/// The built-in close op of each variant of every all-resource union `module`
/// binds. A resource-union bind drops by dispatching to its active variant's close
/// (codegen-emitted on scope exit), so each of those closes must be defined and
/// its platform imports present. bug-851: a `RESOURCE`-declared variant counts
/// toward an all-resource union, but its own close is a LINK thunk the module
/// already emits, so it adds nothing here.
fn resource_union_variant_closes(module: &NirModule) -> Vec<&'static str> {
    let bind_types = resource_union_names_in_use(module);
    let declared_resources =
        crate::codegen::engine::validation::validation::module_resource_names(module);
    let mut closes = Vec::new();
    for type_ in &module.types {
        if type_.kind != "union" || !bind_types.contains(&type_.name) || type_.variants.is_empty() {
            continue;
        }
        let variants: Vec<ParameterType> = type_
            .variants
            .iter()
            .map(|variant| ParameterType::declared(&variant.name))
            .collect();
        if !variants.iter().all(|variant| {
            crate::codegen::builtins::is_resource_type(variant)
                || declared_resources.contains(variant)
        }) {
            continue;
        }
        for variant in &variants {
            if let Some(close) = crate::codegen::builtins::resource_close_function(variant) {
                if !closes.contains(&close) {
                    closes.push(close);
                }
            }
        }
    }
    closes
}

/// bug-842: the builtin close op of every resource a call in `module` can hand back
/// — a call's static return type (a user function's declared return, else the
/// builtin registry's) walked through `RES`, `List`, `Map` and `Result` to its
/// resource leaves. Codegen closes such a result when nothing takes it (a discarded
/// call statement, an inline temporary), so the close must be defined even in a
/// program that binds no resource of that type. A user function's own resources
/// are bound inside its body, which defines their closes already; this adds the
/// ones only a call site can reach, e.g. `useIt(fs::createTempFile())`.
///
/// The walk also descends into declared records' fields and unions' variants, as
/// the codegen resource walk (`emit_for_each_resource`) does when it closes the
/// result: a call returning a union whose record variant holds a `RES fs::File`
/// field references `fs.close` even when the program never calls `fs` itself.
///
/// bug-1729: a global or a binding of a declared record or union is dropped by the
/// same walk, so the resources its record fields (a variant record's included) reach
/// count too, although no call need produce them. `canvas::DrawItem` is the case: its
/// `Picture` variant holds an image and its `Text` variant fonts, and a program that
/// only draws text still drops items through the image's close. A union of resources
/// is [`resource_union_variant_closes`]'s.
pub(crate) fn produced_resource_closes(module: &NirModule) -> Vec<&'static str> {
    use super::nir::visit::{walk_op, walk_value, NirVisitor};
    /// `bare` is whether a resource that is `type_` itself (its element, or a union
    /// variant that is one) counts, as opposed to one reached only through a record
    /// field.
    fn leaves(
        type_: &ParameterType,
        bare: bool,
        types: &HashMap<String, &super::nir::NirType>,
        expanded: &mut HashSet<(String, bool)>,
        out: &mut Vec<&'static str>,
    ) {
        match type_ {
            ParameterType::Res(inner) | ParameterType::ResultOf(inner) => {
                leaves(inner, bare, types, expanded, out)
            }
            ParameterType::ListOf(element) => leaves(element, bare, types, expanded, out),
            ParameterType::MapOf(_, value) => leaves(value, bare, types, expanded, out),
            other => {
                if let Some(close) = crate::codegen::builtins::resource_close_function(other) {
                    if bare && !out.contains(&close) {
                        out.push(close);
                    }
                    return;
                }
                let name = other.without_state().name().into_owned();
                let Some(declared) = types.get(&name) else {
                    return;
                };
                if !expanded.insert((name, bare)) {
                    return;
                }
                for field in &declared.fields {
                    leaves(&field.type_, true, types, expanded, out);
                }
                for variant in &declared.variants {
                    leaves(
                        &ParameterType::declared(&variant.name),
                        bare,
                        types,
                        expanded,
                        out,
                    );
                    for field in &variant.fields {
                        leaves(&field.type_, true, types, expanded, out);
                    }
                }
            }
        }
    }
    struct Calls<'m> {
        returns: HashMap<&'m str, &'m ParameterType>,
        types: HashMap<String, &'m super::nir::NirType>,
        /// The declared types already walked, by whether bare resources counted. One
        /// set for the whole module: the closes only accumulate, so a second walk of
        /// a type adds nothing, and every binding of a union of N variants walking
        /// it again was quadratic.
        expanded: HashSet<(String, bool)>,
        closes: Vec<&'static str>,
    }
    impl Calls<'_> {
        fn reach(&mut self, type_: &ParameterType, bare: bool) {
            leaves(
                type_,
                bare,
                &self.types,
                &mut self.expanded,
                &mut self.closes,
            );
        }
    }
    impl NirVisitor for Calls<'_> {
        fn visit_op(&mut self, op: &NirOp) {
            if let NirOp::Bind { type_, .. } = op {
                self.reach(type_, false);
            }
            walk_op(self, op);
        }
        fn visit_value(&mut self, value: &NirValue) {
            if let NirValue::Call { target, .. }
            | NirValue::CallResult { target, .. }
            | NirValue::RuntimeCall { target, .. } = value
            {
                let returned = match self.returns.get(target.as_str()) {
                    Some(type_) => Some((*type_).clone()),
                    None => crate::codegen::builtins::call_return_type(target),
                };
                if let Some(returned) = returned {
                    self.reach(&returned, true);
                }
            }
            walk_value(self, value);
        }
    }
    let mut calls = Calls {
        returns: module
            .functions
            .iter()
            .map(|function| (function.name.as_str(), &function.returns))
            .collect(),
        types: module
            .types
            .iter()
            .map(|type_| (type_.name.clone(), type_))
            .collect(),
        expanded: HashSet::new(),
        closes: Vec::new(),
    };
    for function in &module.functions {
        calls.visit_ops(&function.body);
    }
    for global in &module.globals {
        calls.reach(&global.type_, false);
    }
    calls.closes
}

pub(super) fn is_thread_type(type_: &ParameterType) -> bool {
    crate::codegen::engine::types::is_parent_thread_type(type_)
}

/// Whether some binding in `module` may drop a parent `Thread` view — the bindings
/// that plan `thread.drop`. A `Thread` parameter is not one: passing a view lends it,
/// so the callee drops nothing (plan-156-C).
pub(super) fn module_has_thread_owner(module: &NirModule) -> bool {
    module
        .functions
        .iter()
        .any(|function| ops_have_thread_owner(&function.body))
}

pub(super) fn ops_have_thread_owner(ops: &[NirOp]) -> bool {
    ops.iter().any(|op| match op {
        NirOp::Bind { type_, .. } | NirOp::StoreGlobal { type_, .. } => is_thread_type(&type_),
        NirOp::ForEach { type_, body, .. } => is_thread_type(&type_) || ops_have_thread_owner(body),
        NirOp::If {
            then_body,
            else_body,
            ..
        } => ops_have_thread_owner(then_body) || ops_have_thread_owner(else_body),
        NirOp::Match { cases, .. } => cases.iter().any(|case| ops_have_thread_owner(&case.body)),
        NirOp::While { body, .. } | NirOp::Trap { body, .. } => ops_have_thread_owner(body),
        NirOp::For { body, .. } | NirOp::DoUntil { body, .. } => ops_have_thread_owner(body),
        NirOp::Assign { .. }
        | NirOp::StateAssign { .. }
        | NirOp::Return { .. }
        | NirOp::ExitLoop { .. }
        | NirOp::ContinueLoop { .. }
        | NirOp::ExitProgram { .. }
        | NirOp::Fail { .. }
        | NirOp::Eval { .. } => false,
    })
}

/// The platform imports the runtime calls in `ops` need.
///
/// A [`NirVisitor`] overriding only what is specific to imports, so every value a statement
/// evaluates is reached by the one traversal ([`nir::visit::walk_op`]) and never by a list
/// kept here (bug-1508: this walk once skipped a `CASE` value).
pub(super) fn collect_platform_imports_from_ops(
    platform: &dyn NativePlanPlatform,
    required_by: &str,
    ops: &[NirOp],
    imports: &mut Vec<PlatformImport>,
) {
    PlatformImportScan {
        platform,
        required_by,
        imports,
    }
    .visit_ops(ops);
}

struct PlatformImportScan<'a> {
    platform: &'a dyn NativePlanPlatform,
    required_by: &'a str,
    imports: &'a mut Vec<PlatformImport>,
}

impl PlatformImportScan<'_> {
    fn push_all(&mut self, imports: Vec<PlatformImport>) {
        for import in imports {
            push_platform_import(self.imports, import);
        }
    }
}

impl NirVisitor for PlatformImportScan<'_> {
    fn visit_op(&mut self, op: &NirOp) {
        match op {
            // A `RES` binding drops its resource at scope end, which emits the
            // registered close helper. Collect that close's platform imports -
            // mirroring `collect_runtime_symbols`, which adds the close symbol.
            // Without this an implicitly-dropped resource whose close needs a
            // unique import (e.g. audio's `_munmap`) links with it missing.
            NirOp::Bind { type_, .. } => {
                if let Some(close) = crate::codegen::builtins::resource_close_function(type_) {
                    let imports = platform_imports_for_runtime_call(self.platform, close);
                    self.push_all(imports);
                }
                nir::visit::walk_op(self, op);
            }
            NirOp::ExitProgram { .. } => {
                nir::visit::walk_op(self, op);
                let imports = self.platform.program_exit_imports(self.required_by);
                self.push_all(imports);
            }
            _ => nir::visit::walk_op(self, op),
        }
    }

    fn visit_value(&mut self, value: &NirValue) {
        match value {
            NirValue::RuntimeCall { target, .. } => {
                if target != "typeName" && !runtime::is_native_direct_call(target) {
                    let imports = platform_imports_for_runtime_call(self.platform, target);
                    self.push_all(imports);
                }
            }
            // A helper-backed `CallResult` (inline `TRAP` on a built-in) pulls in
            // the same platform imports as the equivalent `RuntimeCall`.
            NirValue::Call { target, .. } | NirValue::CallResult { target, .. } => {
                let imports = if target != "typeName"
                    && !runtime::is_native_direct_call(target)
                    && runtime::helper_for_call(target).is_some()
                {
                    platform_imports_for_runtime_call(self.platform, target)
                } else {
                    self.platform.native_call_imports(target, self.required_by)
                };
                self.push_all(imports);
            }
            // `Float MOD Float` lowers to the in-tree exact `fmod` kernel
            // (builder_numeric::emit_float_fmod), so it no longer imports libm.
            _ => {}
        }
        nir::visit::walk_value(self, value);
    }
}

pub(super) fn platform_imports_for_runtime_call(
    platform: &dyn NativePlanPlatform,
    target: &str,
) -> Vec<PlatformImport> {
    let Some(spec) = runtime::spec_for_call(target) else {
        return Vec::new();
    };
    platform.runtime_imports(spec)
}

pub(super) fn collect_runtime_symbols_from_ops(ops: &[NirOp], symbols: &mut Vec<String>) {
    let mut constants = HashMap::new();
    collect_runtime_symbols_from_ops_with_constants(ops, symbols, &mut constants);
}

/// The `_mfb_rt_*` symbols the runtime calls in `ops` need, with `constants` the native
/// constants known on entry (updated by the top-level ops).
///
/// A [`NirVisitor`] that keeps the constant-tracking scope policy and nothing else, so every
/// value a statement evaluates is reached by the one traversal ([`nir::visit::walk_op`])
/// and never by a list kept here (bug-1508: this walk once skipped a `CASE` value).
pub(super) fn collect_runtime_symbols_from_ops_with_constants(
    ops: &[NirOp],
    symbols: &mut Vec<String>,
    constants: &mut HashMap<String, NirValue>,
) {
    nir::visit::walk_ops(&mut RuntimeSymbolScan { symbols, constants }, ops);
}

struct RuntimeSymbolScan<'a> {
    symbols: &'a mut Vec<String>,
    constants: &'a mut HashMap<String, NirValue>,
}

impl RuntimeSymbolScan<'_> {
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

impl NirVisitor for RuntimeSymbolScan<'_> {
    /// A nested block (a branch, a loop, a `TRAP` or a case body) runs in its own scope:
    /// the constants it learns do not escape it.
    fn visit_ops(&mut self, ops: &[NirOp]) {
        let outer = self.constants.clone();
        nir::visit::walk_ops(self, ops);
        *self.constants = outer;
    }

    fn visit_op(&mut self, op: &NirOp) {
        match op {
            NirOp::Bind {
                name, type_, value, ..
            } => {
                if let Some(close) = crate::codegen::builtins::resource_close_function(type_) {
                    if let Some(helper) = runtime::helper_for_call(close) {
                        push_unique(self.symbols, runtime::symbol_for_call(helper, close));
                    }
                }
                match value {
                    Some(value) => {
                        self.visit_value(value);
                        self.track(name, value);
                    }
                    None => {
                        self.constants.remove(name);
                    }
                }
            }
            NirOp::Assign { name, value } => {
                self.visit_value(value);
                self.track(name, value);
            }
            _ => nir::visit::walk_op(self, op),
        }
    }

    fn visit_value(&mut self, value: &NirValue) {
        match value {
            NirValue::RuntimeCall { helper, target, .. } => {
                if target != "typeName" && !runtime::is_native_direct_call(target) {
                    push_unique(self.symbols, runtime::symbol_for_call(*helper, target));
                }
            }
            // A helper-backed `CallResult` (inline `TRAP` on a built-in) invokes
            // the runtime helper directly, so its symbol must be defined just
            // like the equivalent `RuntimeCall` - except `typeName`, which folds to a
            // string constant and owns no helper symbol.
            NirValue::CallResult { target, .. }
                if target != "typeName" && !runtime::is_native_direct_call(target) =>
            {
                if let Some(helper) = runtime::helper_for_call(target) {
                    push_unique(self.symbols, runtime::symbol_for_call(helper, target));
                }
            }
            // No `.result`-means-Thread heuristic: `Thread.result` was removed
            // from the language, so a `.result` access is always a user
            // record/enum field and must not inject the Thread waitFor symbol
            // (bug-119).
            _ => {}
        }
        nir::visit::walk_value(self, value);
    }
}

pub(super) fn push_platform_import(imports: &mut Vec<PlatformImport>, import: PlatformImport) {
    if imports.iter().any(|existing| {
        existing.library == import.library
            && existing.symbol == import.symbol
            && existing.required_by == import.required_by
    }) {
        return;
    }
    imports.push(import);
}

pub(super) fn push_unique(values: &mut Vec<String>, value: String) {
    if !values.contains(&value) {
        values.push(value);
    }
}

/// The lock/unlock imports (pthread mutex, or the Win32 SRW pair) out of the thread
/// runtime's import set, so the platform-correct names and libraries come along.
fn arena_lock_imports(platform: &dyn NativePlanPlatform) -> Vec<PlatformImport> {
    platform_imports_for_runtime_call(platform, "thread.drop")
        .into_iter()
        .filter(|import| {
            [
                "pthread_mutex_lock",
                "pthread_mutex_unlock",
                "AcquireSRWLockExclusive",
                "ReleaseSRWLockExclusive",
            ]
            .contains(&import.symbol.trim_start_matches('_'))
        })
        .collect()
}
