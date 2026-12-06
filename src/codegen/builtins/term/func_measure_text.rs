//! `term::measureText` and its internal ungated measurement primitives.

use crate::codegen::app::hook::app::{prepend_wrong_mode_gate, ModeRequirement};
use crate::codegen::engine::builder::*;
use crate::codegen::engine::operand::*;
use crate::codegen::error::constants::*;
use crate::codegen::memory::data::raise_error_into;
use crate::codegen::registry::{
    AbiCtx, Body, DefaultValue, Implementation, Parameter, RegistryFunction, RegistryPackage,
};
use crate::codegen::term::cluster::{
    CELL_CLUSTER_SYMBOL, CLUSTER_FIELD_MASK, CLUSTER_WIDTH_MASK, CLUSTER_WIDTH_SHIFT,
};
use crate::target::shared::abi;
use crate::types::ParameterType;

const INTRO: &str = r#"Measure text in terminal grid cells."#;

const DESC: &str = r#"`term::measureText` returns the number of terminal grid cells that
`term::drawText` advances for `value`. The empty string measures `0`; ordinary
characters measure one cell; East Asian wide and fullwidth characters generally
measure two. Each grapheme cluster is counted once: a base character plus its
combining marks measures as the base alone (`e` plus a combining acute is `1`),
and an emoji sequence joined with zero-width joiners measures as its first emoji
(a family emoji is `2`). A flag, written as a pair of regional indicator letters
(`"🇯🇵"`), measures `2`; a regional indicator on its own measures `1`. An emoji
followed by the emoji variation selector U+FE0F — the red heart `"❤️"`
(`U+2764 U+FE0F`), a keycap such as `"1️⃣"` (`1 U+FE0F U+20E3`) — measures `2`, as
terminals that draw emoji give it two cells, while the bare `U+2764` measures `1`
and so does the text-style selector U+FE0E. A cluster
made entirely from zero-width scalars still measures one cell, matching the
terminal drawing surface.

Control characters, including newline, tab and the escape that starts a colour
sequence, are not stripped: each one measures one cell, exactly as
`term::drawText` advances one column and draws nothing for it, so `"a\nb"`
measures `3` and `"\r\n"` measures `2`. Strip them before measuring.

When `astrings` is imported, `value` may also be an `AttributedString`; the
answer is the width of its visible text, and its attributes never change it, so
a styled label measures the same as `toString(value)`.

The call requires an active Console TUI. In an app build the mode is checked
first: outside `app::Mode.Console` it raises `ErrWrongMode` whether or not the
terminal is on. In `app::Mode.Console`, and in every non-app build, it raises
`ErrUnsupported` before `term::on()` and after `term::off()`."#;

const EX: &str = r#"Measure text while the terminal surface is active:

```
IMPORT io
IMPORT term

FUNC main() AS Nothing
  term::on()
  LET columns AS Integer = term::measureText("日本語")
  term::off()
  io::print(toString(columns))
END FUNC
```"#;

/// Emit the terminal grid-cell width walk: the sum of the widths the shared
/// cell-cluster function ([`CELL_CLUSTER_SYMBOL`]) gives each cluster in turn —
/// the same function every drawing path stamps cells with (bug-1117).
pub(crate) fn measure_text_of(
    builder: &mut CodeBuilder,
    value: &ValueResult,
) -> Result<ValueResult, String> {
    let value = value.clone();
    builder.require_string("term.measureText value", &value)?;
    let value_slot = builder.spill_to_slot("term_measure_text_value", &value.location);
    let ptr = builder.temporary_vreg();
    let len = builder.temporary_vreg();
    let pos = builder.temporary_vreg();
    let total = builder.temporary_vreg();
    let packed = builder.temporary_vreg();
    let field = builder.temporary_vreg();
    let mask = builder.temporary_vreg();
    let walk = builder.label("term_measure_text_loop");
    let done = builder.label("term_measure_text_done");

    builder.emit(abi::load_u64(ptr, abi::stack_pointer(), value_slot));
    builder.emit(abi::load_u64(len, ptr, 0));
    builder.emit(abi::add_immediate(ptr, ptr, 8));
    builder.emit(abi::move_immediate(pos, "Integer", "0"));
    builder.emit(abi::move_immediate(total, "Integer", "0"));
    builder.emit(abi::label(&walk));
    builder.emit(abi::compare_registers(pos, len));
    builder.emit(abi::branch_ge(&done));
    builder.emit(abi::add_registers(abi::c_arg(0), ptr, pos));
    builder.emit(abi::subtract_registers(abi::c_arg(1), len, pos));
    builder.emit(abi::branch_link(CELL_CLUSTER_SYMBOL));
    builder.push_internal_call_relocation(CELL_CLUSTER_SYMBOL);
    builder.emit(abi::move_register(packed, abi::mfb_return(0)));
    builder.emit(abi::move_immediate(mask, "Integer", CLUSTER_WIDTH_MASK));
    builder.emit(abi::shift_right_immediate(
        field,
        packed,
        CLUSTER_WIDTH_SHIFT,
    ));
    builder.emit(abi::and_registers(field, field, mask));
    builder.emit(abi::add_registers(total, total, field));
    builder.emit(abi::move_immediate(mask, "Integer", CLUSTER_FIELD_MASK));
    builder.emit(abi::and_registers(field, packed, mask));
    builder.emit(abi::add_registers(pos, pos, field));
    builder.emit(abi::branch(&walk));
    builder.emit(abi::label(&done));

    let result = builder.allocate_register();
    builder.emit(abi::move_register(&result, total));
    Ok(ValueResult {
        origin: None,
        type_: ParameterType::Integer,
        location: Operand::from(result),
        text: "term.measureTextRaw".to_string(),
    })
}

/// Return the raw Unicode width of the first scalar. Generated padding code calls
/// this only after proving the String contains exactly one scalar.
pub(crate) fn scalar_width_of(
    builder: &mut CodeBuilder,
    value: &ValueResult,
) -> Result<ValueResult, String> {
    let value = value.clone();
    builder.require_string("term.scalarWidthRaw value", &value)?;
    let ptr = builder.temporary_vreg();
    let data = builder.temporary_vreg();
    let cp = builder.temporary_vreg();
    let adv = builder.temporary_vreg();
    let prop = builder.temporary_vreg();
    let width = builder.allocate_register();
    builder.emit(abi::move_register(&ptr, &value.location));
    builder.emit(abi::add_immediate(&data, &ptr, 8));
    builder.emit_utf8_decode_next(&data, &cp, &adv);
    builder.emit_unicode_property_lookup(&cp, &prop);
    builder.emit_unicode_property_charwidth(&prop, &width);
    Ok(ValueResult {
        origin: None,
        type_: ParameterType::Integer,
        location: Operand::from(width),
        text: "term.scalarWidthRaw".to_string(),
    })
}

fn string_arg(args: &[ValueResult], call: &str) -> Result<ValueResult, String> {
    let Some(arg) = args.first() else {
        return Err(format!("{call}: missing String argument"));
    };
    let mut arg = arg.clone();
    // AbiFunction's generic wrapper carries physical arguments as Integer-shaped
    // values; the registry signature is the authority for this String slot.
    arg.type_ = ParameterType::String;
    Ok(arg)
}

fn inline_arg(args: &[ValueResult], call: &str) -> Result<ValueResult, String> {
    args.first()
        .cloned()
        .ok_or_else(|| format!("{call}: missing String argument"))
}

pub(crate) fn lower_measure_text(
    builder: &mut CodeBuilder,
    args: &[ValueResult],
    ctx: &AbiCtx,
) -> Result<ValueResult, String> {
    let symbol = builder.current_symbol.clone();
    let term_state_offset = ctx
        .term_state_offset
        .ok_or_else(|| format!("native code plan emits '{symbol}' without reserving term state"))?;
    let active = builder.label("term_measure_text_active");
    let active_flag = builder.temporary_vreg();
    builder.emit(abi::load_u64(
        &active_flag,
        ARENA_STATE_REGISTER,
        term_state_offset + TERM_STATE_ACTIVE_OFFSET,
    ));
    builder.emit(abi::compare_immediate(&active_flag, "0"));
    builder.emit(abi::branch_ne(&active));
    raise_error_into(
        &symbol,
        "ErrUnsupported",
        &mut builder.instructions,
        &mut builder.relocations,
    );
    builder.emit(abi::return_());
    builder.emit(abi::label(&active));
    let result = measure_text_of(builder, &string_arg(args, "term.measureText")?)?;
    builder.emit(abi::move_register(RESULT_VALUE_REGISTER, &result.location));
    builder.emit(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    builder.emit(abi::return_());
    prepend_wrong_mode_gate(
        &mut builder.instructions,
        &mut builder.relocations,
        &symbol,
        ctx.presentation_mode_offset,
        ModeRequirement::Console,
    );
    Ok(super::gen_shared::void_result("term.measureText"))
}

fn lower_measure_text_raw(
    builder: &mut CodeBuilder,
    args: &[ValueResult],
    _ctx: &AbiCtx,
) -> Result<ValueResult, String> {
    measure_text_of(builder, &inline_arg(args, "term.measureTextRaw")?)
}

fn lower_scalar_width_raw(
    builder: &mut CodeBuilder,
    args: &[ValueResult],
    _ctx: &AbiCtx,
) -> Result<ValueResult, String> {
    scalar_width_of(builder, &inline_arg(args, "term.scalarWidthRaw")?)
}

fn string_param(desc: &'static str) -> Parameter {
    Parameter {
        name: "value",
        desc,
        aliases: &[],
        ty: ParameterType::String,
        default: DefaultValue::None,
    }
}

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "measureText",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: Some("String"),
        internal_only: false,
        implementations: vec![Implementation {
            params: vec![string_param(
                "The text whose terminal grid-cell width is measured.",
            )],
            return_type: ParameterType::Integer,
            errors: vec!["ErrUnsupported", "ErrWrongMode"],
            body: Body::abi_function(lower_measure_text),
        }],
    });
    pkg.add_function(RegistryFunction {
        name: "measureTextRaw",
        intro: "Internal ungated terminal-cell measurement.",
        desc: "Compiler-generated code only.",
        example: "",
        expected_arguments: Some("String"),
        internal_only: true,
        implementations: vec![Implementation {
            params: vec![string_param(
                "Text to measure without terminal lifecycle gates.",
            )],
            return_type: ParameterType::Integer,
            errors: vec![],
            body: Body::abi_inline(lower_measure_text_raw),
        }],
    });
    pkg.add_function(RegistryFunction {
        name: "scalarWidthRaw",
        intro: "Internal raw scalar-width query.",
        desc: "Compiler-generated code only.",
        example: "",
        expected_arguments: Some("String"),
        internal_only: true,
        implementations: vec![Implementation {
            params: vec![string_param(
                "One Unicode scalar to measure without clamping.",
            )],
            return_type: ParameterType::Integer,
            errors: vec![],
            body: Body::abi_inline(lower_scalar_width_raw),
        }],
    });
}
