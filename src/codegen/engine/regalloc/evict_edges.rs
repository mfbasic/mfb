//! The edge blocks an eviction around a terminator needs (bug-746, plan-171-F).
//! `linear_scan` saves an evicted victim before an instruction and restores it
//! after; after a terminator that "after" is only the fall-through, so each other
//! edge gets its own restoring block. Split out of `linear_scan.rs` (plan-176
//! file-size budget).

use crate::arch::ops::CodeOp;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::types::CodeInstruction;

use super::analysis;

/// The prefix of every label [`split`] mints, so the used-name set `linear_scan`
/// keeps need only hold the function's labels that start with it.
pub(super) const EVICT_LABEL_PREFIX: &str = "ra_evict_";

/// A label name not yet used in this function, derived from `base` (bug-746).
pub(super) fn fresh_label(used: &mut std::collections::HashSet<String>, base: &str) -> String {
    let mut name = base.to_string();
    let mut n = 0usize;
    while used.contains(&name) {
        n += 1;
        name = format!("{base}_{n}");
    }
    used.insert(name.clone());
    name
}

/// The retargeted edges of one evicting terminator.
pub(super) struct Edges {
    /// A conditional branch: `(original target, taken-edge label, join label)`.
    pub(super) taken: Option<(String, String, String)>,
    /// A `br_table`: `(original case, edge label)`, one per distinct case.
    pub(super) table: Vec<(String, String)>,
}

/// Retarget `substituted`'s edges when it is a terminator the allocator had to
/// evict around (`evicting`), and say which edge blocks the caller must emit.
///
/// bug-746: a conditional branch that reads a register is a block terminator
/// with TWO successors (only rv64's `rv.br` names registers; every flag-reading
/// branch has no register operand, so never evicts). The victim restore emitted
/// after it runs on the fall-through edge only, so split the taken edge: branch
/// to a fresh label that restores the victims and then jumps to the original
/// target.
///
/// plan-171-F: a `br_table` reads a register too, and has no fall-through at
/// all — the restores emitted after it never run. Route each distinct `case`
/// through its own restoring edge block.
pub(super) fn split(
    substituted: &mut CodeInstruction,
    i: usize,
    evicting: bool,
    label_names: &mut std::collections::HashSet<String>,
) -> Edges {
    let mut edges = Edges {
        taken: None,
        table: Vec::new(),
    };
    if !evicting {
        return edges;
    }
    if analysis::is_block_terminator(substituted.op)
        && !analysis::is_unconditional_terminator(substituted.op)
    {
        let target = substituted
            .get("target")
            .expect("a conditional branch names its target");
        let taken = fresh_label(label_names, &format!("{EVICT_LABEL_PREFIX}{i}_taken"));
        let join = fresh_label(label_names, &format!("{EVICT_LABEL_PREFIX}{i}_join"));
        for (name, operand) in substituted.fields.iter_mut() {
            if *name == "target" {
                *operand = Operand::from(taken.as_str());
            }
        }
        edges.taken = Some((target, taken, join));
    }
    if substituted.op == CodeOp::BrTable {
        for (name, operand) in substituted.fields.iter_mut() {
            if *name != "case" {
                continue;
            }
            let target = operand.rendered().into_owned();
            let edge = match edges.table.iter().find(|(original, _)| *original == target) {
                Some((_, edge)) => edge.clone(),
                None => {
                    let edge = fresh_label(
                        label_names,
                        &format!("{EVICT_LABEL_PREFIX}{i}_case{}", edges.table.len()),
                    );
                    edges.table.push((target, edge.clone()));
                    edge
                }
            };
            *operand = Operand::from(edge.as_str());
        }
    }
    edges
}
