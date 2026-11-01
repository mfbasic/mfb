//! plan-171-F: `MATCH` through a jump table. A match whose every arm is an
//! unguarded literal Integer/Byte, enum-member or union-member pattern, with at
//! least [`MIN_CASES`] distinct keys at least [`DENSITY_PERCENT`] dense over
//! their span, lowers to one key computation, an unsigned bounds check to the
//! default (`CASE ELSE`, or the match end) and a `br_table` whose holes point at
//! the default. Every other match keeps the compare chain in
//! `statement_dispatch.rs`. The arms are lowered by [`CodeBuilder::lower_match_arm`],
//! which both paths share.

use super::*;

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

/// How a dense match dispatches: rebase by `min`, bounds-check against `span`,
/// then index `entries` (an arm index, or `None` for a hole).
pub(crate) struct MatchTable {
    min: i64,
    entries: Vec<Option<usize>>,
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

/// The table for distinct `(key, arm)` pairs: its `min` and one entry per key
/// of the span (`Some(arm)`, or `None` for a hole), when there are at least
/// [`MIN_CASES`] keys filling at least [`DENSITY_PERCENT`] of a span no wider
/// than [`MAX_SPAN`] and the rebase fits an immediate.
fn table_layout(keys: &[(i64, usize)]) -> Option<(i64, Vec<Option<usize>>)> {
    if keys.len() < MIN_CASES {
        return None;
    }
    let min = keys.iter().map(|(key, _)| *key).min()?;
    let max = keys.iter().map(|(key, _)| *key).max()?;
    let span = u64::try_from(i128::from(max) - i128::from(min) + 1).ok()?;
    if span > MAX_SPAN
        || (keys.len() as u64) * 100 < span * DENSITY_PERCENT
        || min.unsigned_abs() > MAX_REBASE as u64
    {
        return None;
    }
    let mut entries = vec![None; span as usize];
    for &(key, arm) in keys {
        entries[(key - min) as usize] = Some(arm);
    }
    Some((min, entries))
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
        match pattern {
            NirValue::MemberAccess { target, member } => {
                let NirValue::Local(type_name) = target.as_ref() else {
                    return None;
                };
                let ordinal = self
                    .type_model
                    .enum_members
                    .get(&(ParameterType::declared(type_name), member.clone()))?;
                Some((KeyKind::Enum, i64::try_from(*ordinal).ok()?))
            }
            NirValue::Local(variant)
                if self
                    .type_model
                    .union_variants
                    .contains_key(&ParameterType::declared(variant)) =>
            {
                let tag = self
                    .type_model
                    .union_variant_tags
                    .get(&ParameterType::declared(variant))?;
                Some((KeyKind::Union, i64::try_from(*tag).ok()?))
            }
            NirValue::Const { type_, value }
                if matches!(matched.type_, ParameterType::Integer | ParameterType::Byte)
                    && matches!(type_, ParameterType::Integer | ParameterType::Byte) =>
            {
                Some((KeyKind::Integer, value.parse::<i64>().ok()?))
            }
            _ => None,
        }
    }

    /// The table for `cases`, when the match is eligible (see the module doc).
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
        let (min, entries) = table_layout(&keys)?;
        Some(MatchTable {
            min,
            entries,
            else_arm,
            union_tag: kind == KeyKind::Union,
        })
    }

    /// The dispatch itself: `idx = key - min` (an `add_imm` for a negative
    /// `min`, nothing for 0), `cmp_imm idx, len - 1; b.hi default` (unsigned, so
    /// a key below `min` wraps above the range too), then `br_table idx` over
    /// `entries`.
    fn emit_bounded_table(&mut self, key: Operand, min: i64, entries: &[String], default: &str) {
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
        self.emit(abi::compare_immediate(
            &index,
            &(entries.len() - 1).to_string(),
        ));
        self.emit(abi::branch_hi(default).field("reason", "matchTableBounds"));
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
        self.emit_bounded_table(key.clone(), min, &entries, default);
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

    /// Lower an eligible match: the key once, `idx = key - min`, an unsigned
    /// `idx > span - 1` branch to the default, the `br_table`, then every arm
    /// under its own label in source order.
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
        let entries: Vec<String> = table
            .entries
            .iter()
            .map(|entry| entry.map_or_else(|| default.clone(), |arm| arm_labels[arm].clone()))
            .collect();
        self.emit_bounded_table(key, table.min, &entries, &default);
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
