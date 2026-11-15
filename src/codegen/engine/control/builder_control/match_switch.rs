//! plan-189-A: "Switch lowering strategies" (Level 1). A `MATCH` whose arms are
//! all unguarded literal keys (the jump table's eligibility, plan-171-F) but
//! whose keys are too sparse for one table dispatches over the clusters
//! `optimizer::switch_lowering::plan_clusters` made of them: a balanced binary
//! search on the clusters' lower bounds down to leaves of at most
//! [`LEAF_CLUSTERS`] clusters, each tested in turn — a single key by one
//! compare, a dense sub-range by its own `br_table`, a bit-test cluster by
//! `1 << (key - base)` against one mask per arm. A value no cluster names goes
//! to the default (`CASE ELSE`, or the match end). Each key still reaches the
//! arm that named it first, so the match means what the compare chain meant.

use super::*;
use crate::optimizer::switch_lowering::{Cluster, LEAF_CLUSTERS};

/// The widest key compared as an immediate: riscv64's 12-bit `addi`/`slti`
/// range, the narrowest backend's (`cmp_imm` of a negative value is not taken
/// at all). Every other key is materialized first, as the compare chain does.
const MAX_COMPARE_IMMEDIATE: i64 = 2047;

/// What the search knows about the key on entry to a subtree: `lower..=upper`
/// (`None` = unbounded on that side).
#[derive(Clone, Copy)]
struct KeyRange {
    lower: Option<i64>,
    upper: Option<i64>,
}

impl KeyRange {
    /// Whether every key in the range lies in `min..=max`.
    fn within(self, min: i64, max: i64) -> bool {
        self.lower.is_some_and(|lower| lower >= min) && self.upper.is_some_and(|upper| upper <= max)
    }
}

impl CodeBuilder<'_> {
    /// Dispatch `key` over `clusters` (ascending, disjoint) to
    /// `arm_labels[arm]`, every other value to `default`.
    pub(super) fn emit_switch(
        &mut self,
        key: &Operand,
        clusters: &[Cluster],
        arm_labels: &[String],
        default: &str,
    ) {
        let unbounded = KeyRange {
            lower: None,
            upper: None,
        };
        self.emit_cluster_search(key, clusters, unbounded, arm_labels, default);
        crate::optimizer::stats::count_switch_lowerings(1);
    }

    /// A subtree of the search: a leaf tests its clusters in turn and then
    /// branches to `default`; a wider subtree splits at its middle cluster's
    /// lower bound (`key >= pivot` takes the right half).
    fn emit_cluster_search(
        &mut self,
        key: &Operand,
        clusters: &[Cluster],
        range: KeyRange,
        arm_labels: &[String],
        default: &str,
    ) {
        if clusters.len() <= LEAF_CLUSTERS {
            for cluster in clusters {
                if self.emit_cluster(key, cluster, range, arm_labels, default) {
                    return;
                }
            }
            self.emit(abi::branch(default));
            return;
        }
        let middle = clusters.len() / 2;
        let pivot = clusters[middle].low();
        let right = self.label("match_search");
        self.emit_compare_key(key, pivot);
        self.emit(abi::branch_ge(&right).field("reason", "matchSearch"));
        // The left half's clusters all lie below `pivot`, so `pivot - 1` exists.
        let left_range = KeyRange {
            upper: Some(pivot - 1),
            ..range
        };
        self.emit_cluster_search(key, &clusters[..middle], left_range, arm_labels, default);
        self.emit(abi::label(&right));
        let right_range = KeyRange {
            lower: Some(pivot),
            ..range
        };
        self.emit_cluster_search(key, &clusters[middle..], right_range, arm_labels, default);
    }

    /// One cluster of a leaf. Returns `true` when it ended the block (every key
    /// in `range` was decided), so the rest of the leaf is unreachable.
    fn emit_cluster(
        &mut self,
        key: &Operand,
        cluster: &Cluster,
        range: KeyRange,
        arm_labels: &[String],
        default: &str,
    ) -> bool {
        match cluster {
            Cluster::Single { key: value, arm } => {
                if range.within(*value, *value) {
                    self.emit(abi::branch(&arm_labels[*arm]));
                    return true;
                }
                self.emit_compare_key(key, *value);
                self.emit(abi::branch_eq(&arm_labels[*arm]));
                false
            }
            Cluster::Table { min, max, entries } => {
                let entries: Vec<String> = entries
                    .iter()
                    .map(|entry| {
                        entry.map_or_else(|| default.to_string(), |arm| arm_labels[arm].clone())
                    })
                    .collect();
                if range.within(*min, *max) {
                    self.emit_bounded_table(key.clone(), *min, &entries, None);
                    return true;
                }
                let next = self.label("match_cluster_next");
                self.emit_bounded_table(key.clone(), *min, &entries, Some(&next));
                self.emit(abi::label(&next));
                false
            }
            Cluster::Bits {
                base, max, tests, ..
            } => {
                let in_range = range.within(*base, *max);
                let index = self.rebase_key(key, *base);
                let next = (!in_range).then(|| self.label("match_cluster_next"));
                if let Some(next) = &next {
                    // Unsigned, so a key below `base` wraps above the word too.
                    self.emit(abi::compare_immediate(&index, &(max - base).to_string()));
                    self.emit(abi::branch_hi(next).field("reason", "matchBitTestBounds"));
                }
                let one = self.allocate_register();
                self.emit(abi::move_immediate(&one, "Integer", "1"));
                let bit = self.allocate_register();
                self.emit(abi::shift_left_variable(&bit, &one, &index));
                for (mask, arm) in tests {
                    let mask_register = self.allocate_register();
                    self.emit(abi::move_immediate(
                        &mask_register,
                        "Integer",
                        &mask.to_string(),
                    ));
                    let hit = self.allocate_register();
                    self.emit(abi::and_registers(&hit, &bit, &mask_register));
                    self.emit(abi::compare_immediate(&hit, "0"));
                    self.emit(abi::branch_ne(&arm_labels[*arm]));
                }
                // A key in the word that no mask names is no other cluster's
                // either (the clusters are disjoint and the earlier ones were
                // tested first), so it goes to the default.
                self.emit(abi::branch(default));
                match next {
                    Some(next) => {
                        self.emit(abi::label(&next));
                        false
                    }
                    None => true,
                }
            }
        }
    }

    /// `key - base` in a register (`key` itself for a 0 base). Wrapping, so the
    /// unsigned bounds compare after it is exact for every key.
    fn rebase_key(&mut self, key: &Operand, base: i64) -> Operand {
        if base == 0 {
            return key.clone();
        }
        let rebased = self.allocate_register();
        if (1..=MAX_COMPARE_IMMEDIATE).contains(&base) {
            self.emit(abi::subtract_immediate(&rebased, key, base as usize));
        } else if (-MAX_COMPARE_IMMEDIATE..0).contains(&base) {
            self.emit(abi::add_immediate(
                &rebased,
                key,
                base.unsigned_abs() as usize,
            ));
        } else {
            let base_register = self.allocate_register();
            self.emit(abi::move_immediate(
                &base_register,
                "Integer",
                &(base as u64).to_string(),
            ));
            self.emit(abi::subtract_registers(&rebased, key, &base_register));
        }
        Operand::from(rebased)
    }

    /// Set the flags from the signed compare of `key` with `value`: an
    /// immediate when it fits every backend, else through a register.
    fn emit_compare_key(&mut self, key: &Operand, value: i64) {
        if (0..=MAX_COMPARE_IMMEDIATE).contains(&value) {
            self.emit(abi::compare_immediate(key, &value.to_string()));
            return;
        }
        let constant = self.allocate_register();
        // `mov_imm` takes the two's-complement bits, spelled unsigned.
        self.emit(abi::move_immediate(
            &constant,
            "Integer",
            &(value as u64).to_string(),
        ));
        self.emit(abi::compare_registers(key, &constant));
    }
}
