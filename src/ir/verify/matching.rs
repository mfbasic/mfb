use super::*;

impl TypeEnv {
    // 9. Match exhaustiveness + patterns
    // ===========================================================================

    /// Reject a `MATCH` on an enum or union that neither covers every
    /// member/variant nor has an unguarded catch-all (the former source checker's
    /// `TYPE_MATCH_NOT_EXHAUSTIVE`). On decoded package IR this is a
    /// memory-safety gate: a non-exhaustive match falls through with no arm
    /// selected, leaving a typed value uninitialized. Only checked when the
    /// scrutinee resolves to a known enum/union with a complete member set
    /// (Result-matches lower to a Boolean flag and are skipped); guarded cases
    /// do not count toward coverage, matching the source rule.
    pub(super) fn check_match_exhaustive(
        &self,
        value: &IrValue,
        cases: &[super::super::IrMatchCase],
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) {
        let Some(ty) = self.infer_type(value, locals) else {
            return;
        };
        let base = resource_base_type(&ty);
        // The internal `#Result OF T` has no user-visible members to cover (a call
        // scrutinee auto-unwraps to its value, §9), so it is not checked for
        // exhaustiveness. Unknown types are skipped as always.
        //
        // plan-111-B: these four were decided on the RENDERED name — the last of
        // them by handing that name to `codegen::engine::types::is_result_type`,
        // which parsed it straight back. `is_result_type(&t.name())` is
        // `matches!(t, ResultOf(_))` by the `parse`↔`name` round trip, so the
        // whole guard is a variant question. `Unknown` keeps both spellings it
        // could arrive as: the variant, and a decoded-IR `Named("Unknown")`,
        // which is what the string compare accepted.
        if matches!(base, ParameterType::Unknown | ParameterType::ResultOf(_))
            || base.is_named("Unknown")
        {
            return;
        }
        // Still a NAME below here: `union_variants` / `enums` / `unions` are
        // `String`-keyed symbol tables. plan-111-C re-keys them.
        let ty = base.name().into_owned();
        if ty.is_empty() {
            return;
        }
        // bug-632: anything a user reads spells a type the way source writes it
        // (`shapes::Item`), not by its internal identity (`shapes.Item`) —
        // bug-605's rule. The table keys above stay in the name domain.
        let ty_display = base.display();
        // The complete member/variant set, and whether it is a union (for the
        // diagnostic wording). Any other *known* type is an open type: only an
        // unguarded CASE ELSE can make its MATCH exhaustive.
        let (all, is_union) = if let Some(variants) = self.union_variants(&base) {
            (variants, true)
        } else if let Some(members) = self.enums.get(&base) {
            (members.clone(), false)
        } else {
            if !cases.iter().any(|case| {
                case.guard.is_none() && matches!(case.pattern, super::super::IrMatchPattern::Else)
            }) {
                self.emit(
                    "TYPE_MATCH_NOT_EXHAUSTIVE",
                    format!("MATCH on open type {ty_display} requires an unguarded CASE ELSE."),
                );
            }
            return;
        };
        let (covered, has_unguarded_else) = super::fold_match_coverage(cases);
        if has_unguarded_else {
            return; // unguarded catch-all makes the MATCH exhaustive
        }
        if all.difference(&covered).next().is_none() {
            return;
        }
        // Missing-member lists mirror the former source checker's wording exactly: unions list
        // the uncovered variants in declaration order; enums list sorted
        // `Type.member` names.
        let missing = if is_union {
            let mut ordered: Vec<String> = self
                .unions
                .get(&base)
                .map(|info| {
                    info.variant_order
                        .iter()
                        .filter(|v| !covered.contains(*v))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            // Variants reached through INCLUDES have no declaration slot here;
            // append them sorted so the list is complete and deterministic.
            let mut extra: Vec<String> = all
                .difference(&covered)
                .filter(|v| !ordered.contains(v))
                .cloned()
                .collect();
            extra.sort();
            ordered.extend(extra);
            // Each missing VARIANT is a type name of its own, so each takes the
            // source spelling; the enum arm below qualifies the type and appends
            // a member, which is not a package qualifier.
            ordered
                .iter()
                .map(|variant| variant.replace('.', "::"))
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            let mut members: Vec<String> = all
                .difference(&covered)
                .map(|m| format!("{ty_display}.{m}"))
                .collect();
            members.sort();
            members.join(", ")
        };
        let detail = if is_union {
            format!(
                "MATCH on UNION `{ty_display}` does not cover {missing}; add unguarded CASE arms or CASE ELSE."
            )
        } else {
            format!(
                "MATCH on enum `{ty_display}` does not cover {missing}; add unguarded CASE arms or CASE ELSE."
            )
        };
        self.emit("TYPE_MATCH_NOT_EXHAUSTIVE", detail);
    }

    /// the former source checker's `TYPE_MATCH_PATTERN_MISMATCH` on the IR: a CASE pattern
    /// must fit the scrutinee — a union CASE must name one of the union's
    /// variants, a type-named CASE requires a union scrutinee, and a literal
    /// pattern's type must be compatible with the scrutinee type. Unknown
    /// scrutinee or pattern types are skipped (sound skip-if-unknown).
    pub(super) fn check_match_patterns(
        &self,
        value: &IrValue,
        cases: &[super::super::IrMatchCase],
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) {
        let Some(scrutinee) = self.infer_type(value, locals) else {
            return;
        };
        let scrutinee = resource_base_type(&scrutinee);
        // The union table is keyed by type NAME, and the diagnostics below quote
        // the scrutinee; render once.
        let scrutinee_name = scrutinee.name();
        if scrutinee_name.is_empty() || matches!(scrutinee, ParameterType::Unknown) {
            return;
        }
        let union_variants = self.union_variants(&scrutinee);
        // bug-1940/1983: a value arm over a non-comparable scrutinee is refused
        // once per arm, whichever of a one-of list's elements reaches it first.
        let value_arm_reported = std::cell::Cell::new(false);
        let check_pattern = |v: &IrValue| {
            // A pattern that names a declared type is a union-variant arm. A
            // union arm lowers to a bare `Local` spelled as the variant's type
            // name (`ir::lower`'s `HirMatchPattern::Union` arm), so only a
            // `Local` can be one.
            //
            // bug-764: a `MemberAccess` is never a type name. `CASE Op.Add` is
            // an enum arm whatever its member is spelled — the `Op.` qualifier
            // decides (spec §9), exactly as native dispatch resolves it by its
            // target (`lower_match_compare`). Reading the bare `member` here
            // misclassified an enum member that shares a declared type's name
            // as a union-variant arm: rejected against its own enum scrutinee,
            // and silently accepted against a union carrying a variant of that
            // name. A member access falls through to the literal check below,
            // which types it (an enum member as its enum).
            let type_name = match v {
                IrValue::Local(name) => Some(name),
                _ => None,
            }
            .filter(|n| {
                // The pattern names a declared type; the tables are keyed by
                // that nominal (plan-111-B). The built-in records (`Error`,
                // `ErrorLoc`) are types too, so `CASE Error(e)` over a non-union
                // is the same malformed arm as any other record's (bug-945).
                let named = ParameterType::declared(n);
                self.records.contains_key(&named)
                    || self.unions.contains_key(&named)
                    || self.enums.contains_key(&named)
                    || super::builtin_type_fields(&named).is_some()
            });
            if let Some(type_name) = type_name {
                match &union_variants {
                    Some(variants) => {
                        if !variants.contains(type_name.as_str()) {
                            // bug-632: source spellings in the message; the
                            // membership test above stays in the name domain.
                            let (case_display, union_display) = (
                                type_name.replace('.', "::"),
                                scrutinee_name.replace('.', "::"),
                            );
                            self.emit(
                                "TYPE_MATCH_PATTERN_MISMATCH",
                                format!(
                                    "CASE `{case_display}` is not a member of UNION `{union_display}`."
                                ),
                            );
                        }
                    }
                    None => {
                        // An enum scrutinee's member arms share member names
                        // with no type; a declared-type CASE against any
                        // non-union scrutinee is malformed.
                        self.emit(
                            "TYPE_MATCH_PATTERN_MISMATCH",
                            format!(
                                "CASE `{type_name}` requires a UNION value, got {scrutinee_name}."
                            ),
                        );
                    }
                }
                return;
            }
            // A literal (or expression) pattern: its type must fit the
            // scrutinee. Enum member arms are Local names with no local type
            // (infer_type -> None), so they fall through harmlessly here. A
            // literal pattern takes the scrutinee's type (bug-816), so it is
            // range-checked in that type like any other typed slot.
            // An out-of-range literal is reported once, as the range error.
            if self.check_literal_range_errored(&scrutinee, v) {
                return;
            }
            let Some(pattern_type) = self.infer_type(v, locals) else {
                return;
            };
            if !self.expression_compatible(&scrutinee, &pattern_type, v) {
                let hint = byte_literal_hint(&scrutinee, v);
                let pattern_type = pattern_type.name();
                self.emit(
                    "TYPE_MATCH_PATTERN_MISMATCH",
                    format!(
                        "CASE pattern has type {pattern_type}, expected {scrutinee_name}.{hint}"
                    ),
                );
                return;
            }
            // A value arm matches when the scrutinee `=` the pattern (spec §9),
            // so it needs the `=` the operator path checks: a comparable
            // scrutinee type. A pattern of the wrong type is reported above, as
            // the more specific defect.
            //
            // bug-1940: a union is never comparable (§4.11); its matching form
            // is the member binding, so say what to write. A constructor or a
            // member-typed local is assignable to its union, which is why the
            // compatibility test above accepted it, and without this the arm
            // lowered to a block-pointer compare that never matches.
            if union_variants.is_some() {
                if value_arm_reported.replace(true) {
                    return;
                }
                let union_display = scrutinee.display();
                let pattern_base = resource_base_type(&pattern_type);
                let pattern_display = pattern_base.display();
                let member = if pattern_display == union_display {
                    "Member".to_string()
                } else {
                    pattern_display.clone()
                };
                self.emit(
                    "TYPE_MATCH_PATTERN_MISMATCH",
                    format!(
                        "CASE over UNION `{union_display}` must name a member and bind a local (`CASE {member}(x)`, with a guard `CASE {member}(x) WHEN …` to compare the payload); a value pattern of type {pattern_display} cannot be compared with a union."
                    ),
                );
                return;
            }
            // bug-1983: every other non-comparable scrutinee — a List, Set or
            // Map, a record holding a union or collection field — is the
            // operator's own rule. Without it a collection arm never matched
            // (pointer identity) and a record arm failed the build unlocated in
            // native lowering.
            if !self.is_comparable(&scrutinee) && !value_arm_reported.replace(true) {
                let scrutinee_display = scrutinee.display();
                self.emit(
                    "TYPE_REQUIRES_COMPARABLE",
                    format!(
                        "MATCH value arm requires a comparable scrutinee, got {scrutinee_display}; use CASE ELSE or bind the value and test it in a guard."
                    ),
                );
            }
        };
        for case in cases {
            self.current_line.set(case.loc.line);
            value_arm_reported.set(false);
            match &case.pattern {
                super::super::IrMatchPattern::Else => {}
                super::super::IrMatchPattern::Value(v) => check_pattern(v),
                super::super::IrMatchPattern::OneOf(vs) => {
                    for v in vs {
                        check_pattern(v);
                    }
                }
            }
        }
    }

    // ===========================================================================
}
