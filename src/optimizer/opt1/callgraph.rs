//! Interprocedural / global DCE (call-graph) — the Level-1 catalog row of that
//! name (`planning/optimizations.md`): remove every function no root reaches,
//! unreachable cycles (mutually recursive orphans) included.
//!
//! Removing a function that never runs cannot change a value, a trap or an
//! ordering: its code never executes, so nothing it could raise is observable.
//! MFBASIC has no stack traces and function values are not comparable, so the
//! missing code is invisible to the program. The one thing the walk must not
//! do is miss a caller, and the roots are therefore conservative:
//!
//! - the program entry ([`NirModule::entry`]);
//! - the global initializer function (`#mfb_init_globals_*`, every package's
//!   bindings merged into it) — it runs at startup and is never removed — and
//!   every function any global's initializer value mentions;
//! - every builtin helper that emitted native code enters by its bare reserved
//!   symbol rather than through a NIR call
//!   ([`natively_called_helpers_for`](crate::codegen::registry::natively_called_helpers_for)):
//!   a `crypto` lowering branches to an `_mfb_ifn_crypto_…` core, and the canvas
//!   graphics-thread trampoline to the render loop. That code is emitted for a
//!   CALL of a builtin member (`crypto.hash`, `canvas.startGraphics`), so a helper
//!   is a root exactly when a surviving function (or a global's initializer value)
//!   calls a member its descriptor declares
//!   ([`RegistryHelper::natively_called_by`](crate::codegen::registry::RegistryHelper)),
//!   found by iterating the reachability walk until no new helper is named — a
//!   helper's own body may call another member. An `IMPORT crypto` the program never
//!   calls therefore keeps none of the package (bug-1728), and a canvas program
//!   that loads no image compiles no PNG decoder (bug-1729);
//!
//! From the roots, the edges are [`plans::globals::reachable_from`]'s: a direct
//! call, any mention of a function as a value (`FunctionRef` / `Closure` — a
//! callback, a thread entry, a lambda), and a reached function's parameter
//! defaults. A function value only exists once the code that mentions it runs,
//! so a mention from reachable code keeps its function (a function that
//! escapes as a value is never removed), and a mention from a removed function
//! cannot create one.
//!
//! The declared runtime-helper groups are narrowed to what the survivors use
//! ([`prune_runtime_helpers`]). Everything else codegen derives per function — owned/destination variants,
//! closure descriptors, `construct.T` synthesis, string tables — is computed
//! from the surviving functions' bodies, so it stays consistent with the
//! removal by construction. A hidden by-symbol caller this list missed is not a
//! silent miscompile: the module still names the removed symbol, and the build
//! fails with `internal relocation target '…' is not defined`
//! (`NativeCodePlan::validate`) — or, for a NIR mention, the NIR validator's
//! "does not resolve".
//!
//! A module without an entry function (no program root to start from) is left
//! alone;
//! package builds never reach NIR at all (`.mfp` carries IR), so a package's
//! exports are never candidates.

use std::collections::HashSet;

use crate::target::shared::nir::visit::{walk_value, NirVisitor};
use crate::target::shared::nir::{NirModule, NirValue};

use super::plans;

/// Apply the row to the whole module. Self-guarded on its catalog level (1):
/// `-O0` keeps every function. The removal count feeds `optimizer::stats`.
pub(crate) fn eliminate(module: &mut NirModule) {
    if !crate::optimizer::level_enabled(1) {
        return;
    }
    let Some(mut roots) = roots(module) else {
        return;
    };
    let seeds: Vec<&NirValue> = module
        .globals
        .iter()
        .filter_map(|global| global.value.as_ref())
        .collect();
    // The by-symbol helpers are roots only for the members the survivors call, and a
    // helper's own body can call another member, so the walk repeats until it names no new one
    // (each pass adds at least one of the registry's finitely many helpers).
    let mut rooted: HashSet<String> = HashSet::new();
    let live = loop {
        let live = plans::globals::reachable_from(module, roots.clone(), seeds.iter().copied());
        let called = called_targets(module, &live, &seeds);
        let new: Vec<String> = crate::codegen::registry::natively_called_helpers_for(&called)
            .into_iter()
            .filter(|helper| rooted.insert(helper.clone()))
            .collect();
        if new.is_empty() {
            break live;
        }
        roots.extend(new);
    };
    let before = module.functions.len();
    // `retain` keeps the survivors in their original order, so emission order
    // (visible in `.ncode`) stays a function of the module alone.
    module
        .functions
        .retain(|function| live.contains(&function.name));
    let removed = before - module.functions.len();
    // Pruned even when no function was removed: the rows before this one drop
    // calls too (branch simplification folds `IF FALSE` around a program's only
    // `io::` call), and a helper only those calls used is otherwise declared and
    // unused.
    prune_runtime_helpers(module);
    crate::optimizer::stats::count_functions_eliminated(removed as u64);
}

/// Drop the runtime helpers nothing left in the module uses — those only removed
/// functions, or calls an earlier row dropped, used.
///
/// `runtime::required_helpers` declared the set from the IR, before any
/// function was removed, and `validate_nir` requires the declared set to be
/// exactly what the NIR uses — a helper declared and unused fails the build
/// ("NIR declares unused runtime helper"). So the declared list is narrowed to
/// the validator's own used set, keeping its order. A walk error leaves the list
/// alone: the module is invalid either way, and `validate_nir` reports it.
fn prune_runtime_helpers(module: &mut NirModule) {
    if let Ok(used) = crate::target::shared::validate::module_used_runtime_helpers(module) {
        module
            .runtime_helpers
            .retain(|helper| used.contains(helper));
    }
}

/// Every call target and function mention in the functions `live` names (their bodies and
/// parameter defaults) and in `seeds` (a global's initializer value): the builtin members the
/// program calls, which is what decides the natively-called helper roots. A superset is safe: a
/// helper kept for a mention that emits no lowering costs size, never correctness.
fn called_targets(
    module: &NirModule,
    live: &HashSet<String>,
    seeds: &[&NirValue],
) -> HashSet<String> {
    struct Targets(HashSet<String>);
    impl NirVisitor for Targets {
        fn visit_value(&mut self, value: &NirValue) {
            match value {
                NirValue::Call { target, .. }
                | NirValue::CallResult { target, .. }
                | NirValue::RuntimeCall { target, .. } => {
                    self.0.insert(target.clone());
                }
                NirValue::FunctionRef { name, .. } | NirValue::Closure { name, .. } => {
                    self.0.insert(name.clone());
                }
                _ => {}
            }
            walk_value(self, value);
        }
    }
    let mut targets = Targets(HashSet::new());
    for seed in seeds {
        targets.visit_value(seed);
    }
    for function in module
        .functions
        .iter()
        .filter(|function| live.contains(&function.name))
    {
        for default in function
            .params
            .iter()
            .filter_map(|param| param.default.as_ref())
        {
            targets.visit_value(default);
        }
        targets.visit_ops(&function.body);
    }
    targets.0
}

/// The names reachability starts from, or `None` for a module with no entry —
/// or one whose entry names no function, which `validate_nir` rejects anyway
/// ("NIR entry point … does not resolve to a function"): with no program root there is nothing to measure
/// reachability from, and emptying the module would only bury that diagnostic.
fn roots(module: &NirModule) -> Option<Vec<String>> {
    let entry = module
        .entry
        .as_ref()
        .filter(|entry| module.functions.iter().any(|f| f.name == entry.name))?;
    Some(vec![
        entry.name.clone(),
        crate::target::shared::nir::global_initializer_name(&module.project),
    ])
}

#[cfg(test)]
mod tests;
