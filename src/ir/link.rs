use crate::operators::BinaryOp;
use crate::types::{CAbiType, ParameterType};

/// Whether `ctype` may appear on an `ABI (...)` argument slot.
///
/// Everything but `CVoid` and `CBuffer`: a C function takes no `void` argument,
/// so a `CVoid` slot is meaningless, and `CVoid` is valid only as the ABI return.
/// `CBuffer` is OUT-only (plan-58-A §4.3 rule 1): its bytes are produced by the
/// callee into storage the thunk allocates, so there is no input direction to
/// marshal.
///
/// plan-113 deleted the separate `abi_slot_ctype_is_known` this used to call:
/// a [`CAbiType`] **is** the proof of knownness, so `c_abi()` returning `None`
/// is exactly "not one of the 16". That is what keeps
/// `NATIVE_ABI_UNKNOWN_CTYPE` firing on a typo'd or crafted spelling, which
/// arrives here as a [`ParameterType::Named`].
///
/// A third name, `CBuffer`, is restricted further than either position
/// predicate can express — it is legal *only* as an `OUT` slot carrying a
/// `BUFFER … SIZE` clause and named by `RETURN`. Those rules live in
/// [`check_buffer_slots`], not here (plan-58-A §4.3).
pub(crate) fn abi_ctype_valid_as_argument(ctype: &ParameterType) -> bool {
    !matches!(
        ctype.c_abi(),
        None | Some(CAbiType::Void) | Some(CAbiType::Buffer)
    )
}

/// Whether `ctype` may appear as the ABI return (`AS <name> <ctype>`).
///
/// Everything but `CString`: `CString` is the *argument* direction — "build a
/// NUL-terminated copy of this MFBASIC `String` for the duration of the call".
/// A C function that returns `char *` is declared `CPtr` and paired with a
/// wrapper `AS String`, which drives the copy-out (`emit_copy_cstring_to_string`).
/// There is no return-side meaning for `CString` and no arm implementing one.
///
/// `CBuffer` passes here because an `OUT` slot is checked through this predicate
/// (it is a produced value). That makes this predicate *necessary but not
/// sufficient* for `CBuffer`: it is still rejected as the ABI return proper by
/// [`check_buffer_slots`] rule 5. Do not read a `true` here as "legal in every
/// return-shaped position".
pub(crate) fn abi_ctype_valid_as_return(ctype: &ParameterType) -> bool {
    !matches!(ctype.c_abi(), None | Some(CAbiType::Str))
}

/// Which side of a native call a C value of an ABI ctype is on, for
/// [`c_abi_pairing`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CValueSide {
    /// A wrapper parameter marshaled into an input slot or a `BIND IN` field.
    Argument,
    /// What the call produced — the ABI return or an `OUT` slot — named by
    /// `RETURN` and marshaled into the wrapper's result.
    Produced,
    /// An input slot's value read back by a `RETURN` expression.
    Read,
}

/// The MFBASIC type a C value of `ctype` pairs with (bug-1590).
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum CPairing {
    /// Exactly this MFBASIC type.
    Type(ParameterType),
    /// A declared native `RESOURCE`: a `CPtr` handle's only MFBASIC face.
    NativeResource,
    /// A declared native `RESOURCE` the call produced, or the `String` copied out
    /// of a returned `char *`.
    NativeResourceOrString,
    /// No MFBASIC value: a `CString` is the call's own copy of a `String`, and a
    /// `CPtr` argument is a handle no source value may hold.
    Unrepresentable,
    /// Paired by its own rules: `CBuffer` with `List OF Byte` by
    /// [`check_buffer_slots`] rules 7 and 8, `CVoid` by the ABI-position rules.
    OwnRules,
}

/// The single ctype -> MFBASIC-type table a `LINK` wrapper's parameter and
/// result types are checked against (`mfb spec language native-libraries`, the
/// ABI type table). The thunk marshals by ctype only, so a wrapper type this
/// table does not pair moves the raw word across and reinterprets it — an
/// `Integer` dereferenced as a `CPtr`, a `CInt32` read as a `String` header, an
/// `Integer`'s bits passed as a `double`. A mismatch is a binding bug, never a
/// run-time conversion.
pub(crate) fn c_abi_pairing(ctype: CAbiType, side: CValueSide) -> CPairing {
    match ctype {
        CAbiType::Int8
        | CAbiType::Int16
        | CAbiType::Int32
        | CAbiType::Int64
        | CAbiType::UInt8
        | CAbiType::UInt16
        | CAbiType::UInt32
        | CAbiType::UInt64 => CPairing::Type(ParameterType::Integer),
        CAbiType::Byte => CPairing::Type(ParameterType::Byte),
        CAbiType::Bool => CPairing::Type(ParameterType::Boolean),
        CAbiType::Float | CAbiType::Double => CPairing::Type(ParameterType::Float),
        CAbiType::Str => match side {
            CValueSide::Argument => CPairing::Type(ParameterType::String),
            CValueSide::Produced | CValueSide::Read => CPairing::Unrepresentable,
        },
        CAbiType::Ptr => match side {
            CValueSide::Argument => CPairing::NativeResource,
            CValueSide::Produced => CPairing::NativeResourceOrString,
            CValueSide::Read => CPairing::Unrepresentable,
        },
        CAbiType::Buffer | CAbiType::Void => CPairing::OwnRules,
    }
}

/// The largest total size a `CSTRUCT` may lay out to, in bytes (plan-50-B).
///
/// The struct buffer lives in the marshaling thunk's stack frame, so an unbounded
/// size decoded from a crafted `.mfp` would be a frame-overflow primitive. 1024 is
/// ~32x the largest real binding struct (`SF_INFO` is 32 bytes) and far below
/// anything that threatens the frame.
pub(crate) const MAX_CSTRUCT_SIZE: usize = 1024;

/// A `CSTRUCT <CName> AS <MfbType>` declaration: the byte layout of a C struct and
/// the MFBASIC record it presents as (plan-50-B).
#[derive(Clone)]
pub(crate) struct IrCStruct {
    /// The owning `LINK` alias, e.g. `sndLink`.
    pub(crate) alias: String,
    /// The C-side name, e.g. `SfFormatInfo`. Never escapes the LINK block.
    pub(crate) name: String,
    /// The MFBASIC record type this maps to, e.g. `AudioFormat`.
    pub(crate) maps_to: ParameterType,
    /// Fields in C declaration order — the order drives the offsets.
    pub(crate) fields: Vec<IrCStructField>,
}

/// One `CSTRUCT` field: `<name> <ctype>`.
#[derive(Clone)]
pub(crate) struct IrCStructField {
    pub(crate) name: String,
    pub(crate) ctype: ParameterType,
}

/// A computed C struct layout: total size, alignment, and each field's byte
/// offset and C ABI type (both parallel to the declaration order). A layout
/// exists only when every field has a C ABI type, so the marshalling code reads
/// a field's type here instead of re-deriving it from the declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CLayout {
    pub(crate) size: usize,
    pub(crate) align: usize,
    pub(crate) offsets: Vec<usize>,
    pub(crate) ctypes: Vec<CAbiType>,
}

/// The `(size, align)` of an ABI ctype as a C struct member, for `target`.
///
/// Every supported target is LP64 — x86-64, aarch64, and riscv64 are LP64, and
/// Windows x64 is LLP64 but the ABI vocabulary is entirely fixed-width, so the
/// table is identical. `target` is threaded anyway because this is an ABI
/// contract: a future ILP32 target (arm64_32, riscv32) would need 4-byte
/// pointers, and finding every call site under time pressure is worse than
/// carrying the parameter now.
///
/// Returns `None` for a name that is not a valid struct-field ctype — including
/// a spelling outside the 16 (a [`ParameterType::Named`]), which is how a typo'd
/// or crafted field ctype still reaches `NATIVE_ABI_UNKNOWN_CTYPE`.
pub(crate) fn ctype_size_align(ctype: &ParameterType, target: &str) -> Option<(usize, usize)> {
    debug_assert!(
        !target.contains("arm64_32") && !target.contains("riscv32"),
        "ctype_size_align assumes LP64; an ILP32 target needs its own pointer width"
    );
    let _ = target;
    // Exhaustive on `CAbiType`, so a new C type cannot be added without deciding
    // its storage here — the property `ctype_list_is_exhaustive` used to guard by
    // hand (plan-113).
    Some(match ctype.c_abi()? {
        // C `_Bool` and `unsigned char`.
        CAbiType::Int8 | CAbiType::UInt8 | CAbiType::Bool | CAbiType::Byte => (1, 1),
        CAbiType::Int16 | CAbiType::UInt16 => (2, 2),
        CAbiType::Int32 | CAbiType::UInt32 | CAbiType::Float => (4, 4),
        // `CString` is a `const char *` FIELD here: the pointer, not its bytes.
        CAbiType::Int64 | CAbiType::UInt64 | CAbiType::Double | CAbiType::Ptr | CAbiType::Str => {
            (8, 8)
        }
        // `CVoid` has no storage; it is an ABI return type only. `CBuffer` has no
        // *static* storage: its size is a runtime `BUFFER … SIZE` expression, and
        // a struct field must have a constant offset, so it can never be one
        // (plan-58-A §4.1). Both answer `None`, which is what makes
        // `check_cstruct` reject them via `NATIVE_CSTRUCT_INVALID`.
        CAbiType::Void | CAbiType::Buffer => return None,
    })
}

/// Compute a C struct's layout from its field ctypes, using standard natural
/// alignment (plan-50-B §4.2).
///
/// This is the single place C layout knowledge lives. Offsets are **derived**,
/// never declared or transported — which is what makes the `.mfp` package path
/// safe: a crafted package can choose ctypes, but every ctype has a known
/// size/align, so there is no attacker-supplied offset to forge.
///
/// Verified against `gcc` on real hardware (`sndfile.h`, aarch64):
///   `SF_INFO`        size 32 align 8, offsets 0/8/12/16/20/24
///   `SF_FORMAT_INFO` size 24 align 8, offsets 0/8/16  (4 bytes of pad after `format`)
///
/// Returns `Err` naming the offending field for an unlayoutable ctype.
pub(crate) fn compute_c_layout(
    fields: &[(String, ParameterType)],
    target: &str,
) -> Result<CLayout, String> {
    let mut offset = 0usize;
    let mut struct_align = 1usize;
    let mut offsets = Vec::with_capacity(fields.len());
    let mut ctypes = Vec::with_capacity(fields.len());
    for (name, ctype) in fields {
        // `ctype_size_align` answers only for a type with a C ABI, so the pair is
        // `Some` exactly when it is.
        let (abi, (fsize, falign)) = ctype
            .c_abi()
            .zip(ctype_size_align(ctype, target))
            .ok_or_else(|| format!("field `{name}` has no C layout for type `{}`", ctype.name()))?;
        offset = offset.div_ceil(falign) * falign;
        offsets.push(offset);
        ctypes.push(abi);
        offset += fsize;
        struct_align = struct_align.max(falign);
    }
    let size = offset.div_ceil(struct_align) * struct_align;
    Ok(CLayout {
        size,
        align: struct_align,
        offsets,
        ctypes,
    })
}

/// Collect every slot name a link expression reads (plan-50-I).
///
/// Shared by both checkers so a crafted `.mfp` gets the same rejection source
/// does. `IrLinkExpr::Var` carries the identifier verbatim from lowering, which
/// cannot emit diagnostics, so this is where an unknown name is caught.
pub(crate) fn link_expr_var_names<'a>(expr: &'a IrLinkExpr, out: &mut Vec<&'a str>) {
    match expr {
        IrLinkExpr::Var(name) => out.push(name.as_str()),
        IrLinkExpr::Int(_) => {}
        IrLinkExpr::Compare { lhs, rhs, .. }
        | IrLinkExpr::And(lhs, rhs)
        | IrLinkExpr::Or(lhs, rhs)
        | IrLinkExpr::Mul(lhs, rhs)
        | IrLinkExpr::Add(lhs, rhs)
        | IrLinkExpr::Sub(lhs, rhs) => {
            link_expr_var_names(lhs, out);
            link_expr_var_names(rhs, out);
        }
        IrLinkExpr::Not(inner) => link_expr_var_names(inner, out),
    }
}

/// The MFBASIC record field type an ABI ctype maps to inside a `CSTRUCT`
/// (plan-50-E §3), or `None` when the ctype cannot cross into a record.
///
/// `CPtr` never maps: a raw pointer must not surface in ordinary code
/// (`NATIVE_CPTR_ESCAPE`). `CVoid` has no storage.
pub(crate) fn cstruct_field_mfb_type(ctype: &ParameterType) -> Option<&'static str> {
    Some(match ctype.c_abi()? {
        // Every narrow integer widens into MFBASIC's 64-bit `Integer`.
        // `CUInt64` reinterprets: MFBASIC has no unsigned 64-bit type, so a value
        // above i64::MAX wraps. Documented rather than rejected.
        CAbiType::Int8
        | CAbiType::Int16
        | CAbiType::Int32
        | CAbiType::Int64
        | CAbiType::UInt8
        | CAbiType::UInt16
        | CAbiType::UInt32
        | CAbiType::UInt64
        | CAbiType::Byte => "Integer",
        CAbiType::Bool => "Boolean",
        CAbiType::Float | CAbiType::Double => "Float",
        // A `const char *` field, copied out into an owned String (plan-50-F).
        CAbiType::Str => "String",
        CAbiType::Ptr | CAbiType::Void | CAbiType::Buffer => return None,
    })
}

/// One reason a `CSTRUCT` declaration is not usable, paired with the rule that
/// reports it (plan-50-B §4.4).
pub(crate) struct CStructFault {
    pub(crate) rule: &'static str,
    pub(crate) message: String,
}

/// A struct slot's shape, resolved for validation (plan-50-E).
pub(crate) struct StructSlotView<'a> {
    /// The `CSTRUCT`'s fields, in C declaration order.
    pub(crate) cfields: &'a [(String, ParameterType)],
    /// The `AS <MfbType>` record's fields, as `(name, mfb_type)`.
    pub(crate) record: &'a [(String, String)],
    pub(crate) cstruct_name: &'a str,
    pub(crate) maps_to: &'a str,
}

/// Validate one struct slot's record mapping (plan-50-E §3/§4.6).
///
/// Coverage must be **total** both ways: a silently-unmapped field would be
/// zeroed going in and dropped coming out — a wrong answer with no diagnostic.
///
/// plan-50-E accepted scalar fields only and gated `CString` behind an
/// `allow_cstring` parameter; plan-50-F implemented the pointer path and every
/// caller passed `true` from then on, so the gate and its rejection branch were
/// unreachable (bug-326-A8). `CString` struct fields are simply marshaled now.
pub(crate) fn check_struct_slot(view: &StructSlotView) -> Vec<CStructFault> {
    let mut faults = Vec::new();
    let fault = |rule: &'static str, message: String| CStructFault { rule, message };

    for (cname, ctype) in view.cfields {
        // A CPtr field can never surface: it would put a raw pointer in a record.
        if ctype.c_abi() == Some(CAbiType::Ptr) {
            faults.push(fault(
                "NATIVE_CSTRUCT_INVALID",
                format!(
                    "CSTRUCT `{}` field `{cname}` is a `CPtr`, which cannot map into record `{}` — a raw pointer may not surface in ordinary code.",
                    view.cstruct_name, view.maps_to
                ),
            ));
            continue;
        }
        let Some(want) = cstruct_field_mfb_type(ctype) else {
            // An unlayoutable ctype is already reported by `check_cstruct`.
            continue;
        };
        match view.record.iter().find(|(rname, _)| rname == cname) {
            None => faults.push(fault(
                "NATIVE_STRUCT_FIELD_MISMATCH",
                format!(
                    "CSTRUCT `{}` field `{cname}` has no matching field in record `{}`; coverage must be total.",
                    view.cstruct_name, view.maps_to
                ),
            )),
            Some((_, rtype)) if rtype != want => faults.push(fault(
                "NATIVE_STRUCT_FIELD_MISMATCH",
                format!(
                    "CSTRUCT `{}` field `{cname}` is `{}`, which maps to `{want}`, but record `{}` declares it `{rtype}`.",
                    view.cstruct_name, ctype.name(), view.maps_to
                ),
            )),
            Some(_) => {}
        }
    }
    // ...and the other way: a record field with no C field would be dropped.
    for (rname, _) in view.record {
        if !view.cfields.iter().any(|(cname, _)| cname == rname) {
            faults.push(fault(
                "NATIVE_STRUCT_FIELD_MISMATCH",
                format!(
                    "record `{}` field `{rname}` has no matching field in CSTRUCT `{}`; coverage must be total.",
                    view.maps_to, view.cstruct_name
                ),
            ));
        }
    }
    faults
}

/// Validate one `CSTRUCT` declaration and return every fault found.
///
/// Shared verbatim by the source path (the former source checker) and the package path
/// (`ir::verify`) so a crafted `.mfp` cannot get a weaker check than source —
/// deliberately unlike `IrFree`, whose ctypes are dropped at lowering, leaving
/// the package path able to check strictly less than the frontend.
///
/// `cstruct_names` is every `CSTRUCT` name declared in the same LINK alias, used
/// to reject nesting.
pub(crate) fn check_cstruct(
    name: &str,
    fields: &[(String, ParameterType)],
    cstruct_names: &[String],
    target: &str,
) -> Vec<CStructFault> {
    let mut faults = Vec::new();
    let fault = |rule: &'static str, message: String| CStructFault { rule, message };

    if fields.is_empty() {
        faults.push(fault(
            "NATIVE_CSTRUCT_INVALID",
            format!("CSTRUCT `{name}` declares no fields; a C struct needs at least one."),
        ));
    }

    let mut seen: Vec<&str> = Vec::new();
    for (field, ctype) in fields {
        if seen.contains(&field.as_str()) {
            faults.push(fault(
                "NATIVE_CSTRUCT_INVALID",
                format!("CSTRUCT `{name}` declares field `{field}` more than once."),
            ));
        }
        seen.push(field.as_str());

        // Nesting is out of scope: a struct-valued field would need its own
        // layout recursion and has no consumer. Reject it explicitly rather than
        // letting it fall into "unknown ctype", which would misdescribe the cause.
        if cstruct_names.iter().any(|n| ctype.is_named(n)) {
            faults.push(fault(
                "NATIVE_CSTRUCT_INVALID",
                format!(
                    "CSTRUCT `{name}` field `{field}` has struct type `{}`; nested structs are not supported.",
                    ctype.name()
                ),
            ));
            continue;
        }
        // plan-113: "is this one of the 16?" is now the type itself — a spelling
        // outside them parsed to a `Named` and answers `None` here, which is
        // exactly what `abi_slot_ctype_is_known` used to answer `false` for.
        if ctype.c_abi().is_none() {
            faults.push(fault(
                "NATIVE_ABI_UNKNOWN_CTYPE",
                format!(
                    "CSTRUCT `{name}` field `{field}` uses unknown C type `{}`.",
                    ctype.name()
                ),
            ));
            continue;
        }
        if ctype_size_align(ctype, target).is_none() {
            faults.push(fault(
                "NATIVE_CSTRUCT_INVALID",
                format!(
                    "CSTRUCT `{name}` field `{field}` uses `{}`, which has no storage and cannot be a struct field.",
                    ctype.name()
                ),
            ));
        }
    }

    // Only meaningful once every field is layoutable.
    if faults.is_empty() {
        match compute_c_layout(fields, target) {
            Ok(layout) => {
                if layout.size > MAX_CSTRUCT_SIZE {
                    faults.push(fault(
                        "NATIVE_CSTRUCT_TOO_LARGE",
                        format!(
                            "CSTRUCT `{name}` lays out to {} bytes, over the {MAX_CSTRUCT_SIZE}-byte maximum.",
                            layout.size
                        ),
                    ));
                }
            }
            Err(message) => faults.push(fault(
                "NATIVE_CSTRUCT_INVALID",
                format!("CSTRUCT `{name}`: {message}"),
            )),
        }
    }
    faults
}

/// A native `LINK` resource declaration carried through to package metadata.
#[derive(Clone)]
pub(crate) struct IrNativeResource {
    pub(crate) name: String,
    pub(crate) visibility: String,
    /// The registered close op, dotted `alias.func` (plan-link-update.md §5).
    pub(crate) close_function: String,
    pub(crate) sendable: bool,
    pub(crate) close_may_fail: bool,
}

/// A native `LINK` function carried end to end so the backend can emit its MFB↔C
/// marshaling thunk and the per-library dlopen/dlsym initializer (plan-linker.md
/// §12). Unlike [`IrNativeResource`], this carries the full ABI surface.
#[derive(Clone)]
pub(crate) struct IrLinkFunction {
    /// The block binding, e.g. `sqliteLink`.
    pub(crate) alias: String,
    /// The MFBASIC-facing function name, e.g. `open`.
    pub(crate) name: String,
    /// The native library logical name, e.g. `sqlite3`.
    pub(crate) library: String,
    /// The native C symbol, e.g. `sqlite3_open`.
    pub(crate) symbol: String,
    /// Wrapper parameters in declared order: `(name, mfb_type)`.
    ///
    /// plan-111-B: typed. The `.mfp`/IR **wire** encoding is unchanged — it
    /// still carries the spelling, which `src/ir/binary/` (boundary #2)
    /// renders on encode and parses on decode. Only the in-memory shape moved,
    /// so `ir::verify::link` and `ir::lower` stop re-deriving structure from a
    /// string they were handed.
    pub(crate) params: Vec<(String, ParameterType)>,
    /// The wrapper return type (`Db`, `Integer`, `String`, `Boolean`, `Nothing`).
    pub(crate) return_type: ParameterType,
    /// Whether the return was declared `RES` (a produced resource handle).
    pub(crate) return_resource: bool,
    /// The `STATE T` on a `RES` return (plan-53-A): this native func produces a
    /// resource RECORD carrying a `T` payload, not a bare scalar handle. Drives
    /// the producing thunk's resource record allocation and STATE init. `None` for
    /// a bare native resource (which stays a scalar handle).
    pub(crate) return_state_type: Option<ParameterType>,
    /// ABI slots in native C argument order.
    pub(crate) abi_slots: Vec<IrAbiSlot>,
    /// The native return-slot name (`return` ⇒ the C return is the wrapper result;
    /// any other name ⇒ a status used only by `SUCCESS_ON`/`RESULT`).
    pub(crate) abi_return_name: String,
    /// The native return C type, e.g. `CInt32` or `CPtr`.
    pub(crate) abi_return_ctype: ParameterType,
    /// `CONST slot = value` pins resolved to an integer immediate.
    pub(crate) consts: Vec<(String, i64)>,
    /// `SUCCESS_ON <expr>` over the native return variable.
    pub(crate) success_on: Option<IrLinkExpr>,
    /// `RETURN <expr>`: what the wrapper's result is. A bare `Var` naming a slot
    /// selects that slot's value; any other expression computes one (plan-50-H).
    pub(crate) result: Option<IrLinkExpr>,
    /// `BIND IN <slot>` blocks: struct fields written before the call, as
    /// `(slot, [(field, value)])`. A value is a wrapper parameter name or an
    /// integer literal. Fields not listed are zero (plan-50-E).
    pub(crate) bind_in: Vec<IrBindIn>,
    /// `BIND STATE <res> = <out-struct-slot>` (plan-53-B): the OUT struct slot
    /// whose filled buffer is marshalled into the returned resource's STATE. The
    /// resource slot is the native return; only the struct slot is needed at
    /// codegen. `None` when the native func has no BIND STATE.
    pub(crate) bind_state: Option<String>,
    /// The `<res>` half of `BIND STATE <res> = <out-struct-slot>`, carried purely
    /// so `ir::verify` can check it names the slot the wrapper actually returns
    /// (bug-326-A10). Codegen never reads it — the STATE always attaches to the
    /// return — but the grammar makes the word mandatory, so it must mean
    /// something rather than be silently ignored.
    ///
    /// Source-path only: it does **not** ride the `.mfp` trailer, so a decoded
    /// package leaves it `None` and the check is skipped. That is correct rather
    /// than a gap — the name is surface syntax that was already validated when
    /// that package was built from source, and it binds nothing at the boundary.
    pub(crate) bind_state_resource: Option<String>,
    /// `FREE <slot>` deallocation of a caller-owned native return (17_native-libraries.md).
    pub(crate) free: Option<IrFree>,
    /// `BUFFER <slot> SIZE <expr>` clauses (plan-58-A §4.2): the byte capacity of
    /// each `OUT CBuffer` slot. Exactly one per `CBuffer` slot, and every entry
    /// names a `CBuffer` slot — both enforced by [`check_buffer_slots`].
    ///
    /// Source-path only in plan-58-A: it does **not** ride the `.mfp` trailer yet,
    /// so a decoded package leaves this empty. That is safe *only* because
    /// `link_thunk` refuses to lower a `CBuffer` slot at all until plan-58-B; the
    /// moment marshaling lands, plan-58-C must carry this on the wire or a
    /// packaged binding would marshal a zero-capacity buffer.
    pub(crate) buffers: Vec<IrBuffer>,
    /// `RETURN <expr> LENGTH <expr>` (plan-58-B): how many of the returned
    /// buffer's bytes the callee wrote, in bytes. Clamped to `[0, capacity]` at
    /// runtime, so a callee returning `-1` or a count past the buffer cannot
    /// produce a list that reads out of bounds.
    ///
    /// Mandatory whenever `RETURN` names a `CBuffer`; see `check_buffer_slots`.
    /// Source-path only in plan-58-B, like `buffers` — plan-58-C owns the wire.
    pub(crate) result_length: Option<IrLinkExpr>,
}

impl IrLinkFunction {
    /// Whether the wrapper's `String` result is the thunk's own fresh copy of the C
    /// return: `RETURN` names the ABI return, which is a `CPtr`, and the wrapper is
    /// declared `AS String`. The thunk then copies the bytes into a new arena block
    /// (`emit_copy_cstring_to_string`, which allocates on its NULL path too), so the
    /// caller owns exactly one block no other value holds (bug-1596). The one
    /// predicate behind both the thunk's copy-out and the call site's freshness
    /// promise (`call_returns_fresh_string`), so the two cannot drift: a `String`
    /// result produced any other way is not promised fresh.
    pub(crate) fn returns_fresh_string(&self) -> bool {
        matches!(&self.result, Some(IrLinkExpr::Var(name)) if *name == self.abi_return_name)
            && self.abi_return_ctype.is_c_abi(CAbiType::Ptr)
            && self.return_type == ParameterType::String
    }
}

/// One `BUFFER <slot> SIZE <expr>` clause — the byte capacity of an `OUT CBuffer`
/// slot (plan-58-A §4.2).
///
/// The capacity is an expression rather than a literal because every real C
/// bulk-read API sizes its buffer from its arguments (`frames * channels * 2`),
/// not from a constant. Deriving it from a sibling slot by naming convention was
/// rejected: it is implicit, unstated in the `ABI` line, and picks the wrong slot
/// whenever a C function takes two lengths.
#[derive(Clone)]
pub(crate) struct IrBuffer {
    /// The `OUT CBuffer` ABI slot this sizes.
    pub(crate) slot: String,
    /// The capacity in **bytes**. A unit suffix (`SIZE_BYTES`) was considered and
    /// rejected as noise; the spec and the DOC template carry the unit.
    pub(crate) size: IrLinkExpr,
}

/// The canonical MFBASIC type string for a byte list, which is the only wrapper
/// return type a `CBuffer` slot may surface as.
///
/// Spelled once here rather than inline at each rule: it is the encoding
/// `src/docs/spec/architecture/21_type-name-encoding.md:29` specifies, and it is
/// already written verbatim at `audio_specs.rs:100,201,212` and
/// `fs_specs.rs:90,103`.
pub(crate) const BYTE_LIST_TYPE: &str = "List OF Byte";

/// Whether `type_` is the `List OF Byte` a `CBuffer` slot surfaces —
/// [`BYTE_LIST_TYPE`] as a structure rather than a spelling (plan-111-B).
pub(crate) fn is_byte_list(type_: &ParameterType) -> bool {
    matches!(type_, ParameterType::ListOf(element) if **element == ParameterType::Byte)
}

/// A native function's buffer-relevant surface, resolved for validation
/// (plan-58-A §4.3).
///
/// Carries *pre-extracted primitives* rather than the caller's expression type:
/// the former source checker holds `ast::Expression` and `ir::verify` holds [`IrLinkExpr`],
/// and the rules need only two things from an expression — the identifiers it
/// reads, and whether `RETURN` is a bare slot reference. Extracting those at each
/// call site keeps one checker instead of two, which is the whole point (the two
/// `is_c_abi_type` copies are what happens otherwise).
pub(crate) struct BufferSlotsView<'a> {
    /// The wrapper's name, for diagnostics.
    pub(crate) function: &'a str,
    /// `(slot name, ctype, direction)` in native argument order.
    pub(crate) slots: Vec<(&'a str, &'a ParameterType, AbiDirection)>,
    /// `(BUFFER slot, identifiers its SIZE expression reads)`, in declared order.
    pub(crate) buffers: Vec<(&'a str, Vec<&'a str>)>,
    /// Slot names pinned by `CONST`.
    pub(crate) const_slots: Vec<&'a str>,
    /// Wrapper parameter names, which a `SIZE` expression may read.
    pub(crate) param_names: Vec<&'a str>,
    /// The wrapper's MFBASIC return type (`Nothing` when it returns none).
    pub(crate) return_type: &'a ParameterType,
    /// The ABI return's name and ctype (`AS <name> <ctype>`).
    pub(crate) abi_return_name: &'a str,
    pub(crate) abi_return_ctype: &'a ParameterType,
    /// The slot `RETURN` names, when the clause is a bare identifier. `None` for a
    /// computed `RETURN` (`RETURN status = 0`) or no `RETURN` at all — neither can
    /// surface a buffer, which is exactly what rules 6 and 8 turn on.
    pub(crate) result_slot: Option<&'a str>,
    /// The identifiers `RETURN … LENGTH <expr>` reads, or `None` when there is no
    /// `LENGTH` clause. Unlike `SIZE`, a `LENGTH` expression is evaluated AFTER
    /// the call, so it may read the ABI return and OUT slots — that is the whole
    /// point, since the callee reports there how much it wrote.
    pub(crate) length_reads: Option<Vec<&'a str>>,
}

/// Validate every `CBuffer` slot and `BUFFER` clause, returning each fault found
/// (plan-58-A §4.3).
///
/// Shared by the source path (the former source checker) and the package path (`ir::verify`)
/// so a crafted `.mfp` cannot get a weaker check than source — the same shape as
/// [`check_cstruct`] / [`check_struct_slot`].
///
/// **Completeness is the correctness property here**, not mechanism. `CBuffer` is
/// the first ctype that is not interchangeable across positions, so every position
/// left unrejected becomes a path that reaches plan-58-B's marshaler with an
/// assumption it does not hold — an unallocated or wrong-sized buffer handed to a
/// C function. Each rule below therefore carries its own negative fixture; do not
/// collapse two rules into one message.
pub(crate) fn check_buffer_slots(view: &BufferSlotsView) -> Vec<CStructFault> {
    let mut faults = Vec::new();
    let fault = |rule: &'static str, message: String| CStructFault { rule, message };
    let name = view.function;

    let is_buffer_slot = |slot: &str| {
        view.slots
            .iter()
            .any(|(n, c, _)| *n == slot && c.c_abi() == Some(CAbiType::Buffer))
    };

    // Rule 5: `CBuffer` as the ABI return proper. `abi_ctype_valid_as_return`
    // cannot express this — an OUT slot is checked through that same predicate —
    // so it is a position rule here. A C function cannot *return* a buffer whose
    // size the caller declared; it fills storage the caller passed in.
    if view.abi_return_ctype.c_abi() == Some(CAbiType::Buffer) {
        faults.push(fault(
            "NATIVE_ABI_UNKNOWN_CTYPE",
            format!(
                "Native function `{name}` ABI return `{}` uses C type `CBuffer`, which is valid only on an OUT slot, never as the ABI return.",
                view.abi_return_name
            ),
        ));
    }

    for (slot, ctype, direction) in &view.slots {
        if ctype.c_abi() != Some(CAbiType::Buffer) {
            continue;
        }
        // Rule 1: OUT-only. An IN or INOUT CBuffer would need a `List OF Byte`
        // *input* marshal, which is independent work with its own failure modes
        // (plan-58-A §3, Open Decision 1). Rejected rather than silently ignored.
        if *direction != AbiDirection::Out {
            let spelled = match direction {
                AbiDirection::In => "IN",
                AbiDirection::InOut => "INOUT",
                AbiDirection::Out => unreachable!("guarded above"),
            };
            faults.push(fault(
                "NATIVE_BUFFER_INVALID",
                format!(
                    "Native function `{name}` ABI slot `{slot}` is `{spelled} CBuffer`; a CBuffer slot must be OUT."
                ),
            ));
        }
        // Rule 4: a CONST pin on an OUT slot is already `NATIVE_CONST_OUT`, but a
        // non-OUT CBuffer would escape that check while still being pinned, so
        // name it here too rather than depending on rule 1 having fired.
        if view.const_slots.contains(slot) && !direction.writes_back() {
            faults.push(fault(
                "NATIVE_CONST_OUT",
                format!(
                    "Native function `{name}` pins ABI slot `{slot}` with CONST, which cannot also be a CBuffer."
                ),
            ));
        }
        // Rule 2: exactly one BUFFER clause. Zero leaves the capacity undefined;
        // more than one leaves it ambiguous. Neither may reach the marshaler.
        let clauses = view.buffers.iter().filter(|(s, _)| s == slot).count();
        if clauses == 0 {
            faults.push(fault(
                "NATIVE_BUFFER_INVALID",
                format!(
                    "Native function `{name}` ABI slot `{slot}` is a CBuffer but declares no `BUFFER {slot} SIZE <expr>` clause giving its capacity."
                ),
            ));
        } else if clauses > 1 {
            faults.push(fault(
                "NATIVE_BUFFER_INVALID",
                format!(
                    "Native function `{name}` declares {clauses} `BUFFER {slot} SIZE` clauses; a CBuffer slot takes exactly one."
                ),
            ));
        }
        // Rule 6: an unreachable buffer is always a mistake. Unlike a scalar OUT,
        // which merely goes unread, an unreturned CBuffer costs a runtime-sized
        // allocation whose bytes nothing can ever observe.
        if view.result_slot != Some(*slot) {
            faults.push(fault(
                "NATIVE_BUFFER_INVALID",
                format!(
                    "Native function `{name}` ABI slot `{slot}` is a CBuffer that `RETURN` does not name; its bytes would be unreachable."
                ),
            ));
        }
    }

    for (slot, size_reads) in &view.buffers {
        // Rule 3: a BUFFER clause must name a CBuffer slot of this function.
        // Reported as two distinct messages because "you typo'd the name" and
        // "that slot is not a buffer" are different mistakes.
        match view.slots.iter().find(|(n, _, _)| n == slot) {
            None => faults.push(fault(
                "NATIVE_BUFFER_INVALID",
                format!(
                    "Native function `{name}` declares `BUFFER {slot} SIZE`, but `{slot}` is not an ABI slot of this function."
                ),
            )),
            Some((_, ctype, _)) if ctype.c_abi() != Some(CAbiType::Buffer) => faults.push(fault(
                "NATIVE_BUFFER_INVALID",
                format!(
                    "Native function `{name}` declares `BUFFER {slot} SIZE`, but ABI slot `{slot}` is `{}`, not a CBuffer.",
                    ctype.name()
                ),
            )),
            Some(_) => {}
        }
        // Rule 9: every identifier a SIZE expression reads must resolve, AND must
        // be something whose value exists *before the call*.
        //
        // This is narrower than `SUCCESS_ON`/`RETURN`, deliberately. Those are
        // evaluated after the call, so they may read the ABI return and OUT slots.
        // A `SIZE` expression is evaluated during staging — it decides how many
        // bytes to allocate before the C function runs — so the only values in
        // existence are the wrapper's parameters (spilled to the frame on entry)
        // and `CONST` pins (compile-time immediates). Reading the ABI return or an
        // OUT slot here is not an unbound name but a *causality* error: it would
        // silently size the buffer from an uninitialized frame word.
        //
        // plan-58-A shipped this accepting slots and the ABI return, which was
        // wrong; found while implementing plan-58-B's staging pass, where there is
        // demonstrably nothing to load. See that plan's Corrections.
        for read in size_reads {
            if *read == "NOTHING"
                || view.param_names.contains(read)
                || view.const_slots.contains(read)
            {
                continue;
            }
            let known_after_call = *read == view.abi_return_name
                || view
                    .slots
                    .iter()
                    .any(|(n, _, d)| n == read && d.writes_back());
            let why = if known_after_call {
                "which is not known until after the native call; a BUFFER SIZE is evaluated before it"
            } else if view.slots.iter().any(|(n, _, _)| n == read) {
                "which is an ABI slot with no value of its own before the call; name the wrapper parameter or CONST pin that feeds it"
            } else {
                "which is not a wrapper parameter or a CONST pin"
            };
            faults.push(fault(
                "NATIVE_ABI_UNBOUND_SLOT",
                format!(
                    "Native function `{name}` `BUFFER {slot} SIZE` expression reads `{read}`, {why}."
                ),
            ));
        }
    }

    // Rule 7: RETURN names a CBuffer, so the wrapper must surface it as bytes.
    if let Some(slot) = view.result_slot {
        // plan-111-B: `!= BYTE_LIST_TYPE` compared a rendered name against the
        // spelling `"List OF Byte"`. `List OF Byte` is `ListOf(Byte)`, so this is
        // a variant question; the constant survives as the diagnostic's wording.
        if is_buffer_slot(slot) && !is_byte_list(view.return_type) {
            faults.push(fault(
                "NATIVE_BUFFER_INVALID",
                format!(
                    "Native function `{name}` returns CBuffer slot `{slot}`, so its return type must be `{BYTE_LIST_TYPE}`, not `{}`.",
                    view.return_type.name()
                ),
            ));
        }
    }
    // Rule 10 (plan-58-B): a CBuffer MUST carry a LENGTH clause.
    //
    // Not a style rule. Without one the list's `count` is its full capacity, so a
    // callee that writes fewer bytes than the buffer holds leaves the remainder as
    // uninitialized arena memory that ordinary code then reads as data. That was
    // observed, not theorized: a `pread` short-write surfaced stale bytes as the
    // wrapper's result during plan-58-B Phase 2.
    //
    // Requiring LENGTH closes it by construction and costs nothing at runtime,
    // which is why it beat zero-filling the buffer (an O(N) memset paid on every
    // call, including the ones that fill it completely). Every real C bulk-read
    // API reports how much it wrote, so there is always something to name; a
    // fill-completely callee writes `LENGTH n`.
    if let Some(slot) = view.result_slot {
        if is_buffer_slot(slot) && view.length_reads.is_none() {
            faults.push(fault(
                "NATIVE_BUFFER_INVALID",
                format!(
                    "Native function `{name}` returns CBuffer slot `{slot}` without a `RETURN {slot} LENGTH <expr>` clause; without one the result would expose the buffer's unwritten bytes."
                ),
            ));
        }
    }
    // Rule 11: a LENGTH clause is meaningless unless RETURN names a CBuffer —
    // every other result is a scalar with no length to set.
    if view.length_reads.is_some() && !view.result_slot.is_some_and(is_buffer_slot) {
        faults.push(fault(
            "NATIVE_BUFFER_INVALID",
            format!(
                "Native function `{name}` declares `RETURN … LENGTH`, but `RETURN` does not name an OUT CBuffer slot; only a buffer has a length to set."
            ),
        ));
    }
    // Rule 12: every name a LENGTH expression reads must resolve. The accept set
    // is the WIDE one here — parameters, CONST pins, any ABI slot, and the ABI
    // return — because LENGTH is evaluated after the call, when all of those hold
    // real values. Contrast rule 9.
    if let Some(reads) = &view.length_reads {
        for read in reads {
            if *read == "NOTHING"
                || *read == view.abi_return_name
                || view.param_names.contains(read)
                || view.const_slots.contains(read)
                || view.slots.iter().any(|(n, _, _)| n == read)
            {
                continue;
            }
            faults.push(fault(
                "NATIVE_ABI_UNBOUND_SLOT",
                format!(
                    "Native function `{name}` `RETURN … LENGTH` expression reads `{read}`, which is not a parameter, a CONST pin, an ABI slot, or the ABI return."
                ),
            ));
        }
    }

    // Rule 8: the converse, and the reason this checker had to land with the
    // ctype rather than after it. A wrapper declaring `AS List OF Byte` without a
    // CBuffer result compiled *before* plan-58 and produced garbage:
    // `emit_return_passthrough` has no List-building arm, so the caller
    // dereferenced a raw scalar as a collection block, with no diagnostic
    // (plan-58-A §2.3).
    if is_byte_list(view.return_type) && !view.result_slot.is_some_and(is_buffer_slot) {
        faults.push(fault(
            "NATIVE_BUFFER_INVALID",
            format!(
                "Native function `{name}` returns `{BYTE_LIST_TYPE}`, but `RETURN` does not name an OUT CBuffer slot; only a CBuffer can produce a byte list."
            ),
        ));
    }

    faults
}

/// A `BIND IN <slot>` block on the IR (plan-50-E).
#[derive(Clone)]
pub(crate) struct IrBindIn {
    pub(crate) slot: String,
    pub(crate) fields: Vec<IrBindInField>,
}

/// One `<field> = <value>` binding. `param` names a wrapper parameter; `literal`
/// is a folded integer immediate. Exactly one is set.
#[derive(Clone)]
pub(crate) struct IrBindInField {
    pub(crate) name: String,
    pub(crate) param: Option<String>,
    pub(crate) literal: Option<i64>,
}

/// A `FREE` block: after the wrapper copies the produced pointer into its owned
/// MFBASIC result, the original native pointer is passed to `symbol`.
#[derive(Clone)]
pub(crate) struct IrFree {
    /// The produced slot freed (currently always `return`).
    pub(crate) slot: String,
    /// The deallocator native symbol, e.g. `sqlite3_free`.
    pub(crate) symbol: String,
}

/// An `ABI (...)` slot's direction (plan-50-C).
///
/// Replaces the old `is_out: bool`. plan-50-E adds `InOut`, which a bool cannot
/// express, and two bools would admit an illegal `(true, true)` state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum AbiDirection {
    /// A C argument marshaled from a wrapper parameter or a `CONST` pin.
    In,
    /// Native storage the callee writes; its value is copied back after the call.
    Out,
    /// Both: fields are written in before the call and read back after. Only
    /// meaningful for a struct slot (plan-50-E).
    InOut,
}

impl AbiDirection {
    /// The wire byte. Decode rejects anything outside `0..=2` — an unknown
    /// direction must be an error, never a silent default.
    pub(crate) fn code(self) -> u8 {
        match self {
            AbiDirection::In => 0,
            AbiDirection::Out => 1,
            AbiDirection::InOut => 2,
        }
    }

    pub(crate) fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(AbiDirection::In),
            1 => Some(AbiDirection::Out),
            2 => Some(AbiDirection::InOut),
            _ => None,
        }
    }

    /// Whether the callee writes this slot — i.e. it needs an output buffer.
    pub(crate) fn writes_back(self) -> bool {
        matches!(self, AbiDirection::Out | AbiDirection::InOut)
    }
}

/// One `ABI (...)` slot: `name ctype`, `name OUT ctype`, or `name INOUT ctype`.
#[derive(Clone)]
pub(crate) struct IrAbiSlot {
    pub(crate) name: String,
    pub(crate) ctype: ParameterType,
    pub(crate) direction: AbiDirection,
}

/// A boolean/integer expression over the function's ABI slot names, used for
/// `SUCCESS_ON`/`RESULT`/`RETURN`. Kept deliberately small: comparisons and
/// boolean connectives over named slots and integer literals cover the surface.
#[derive(Clone)]
pub(crate) enum IrLinkExpr {
    /// The value of a named ABI slot, or of the ABI return (`AS <name> <ctype>`).
    ///
    /// plan-50-I: this used to be a nameless unit variant meaning "the native
    /// return", and `lower_link_expr` mapped *every* identifier onto it — so
    /// `SUCCESS_ON typo = 0` silently meant `status = 0`, and an expression could
    /// not name any other slot even though the spec said it could.
    Var(String),
    Int(i64),
    /// A comparison `lhs <op> rhs` producing `0`/`1`. `op` is one of
    /// `= <> < > <= >=`.
    Compare {
        op: String,
        lhs: Box<IrLinkExpr>,
        rhs: Box<IrLinkExpr>,
    },
    And(Box<IrLinkExpr>, Box<IrLinkExpr>),
    Or(Box<IrLinkExpr>, Box<IrLinkExpr>),
    Not(Box<IrLinkExpr>),
    /// Integer arithmetic (plan-58-B §4.1), added for `BUFFER … SIZE` and
    /// `RETURN … LENGTH`: a C bulk API sizes its buffer from its arguments
    /// (`frames * channels * 2`), never from a constant, and a callee reports a
    /// count in elements that has to be scaled to bytes. Without these a CBuffer
    /// could only ever be sized and truncated in raw bytes, which no real audio
    /// or codec API speaks.
    ///
    /// Wrapping is two's-complement, matching every other integer path here. The
    /// values these feed are range-gated where it matters — a `SIZE` result is
    /// checked against `[0, CBUFFER_MAX_BYTES]` before it reaches an allocation,
    /// and a `LENGTH` result is clamped to the buffer's capacity — so an overflow
    /// cannot become an out-of-bounds size.
    Mul(Box<IrLinkExpr>, Box<IrLinkExpr>),
    Add(Box<IrLinkExpr>, Box<IrLinkExpr>),
    Sub(Box<IrLinkExpr>, Box<IrLinkExpr>),
}

/// The six comparison operators an `IrLinkExpr::Compare` may carry
/// (`= <> < > <= >=`). This is the single source of truth shared by the decoder
/// — which rejects any other operator on the package (`.mfp`) path (bug-403),
/// exactly as [`AbiDirection::from_code`] rejects an unknown direction — and by
/// `link_thunk`'s codegen, whose comparison `match` is exhaustive over this set.
pub(crate) fn link_compare_op_valid(op: &str) -> bool {
    BinaryOp::parse(op).is_some_and(BinaryOp::is_comparison)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(spec: &[(&str, &str)]) -> Vec<(String, ParameterType)> {
        spec.iter()
            .map(|(n, t)| ((*n).to_string(), ParameterType::parse(t)))
            .collect()
    }

    // plan-113 deleted `ctype_list_is_exhaustive`. It asserted that
    // `link_thunk::tests::every_known_ctype_lowers`'s hand-written `CTYPES`
    // array agreed with `abi_slot_ctype_is_known`, and probed a candidate set to
    // catch the converse. Both sides of that assertion are now the SAME value:
    // the array is `CAbiType::ALL`, and the authority is `c_abi()` — a `Some`
    // exactly for the 16 the enum defines. There is nothing left that could
    // disagree, so the test could no longer fail for any input.
    //
    // The lowering half it guarded is NOT redundant and was kept:
    // `every_known_ctype_lowers` still walks every variant through
    // `lower_link_thunk` and asserts `is_ok()`, which an exhaustive `match`
    // proves nothing about.

    /// Ground truth probed with gcc against the real `sndfile.h` on the aarch64
    /// box during planning:
    ///   SF_INFO size=32 align=8 frames=0 samplerate=8 channels=12 format=16
    ///           sections=20 seekable=24
    /// Note `channels` at 12, not 16: MFBASIC's `8*i` record layout gets this
    /// wrong, which is why a real layout computer exists.
    #[test]
    fn sf_info_matches_gcc() {
        let layout = compute_c_layout(
            &fields(&[
                ("frames", "CInt64"),
                ("samplerate", "CInt32"),
                ("channels", "CInt32"),
                ("format", "CInt32"),
                ("sections", "CInt32"),
                ("seekable", "CInt32"),
            ]),
            "macos-aarch64",
        )
        .expect("SF_INFO lays out");
        assert_eq!(layout.size, 32);
        assert_eq!(layout.align, 8);
        assert_eq!(layout.offsets, vec![0, 8, 12, 16, 20, 24]);
    }

    /// gcc: SF_FORMAT_INFO size=24 align=8 format=0 name=8 extension=16.
    /// The 4 bytes of padding after `format` are the case that proves natural
    /// alignment is being applied rather than fields being packed.
    #[test]
    fn sf_format_info_matches_gcc() {
        let layout = compute_c_layout(
            &fields(&[
                ("format", "CInt32"),
                ("name", "CString"),
                ("extension", "CString"),
            ]),
            "macos-aarch64",
        )
        .expect("SF_FORMAT_INFO lays out");
        assert_eq!(layout.size, 24);
        assert_eq!(layout.align, 8);
        assert_eq!(layout.offsets, vec![0, 8, 16]);
    }

    #[test]
    fn single_byte_field() {
        let layout = compute_c_layout(&fields(&[("flag", "CInt8")]), "macos-aarch64").unwrap();
        assert_eq!((layout.size, layout.align, layout.offsets), (1, 1, vec![0]));
    }

    /// Trailing padding: a 1-byte field followed by an 8-byte one pads to 16, not 9.
    #[test]
    fn pads_to_struct_alignment() {
        let layout = compute_c_layout(
            &fields(&[("flag", "CInt8"), ("big", "CInt64")]),
            "macos-aarch64",
        )
        .unwrap();
        assert_eq!(
            (layout.size, layout.align, layout.offsets),
            (16, 8, vec![0, 8])
        );
    }

    /// A trailing small field still pads the struct out to its alignment.
    #[test]
    fn pads_after_last_field() {
        let layout = compute_c_layout(
            &fields(&[("big", "CInt64"), ("flag", "CInt8")]),
            "macos-aarch64",
        )
        .unwrap();
        assert_eq!(
            (layout.size, layout.align, layout.offsets),
            (16, 8, vec![0, 8])
        );
    }

    #[test]
    fn all_byte_fields_need_no_padding() {
        let layout = compute_c_layout(
            &fields(&[("a", "CInt8"), ("b", "CByte"), ("c", "CBool")]),
            "macos-aarch64",
        )
        .unwrap();
        assert_eq!(
            (layout.size, layout.align, layout.offsets),
            (3, 1, vec![0, 1, 2])
        );
    }

    #[test]
    fn sixteen_bit_alignment() {
        let layout = compute_c_layout(
            &fields(&[("a", "CInt8"), ("b", "CInt16"), ("c", "CInt32")]),
            "macos-aarch64",
        )
        .unwrap();
        assert_eq!(
            (layout.size, layout.align, layout.offsets),
            (8, 4, vec![0, 2, 4])
        );
    }

    #[test]
    fn rejects_cvoid_field() {
        let err = compute_c_layout(&fields(&[("nothing", "CVoid")]), "macos-aarch64").unwrap_err();
        assert!(err.contains("CVoid"), "{err}");
    }

    #[test]
    fn rejects_unknown_field_ctype() {
        let err = compute_c_layout(&fields(&[("x", "CSize")]), "macos-aarch64").unwrap_err();
        assert!(err.contains("CSize"), "{err}");
    }

    /// The layout table must be identical on every supported target — all four are
    /// LP64 for this vocabulary.
    #[test]
    fn layout_is_target_invariant() {
        let f = fields(&[
            ("format", "CInt32"),
            ("name", "CString"),
            ("extension", "CString"),
        ]);
        let a = compute_c_layout(&f, "macos-aarch64").unwrap();
        for target in [
            "linux-x86_64",
            "linux-aarch64",
            "linux-riscv64",
            "windows-x86_64",
        ] {
            assert_eq!(compute_c_layout(&f, target).unwrap(), a, "{target} differs");
        }
    }

    // ---- cstruct_field_mfb_type: the non-Integer mapping arms ----------------

    #[test]
    fn cstruct_field_mfb_type_maps_each_scalar_class() {
        assert_eq!(
            cstruct_field_mfb_type(&ParameterType::parse("CInt64")),
            Some("Integer")
        );
        assert_eq!(
            cstruct_field_mfb_type(&ParameterType::parse("CBool")),
            Some("Boolean")
        );
        assert_eq!(
            cstruct_field_mfb_type(&ParameterType::parse("CFloat")),
            Some("Float")
        );
        assert_eq!(
            cstruct_field_mfb_type(&ParameterType::parse("CDouble")),
            Some("Float")
        );
        assert_eq!(
            cstruct_field_mfb_type(&ParameterType::parse("CString")),
            Some("String")
        );
        // CPtr/CVoid and any unknown ctype never map into a record field.
        assert_eq!(cstruct_field_mfb_type(&ParameterType::parse("CPtr")), None);
        assert_eq!(cstruct_field_mfb_type(&ParameterType::parse("CVoid")), None);
        assert_eq!(cstruct_field_mfb_type(&ParameterType::parse("CSize")), None);
    }

    // ---- check_struct_slot fault arms ---------------------------------------

    /// The MFBASIC record side of a struct slot. Unlike [`fields`] these stay
    /// `(name, mfb type NAME)`: `StructSlotView.record` is the declared record's
    /// rendered field types, which plan-113 did not touch.
    fn record(spec: &[(&str, &str)]) -> Vec<(String, String)> {
        spec.iter()
            .map(|(n, t)| ((*n).to_string(), (*t).to_string()))
            .collect()
    }

    /// A C ABI spelling as a `&'static ParameterType`, so a [`BufferSlotsView`]
    /// — which borrows its slots — can still be built inline in a test. The leak
    /// is one small allocation per call in a test binary; the alternative is a
    /// `let` binding per slot in every view below.
    fn ct(spelling: &str) -> &'static ParameterType {
        Box::leak(Box::new(ParameterType::parse(spelling)))
    }

    #[test]
    fn struct_slot_rejects_cptr_field() {
        // A CPtr field would surface a raw pointer inside a record — rejected
        // before any record-matching is attempted.
        let cfields = fields(&[("handle", "CPtr")]);
        let rec = record(&[]);
        let view = StructSlotView {
            cfields: &cfields,
            record: &rec,
            cstruct_name: "Node",
            maps_to: "NodeRec",
        };
        let faults = check_struct_slot(&view);
        assert!(
            faults
                .iter()
                .any(|f| f.rule == "NATIVE_CSTRUCT_INVALID" && f.message.contains("CPtr")),
            "expected a CPtr fault"
        );
    }

    #[test]
    fn struct_slot_skips_unlayoutable_field_and_flags_missing_record_field() {
        // `CVoid` has no record mapping (skipped via the `continue`), while the
        // scalar `count` field has no matching record field → a mismatch fault.
        let cfields = fields(&[("pad", "CVoid"), ("count", "CInt32")]);
        let rec = record(&[]);
        let view = StructSlotView {
            cfields: &cfields,
            record: &rec,
            cstruct_name: "Hdr",
            maps_to: "HdrRec",
        };
        let faults = check_struct_slot(&view);
        assert!(
            faults
                .iter()
                .any(|f| f.rule == "NATIVE_STRUCT_FIELD_MISMATCH" && f.message.contains("count")),
            "expected a coverage-must-be-total fault for `count`"
        );
    }

    // ---- check_buffer_slots: CONST-on-non-OUT-CBuffer and unbound SIZE read ---

    #[test]
    fn buffer_const_pinned_non_out_cbuffer_is_rejected() {
        // An IN CBuffer that is ALSO CONST-pinned trips both rule 1 (OUT-only) and
        // rule 4 (a CONST slot cannot be a CBuffer).
        let view = BufferSlotsView {
            function: "grab",
            slots: vec![("buf", ct("CBuffer"), AbiDirection::In)],
            buffers: vec![("buf", vec![])],
            const_slots: vec!["buf"],
            param_names: vec![],
            return_type: &ParameterType::Nothing,
            abi_return_name: "status",
            abi_return_ctype: ct("CInt32"),
            result_slot: None,
            length_reads: None,
        };
        let faults = check_buffer_slots(&view);
        assert!(
            faults.iter().any(|f| f.rule == "NATIVE_CONST_OUT"),
            "expected a NATIVE_CONST_OUT fault for the const-pinned CBuffer"
        );
    }

    #[test]
    fn buffer_size_reading_a_bare_abi_slot_is_unbound() {
        // A `BUFFER buf SIZE n` where `n` is an IN ABI slot (not a parameter or a
        // CONST pin) is a causality error: `n` has no value before the call.
        let view = BufferSlotsView {
            function: "read",
            slots: vec![
                ("buf", ct("CBuffer"), AbiDirection::Out),
                ("n", ct("CInt32"), AbiDirection::In),
            ],
            buffers: vec![("buf", vec!["n"])],
            const_slots: vec![],
            param_names: vec![],
            return_type: &ParameterType::ListOf(Box::new(ParameterType::Byte)),
            abi_return_name: "status",
            abi_return_ctype: ct("CInt32"),
            result_slot: Some("buf"),
            length_reads: Some(vec!["status"]),
        };
        let faults = check_buffer_slots(&view);
        assert!(
            faults.iter().any(|f| f.rule == "NATIVE_ABI_UNBOUND_SLOT"
                && f.message.contains("no value of its own")),
            "expected the 'ABI slot with no value before the call' fault"
        );
    }

    // ---- AbiDirection wire encoding -----------------------------------------

    #[test]
    fn abi_direction_code_round_trips_including_inout() {
        for dir in [AbiDirection::In, AbiDirection::Out, AbiDirection::InOut] {
            assert_eq!(AbiDirection::from_code(dir.code()), Some(dir));
        }
        assert_eq!(AbiDirection::InOut.code(), 2);
        assert_eq!(AbiDirection::from_code(2), Some(AbiDirection::InOut));
        assert_eq!(AbiDirection::from_code(3), None);
        assert!(AbiDirection::InOut.writes_back());
        assert!(!AbiDirection::In.writes_back());
    }
}
