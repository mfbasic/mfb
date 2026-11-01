//! "Identical code folding" (Level 1, stage `codegen`; plan-188-D).
//!
//! Monomorphization, package helpers and platform variants leave functions
//! whose finished machine code is identical. After every function of a module
//! is finalized, [`fold`] keeps one function of each identical group and
//! redirects every reference to a removed symbol to that survivor.
//!
//! **Identity.** Two functions fold only when their [`fold_key`]s are equal:
//! the same instructions (op and every field, in order), where a field naming
//! one of the function's own labels is replaced by the label's first-appearance
//! index and a field naming the function's own symbol by `SELF`; the same frame
//! (stack size, callee-saved set); the same stack slots; and the same
//! relocations (target with self as `SELF`, intent, binding, library). Labels
//! are per-function (`encode_plan` clears its label table per function), so
//! their spelling is the only thing the key may ignore. Every symbol a function
//! names is compared literally, so two functions that call different helpers
//! never fold.
//!
//! **Why behavior is preserved.** The survivor executes the same instructions
//! with the same relocated operands as each removed copy. MFBASIC cannot
//! compare function values (`mfb spec language types` §4.11), and a function
//! value is a closure descriptor in data (`_mfb_closure_desc_*`), not the code
//! address, so no program can observe that two functions now share an address.
//! Data objects carry no relocations, so no data names a function symbol; a
//! reference the redirect missed would fail `NativeCodePlan::validate` ("internal
//! relocation target … is not defined") or the encoder, never miscompile.
//!
//! **Symbols.** A build without `--debug` writes no function names at all
//! (`mfb spec tooling debugger`), so nothing that symbolizes an address can see
//! a fold. A `--debug` build folds nothing and keeps every symbol, and `-O0`
//! folds nothing. The program entry `_main` is never removed.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::arch::ops::CodeOp;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::types::CodeFunction;

/// The catalog level of the row.
const LEVEL: u8 = 1;

/// Whether the row runs: at `-O1` and above, and never in a `--debug` build.
pub(crate) fn enabled(debug: bool) -> bool {
    #[cfg(test)]
    if SUSPENDED.with(std::cell::Cell::get) {
        return false;
    }
    !debug && crate::optimizer::level_enabled(LEVEL)
}

// A codegen test that asks what a lowering EMITS (every backend emits the whole
// canvas surface; one environment routine per capturing closure) reads the
// plan's function list, which this row shrinks after lowering is done.
// Suspending only this row on the lowering thread lets such a test see the
// lowering's output at the shipped level, every other row on. Thread-local for
// the reason `optimizer::with_opt_level` is.
#[cfg(test)]
thread_local! {
    static SUSPENDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `body` with this row off on this thread only.
#[cfg(test)]
pub(crate) fn without_folding<T>(body: impl FnOnce() -> T) -> T {
    let previous = SUSPENDED.with(|slot| slot.replace(true));
    let result = body();
    SUSPENDED.with(|slot| slot.set(previous));
    result
}

/// Fold every group of functions with equal [`fold_key`]s into one survivor
/// and redirect every instruction field and relocation that named a removed
/// symbol. Repeats until a round folds nothing (a redirect can make two
/// callers identical). Returns the number of functions removed. A no-op unless
/// [`enabled`]`(debug)`, and for a module with no program entry (`entry_symbol`
/// `None`): only a program is encoded into an image, and a module without one
/// may have its symbols named from outside the plan.
pub(crate) fn fold(
    functions: &mut Vec<CodeFunction>,
    entry_symbol: Option<&str>,
    debug: bool,
) -> u64 {
    if !enabled(debug) || entry_symbol.is_none() {
        return 0;
    }
    let mut removed_total = 0u64;
    loop {
        let redirect = fold_round(functions, entry_symbol);
        if redirect.is_empty() {
            break;
        }
        removed_total += redirect.len() as u64;
        functions.retain(|function| !redirect.contains_key(&function.symbol));
        for function in functions.iter_mut() {
            redirect_references(function, &redirect);
        }
    }
    crate::optimizer::stats::count_identical_functions_folded(removed_total);
    removed_total
}

/// One round: group the functions by key and map each removed symbol to its
/// group's survivor — the entry symbol if the group holds it, otherwise the
/// earliest member in plan order.
fn fold_round(functions: &[CodeFunction], entry_symbol: Option<&str>) -> HashMap<String, String> {
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, function) in functions.iter().enumerate() {
        groups.entry(fold_key(function)).or_default().push(index);
    }
    let mut redirect = HashMap::new();
    for members in groups.values().filter(|members| members.len() > 1) {
        let survivor = members
            .iter()
            .copied()
            .find(|&index| Some(functions[index].symbol.as_str()) == entry_symbol)
            .unwrap_or(members[0]);
        for &index in members {
            if index != survivor {
                redirect.insert(
                    functions[index].symbol.clone(),
                    functions[survivor].symbol.clone(),
                );
            }
        }
    }
    redirect
}

/// The labels `function` defines.
fn own_labels(function: &CodeFunction) -> HashSet<String> {
    function
        .instructions
        .iter()
        .filter(|instruction| instruction.op == CodeOp::Label)
        .filter_map(|instruction| instruction.get("name"))
        .collect()
}

/// The fold key of plan-188-D §4.1. Separators are ASCII control characters no
/// operand spelling contains, so distinct keys never render alike.
pub(crate) fn fold_key(function: &CodeFunction) -> String {
    let labels = own_labels(function);
    let mut label_index: HashMap<String, usize> = HashMap::new();
    let mut key = String::new();
    for instruction in &function.instructions {
        key.push_str(instruction.op.mnemonic());
        for (name, operand) in &instruction.fields {
            key.push('\x1f');
            key.push_str(name);
            key.push('=');
            let rendered = operand.rendered();
            if labels.contains(rendered.as_ref()) {
                let next = label_index.len();
                let index = *label_index.entry(rendered.into_owned()).or_insert(next);
                key.push_str(&format!("\x02L{index}"));
            } else if rendered == function.symbol {
                key.push_str("\x02SELF");
            } else {
                key.push_str(&rendered);
            }
        }
        key.push('\x1e');
    }
    key.push_str(&format!(
        "\x1dframe {} {:?}\x1dslots",
        function.frame.stack_size, function.frame.callee_saved
    ));
    for slot in &function.stack_slots {
        key.push_str(&format!("\x1f{}:{}@{}", slot.name, slot.type_, slot.offset));
    }
    key.push_str("\x1drelocs");
    for relocation in &function.relocations {
        let to = if relocation.to == function.symbol {
            "\x02SELF"
        } else {
            relocation.to.as_str()
        };
        key.push_str(&format!(
            "\x1f{to} {} {} {:?}",
            relocation.kind.name(),
            relocation.binding,
            relocation.library
        ));
    }
    key
}

/// Rewrite every instruction field and relocation of `function` naming a
/// removed symbol to its survivor. A field naming one of the function's own
/// labels is a label even when it is spelled like a function symbol
/// (`_mfb_macapp_reconcile` branches to a local label `_mfb_macapp_reconcile_canvas`),
/// so it is left alone.
fn redirect_references(function: &mut CodeFunction, redirect: &HashMap<String, String>) {
    let labels = own_labels(function);
    for instruction in &mut function.instructions {
        for (_, operand) in &mut instruction.fields {
            if let Operand::Raw(text) = operand {
                if labels.contains(&**text) {
                    continue;
                }
                if let Some(survivor) = redirect.get(&**text) {
                    *operand = Operand::Raw(survivor.as_str().into());
                }
            }
        }
    }
    for relocation in &mut function.relocations {
        if let Some(survivor) = redirect.get(&relocation.to) {
            relocation.to = survivor.clone();
        }
    }
}

#[cfg(test)]
mod tests;
