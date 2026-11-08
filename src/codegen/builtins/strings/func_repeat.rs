//! `strings.repeat` — descriptor + clean-room native lowering.

// --- codegen tier imports (migration) ---
use crate::codegen::engine::builder::*;
use crate::codegen::engine::operand::*;
use crate::codegen::registry::{
    AbiCtx, Body, DefaultValue, Implementation, Parameter, RegistryFunction, RegistryPackage,
};
use crate::target::shared::abi;
use crate::types::ParameterType;

const INTRO: &str = r#"Concatenate a string with itself a given number of times."#;

const DESC: &str = r#"`strings::repeat` returns a new `String` made of `times` consecutive copies of
`value`, written end to end with nothing inserted between them.

Copying works on the raw UTF-8 bytes of `value`, so every multi-byte scalar and
every grapheme cluster is reproduced intact in each copy — `repeat` never splits
a character. The byte length of the result is exactly
`strings::byteLen(value) * times`.

A `times` of `0` returns the empty string regardless of `value`, and a `times` of
`1` returns a copy equal to `value`. Repeating the empty string yields the empty
string for any valid `times`, at once. The time `repeat` takes follows the length
of the result, not `times`. A negative `times` is rejected with
`ErrInvalidArgument`.

A result too large to build never comes back truncated. If
`byteLen(value) * times` is so large it cannot even be counted, `repeat` raises
`ErrInvalidArgument`; if it can be counted but the memory is not available, it
raises `ErrOutOfMemory`. Both can be caught with `TRAP`.

`value` is not mutated; the result is a new `String`.

`value` may also be an `AttributedString`: it returns an `AttributedString`
whose text is repeated exactly as for a `String`, and every copy carries the
styling of the original, so a bold first letter is bold in each copy. A `times`
of `0` gives an empty `AttributedString`, and a negative `times` raises
`ErrInvalidArgument` just as for a `String`."#;

const EX: &str = r#"Repeat a short string; zero copies yields the empty string:

```
IMPORT io
IMPORT strings

FUNC main() AS Integer
  io::print(strings::repeat("ab", 3))
  io::print("[" & strings::repeat("x", 0) & "]")
  RETURN 0
END FUNC
```

Build a horizontal rule:

```
IMPORT io
IMPORT strings

FUNC main() AS Integer
  io::print(strings::repeat("-", 40))
  RETURN 0
END FUNC
```"#;

/// plan-146-D: what the repeat measure half leaves for its caller: `byteLen(value)
/// * times` (every raise this row has already emitted), plus the slots and labels
/// the copying path goes on to use — created here so the copying path and the
/// in-place arm keep one allocation order.
pub(crate) struct RepeatMeasure {
    pub(crate) total_slot: usize,
    pub(crate) result_slot: usize,
    pub(crate) invalid: String,
    pub(crate) alloc_ok: String,
    pub(crate) val_ptr: VirtualRegister,
    pub(crate) len: VirtualRegister,
    pub(crate) total: VirtualRegister,
}

/// plan-146-D: the measure half of `strings::repeat` — reject a negative `times`
/// and compute `byteLen(value) * times` with the checked multiply (audit-unicode
/// #1). Every raise happens here, before any output byte exists.
pub(crate) fn repeat_measure(
    builder: &mut CodeBuilder,
    value_slot: usize,
    times_slot: usize,
) -> Result<RepeatMeasure, String> {
    let total_slot = builder.allocate_stack_object("strings_repeat_total", 8);
    let result_slot = builder.allocate_stack_object("strings_repeat_result", 8);

    let invalid = builder.label("strings_repeat_invalid");
    let alloc_ok = builder.label("strings_repeat_alloc_ok");

    // Scratch as vregs. The arena_alloc ABI arg/result register stays
    // physical only across that call; the allocation pointer is then carried
    // in a neutral vreg across the copy loops, since a held physical result
    // register is fragile on ISAs whose result/argument registers differ
    // (x86-64).
    let val_ptr_v = builder.temporary_vreg();
    let times_v = builder.temporary_vreg();
    let len_v = builder.temporary_vreg();
    let total_v = builder.temporary_vreg();
    let val_ptr = &val_ptr_v;
    let times = &times_v;
    let len = &len_v;
    let total = &total_v;

    builder.emit(abi::load_u64(val_ptr, abi::stack_pointer(), value_slot));
    builder.emit(abi::load_u64(times, abi::stack_pointer(), times_slot));
    builder.emit(abi::compare_immediate(times, "0"));
    builder.emit(abi::branch_lt(&invalid));
    builder.emit(abi::load_u64(len, val_ptr, 0));
    // total = len * times, rejecting products (and the +9 header below) that
    // do not fit in 64 bits: an unchecked wrap here allocated small while the
    // copy loop wrote the full len*times bytes (audit-unicode #1, heap
    // overflow). Unrepresentable sizes raise the same catchable 77050002 as
    // the other argument rejections.
    builder.emit_checked_size_multiply(total, len, times, &invalid);
    builder.emit(abi::store_u64(total, abi::stack_pointer(), total_slot));
    Ok(RepeatMeasure {
        total_slot,
        result_slot,
        invalid,
        alloc_ok,
        val_ptr: val_ptr_v,
        len: len_v,
        total: total_v,
    })
}

/// bug-1005: fill a string block's bytes `[written, total)` with copies of its
/// first bytes by doubling the written prefix — each pass copies
/// `min(written, total - written)` bytes from the block's start to its end of
/// writing, so source and destination never overlap. The work is bounded by the
/// bytes produced, never by the repeat count: an empty source makes `total` 0 and
/// the loop exits before its first pass. (`written` is 0 only when the source is
/// empty, and then `total` is 0 too, so a pass always copies at least one byte.)
///
/// `base_slot` holds the block pointer (bytes at `+8`); `written` and `total` are
/// byte counts, and `written` is advanced to `total`. `strings::repeat` and the
/// in-place `s = strings::repeat(s, n)` arm both fill through here.
pub(crate) fn emit_repeat_fill(
    builder: &mut CodeBuilder,
    base_slot: usize,
    written: &VirtualRegister,
    total: &VirtualRegister,
    prefix: &str,
) {
    let top = builder.label(&format!("{prefix}_fill"));
    let whole = builder.label(&format!("{prefix}_fill_whole"));
    let done = builder.label(&format!("{prefix}_fill_done"));
    let chunk = builder.temporary_vreg();
    let src = builder.temporary_vreg();
    let dst = builder.temporary_vreg();
    builder.emit(abi::label(&top));
    builder.emit(abi::subtract_registers(&chunk, total, written)); // still to write
    builder.emit(abi::compare_immediate(&chunk, "0"));
    builder.emit(abi::branch_le(&done));
    builder.emit(abi::compare_registers(&chunk, written));
    builder.emit(abi::branch_lt(&whole));
    builder.emit(abi::move_register(&chunk, written)); // min(written, left)
    builder.emit(abi::label(&whole));
    builder.emit(abi::load_u64(&src, abi::stack_pointer(), base_slot));
    builder.emit(abi::add_immediate(&src, &src, 8));
    builder.emit(abi::add_registers(&dst, &src, written));
    builder.emit_copy_bytes(&dst, &src, &chunk, &format!("{prefix}_fill_copy"));
    builder.emit(abi::add_registers(written, written, &chunk));
    builder.emit(abi::branch(&top));
    builder.emit(abi::label(&done));
}

pub(crate) fn lower(
    builder: &mut CodeBuilder,
    args: &[ValueResult],
    _ctx: &AbiCtx,
) -> Result<ValueResult, String> {
    if args.len() != 2 {
        return Err("strings.repeat: no native lowering for these arguments".to_string());
    }
    let value = &args[0];
    let times = &args[1];

    let value = value.clone();
    builder.require_string("strings.repeat value", &value)?;
    let value_slot = builder.spill_to_slot("strings_repeat_value", &value.location);
    let times = times.clone();
    if times.type_ != ParameterType::Integer {
        return Err(format!(
            "strings.repeat times must be Integer, got {}",
            times.type_
        ));
    }
    let times_slot = builder.spill_to_slot("strings_repeat_times", &times.location);
    let RepeatMeasure {
        total_slot,
        result_slot,
        invalid,
        alloc_ok,
        val_ptr,
        len,
        total,
    } = repeat_measure(builder, value_slot, times_slot)?;
    // allocate total + 9.
    builder.emit_checked_size_add_immediate(abi::return_register(), &total, 9, &invalid);
    builder.emit(abi::move_immediate(abi::c_arg(1), "Integer", "8"));
    builder.emit_arena_alloc_call();
    builder.emit(abi::branch_eq(&alloc_ok));
    builder.raise_error_bare("ErrOutOfMemory")?;
    builder.emit(abi::label(&alloc_ok));
    // Capture the allocation result while x1 is unambiguously the call result.
    let result_ptr = builder.allocate_register();
    builder.emit(abi::move_register(&result_ptr, abi::mfb_return(1)));
    builder.emit(abi::store_u64(
        &result_ptr,
        abi::stack_pointer(),
        result_slot,
    ));
    builder.emit(abi::load_u64(&total, abi::stack_pointer(), total_slot));
    builder.emit(abi::store_u64(&total, &result_ptr, 0));

    // bug-1005: the copy is bounded by the output. The first copy is
    // `min(len, total)` bytes of `value` (none when `times` is 0), and
    // `emit_repeat_fill` doubles it out to `total`.
    let first = builder.temporary_vreg();
    let first_ok = builder.label("strings_repeat_first");
    let src = builder.temporary_vreg();
    let dst = builder.temporary_vreg();
    builder.emit(abi::load_u64(&val_ptr, abi::stack_pointer(), value_slot));
    builder.emit(abi::load_u64(&len, &val_ptr, 0));
    builder.emit(abi::move_register(&first, &len));
    builder.emit(abi::compare_registers(&first, &total));
    builder.emit(abi::branch_le(&first_ok));
    builder.emit(abi::move_register(&first, &total));
    builder.emit(abi::label(&first_ok));
    builder.emit(abi::add_immediate(&src, &val_ptr, 8));
    builder.emit(abi::add_immediate(&dst, &result_ptr, 8));
    builder.emit_copy_bytes(&dst, &src, &first, "strings_repeat_first_copy");
    emit_repeat_fill(builder, result_slot, &first, &total, "strings_repeat");
    // The terminator after the `total` bytes.
    builder.emit(abi::load_u64(&dst, abi::stack_pointer(), result_slot));
    builder.emit(abi::add_registers(&dst, &dst, &total));
    builder.emit(abi::move_immediate(&src, "Integer", "0"));
    builder.emit(abi::store_u8(&src, &dst, 8));
    let result = builder.allocate_register();
    builder.emit(abi::load_u64(&result, abi::stack_pointer(), result_slot));
    let after = builder.label("strings_repeat_after");
    builder.emit(abi::branch(&after));
    builder.emit(abi::label(&invalid));
    builder.raise_error("strings.repeat", "ErrInvalidArgument")?;
    builder.emit(abi::label(&after));
    // bug-536 shape B: `result_slot` was written from this lowering's own
    // `emit_arena_alloc_call` and the source bytes were copied in, so the block
    // is fresh and unaliased.
    builder.mark_fresh_string(Operand::from(result));
    Ok(ValueResult {
        origin: None,
        type_: ParameterType::String,
        location: Operand::from(result),
        text: "strings.repeat".to_string(),
    })
}

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "repeat",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: None,
        internal_only: false,
        implementations: vec![Implementation {
            params: vec![
                Parameter {
                    name: "value",
                    desc: "The string to repeat. Any `String`, including the empty one.",
                    aliases: &[],
                    ty: ParameterType::String,
                    default: DefaultValue::None,
                },
                Parameter {
                    name: "times",
                    desc: "The number of copies to concatenate. Must be `0` or greater. `0` yields `\"\"` and `1` yields a copy of `value`.",
                    aliases: &[],
                    ty: ParameterType::Integer,
                    default: DefaultValue::None,
                },
            ],
            return_type: ParameterType::String,
            errors: vec!["ErrInvalidArgument", "ErrOutOfMemory"],
            body: Body::abi_inline(lower),
        }],
    });
}
