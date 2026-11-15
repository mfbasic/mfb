//! plan-171-F: `MATCH` through a jump table. A match whose every arm is an
//! unguarded literal Integer/Byte, enum-member or union-member pattern, with at
//! least [`MIN_CASES`] distinct keys at least [`DENSITY_PERCENT`] dense over
//! their span, lowers to one key computation, an unsigned bounds check to the
//! default (`CASE ELSE`, or the match end) and a `br_table` whose holes point at
//! the default. An eligible match the table does not take whole is a sparse
//! switch (plan-189-A, Level 1, `match_switch.rs`): its keys are clustered by
//! `optimizer::switch_lowering` and dispatched by a binary search. Every other
//! match keeps the compare chain in `statement_dispatch.rs`. The arms are
//! lowered by [`CodeBuilder::lower_match_arm`], which every path shares.

use super::*;
use crate::optimizer::switch_lowering::{plan_clusters, Cluster};

/// Fewest distinct keys a table is worth: below it the chain's compares are as
/// cheap as the dispatch (Open Decision 1).
pub(crate) const MIN_CASES: usize = 4;
/// Keys per span slot, in percent, at or above which the table's holes are
/// worth their entries (Open Decision 1).
pub(crate) const DENSITY_PERCENT: u64 = 40;
/// Widest table: 1024 entries (4–5 KiB of code), and the bounds compare's
/// immediate (`span - 1`) fits every backend's `cmp` immediate.
pub(crate) const MAX_SPAN: u64 = 1024;
/// Largest `|min|` the rebase subtracts as an immediate (riscv64 `addi`'s
/// 12-bit range, the narrowest backend).
const MAX_REBASE: i64 = 2047;

/// How an eligible match dispatches.
pub(crate) enum Dispatch {
    /// Dense: rebase by `min`, bounds-check against the span, then index
    /// `entries` (an arm index, or `None` for a hole).
    Table {
        min: i64,
        entries: Vec<Option<usize>>,
    },
    /// Sparse (plan-189-A): a binary search over these clusters, ascending.
    Switch(Vec<Cluster>),
}

/// A match whose arms are all literal keys, and how it dispatches.
pub(crate) struct MatchTable {
    dispatch: Dispatch,
    /// The `CASE ELSE` arm's index (always the last arm), if any.
    else_arm: Option<usize>,
    /// A union scrutinee: the key is its tag word, not the value itself.
    union_tag: bool,
}

/// Which kind of key a pattern is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyKind {
    Integer,
    Enum,
    Union,
}

/// Whether `count` distinct keys spanning `min..=max` take a table: at least
/// [`MIN_CASES`] keys filling at least [`DENSITY_PERCENT`] of a span no wider
/// than [`MAX_SPAN`], with a rebase that fits an immediate. The one rule both
/// the whole-match table and a sparse switch's table clusters (plan-189-A) use.
pub(crate) fn table_range_fits(count: usize, min: i64, max: i64) -> bool {
    let Ok(span) = u64::try_from(i128::from(max) - i128::from(min) + 1) else {
        return false;
    };
    count >= MIN_CASES
        && span <= MAX_SPAN
        && (count as u64) * 100 >= span * DENSITY_PERCENT
        && min.unsigned_abs() <= MAX_REBASE as u64
}

/// The table for distinct `(key, arm)` pairs: its `min` and one entry per key
/// of the span (`Some(arm)`, or `None` for a hole), when [`table_range_fits`].
fn table_layout(keys: &[(i64, usize)]) -> Option<(i64, Vec<Option<usize>>)> {
    let min = keys.iter().map(|(key, _)| *key).min()?;
    let max = keys.iter().map(|(key, _)| *key).max()?;
    if !table_range_fits(keys.len(), min, max) {
        return None;
    }
    let span = (i128::from(max) - i128::from(min) + 1) as usize;
    let mut entries = vec![None; span];
    for &(key, arm) in keys {
        entries[(key - min) as usize] = Some(arm);
    }
    Some((min, entries))
}

/// plan-189-A: the clusters a sparse match dispatches over, when the
/// "Switch lowering strategies" row (Level 1) runs and they beat the compare
/// chain: at least [`MIN_CASES`] keys (a binary search's depth is below the
/// chain's length), or a bit-test cluster (several keys in one test). A match
/// with fewer keys and no bit test keeps the chain (Open Decision 1).
fn sparse_switch(keys: &[(i64, usize)]) -> Option<Vec<Cluster>> {
    if !crate::optimizer::level_enabled(1) {
        return None;
    }
    let clusters = plan_clusters(keys, table_range_fits, MAX_SPAN);
    let bit_test = clusters.iter().any(|c| matches!(c, Cluster::Bits { .. }));
    (keys.len() >= MIN_CASES || bit_test).then_some(clusters)
}

/// plan-171-F Phase 4: whether a hand-written dispatch over these distinct
/// keys would take a table ([`CodeBuilder::emit_table_dispatch`]), decided
/// before the caller mints any label so a chain that stays a chain keeps its
/// label numbering.
pub(crate) fn dispatch_fits_a_table(keys: &[i64]) -> bool {
    let pairs: Vec<(i64, usize)> = keys.iter().copied().zip(0..).collect();
    table_layout(&pairs).is_some()
}

impl CodeBuilder<'_> {
    /// The key a literal pattern compares — the same value
    /// `lower_match_compare` tests (an enum ordinal, a union tag, the integer
    /// itself) — or `None` for any pattern the table cannot dispatch on.
    fn match_table_key(&self, matched: &ValueResult, pattern: &NirValue) -> Option<(KeyKind, i64)> {
        use crate::codegen::memory::value::builder_value_semantics::MatchKey;
        match self.match_member_key(pattern) {
            Some(Ok(MatchKey::Enum(ordinal))) => {
                return Some((KeyKind::Enum, i64::try_from(ordinal).ok()?))
            }
            Some(Ok(MatchKey::Union(tag))) => {
                return Some((KeyKind::Union, i64::try_from(tag).ok()?))
            }
            // An unresolved member keeps the chain, which reports it.
            Some(Err(_)) => return None,
            None => {}
        }
        match pattern {
            NirValue::Const { type_, value }
                if matches!(matched.type_, ParameterType::Integer | ParameterType::Byte)
                    && matches!(type_, ParameterType::Integer | ParameterType::Byte) =>
            {
                Some((KeyKind::Integer, value.parse::<i64>().ok()?))
            }
            _ => None,
        }
    }

    /// The dispatch for `cases`, when the match is eligible (see the module
    /// doc): a table, or at Level 1 and above a sparse switch.
    pub(super) fn classify_match_table(
        &self,
        matched: &ValueResult,
        cases: &[NirMatchCase],
    ) -> Option<MatchTable> {
        // The key is read from the scrutinee's register (a constant scrutinee
        // keeps the chain, which stores whatever the value is first).
        if !matches!(
            matched.location,
            Operand::VReg { .. } | Operand::Phys { .. }
        ) {
            return None;
        }
        let mut kind: Option<KeyKind> = None;
        // (key, arm) in arm order; the first arm naming a key owns it.
        let mut keys: Vec<(i64, usize)> = Vec::new();
        let mut else_arm = None;
        for (arm, case) in cases.iter().enumerate() {
            if case.guard.is_some() || else_arm.is_some() {
                return None;
            }
            let patterns: &[NirValue] = match &case.pattern {
                NirMatchPattern::Else => {
                    else_arm = Some(arm);
                    continue;
                }
                NirMatchPattern::Value(pattern) => std::slice::from_ref(pattern),
                NirMatchPattern::OneOf(patterns) => patterns,
            };
            for pattern in patterns {
                let (pattern_kind, key) = self.match_table_key(matched, pattern)?;
                if kind.is_some_and(|kind| kind != pattern_kind) {
                    return None;
                }
                kind = Some(pattern_kind);
                if !keys.iter().any(|(seen, _)| *seen == key) {
                    keys.push((key, arm));
                }
            }
        }
        let kind = kind?;
        let dispatch = match table_layout(&keys) {
            Some((min, entries)) => Dispatch::Table { min, entries },
            None => Dispatch::Switch(sparse_switch(&keys)?),
        };
        Some(MatchTable {
            dispatch,
            else_arm,
            union_tag: kind == KeyKind::Union,
        })
    }

    /// The dispatch itself: `idx = key - min` (an `add_imm` for a negative
    /// `min`, nothing for 0), `cmp_imm idx, len - 1; b.hi default` (unsigned, so
    /// a key below `min` wraps above the range too), then `br_table idx` over
    /// `entries`.
    /// `out_of_range` is where a key outside the span goes; `None` when the
    /// key is already known to be inside it (a switch's search narrowed it,
    /// plan-189-A), which drops the compare.
    pub(super) fn emit_bounded_table(
        &mut self,
        key: Operand,
        min: i64,
        entries: &[String],
        out_of_range: Option<&str>,
    ) {
        let index = if min == 0 {
            key
        } else {
            let rebased = self.allocate_register();
            if min > 0 {
                self.emit(abi::subtract_immediate(&rebased, &key, min as usize));
            } else {
                self.emit(abi::add_immediate(
                    &rebased,
                    &key,
                    min.unsigned_abs() as usize,
                ));
            }
            Operand::from(rebased)
        };
        if let Some(out_of_range) = out_of_range {
            self.emit(abi::compare_immediate(
                &index,
                &(entries.len() - 1).to_string(),
            ));
            self.emit(abi::branch_hi(out_of_range).field("reason", "matchTableBounds"));
        }
        let scratch = self.allocate_register();
        let scratch2 = self.allocate_register();
        self.emit(abi::branch_table(&index, &scratch, &scratch2, entries));
        crate::optimizer::stats::count_jump_tables(1);
    }

    /// plan-171-F Phase 4: a hand-written dispatch on a kind/tag word. When the
    /// `(key, label)` arms are dense enough for a table (the `MATCH` rules:
    /// [`MIN_CASES`], [`DENSITY_PERCENT`], [`MAX_SPAN`]) this emits the bounded
    /// table — every other key to `default` — and returns `true`; otherwise it
    /// emits nothing and the caller keeps its compare chain. The first arm
    /// naming a key owns it, as in a chain.
    pub(crate) fn emit_table_dispatch(
        &mut self,
        key: &Operand,
        arms: &[(i64, String)],
        default: &str,
    ) -> bool {
        let mut keys: Vec<(i64, usize)> = Vec::new();
        for (arm, (key, _)) in arms.iter().enumerate() {
            if !keys.iter().any(|(seen, _)| seen == key) {
                keys.push((*key, arm));
            }
        }
        let Some((min, entries)) = table_layout(&keys) else {
            return false;
        };
        let entries: Vec<String> = entries
            .iter()
            .map(|entry| entry.map_or_else(|| default.to_string(), |arm| arms[arm].1.clone()))
            .collect();
        self.emit_bounded_table(key.clone(), min, &entries, Some(default));
        true
    }

    /// plan-171-F Phase 4: a hand-written `cmp key, k; b.eq label` chain
    /// followed by `b default`, or — when the keys fit — the same dispatch
    /// through a table ([`Self::emit_table_dispatch`]).
    pub(crate) fn emit_tag_dispatch(
        &mut self,
        key: &Operand,
        arms: &[(i64, String)],
        default: &str,
    ) {
        let keys: Vec<i64> = arms.iter().map(|(key, _)| *key).collect();
        if dispatch_fits_a_table(&keys) && self.emit_table_dispatch(key, arms, default) {
            return;
        }
        for (value, label) in arms {
            self.emit(abi::compare_immediate(key, &value.to_string()));
            self.emit(abi::branch_eq(label));
        }
        self.emit(abi::branch(default));
    }

    /// Lower an eligible match: the key once, then its dispatch — a table
    /// (`idx = key - min`, an unsigned `idx > span - 1` branch to the default,
    /// the `br_table`) or a sparse switch's search — then every arm under its
    /// own label in source order.
    pub(super) fn lower_match_table(
        &mut self,
        matched: &ValueResult,
        cases: &[NirMatchCase],
        table: &MatchTable,
        end_label: &str,
    ) -> Result<(), String> {
        let key = if table.union_tag {
            let tag = self.allocate_register();
            self.emit(abi::load_u64(&tag, &matched.location, 0));
            Operand::from(tag)
        } else {
            matched.location.clone()
        };
        let arm_labels: Vec<String> = cases.iter().map(|_| self.label("match_case")).collect();
        let default = match table.else_arm {
            Some(arm) => arm_labels[arm].clone(),
            None => end_label.to_string(),
        };
        match &table.dispatch {
            Dispatch::Table { min, entries } => {
                let entries: Vec<String> = entries
                    .iter()
                    .map(|entry| {
                        entry.map_or_else(|| default.clone(), |arm| arm_labels[arm].clone())
                    })
                    .collect();
                self.emit_bounded_table(key, *min, &entries, Some(&default));
            }
            Dispatch::Switch(clusters) => {
                self.emit_switch(&key, clusters, &arm_labels, &default);
            }
        }
        for (case, label) in cases.iter().zip(&arm_labels) {
            self.emit(abi::label(label));
            self.lower_match_arm(case, None, end_label)?;
        }
        Ok(())
    }

    /// One arm after its pattern matched: the union binds, the guard (a false
    /// guard branches to `next_label`, which only the chain has — a table never
    /// carries a guarded arm), the body, and the branch to `end_label`.
    pub(super) fn lower_match_arm(
        &mut self,
        case: &NirMatchCase,
        next_label: Option<&str>,
        end_label: &str,
    ) -> Result<(), String> {
        let constants_before_case = self.local_constants();
        let mut case_locals = self.locals.clone();
        let mut body_index = 0;
        while let Some(NirOp::Bind {
            name,
            type_,
            value: Some(NirValue::UnionExtract { .. }),
            ..
        }) = case.body.get(body_index)
        {
            let bind = &case.body[body_index..body_index + 1];
            self.lower_ops(bind)?;
            if let Some(local) = self.locals.get(name).cloned() {
                case_locals.insert(
                    name.clone(),
                    LocalValue {
                        type_: type_.clone(),
                        stack_offset: local.stack_offset,
                        constant: local.constant,
                        by_ref: local.by_ref,
                    },
                );
            }
            body_index += 1;
        }
        if let Some(guard) = &case.guard {
            let next_label = next_label
                .ok_or_else(|| "native code: a guarded MATCH arm has no next arm".to_string())?;
            let saved_locals = self.locals.clone();
            self.locals = case_locals.clone();
            let guard_value = self.lower_value(guard)?;
            self.emit(abi::compare_immediate(&guard_value.location, "0"));
            self.emit(abi::branch_eq(next_label).field("reason", "matchGuardFalse"));
            self.locals = saved_locals;
        }
        self.lower_ops(&case.body[body_index..])?;
        if !self.current_block_returns() {
            self.emit(abi::branch(end_label));
        }
        self.restore_local_constants(&constants_before_case);
        Ok(())
    }
}
