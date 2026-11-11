use super::compat::builtin_call_target;
use super::*;

impl TypeEnv {
    // ===========================================================================
    // 4. Member access + visibility
    // ===========================================================================

    /// Whether a hash-selector argument to `target` is a use whose security does NOT
    /// rest on the selected digest being collision-resistant — so `crypto::Hash.SHA1`
    /// there is sound and carries no advisory (bug-517).
    ///
    /// **This reverses a recorded decision, on the owner's ruling (2026-09-05).**
    /// `planning/completed/plan-109-A-hash-api-sha1-warning.md:92` chose the opposite
    /// — "the warning applies regardless of which public function consumes the
    /// selector" — and the spec stated it twice. The reversal is deliberate: the
    /// advisory's own text is "SHA-1 is not collision-resistant", and for these three
    /// members that is not the property being relied on. HMAC's security proof rests
    /// on the compression function behaving as a PRF, not on collision resistance;
    /// HKDF and PBKDF2 are built on HMAC. Warning there told authors of RFC 6238
    /// TOTP, WPA2 and TLS-era interop to switch away from an algorithm their peer
    /// specifies, giving a reason that does not apply.
    ///
    /// `crypto::hash` is deliberately absent: collision resistance is exactly the
    /// claim a bare digest makes, so SHA-1 there IS the broken use the advisory is
    /// for.
    ///
    /// **Suppression is fail-closed.** It applies only to a DIRECT selector argument;
    /// anything else — a bare occurrence, a `MATCH` literal, a value bound to a local
    /// and passed on, a `Hash.SHA1` nested deeper inside the argument — still warns.
    /// A false positive here is a warning on a sound use; a false negative is silence
    /// on a broken one, so the ambiguous cases keep warning.
    /// **Judged by the public member the call names.** A `crypto::hash(…)` call
    /// reaches the IR as the dotted `crypto.hash`, but `hmac`/`hkdf`/`pbkdf2` are
    /// rewritten to their overload's internal body (`#crypto_hmac`, and
    /// `#crypto_hmacText` for `hmac`'s String-data overload), so the target is
    /// mapped back to the member it rewrites from (`builtin_call_target`, the
    /// registry's `rewrite_owner`) before it is judged: every overload of a sound
    /// member is sound (bug-871).
    pub(super) fn hash_selector_use_is_sound(target: &str) -> bool {
        let public = builtin_call_target(target);
        let member = public
            .as_deref()
            .and_then(|name| name.strip_prefix("crypto."));
        matches!(member, Some("hmac" | "hkdf" | "pbkdf2"))
    }

    /// A registry enum value may carry a compile-time advisory
    /// (`EnumVariant::advisory`, plan-109-A — `Hash.SHA1` → CRYPTO_SHA1_INSECURE):
    /// report it once per user-authored occurrence. An expression and a `MATCH`
    /// literal both reach the member-access arm exactly once, so one occurrence
    /// yields exactly one warning. Injected builtin source is exempt (a package's
    /// own dispatch helpers compare against every value of their selector), and
    /// so is the package path (a decoded package was never source-checked; the
    /// advisory is for the author writing the value). The enum must be a builtin
    /// package's — declared in the injected `builtins/<pkg>.mfb` — so a user enum
    /// sharing a builtin's name never resolves here.
    fn check_enum_member_advisory(&self, enum_name: &str, member: &str, sound_hash_selector: bool) {
        if !self.source_path.get() || self.current_file.borrow().starts_with("builtins/") {
            return;
        }
        // bug-517: the advisory is USE-scoped, not value-scoped. See
        // `hash_selector_use_is_sound` for which uses are sound and why.
        if sound_hash_selector {
            return;
        }
        let Some(home) = self.type_homes.get(&ParameterType::declared(enum_name)) else {
            return;
        };
        let Some(import_name) = home
            .file
            .strip_prefix("builtins/")
            .and_then(|file| file.strip_suffix(".mfb"))
        else {
            return;
        };
        // bug-480 Phase 4b: the enum arrives package-qualified (`crypto.Hash`),
        // but a registry enum row still carries the bare member id it declares
        // (`Hash`) -- `name` is a `&'static str` descriptor literal. Strip the
        // qualifier for the lookup, or every builtin enum advisory silently stops
        // firing: `crypto::Hash.SHA1` lost its CRYPTO_SHA1_INSECURE warning.
        let member_id = enum_name.rsplit_once('.').map_or(enum_name, |(_, id)| id);
        if let Some(advisory) = crate::codegen::registry::registry().enum_variant_advisory(
            import_name,
            member_id,
            member,
        ) {
            self.emit(advisory.rule, advisory.detail.to_string());
        }
    }

    /// Reject a `MemberAccess` whose target provably cannot carry the member: a
    /// primitive-typed target, or a known record that does not declare it.
    pub(super) fn check_member_access(
        &self,
        target: &IrValue,
        member: &str,
        locals: &HashMap<String, ParameterType>,
        sound_hash_selector: bool,
    ) {
        // `Enum.Member` selection: the target is the bare enum TYPE name (no
        // local shadows it), so the member must be one of the enum's declared
        // members — the former source checker's TYPE_UNKNOWN_ENUM_MEMBER.
        if let IrValue::Local(name) = target {
            if !locals.contains_key(name) {
                // The target is a bare ENUM type name (no local shadows it).
                if let Some(members) = self.enums.get(&ParameterType::declared(name)) {
                    if !members.contains(member) {
                        self.emit(
                            "TYPE_UNKNOWN_ENUM_MEMBER",
                            format!("ENUM `{name}` has no member `{member}`."),
                        );
                    } else {
                        self.check_enum_member_advisory(name, member, sound_hash_selector);
                    }
                    return;
                }
            }
        }
        let Some(target_type) = self.infer_type(target, locals) else {
            return;
        };
        // plan-111-B: the record-field tables are keyed by the TYPE now; the
        // rendered name is still needed for the primitive-set membership test
        // and for diagnostic text.
        //
        // Correction G6: the record-field lookup below keys on `target_type`
        // ITSELF, not on its resource base. Stripping `RES`/`STATE` first looks
        // like a tidier key, but it changes the RULE: a `fs.File STATE Cursor`
        // spelling is absent from the record table, so the member access is left
        // unchecked (`.state` is handled structurally above, and by `ir::shape`),
        // whereas the bare `fs.File` base IS present as a record — a resource
        // declares its inline fields — and the check then rejects `f.state` on
        // every stateful resource. `resource_base_type` is the right key for
        // `field_types` (which wants the base's field TYPES) and for the
        // resource/thread predicates below; it is the wrong key here.
        let type_name = target_type.name();
        // Reading `.state` off a resource that declares none. Diagnosed here so it
        // names STATE, matching the write path's `TYPE_STATE_INVALID` (plan-52-C
        // §4). Without this the read degrades to `Unknown` and the error surfaces
        // wherever that Unknown lands — observed as a `TYPE_CALL_ARGUMENT_MISMATCH`
        // blaming `toString`'s argument types, which never mentions STATE and
        // points at the wrong line. It was always *rejected*; it just said so
        // unhelpfully.
        //
        // A bare `p AS File` parameter reaches this on purpose: bare means
        // "opaque" at a parameter, so `.state` is inaccessible through it even
        // though the caller's owner attached one (§15.5).
        //
        // Skipped inside a state ASSIGNMENT: `s.state = WITH s.state { … }` reads
        // `s.state` as part of the update, so this rule would fire on the
        // sub-expression and report the same line twice, alongside the assign
        // path's more precise "`s` has no STATE to assign". One error per
        // statement, from whichever rule knows the most.
        if member == "state"
            && !self.checking_state_assign.get()
            && target_type.state().is_none()
            && self.is_resource_or_resource_union(&resource_base_type(&target_type))
        {
            let base = resource_base_type(&target_type).name();
            self.emit(
                "TYPE_STATE_INVALID",
                format!(
                    "`{base}` here has no STATE to read; declare the resource with `STATE T`. Bare means \"no state\" on an owner, and \"opaque\" on a resource parameter — a bare parameter cannot read the state its caller attached."
                ),
            );
            return;
        }
        // The `t.result` field is removed; worker outcomes come only through
        // `thread::waitFor(t)` (the former source checker's TYPE_THREAD_RESULT_REMOVED).
        if is_thread_type(&resource_base_type(&target_type)) && member == "result" {
            self.emit(
                "TYPE_THREAD_RESULT_REMOVED",
                "Thread values have no `result` field; use `thread::waitFor(t)` to retrieve the worker outcome."
                    .to_string(),
            );
            return;
        }
        if PRIMITIVE_TYPES.contains(&type_name.as_ref()) {
            self.emit(
                "TYPE_FIELD_ACCESS_REQUIRES_RECORD",
                format!("field access requires a record value, got `{type_name}`."),
            );
            return;
        }
        // An opaque built-in is not a record either: it exposes no field, so a
        // field read is the same rejection a primitive gets. Without this the
        // record lookup below found no user-visible field set and left the
        // access unchecked — `a.text` compiled, and `a.foo` reached native
        // lowering as an internal error (bug-1115).
        if is_opaque_builtin(&target_type) {
            self.emit(
                "TYPE_FIELD_ACCESS_REQUIRES_RECORD",
                format!(
                    "field access requires a record value, got `{type_name}`, an opaque built-in type with no fields; read it through its package's functions."
                ),
            );
            return;
        }
        // A UNION is not a record, and its payload is reached with `MATCH` (spec
        // §4.3, §9) — there is no field to read on the union itself. This used to fall
        // into the "left unchecked" case below, where it inferred `Unknown`: passed to
        // a builtin that rejects `Unknown` it surfaced as a confusing argument
        // mismatch, and in a comparison (`s.label <> "hi"`) it type-checked, compiled,
        // and read a field off a value that has no such field — SIGSEGV at runtime.
        //
        // `TYPE_FIELD_ACCESS_REQUIRES_RECORD` rather than a new code because the
        // existing message is already exactly right: a union is not a record. The
        // hint names `MATCH`, since a reader who wrote this wanted the payload.
        if self.unions.contains_key(&target_type) {
            self.emit(
                "TYPE_FIELD_ACCESS_REQUIRES_RECORD",
                format!(
                    "field access requires a record value, got union `{type_name}`. A union's payload is reached with `MATCH`: `MATCH value` / `CASE {type_name}Variant(v)` / `v.{member}`."
                ),
            );
            return;
        }
        // A `MapEntry OF K TO V` has exactly the fields `key` and `value`
        // (`mfb spec language` control flow, map loops); any other is unknown.
        // bug-846: this used to fall into the unchecked case below, and native
        // lowering was the first to notice.
        if matches!(target_type, ParameterType::MapEntryOf(_, _)) {
            if !matches!(member, "key" | "value") {
                self.emit(
                    "TYPE_UNKNOWN_FIELD",
                    format!("record `{type_name}` has no member `{member}`."),
                );
            }
            return;
        }
        // A `List`, `Set` or `Map` is not a record: it has no fields to read.
        if matches!(
            target_type,
            ParameterType::ListOf(_) | ParameterType::SetOf(_) | ParameterType::MapOf(_, _)
        ) {
            self.emit(
                "TYPE_FIELD_ACCESS_REQUIRES_RECORD",
                format!("field access requires a record value, got `{type_name}`."),
            );
            return;
        }
        // Only a record can be member-accessed. When the target resolves to a
        // record whose complete field set is known, the member must be present;
        // otherwise (unresolved includes, unknown types) the access is left
        // unchecked.
        if let Some(fields) = self.record_fields(&target_type) {
            if !fields.contains(member) {
                self.emit(
                    "TYPE_UNKNOWN_FIELD",
                    format!("record `{type_name}` has no member `{member}`."),
                );
            } else if self.hidden_from_here(&target_type, member) {
                self.emit(
                    "TYPE_MEMBER_NOT_VISIBLE",
                    format!("Field `{type_name}::{member}` is not visible from this file."),
                );
            }
        }
    }

    /// Whether field `member` of `type_` is hidden from the declaration being
    /// checked: the field-visibility question every access path asks — a `.`
    /// read, a constructor and a `WITH` update (bugs 848, 849). A field that is
    /// not `EXPORT` is seen only from its type's package (`PUBLIC`) or file
    /// (`PRIVATE`), by `visible_from_here`.
    pub(super) fn hidden_from_here(&self, type_: &ParameterType, member: &str) -> bool {
        let Some(visibility) = self
            .field_visibility
            .get(type_)
            .and_then(|fields| fields.get(member))
        else {
            return false;
        };
        self.type_homes
            .get(type_)
            .is_some_and(|home| !self.visible_from_here(home, *visibility))
    }
}
