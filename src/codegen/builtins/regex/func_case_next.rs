//! `regex::caseNext` — internal-only native case-equivalence lookup (`Body::abi_inline`,
//! bug-1501).
//!
//! Never user-callable (`internal_only`): the regex companion walks a scalar's case orbit
//! through it, so a `(?i)` character class compares by the one relation the literal path
//! uses — two scalars are equivalent when `strings::caseFold` folds them alike — instead
//! of probing only `lower`/`upper` of the subject. It answers an `Integer`: the next
//! scalar, ascending and cyclic, of the orbit the argument belongs to (`K` → `k` →
//! U+212A → `K`), or `0` for a scalar with no case partner. The value is read straight
//! out of the run the same rodata bisection as `strings::lineBreakClass` finds in the
//! generated `unicode_case_orbit_ranges.txt`
//! (`tools/unicode-tables/gen_case_orbit_table.py`).

// --- codegen tier imports (migration) ---
use crate::codegen::engine::builder::*;
use crate::codegen::engine::operand::Operand;
use crate::codegen::error::constants::UNICODE_CASE_ORBIT_RANGES_SYMBOL;
use crate::codegen::registry::{
    AbiCtx, Body, DefaultValue, Implementation, Parameter, RegistryFunction, RegistryPackage,
};
use crate::types::ParameterType;

pub(crate) fn lower(
    builder: &mut CodeBuilder,
    args: &[ValueResult],
    _ctx: &AbiCtx,
) -> Result<ValueResult, String> {
    if args.len() != 1 || args[0].type_ != ParameterType::Integer {
        return Err("regex.caseNext: no native lowering for these arguments".into());
    }
    let result = builder.allocate_register();
    builder.emit_unicode_range_value(
        args[0].location.clone(),
        result,
        UNICODE_CASE_ORBIT_RANGES_SYMBOL,
        crate::unicode::range_tables::case_orbit().runs.len(),
    );
    Ok(ValueResult {
        origin: None,
        type_: ParameterType::Integer,
        location: Operand::from(result),
        text: "regex.caseNext".to_string(),
    })
}

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "caseNext",
        intro: "",
        desc: "",
        example: "",
        expected_arguments: None,
        internal_only: true,
        implementations: vec![Implementation {
            params: vec![Parameter {
                name: "codepoint",
                desc: "",
                aliases: &[],
                ty: ParameterType::Integer,
                default: DefaultValue::None,
            }],
            return_type: ParameterType::Integer,
            errors: vec![],
            body: Body::abi_inline(lower),
        }],
    });
}
