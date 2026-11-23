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
    /// target whose type has no fields at all (`fieldless_reason`), or a known
    /// record that does not declare it.
    pub(super) fn check_member_access(
        &self,
        target: &IrValue,
        member: &str,
        locals: &dyn crate::scope::Scope<ParameterType>,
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
        //
        // Inside the assignment the read is the assign path's (it returns here
        // either way): a stateless resource has no field `state`, and the general
        // field rule below would otherwise report it a second time (bug-1491).
        if member == "state"
            && target_type.state().is_none()
            && self.is_resource_or_resource_union(&resource_base_type(&target_type))
        {
            if self.checking_state_assign.borrow().is_some() {
                return;
            }
            let base = resource_base_type(&target_type).name();
            self.emit(
                "TYPE_STATE_INVALID",
                format!(
                    "`{base}` here has no STATE to read; declare the resource with `STATE T`. Bare means \"no state\" on an owner, and \"opaque\" on a resource parameter — a bare parameter cannot read the state its caller attached."
                ),
            );
            return;
        }
        // bug-1968: the same for the assignment's own target when it holds data.
        // `x.state.f = v` reads `x.state` in its update, and the assign path
        // already reports `x` as no resource (`TYPE_STATE_REQUIRES_RESOURCE`); the
        // field rule below would report the same line a second time. Any other
        // `.state` read in the value is still held to the field rule.
        if member == "state"
            && matches!(target, IrValue::Local(name)
                if self.checking_state_assign.borrow().as_deref() == Some(name.as_str()))
            && self.state_host_is_data(&target_type)
        {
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
        // bug-1491: a field read is accepted only on a type that HAS fields. The
        // check used to reject types from a list and let every other type fall
        // through to "left unchecked" — a silent `Unknown` — so `t.output` on a
        // thread handle (and a read off a `FUNC` value, a `#Result`, a C ABI type)
        // reported nothing at the read and the error surfaced wherever the
        // `Unknown` landed, or not until native lowering. `fieldless_reason` is
        // the general rule; only a field-bearing type, or one this checker cannot
        // resolve, passes it.
        if let Some(reason) = self.fieldless_reason(&target_type, member) {
            self.emit(
                "TYPE_FIELD_ACCESS_REQUIRES_RECORD",
                format!("field access requires a record value, got {reason}"),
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

    /// Why a field read off a `type_` value is refused — the text after "got " —
    /// or `None` when `type_` carries fields (a record, `Error`/`ErrorLoc`, a
    /// resource, a `MapEntry`) or is one this checker cannot resolve (`Unknown`,
    /// a type variable, an unresolved nominal), whose read is left to the rules
    /// that can judge it. The classification is [`fieldless_class`]'s, the one
    /// `ir::shape` asks too; this adds the reader-facing text and hint.
    pub(super) fn fieldless_reason(&self, type_: &ParameterType, member: &str) -> Option<String> {
        let (class, type_) =
            fieldless_class(type_, member, &|t| self.unions.contains_key(t), &|t| {
                self.enums.contains_key(t)
            })?;
        let type_name = type_.name();
        Some(match class {
            // The hint names `MATCH`, since a reader who wrote this wanted the
            // payload.
            Fieldless::Union => format!(
                "union `{type_name}`. A union's payload is reached with `MATCH`: `MATCH value` / `CASE {type_name}Variant(v)` / `v.{member}`."
            ),
            // bug-1969: a member is addressed from the TYPE name,
            // `EnumType.Member` (spec §4.5), never off a value.
            Fieldless::Enum => {
                let named = self
                    .enums
                    .get(type_)
                    .is_some_and(|members| members.contains(member));
                let hint = if named {
                    // A package enum is written `pkg::Enum.Member` in source.
                    let source = type_name.replacen('.', "::", 1);
                    format!("; write `{source}.{member}` to name the member")
                } else {
                    String::new()
                };
                format!("enum `{type_name}`, which has no fields{hint}.")
            }
            Fieldless::Thread => format!(
                "`{type_name}`, a thread handle with no fields; use the `thread` package's functions (`thread::waitFor(t)` retrieves the worker outcome)."
            ),
            Fieldless::Opaque => format!(
                "`{type_name}`, an opaque built-in type with no fields; read it through its package's functions."
            ),
            Fieldless::Plain => format!("`{type_name}`."),
        })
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

/// Which kind of fieldless type a read or `WITH` target is (see [`fieldless_class`]).
pub(crate) enum Fieldless {
    Union,
    Enum,
    /// A thread handle, structurally or by a truncated decoded spelling.
    Thread,
    /// An opaque built-in (`AttributedString`, bug-1115).
    Opaque,
    /// A primitive, collection, `FUNC` value, `#Result` or C ABI type.
    Plain,
}

/// The one classification of a type that carries NO fields, with the type it
/// was decided on (`RES`/`STATE` peeled), or `None` when the type has fields (a
/// record, `Error`/`ErrorLoc`, a resource, a `MapEntry`) or cannot be resolved
/// here (`Unknown`, a type variable, an unresolved nominal), whose read is left
/// to the rules that can judge it. `ir::verify` reports a field read or `WITH`
/// over such a type (`TYPE_FIELD_ACCESS_REQUIRES_RECORD`) and `ir::shape` asks
/// the same question to leave its own `Unknown`-value cascade out
/// (bug-1969), so the two can never disagree on what a record is.
///
/// A union and an enum are nominals the caller's tables identify (`is_union`,
/// `is_enum`). The variant dispatch is a `match` with no `_` arm
/// (`.ai/codegen-invariants.md`, "A classifier's fall-through default is a decision
/// nobody made"): a new `ParameterType` variant fails to compile here until
/// someone decides whether it has fields. The list this replaces let every
/// unlisted type through (bug-1491).
#[deny(clippy::wildcard_enum_match_arm)]
pub(crate) fn fieldless_class<'t>(
    type_: &'t ParameterType,
    member: &str,
    is_union: &dyn Fn(&ParameterType) -> bool,
    is_enum: &dyn Fn(&ParameterType) -> bool,
) -> Option<(Fieldless, &'t ParameterType)> {
    // A top-level `STATE` clause IS a field: `.state` reads it, whatever the
    // base (a resource, a resource union, a `ThreadWorker` view).
    if member == "state" && type_.state().is_some() {
        return None;
    }
    // A UNION is not a record, and its payload is reached with `MATCH` (spec
    // §4.3, §9). Asked before the variant dispatch because a union is a nominal
    // (`Named` or a generic `UserOf`).
    if is_union(type_) {
        return Some((Fieldless::Union, type_));
    }
    // An ENUM value has no fields (bug-1969). It is a nominal with no record
    // table, so without this arm the access fell to the unchecked case and typed
    // `Unknown` with nothing reported.
    if is_enum(type_) {
        return Some((Fieldless::Enum, type_));
    }
    // A thread handle — structurally, or by a truncated spelling a decoded
    // package can carry (`is_thread_type`) — exposes no fields.
    if is_thread_type(type_) {
        return Some((Fieldless::Thread, type_));
    }
    match type_ {
        // An opaque built-in exposes no field (bug-1115); it is a nominal, so it
        // is told apart from a record by name.
        ParameterType::Named(_) if is_opaque_builtin(type_) => Some((Fieldless::Opaque, type_)),
        // A primitive spelled as a nominal (`Scalar`, or a decoded package's
        // `Named("Integer")`) is still a primitive.
        ParameterType::Named(_) if PRIMITIVE_TYPES.contains(&type_.name().as_ref()) => {
            Some((Fieldless::Plain, type_))
        }
        // A record, a resource, `Error`/`ErrorLoc`, or a nominal this checker has
        // no table for: the record lookup after this judges the member.
        ParameterType::Named(_) | ParameterType::UserOf(_, _) => None,
        ParameterType::MapEntryOf(_, _) => None,
        // The `RES` marker and a top-level `STATE` clause wrap a type; any member
        // but the state (judged above) is the wrapped type's question.
        ParameterType::Res(inner) => fieldless_class(inner, member, is_union, is_enum),
        ParameterType::Stateful { base, .. } => fieldless_class(base, member, is_union, is_enum),
        // Unresolved here: an `Unknown` already carries (or will get) its own
        // report, and a type variable or argument echo is not a concrete type.
        ParameterType::Unknown | ParameterType::Var(_) | ParameterType::Arg(_) => None,
        ParameterType::AttributeString
        | ParameterType::Boolean
        | ParameterType::Byte
        | ParameterType::Integer
        | ParameterType::Fixed
        | ParameterType::Float
        | ParameterType::Money
        | ParameterType::Nothing
        | ParameterType::String
        | ParameterType::ListOf(_)
        | ParameterType::SetOf(_)
        | ParameterType::MapOf(_, _)
        | ParameterType::ResultOf(_)
        | ParameterType::Func(_, _, _)
        | ParameterType::C(_)
        | ParameterType::ThreadHandle { .. } => Some((Fieldless::Plain, type_)),
    }
}
