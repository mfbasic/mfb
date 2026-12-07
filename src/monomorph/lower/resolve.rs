//! plan-176-M: the monomorphizer's call resolution — imported overload sets, overload and
//! function-reference resolution, builtin overrides and type compatibility. The driver
//! (`new`, `run`, `into_project`) lives in `monomorph/lower/mod.rs`.

use super::*;

impl<'a> Monomorphizer<'a> {
    /// Rewrites a `collections::` call callee (`collections.sort`, or an aliased
    /// `c.sort`) to its internal generic implementation (`__collections_sort`).
    /// Returns the callee unchanged when it is not a `collections::` call.
    ///
    /// The rewrite symbol comes from the member's registered `Body::Mfb` descriptor
    /// (`registry::rewrite_target`), so only the source-generic members rewrite here
    /// — a native member (`get`, `transform`, …) has a non-rewrite body and stays a
    /// `collections.` call for the IR-lower native path. The rewrite happens at
    /// monomorph (not IR lowering, where the other packages' `Body::Mfb` members
    /// rewrite) because these bodies are GENERIC — the rewritten `#collections_sort`
    /// must flow into `instantiate_function` to be type-mangled and instantiated.
    ///
    /// Routed by ARGUMENT COUNT (bug-527). A member whose optional trailing parameter
    /// selects a different body — `findLastIndex`, whose two-argument form scans from
    /// the last element and whose three-argument form scans from the index it is given
    /// — has one rewrite target per form, and only the count tells them apart: both
    /// forms take the same types in the same order. `rewrite_target`'s type-based
    /// selection is answered here with an empty argument list (a `collections::` call
    /// is generic, so its argument types are pre-substitution and would mis-select),
    /// so the count is the only signal available and `rewrite_target_for_arity` falls
    /// back to the historical first-implementation answer for every other member.
    pub(super) fn collections_internal_callee(&self, callee: &str, argc: usize) -> Option<String> {
        let (binding, member) = callee.split_once('.')?;
        if !self.collections_bindings.contains(binding) {
            return None;
        }
        crate::codegen::registry::rewrite_target_for_arity(&format!("collections.{member}"), argc)
            .map(crate::internal_name::internalize)
    }

    /// The imported overload set a `binding.member` callee names, with that
    /// binding: the exports of base name `member` a call must be resolved through
    /// to name its member. That is every base name the package exports ≥2 functions
    /// under, and a sole export whose name is not the base name — a template
    /// instantiation is exported mangled (`identity$Integer`, bug-1493), so a call
    /// keeping the bare name would name no export. A sole export under its own name
    /// is no set: the call keeps its bare name (bug-653).
    fn imported_overload_set(&self, callee: &str) -> Option<(String, &Vec<ImportedFunction>)> {
        let (binding, member) = callee.split_once('.')?;
        self.imported_function_group(binding, member)
            .filter(|set| {
                set.len() > 1 || set.iter().any(|function| function.export_name != member)
            })
            .map(|set| (binding.to_string(), set))
    }

    /// The exported functions of base name `member` in the package `binding`
    /// names. The binding is resolved through the file being lowered, since
    /// import bindings are per file (bug-914) — one alias may name different
    /// packages in different files.
    fn imported_function_group(
        &self,
        binding: &str,
        member: &str,
    ) -> Option<&Vec<ImportedFunction>> {
        let package = self
            .file_imports
            .get(self.current_file.as_ref()?)?
            .get(binding)?;
        self.imported_functions.get(&format!("{package}.{member}"))
    }

    /// The declared return type of the imported function a lowered call names
    /// (bug-1039): `binding.name` for a sole export, `binding.name$Types` once
    /// overload resolution rewrote the call to the member it selected. The type
    /// is package-qualified, as the importer spells the package's types.
    pub(super) fn imported_call_return_type(&self, callee: &str) -> Option<ParameterType> {
        let (binding, export) = callee.split_once('.')?;
        let base = export.split('$').next().unwrap_or(export);
        self.imported_function_group(binding, base)?
            .iter()
            .find(|function| function.export_name == export)
            .and_then(|function| opt_type(&function.return_type))
    }

    /// Rewrite a call to an imported overloaded function to the package's mangled
    /// name: the member [`Self::select_call_overload`] selects — the rule a
    /// same-project set follows — compared through the package-qualified
    /// signatures. Returns `None` for a non-imported call, a non-overloaded
    /// import, or an unresolved match; a call no member accepts is reported here
    /// (bug-1492), by the call rule's own rules, because the bare name it would
    /// keep is no export and types `Unknown`, so no later pass could name it.
    ///
    /// Parameters compare after stripping built-in package qualifiers, and
    /// `Unknown` (from an untyped `[]` literal) is a wildcard, so `f([])` matches
    /// both `f(List OF Integer)` and `f(List OF String)`: ambiguous, never
    /// whichever overload the package happened to export first. A set that
    /// differs only by return type is selected by the call's expected type
    /// (bug-1038), exactly as a local one is.
    pub(super) fn resolve_imported_overload(
        &mut self,
        callee: &str,
        arguments: &[HirCallArg],
        arg_types: &[ParameterType],
        expected: Option<&ParameterType>,
        line: usize,
    ) -> Option<String> {
        let (binding, candidates) = self.imported_overload_set(callee)?;
        let (symbols, signatures): (Vec<String>, Vec<_>) = candidates
            .iter()
            .map(|candidate| {
                (
                    format!("{binding}.{}", candidate.export_name),
                    (
                        candidate.param_types.clone(),
                        opt_type(&candidate.return_type),
                    ),
                )
            })
            .unzip();
        // plan-111-B: both sides are types. The decoded package signature
        // (`ImportedFunction::param_types`) arrives typed from
        // `binary_repr::builder` (boundary #4), and both algorithms are
        // structural — see their doc comments and the equivalence tests that pin
        // them against the token forms they replace.
        // The package's signature is the member's full declared type, so its
        // `STATE` clause takes part (bug-1200): the clause-free types must be
        // compatible, and a stateful parameter's clause must be the argument's,
        // qualifiers aside — the relation a same-project member's parameter
        // uses (`state_param_accepts`).
        let chosen = match self.select_call_overload(
            &signatures,
            |this, declared, actual| {
                let (wanted, given) = (this.normalize_type(declared), this.normalize_type(actual));
                (this.types_compatible(&wanted, &given) || untyped_argument_fits(&wanted, &given))
                    && this
                        .normalize_qualifiers(declared)
                        .state()
                        .is_none_or(|state| {
                            this.normalize_qualifiers(actual).state().as_ref() == Some(&state)
                        })
            },
            arg_types,
            expected,
            callee,
            line,
        ) {
            Ok(chosen) => chosen,
            Err(NoOverload::NoneAccepts) => {
                // No member accepts the call: the call rule's count form when no
                // member takes that many arguments, its type form otherwise.
                let display = callee.replacen('.', "::", 1);
                let rule = if signatures
                    .iter()
                    .any(|(params, _)| params.len() == arg_types.len())
                {
                    "TYPE_CALL_ARGUMENT_MISMATCH"
                } else {
                    "TYPE_CALL_ARITY_MISMATCH"
                };
                let members = signatures
                    .iter()
                    .map(|(params, returns)| plain_member(&display, params, returns))
                    .collect::<Vec<_>>();
                self.note_refusal_inputs(arguments, arg_types);
                self.report_call_no_match(rule, &display, &members, arg_types, line);
                return None;
            }
            Err(NoOverload::Ambiguous) => return None,
        };
        symbols.into_iter().nth(chosen)
    }

    /// The member of a call's overload set the call denotes — ONE rule for a
    /// same-project set and an imported one (bug-1038). `signatures` holds each
    /// candidate's declared parameter types and return type; `fits(declared,
    /// actual)` is the set's type comparison (exact for a project set, the
    /// package-qualified one for an imported set).
    ///
    /// The candidates whose parameters accept the arguments are kept; a sole one
    /// is the answer, and none is [`NoOverload::NoneAccepts`], which the caller
    /// reports for its kind of set (bug-836). When several remain, the call's expected (contextual) type
    /// selects the one that returns it (plan-01-overload.md §F.2.3) — a candidate
    /// with no return type is selected only where no value is expected.
    /// Anything else is ambiguous and reported here: a set whose remaining
    /// members share their parameter types differs only by return type and
    /// needs the expected type; one whose arguments matched different parameter
    /// lists (an untyped `[]` against two element types) needs the arguments
    /// annotated. Returns the selected candidate's index.
    pub(super) fn select_call_overload(
        &mut self,
        signatures: &[(Vec<ParameterType>, Option<ParameterType>)],
        fits: impl Fn(&Self, &ParameterType, &ParameterType) -> bool,
        arg_types: &[ParameterType],
        expected: Option<&ParameterType>,
        display: &str,
        line: usize,
    ) -> Result<usize, NoOverload> {
        let accepts = |declared: &[ParameterType], actual: &[ParameterType]| {
            declared.len() == actual.len()
                && declared
                    .iter()
                    .zip(actual)
                    .all(|(declared, actual)| fits(self, declared, actual))
        };
        let param_matches = signatures
            .iter()
            .enumerate()
            .filter(|(_, (params, _))| accepts(params, arg_types))
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        let Some(&first_match) = param_matches.first() else {
            return Err(NoOverload::NoneAccepts);
        };
        if param_matches.len() == 1 {
            return Ok(first_match);
        }
        let returns_expected = |returns: &Option<ParameterType>| match (returns, expected) {
            (Some(returns), Some(expected)) => fits(self, returns, expected),
            (None, None) => true,
            _ => false,
        };
        let mut by_return = param_matches
            .iter()
            .filter(|index| returns_expected(&signatures[**index].1));
        if let (Some(unique), None) = (by_return.next(), by_return.next()) {
            return Ok(*unique);
        }
        let first = &signatures[param_matches[0]].0;
        let return_type_set = param_matches
            .iter()
            .all(|index| accepts(&signatures[*index].0, first));
        let count = param_matches.len();
        let message = if return_type_set {
            format!(
                "Call to `{display}` matches {count} overloads that differ only by return \
                 type; supply the expected type (e.g. a `LET … AS` annotation) to select one."
            )
        } else {
            format!(
                "Call to `{display}` matches {count} overloads; annotate the argument types \
                 (an untyped `[]` selects none of them) to choose one."
            )
        };
        self.report("TYPE_OVERLOAD_AMBIGUOUS", &message, line);
        Err(NoOverload::Ambiguous)
    }

    /// bug-836, bug-1461, bug-1492: `rule` for a call no member of the overload set
    /// `display` accepts — `TYPE_OVERLOAD_NO_MATCH` for a project set, the call rule's
    /// `TYPE_CALL_ARITY_MISMATCH` / `TYPE_CALL_ARGUMENT_MISMATCH` for an imported
    /// one —  naming the argument types and every
    /// member — plain and template alike, each as its declaration spells it (see
    /// [`plain_member`], [`template_member`]). Reported here, where the members are
    /// still visible: left unrevised, the bare name reads as undeclared once every
    /// member is mangled ("is not a top-level function").
    fn report_call_no_match(
        &mut self,
        rule: &str,
        display: &str,
        members: &[String],
        arg_types: &[ParameterType],
        line: usize,
    ) {
        self.report(
            rule,
            &format!(
                "No overload of `{display}` accepts the argument types ({}); its overloads \
                 are {}.",
                render_types(arg_types),
                members.join(", ")
            ),
            line,
        );
    }

    /// Whether a declared parameter type and an actual argument type match,
    /// treating `Unknown` (e.g. from an empty `[]` literal) as a wildcard so an
    /// untyped empty collection still selects an overload.
    ///
    /// plan-111-B: this was a token algorithm over the two RENDERED spellings —
    /// equal token counts, then each pair equal or either literally `"Unknown"`.
    /// The structural form reproduces it exactly, and the one subtlety is worth
    /// stating because it looks like a bug: **`Unknown` is a LEAF wildcard, not
    /// a universal one.** It stood in for a single whitespace token, so
    /// `Unknown` never matched `List OF Integer` — the token counts differed (1
    /// vs 3) — and it must not start matching it now. That is what the
    /// "an untyped `[]` selects none of them" half of `TYPE_OVERLOAD_AMBIGUOUS`
    /// depends on: a wholly-unknown argument selects NO overload rather than
    /// every one of them. `types_compatible_matches_the_token_algorithm` pins
    /// the equivalence over a corpus that includes exactly that case.
    pub(super) fn types_compatible(&self, param: &ParameterType, actual: &ParameterType) -> bool {
        if param == actual {
            return true;
        }
        // A single-token type: what one `Unknown` token could stand in for.
        fn is_leaf(type_: &ParameterType) -> bool {
            match type_ {
                ParameterType::ListOf(_)
                | ParameterType::SetOf(_)
                | ParameterType::MapOf(_, _)
                | ParameterType::MapEntryOf(_, _)
                | ParameterType::ResultOf(_)
                | ParameterType::Res(_)
                | ParameterType::Stateful { .. }
                | ParameterType::UserOf(_, _)
                | ParameterType::Func(_, _, _)
                | ParameterType::ThreadHandle { .. } => false,
                // A nominal is one token only if its spelling holds no space; a
                // composite that `parse` declined to decompose is not.
                ParameterType::Named(sym) => !sym.resolve().contains(' '),
                _ => true,
            }
        }
        match (param, actual) {
            (ParameterType::Unknown, other) | (other, ParameterType::Unknown) => is_leaf(other),
            (ParameterType::ListOf(p), ParameterType::ListOf(a))
            | (ParameterType::SetOf(p), ParameterType::SetOf(a))
            | (ParameterType::ResultOf(p), ParameterType::ResultOf(a))
            | (ParameterType::Res(p), ParameterType::Res(a)) => self.types_compatible(p, a),
            (ParameterType::MapOf(pk, pv), ParameterType::MapOf(ak, av))
            | (ParameterType::MapEntryOf(pk, pv), ParameterType::MapEntryOf(ak, av)) => {
                self.types_compatible(pk, ak) && self.types_compatible(pv, av)
            }
            (
                ParameterType::Stateful {
                    base: pb,
                    state: ps,
                },
                ParameterType::Stateful {
                    base: ab,
                    state: as_,
                },
            ) => self.types_compatible(pb, ab) && self.types_compatible(ps, as_),
            (ParameterType::UserOf(ph, pa), ParameterType::UserOf(ah, aa)) => {
                ph == ah
                    && pa.len() == aa.len()
                    && pa
                        .iter()
                        .zip(aa.iter())
                        .all(|(p, a)| self.types_compatible(p, a))
            }
            (ParameterType::Func(pp, pr, pi), ParameterType::Func(ap, ar, ai)) => {
                pi == ai
                    && pp.len() == ap.len()
                    && pp
                        .iter()
                        .zip(ap.iter())
                        .all(|(p, a)| self.types_compatible(p, a))
                    && self.types_compatible(pr, ar)
            }
            (
                ParameterType::ThreadHandle {
                    worker: pw,
                    msg: pm,
                    res: pres,
                    out: po,
                },
                ParameterType::ThreadHandle {
                    worker: aw,
                    msg: am,
                    res: ares,
                    out: ao,
                },
            ) => {
                pw == aw
                    && self.types_compatible(pm, am)
                    && self.types_compatible(pres, ares)
                    && self.types_compatible(po, ao)
            }
            _ => false,
        }
    }

    /// Strip package/import-binding qualifiers from each user/resource type name
    /// inside `type_` so an importer's `sqlite.Db` matches the package's bare `Db`,
    /// and drop a resource's own top-level `STATE` clause.
    pub(super) fn normalize_type(&self, type_: &ParameterType) -> ParameterType {
        // Drop a resource's `STATE T` suffix, exactly as the former source checker's `parse_type`
        // does and for the same reason (plan-52-D §4): an imported signature
        // spells a stateful resource parameter inline as `SoundFile STATE FileInfo`,
        // while the call site's argument type is the bare `SoundFile`. Without
        // this, `types_compatible` compares 3 tokens against 1 and NO overload
        // whose first parameter is a stateful resource can ever match — the call
        // silently resolved to `Type::Unknown` instead of reporting an error.
        self.normalize_qualifiers(type_).without_state()
    }

    /// `type_` with every package/import-binding qualifier stripped from its
    /// nominals, its `STATE` clauses kept: the domain in which an imported
    /// overload's full declared parameter type meets an argument's (bug-1200).
    pub(super) fn normalize_qualifiers(&self, type_: &ParameterType) -> ParameterType {
        // Strip each qualifier only where it prefixes a type-name token — at the
        // start of the string or after a non-identifier byte — never as a bare
        // substring. An unanchored `replace` lets a short qualifier (`io.`) eat
        // into a longer name (`radio.`), and iterating `package_qualifiers` (a
        // `HashSet`-derived Vec) in hash order made the result depend on hash
        // seed, so the same source produced different overload resolutions and
        // flapping diagnostics run-to-run (bug-104). Sort longest-first for a
        // stable, prefix-preferring order.
        //
        // plan-111-B: applied per NOMINAL rather than over the whole rendered
        // spelling. Every qualifier is `"<binding>."` or `"<package>."`
        // (`helpers.rs:419`), and a `.` appears nowhere else in the type
        // grammar, so a qualifier can only ever match at the head of a nominal —
        // which is exactly what the byte-anchored scan found. Pinned by
        // `normalize_type_matches_the_string_algorithm`.
        let mut qualifiers: Vec<&str> =
            self.package_qualifiers.iter().map(String::as_str).collect();
        qualifiers.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        let strip = |name: &str| {
            let mut normalized = name.to_string();
            for qualifier in &qualifiers {
                normalized = strip_qualifier_prefixes(&normalized, qualifier);
            }
            normalized
        };
        fn walk(type_: &ParameterType, strip: &impl Fn(&str) -> String) -> ParameterType {
            match type_ {
                ParameterType::Named(sym) => ParameterType::named(&strip(sym.resolve())),
                ParameterType::UserOf(head, args) => ParameterType::user_of(
                    &strip(head.resolve()),
                    args.iter().map(|a| walk(a, strip)).collect(),
                ),
                ParameterType::ListOf(e) => ParameterType::list_of(walk(e, strip)),
                ParameterType::SetOf(e) => ParameterType::set_of(walk(e, strip)),
                ParameterType::ResultOf(e) => ParameterType::result_of(walk(e, strip)),
                ParameterType::Res(e) => ParameterType::res(walk(e, strip)),
                ParameterType::MapOf(k, v) => ParameterType::map_of(walk(k, strip), walk(v, strip)),
                ParameterType::MapEntryOf(k, v) => {
                    ParameterType::map_entry_of(walk(k, strip), walk(v, strip))
                }
                ParameterType::Stateful { base, state } => {
                    ParameterType::stateful(walk(base, strip), walk(state, strip))
                }
                ParameterType::Func(params, ret, isolated) => ParameterType::Func(
                    params.iter().map(|p| walk(p, strip)).collect(),
                    Box::new(walk(ret, strip)),
                    *isolated,
                ),
                ParameterType::ThreadHandle {
                    worker,
                    msg,
                    res,
                    out,
                } => ParameterType::ThreadHandle {
                    worker: *worker,
                    msg: Box::new(walk(msg, strip)),
                    res: Box::new(walk(res, strip)),
                    out: Box::new(walk(out, strip)),
                },
                other => other.clone(),
            }
        }
        walk(type_, &strip)
    }

    /// The target of a call no template member took ([`TemplateCall::Declined`]):
    /// a built-in override, the name's plain overloads, or an imported set — and,
    /// when none of them takes it, the public callee, so the later passes name the
    /// call (bug-443).
    pub(super) fn resolve_declined_call(
        &mut self,
        callee: &str,
        public_callee: &str,
        arguments: &[HirCallArg],
        arg_types: &[ParameterType],
        expected: Option<&ParameterType>,
        line: usize,
    ) -> String {
        if let Some(target) = self.resolve_general_builtin_override(callee, arg_types) {
            target
        } else if let Some(target) =
            self.resolve_overload(callee, public_callee, arg_types, expected, line)
        {
            target
        } else if let Some(target) =
            self.resolve_imported_overload(callee, arguments, arg_types, expected, line)
        {
            target
        } else {
            // Overload resolution failed (wrong arity/argument types): keep the
            // PUBLIC callee, not the mangled `#name`, so the second resolver pass
            // resolves it and the former source checker emits the proper argument
            // diagnostic naming the public call (bug-443).
            public_callee.to_string()
        }
    }

    pub(super) fn resolve_overload(
        &mut self,
        name: &str,
        display: &str,
        arg_types: &[ParameterType],
        expected: Option<&ParameterType>,
        line: usize,
    ) -> Option<String> {
        // Built-in-named overrides are routed by `resolve_general_builtin_override`,
        // which enforces the gap-fill rule (the built-in wins for its own types).
        if overridden_builtin(name).is_some() {
            return None;
        }
        let candidates = self.function_overloads.get(name)?;
        // The template members of the set (bug-1461): the call reaches here only
        // once none of them took it, but the name's no-match is the whole set's.
        let templates = self
            .function_templates
            .get(self.template_name(name))
            .map(|templates| {
                templates
                    .iter()
                    .map(|(template, _)| template_member(display, template))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if candidates.len() <= 1 && templates.is_empty() {
            return self.sole_file_sibling(name);
        }
        let signatures = candidates
            .iter()
            .map(|function| {
                (
                    function
                        .params
                        .iter()
                        .map(HirParam::signature_type)
                        .collect::<Vec<_>>(),
                    opt_type(&function.returns),
                )
            })
            .collect::<Vec<_>>();
        // Keyed by the member's own name: a file-scoped set also holds the
        // file's PUBLIC/EXPORT siblings, which are declared under the bare name.
        let keys = candidates
            .iter()
            .map(|function| {
                overload_key(
                    &function.name,
                    &function.params,
                    opt_type_name(&function.returns).as_deref(),
                )
            })
            .collect::<Vec<_>>();
        // A built-in package's set keeps the registry's call rules: its call is
        // judged under the public name by `ir::shape` and `ir::verify`.
        let builtin_set = self
            .function_files
            .get(name)
            .is_some_and(|path| self.internal_files.contains(path));
        // bug-2600: a member declares `Box OF String`, a lowered argument is the
        // concrete `Box$String`. Compare in the declaration's spelling.
        let arg_types = &self.template_views(arg_types);
        let expected = expected.map(|expected| self.template_view(expected));
        // A project set compares as `params_match` does, and keeps the members an
        // untyped `[]` fits (bug-1882).
        let chosen_index = match self.select_call_overload(
            &signatures,
            |_, declared, actual| {
                param_type_matches(declared, actual)
                    || (!builtin_set && untyped_argument_fits(declared, actual))
            },
            arg_types,
            expected.as_ref(),
            display,
            line,
        ) {
            Ok(index) => index,
            Err(NoOverload::NoneAccepts) => {
                // A built-in package's set keeps the registry's call rule:
                // `ir::verify` still sees its bare name and names the accepted
                // types (`TYPE_CALL_ARITY_MISMATCH`, `TYPE_CALL_ARGUMENT_MISMATCH`).
                // A project set's members are mangled by then, so only here can
                // its no-match be named.
                if !builtin_set {
                    let members = signatures
                        .iter()
                        .map(|(params, returns)| plain_member(display, params, returns))
                        .chain(templates)
                        .collect::<Vec<_>>();
                    self.report_call_no_match(
                        "TYPE_OVERLOAD_NO_MATCH",
                        display,
                        &members,
                        arg_types,
                        line,
                    );
                    return None;
                }
                return if signatures.len() <= 1 {
                    self.sole_file_sibling(name)
                } else {
                    None
                };
            }
            Err(NoOverload::Ambiguous) => return None,
        };
        // A sole plain member beside templates is declared under its own name and
        // needs no rewrite, as when it stands alone.
        if signatures.len() <= 1 {
            return self.sole_file_sibling(name);
        }
        self.overload_names.get(&keys[chosen_index]).cloned()
    }

    /// The template `name` denotes: itself, or — for a file-scoped PRIVATE name
    /// with no template of its own — the same file's PUBLIC/EXPORT template of
    /// that name (bug-912), which is instantiated under its own name.
    pub(super) fn template_name<'n>(&'n self, name: &'n str) -> &'n str {
        self.template_views.get(name).map_or(name, String::as_str)
    }

    /// The concrete symbol of the one function a file-scoped PRIVATE name
    /// denotes when that function is the same file's PUBLIC/EXPORT declaration
    /// (bug-912) — the name's PRIVATE declaration being a template, which is
    /// tried first. `None` for any other name: a set of one that is declared
    /// under the name itself needs no rewrite.
    fn sole_file_sibling(&self, name: &str) -> Option<String> {
        let [only] = self.function_overloads.get(name)?.as_slice() else {
            return None;
        };
        if only.name == name {
            return None;
        }
        self.overload_names
            .get(&overload_key(
                &only.name,
                &only.params,
                opt_type_name(&only.returns).as_deref(),
            ))
            .cloned()
    }

    /// Select the member of an overloaded function that a bare-name VALUE
    /// reference denotes, returning its concrete symbol (bug-822).
    ///
    /// A call picks its overload from argument types; a reference has none, so
    /// it is selected by the complete callable type its context expects — the
    /// `FUNC` annotation of a `LET`/`MUT`/global, an assignment target, a
    /// callback parameter, the enclosing return type, or a typed field, element
    /// or map value. A member matches when its ordered parameter types and its
    /// return type equal the expected type's (exactly, as overload resolution is
    /// exact) and it is `ISOLATED` whenever the expected type is — an isolated
    /// member may stand where a plain `FUNC` is expected (bug-786), never the
    /// reverse. Parameter names, defaults and visibility are not part of the
    /// callable type. Exactly one member must match.
    ///
    /// The overload set is the one a direct call resolves against: the
    /// project's own declarations of `name`, or an imported package's `EXPORT`
    /// members of `binding.name`. Returns `None` — leaving the name unrevised —
    /// for anything else: a local that shadows the name, a non-overloaded or
    /// unknown name, or a built-in-named override (routed by its own rule). An
    /// ambiguous or unmatched reference is diagnosed HERE, while the overload set
    /// is still visible; once monomorphization has mangled every member, the
    /// bare name would only read as undeclared.
    pub(super) fn resolve_function_reference(
        &mut self,
        name: &str,
        expected: Option<&ParameterType>,
        substitutions: &HashMap<crate::intern::Symbol, crate::types::ParameterType>,
        context: &FunctionContext,
        line: usize,
    ) -> Option<String> {
        if context.bound.contains(name) || context.locals.contains_key(name) {
            return None;
        }
        // Each member's concrete symbol and callable type, and whether the set
        // is imported (its package types compare as an imported call's do).
        let (display, imported, members): (String, bool, Vec<(String, ParameterType)>) =
            if let Some(candidates) = self.function_overloads.get(name) {
                if overridden_builtin(name).is_some() {
                    return self.resolve_builtin_override_reference(name, expected, substitutions);
                }
                if candidates.len() <= 1 {
                    return self.sole_file_sibling(name);
                }
                let members = candidates
                    .iter()
                    .map(|function| {
                        let symbol = self
                            .overload_names
                            .get(&overload_key(
                                &function.name,
                                &function.params,
                                opt_type_name(&function.returns).as_deref(),
                            ))
                            .cloned()
                            .unwrap_or_else(|| function.name.clone());
                        (symbol, reference_signature(function))
                    })
                    .collect::<Vec<_>>();
                (
                    crate::internal_name::display_name(name).into_owned(),
                    false,
                    members,
                )
            } else if let Some((binding, candidates)) = self.imported_overload_set(name) {
                let members = candidates
                    .iter()
                    .map(|candidate| {
                        (
                            format!("{binding}.{}", candidate.export_name),
                            ParameterType::Func(
                                candidate.param_types.clone(),
                                Box::new(candidate.return_type.clone()),
                                candidate.isolated,
                            ),
                        )
                    })
                    .collect();
                (name.replacen('.', "::", 1), true, members)
            } else {
                return None;
            };
        // Compare concrete types: inside a generic body the annotation still
        // names the template's parameters (`FUNC(T) AS T`), and a user generic is
        // spelled `Box OF Integer` in a declaration but `Box$Integer` once
        // instantiated. `concrete_type` settles both, exactly as it does for the
        // declarations themselves when they are lowered.
        let expected = expected.map(|expected| self.concrete_type(expected, substitutions));
        let members = if imported {
            members
        } else {
            members
                .into_iter()
                .map(|(symbol, signature)| {
                    (symbol, self.concrete_type(&signature, &HashMap::new()))
                })
                .collect()
        };
        let selected = |signature: &ParameterType| match &expected {
            Some(expected) if imported => {
                callable_matches_with(expected, signature, |want, have| {
                    self.types_compatible(&self.normalize_type(have), &self.normalize_type(want))
                })
            }
            Some(expected) => callable_matches(expected, signature),
            None => false,
        };
        let matching = members
            .iter()
            .filter(|(_, signature)| selected(signature))
            .map(|(symbol, _)| symbol.clone())
            .collect::<Vec<_>>();
        let signatures = members
            .iter()
            .map(|(_, signature)| format!("`{}`", signature.name()))
            .collect::<Vec<_>>()
            .join(", ");
        let Some(expected) = expected else {
            self.report(
                "TYPE_OVERLOAD_AMBIGUOUS",
                &format!(
                    "`{display}` names {} overloaded functions ({signatures}); a reference to \
                     it as a value needs an expected `FUNC` type to select one — annotate it \
                     (e.g. `LET f AS FUNC(…) AS … = {display}`).",
                    members.len()
                ),
                line,
            );
            return None;
        };
        match matching.len() {
            1 => matching.into_iter().next(),
            0 if matches!(expected, ParameterType::Func(..)) => {
                self.report(
                    "TYPE_OVERLOAD_NO_MATCH",
                    &format!(
                        "No overload of `{display}` has the callable type `{}`; its overloads \
                         are {signatures}.",
                        expected.name()
                    ),
                    line,
                );
                None
            }
            0 => {
                self.report(
                    "TYPE_OVERLOAD_NO_MATCH",
                    &format!(
                        "`{display}` names overloaded functions ({signatures}), which cannot be \
                         used where `{}` is expected.",
                        expected.name()
                    ),
                    line,
                );
                None
            }
            count => {
                self.report(
                    "TYPE_OVERLOAD_AMBIGUOUS",
                    &format!(
                        "{count} overloads of `{display}` have the callable type `{}`.",
                        expected.name()
                    ),
                    line,
                );
                None
            }
        }
    }

    /// The user override a value reference to an overridable general built-in
    /// name selects (bug-822). Such a declaration is always force-mangled, so the
    /// bare name never reaches it; it is selected exactly as a call to it is — by
    /// the gap-fill rule: only when the built-in rejects the expected callable
    /// type's parameter types, and only the one override whose complete callable
    /// type is the expected one. Anything else keeps the bare built-in name for IR
    /// lowering's own built-in reference handling, undiagnosed here.
    fn resolve_builtin_override_reference(
        &mut self,
        name: &str,
        expected: Option<&ParameterType>,
        substitutions: &HashMap<crate::intern::Symbol, crate::types::ParameterType>,
    ) -> Option<String> {
        let expected = self.concrete_type(expected?, substitutions);
        let ParameterType::Func(params, _, _) = &expected else {
            return None;
        };
        let builtin = overridden_builtin(name)?;
        if crate::codegen::builtins::resolve_call_return_type_with_kinds(
            builtin, params, false, self,
        )
        .is_some()
        {
            // The built-in, by its own name: a file-scoped override's spelling is
            // not the built-in's (bug-1040).
            return (builtin != name).then(|| builtin.to_string());
        }
        let candidates = self.function_overloads.get(name)?.clone();
        let mut matching = Vec::new();
        for function in &candidates {
            let signature = self.concrete_type(&reference_signature(function), &HashMap::new());
            if callable_matches(&expected, &signature) {
                matching.extend(
                    self.overload_names
                        .get(&overload_key(
                            &function.name,
                            &function.params,
                            opt_type_name(&function.returns).as_deref(),
                        ))
                        .cloned(),
                );
            }
        }
        (matching.len() == 1).then(|| matching.remove(0))
    }

    /// Route a call whose callee is an **overridable general built-in** to a user
    /// override (plan-01-overload.md §A.3 / Phase 5.2). The built-in is
    /// authoritative for the types it already supports, so an override is selected
    /// only when the built-in rejects the argument types — a non-matching call
    /// (scalar/collection args) is left as the bare built-in name for codegen to
    /// dispatch. Fires for a sole built-in-named overload too, unlike the ordinary
    /// `resolve_overload`.
    pub(super) fn resolve_general_builtin_override(
        &self,
        name: &str,
        arg_types: &[ParameterType],
    ) -> Option<String> {
        let builtin = overridden_builtin(name)?;
        // `name` is already gated to a general-overridable builtin above, so the
        // registry aggregate resolves it exactly as `general::resolve_call` did
        // (plan-72-BB). plan-106-A: through the TYPED entry (plan-104-C's
        // `resolve_call_return_type_typed`), so no type is rendered here.
        // plan-140-A: with this monomorphizer as the enum oracle, so a built-in
        // that supports enums is authoritative for them here too, while a record
        // override keeps its gap-fill dispatch.
        if crate::codegen::builtins::resolve_call_return_type_with_kinds(
            builtin, arg_types, false, self,
        )
        .is_some()
        {
            // The built-in answers these types. A file-scoped override's call is
            // spelled `#<hash>$len`; it goes to the built-in by the built-in's own
            // name, exactly as a PUBLIC override's bare `len` does (bug-1040).
            return (builtin != name).then(|| builtin.to_string());
        }
        let arg_views = self.template_views(arg_types);
        let chosen = self
            .function_overloads
            .get(name)?
            .iter()
            .find(|function| params_match(function, &arg_views))?;
        self.overload_names
            .get(&overload_key(
                name,
                &chosen.params,
                opt_type_name(&chosen.returns).as_deref(),
            ))
            .cloned()
    }

    /// The parameter list of `callee` when it names exactly one user function (no
    /// overloading). Supplies the expected (contextual) type for an argument slot
    /// so a return-type-overloaded call passed as an argument resolves
    /// (plan-01-overload.md §F.2); `None` when the callee is overloaded, a package
    /// member, or unknown.
    pub(super) fn single_signature_params(&self, callee: &str) -> Option<Vec<HirParam>> {
        let candidates = self.function_overloads.get(callee)?;
        (candidates.len() == 1).then(|| candidates[0].params.clone())
    }
}

/// The overridable general built-in `name` overloads, read off the name its source
/// declared (bug-1040). A file's `PRIVATE FUNC len` and every in-file call to it are
/// spelled `#<hash>$len` (`ast::scope_privates`), an internal spelling: the built-in
/// `len` is still a candidate for those calls and fills the gaps the override leaves,
/// exactly as it does for a PUBLIC `len`. `None` when `name` overloads no built-in.
fn overridden_builtin(name: &str) -> Option<&str> {
    let declared = crate::internal_name::private_name_parts(name).map_or(name, |(_, plain)| plain);
    crate::codegen::builtins::general::is_overridable(declared).then_some(declared)
}

/// A comma-separated list of types, as a signature spells them.
fn render_types(types: &[ParameterType]) -> String {
    types
        .iter()
        .map(|type_| type_.name().into_owned())
        .collect::<Vec<_>>()
        .join(", ")
}

/// A plain overload as a `TYPE_OVERLOAD_NO_MATCH` names it: `` `f(Integer) AS String` ``.
fn plain_member(
    display: &str,
    params: &[ParameterType],
    returns: &Option<ParameterType>,
) -> String {
    match returns {
        Some(returns) => format!(
            "`{display}({}) AS {}`",
            render_types(params),
            returns.name()
        ),
        None => format!("`{display}({})`", render_types(params)),
    }
}

/// A template overload as `TYPE_OVERLOAD_NO_MATCH` names it, spelled as its
/// declaration is, with its type parameters: `` `f OF T(List OF T) AS Integer` ``
/// (`f OF (K, V)(…)` for several).
fn template_member(display: &str, template: &HirFunction) -> String {
    let params = match template.template_params.as_slice() {
        [only] => only.clone(),
        several => format!("({})", several.join(", ")),
    };
    let signature = template
        .params
        .iter()
        .map(HirParam::signature_type)
        .collect::<Vec<_>>();
    plain_member(
        &format!("{display} OF {params}"),
        &signature,
        &opt_type(&template.returns),
    )
}

/// Why [`Monomorphizer::select_call_overload`] selected no member.
pub(super) enum NoOverload {
    /// No member's parameters accept the arguments; the caller reports it for
    /// its kind of set (bug-836).
    NoneAccepts,
    /// Several members accept them; already reported (`TYPE_OVERLOAD_AMBIGUOUS`).
    Ambiguous,
}
