use super::*;
use crate::hir::build::*;
use crate::hir::{HirCallArg, HirExpression, HirStatement};
use crate::operators::BinaryOp;
use crate::types::ParameterType;

// bug-879: the generated renderers an equality failure's detail calls for a
// numeric operand, so two unequal values never print the same. Plain names, the
// `__mfb_` prefix as for the coverage helpers.
const RENDER_FLOAT: &str = "__mfb_expect_render_float";
const RENDER_FIXED: &str = "__mfb_expect_render_fixed";
const RENDER_MONEY: &str = "__mfb_expect_render_money";

/// The renderers [`expand_expect`]'s equality details call, as `FUNC`s for the
/// driver's file (which then needs `IMPORT json` and `IMPORT strings`):
///
/// - `Float`: the shortest decimal that reads back to the same value, the form
///   `json::stringify` writes a number in;
/// - `Fixed`: its exact value (`toString(x, 32)`, every digit a Q32.32 fraction
///   has), trailing zeros removed down to one decimal place;
/// - `Money`: its stored digits (`toString(x, 5)`).
pub(crate) fn expect_render_helpers() -> Vec<crate::ast::Item> {
    use crate::ast::build::{
        binary as ast_binary, call as ast_call, func, ident as ast_ident, let_mut_at,
        num as ast_num, param, ret, str_lit as ast_str, while_loop,
    };
    use crate::ast::{ConstructorArg, Expression, Item};
    let value = || ast_ident("value");
    let float = func(
        RENDER_FLOAT,
        vec![param("value", "Float")],
        Some("String"),
        vec![ret(ast_call(
            "json.stringify",
            vec![Expression::Constructor {
                type_name: "json.JsonNum".to_string(),
                arguments: vec![ConstructorArg::Positional(value())],
                at: Default::default(),
            }],
        ))],
    );
    let trailing_zero = ast_binary(
        ast_call(
            "strings.endsWith",
            vec![ast_ident("text"), ast_str("0".to_string())],
        ),
        BinaryOp::And,
        crate::ast::Expression::Unary {
            operator: crate::operators::UnaryOp::Not,
            operand: Box::new(ast_call(
                "strings.endsWith",
                vec![ast_ident("text"), ast_str(".0".to_string())],
            )),
            line: 0,
            column: 0,
        },
    );
    let fixed = func(
        RENDER_FIXED,
        vec![param("value", "Fixed")],
        Some("String"),
        vec![
            let_mut_at(
                "text",
                "String",
                ast_call("toString", vec![value(), ast_num(32)]),
                0,
            ),
            while_loop(
                trailing_zero,
                vec![crate::ast::build::assign_at(
                    "text",
                    ast_call(
                        "strings.left",
                        vec![
                            ast_ident("text"),
                            ast_binary(
                                ast_call("strings.byteLen", vec![ast_ident("text")]),
                                BinaryOp::Subtract,
                                ast_num(1),
                            ),
                        ],
                    ),
                    0,
                )],
            ),
            ret(ast_ident("text")),
        ],
    );
    let money = func(
        RENDER_MONEY,
        vec![param("value", "Money")],
        Some("String"),
        vec![ret(ast_call("toString", vec![value(), ast_num(5)]))],
    );
    vec![
        Item::Function(float),
        Item::Function(fixed),
        Item::Function(money),
    ]
}

/// An equality detail's rendering of `value`, an operand of type `operand`: the
/// numeric renderers above for `Float`/`Fixed`/`Money`, `toString` for the rest
/// (an `Integer`, `String` or `Byte` already prints distinguishably).
fn render(value: HirExpression, operand: Option<&ParameterType>) -> HirExpression {
    match operand {
        Some(ParameterType::Float) => call(RENDER_FLOAT, vec![value]),
        Some(ParameterType::Fixed) => call(RENDER_FIXED, vec![value]),
        Some(ParameterType::Money) => call(RENDER_MONEY, vec![value]),
        _ => to_string(value),
    }
}

/// The value expression of a HIR call argument (positional or named).
fn hir_call_arg_value(argument: &HirCallArg) -> &HirExpression {
    match argument {
        HirCallArg::Positional(value) => value,
        HirCallArg::Named { value, .. } => value,
    }
}

/// The case body is used verbatim as the generated `FUNC … AS Nothing` body — the assertion
/// builtins inside it are lowered later, in `src/ir/lower/`. Kept as a named
/// seam so coverage instrumentation (plan-18-C) has a hook.
pub(crate) fn desugar_case_body(body: Vec<Statement>) -> Vec<Statement> {
    body
}

// ---------------------------------------------------------------------------
// Assertion lowering (called from src/ir/lower/)
// ---------------------------------------------------------------------------

/// Expand one assertion builtin call into the equivalent MFBASIC statements. The
/// result is lowered by the caller through the ordinary statement path, so no new
/// IR is introduced. `uid` disambiguates the synthesized temporaries. `line` is
/// the assertion's source line (stamped into the raised error's `ErrorLoc`).
/// `operands` holds each argument's type (lowering's typing, in argument order),
/// which picks how an equality detail renders that operand.
///
/// A failed assertion raises `error(TEST_ABORT_CODE, <detail>)`; the synthesized
/// driver recognizes the code and formats `<detail>` plus the stamped location.
pub(crate) fn expand_expect(
    callee: &str,
    arguments: &[HirCallArg],
    uid: usize,
    line: usize,
    operands: &[Option<ParameterType>],
) -> Vec<HirStatement> {
    use crate::codegen::builtins_testing::{
        is_equality_assert, is_inequality_assert, EXPECT_NTRAP, EXPECT_TRAP,
    };
    let argument = |index: usize| arguments.get(index).map(hir_call_arg_value).cloned();
    let types = (
        operands.first().cloned().flatten(),
        operands.get(1).cloned().flatten(),
    );
    // Every equality assertion (`expectEqual` and the typed `expectFloat`/… ) lowers
    // the same way — a `=` comparison and a FAIL on mismatch; the operand-type check
    // is a typecheck concern. The inequality family mirrors it with `<>`.
    if is_equality_assert(callee) {
        expand_eq(argument(0), argument(1), uid, line, false, types.clone())
    } else if is_inequality_assert(callee) {
        expand_eq(argument(0), argument(1), uid, line, true, types)
    } else if callee == EXPECT_TRAP {
        expand_trap(argument(0), argument(1), uid, line)
    } else if callee == EXPECT_NTRAP {
        expand_ntrap(argument(0), uid, line)
    } else {
        Vec::new()
    }
}

fn expand_eq(
    actual: Option<HirExpression>,
    expected: Option<HirExpression>,
    uid: usize,
    line: usize,
    negate: bool,
    (actual_type, expected_type): (Option<ParameterType>, Option<ParameterType>),
) -> Vec<HirStatement> {
    let (Some(actual), Some(expected)) = (actual, expected) else {
        return Vec::new();
    };
    let actual_name = format!("$expect_a{uid}");
    let expected_name = format!("$expect_e{uid}");
    let equal = binary(ident(&actual_name), BinaryOp::Equal, ident(&expected_name));
    if negate {
        // expectNQ: fail when the two are equal.
        let detail = concat(vec![
            str_lit("expected values to differ, but both were ".to_string()),
            render(ident(&actual_name), actual_type.as_ref()),
        ]);
        vec![
            let_imm(&actual_name, actual, line),
            let_imm(&expected_name, expected, line),
            if_then(equal, vec![fail_test(detail, line)], line),
        ]
    } else {
        // expectEQ: fail when the two differ.
        let detail = concat(vec![
            str_lit("expected ".to_string()),
            render(ident(&expected_name), expected_type.as_ref()),
            str_lit(", got ".to_string()),
            render(ident(&actual_name), actual_type.as_ref()),
        ]);
        vec![
            let_imm(&actual_name, actual, line),
            let_imm(&expected_name, expected, line),
            if_then(not(equal), vec![fail_test(detail, line)], line),
        ]
    }
}

fn expand_trap(
    expression: Option<HirExpression>,
    expected_code: Option<HirExpression>,
    uid: usize,
    line: usize,
) -> Vec<HirStatement> {
    let Some(expression) = expression else {
        return Vec::new();
    };
    let trapped = format!("$expect_trapped{uid}");
    let error_binding = format!("$expect_err{uid}");
    let code_name = format!("$expect_code{uid}");

    let mut statements = vec![let_mut_at(&trapped, "Boolean", boolean(false), line)];

    // Guard the expression: a trap flips the flag (pass); no trap falls through.
    let mut handler = vec![assign_at(&trapped, boolean(true), line)];
    if expected_code.is_some() {
        statements.push(let_mut_at(&code_name, "Integer", num(0), line));
        handler.push(assign_at(
            &code_name,
            member(ident(&error_binding), "code"),
            line,
        ));
    }
    handler.push(HirStatement::Recover { value: None, line });
    statements.push(trap_stmt(expression, &error_binding, handler, line));

    match expected_code {
        None => {
            let detail = str_lit("expected a trap, but none occurred".to_string());
            statements.push(if_then(
                not(ident(&trapped)),
                vec![fail_test(detail, line)],
                line,
            ));
        }
        Some(code) => {
            let code_name_expected = format!("$expect_want{uid}");
            statements.push(let_imm(&code_name_expected, code, line));
            let missing_detail = concat(vec![
                str_lit("expected a trap with code ".to_string()),
                to_string(ident(&code_name_expected)),
                str_lit(", but none occurred".to_string()),
            ]);
            statements.push(if_then(
                not(ident(&trapped)),
                vec![fail_test(missing_detail, line)],
                line,
            ));
            let mismatch_detail = concat(vec![
                str_lit("expected trap code ".to_string()),
                to_string(ident(&code_name_expected)),
                str_lit(", got ".to_string()),
                to_string(ident(&code_name)),
            ]);
            statements.push(if_then(
                binary(
                    ident(&trapped),
                    BinaryOp::And,
                    binary(
                        ident(&code_name),
                        BinaryOp::NotEqual,
                        ident(&code_name_expected),
                    ),
                ),
                vec![fail_test(mismatch_detail, line)],
                line,
            ));
        }
    }
    statements
}

fn expand_ntrap(expression: Option<HirExpression>, uid: usize, line: usize) -> Vec<HirStatement> {
    let Some(expression) = expression else {
        return Vec::new();
    };
    let error_binding = format!("$expect_err{uid}");
    // A trap here is a failure; the handler diverges (no RECOVER needed). No trap
    // falls through as a pass.
    let detail = concat(vec![
        str_lit("unexpected trap: ".to_string()),
        member(ident(&error_binding), "message"),
    ]);
    let handler = vec![fail_test(detail, line)];
    vec![trap_stmt(expression, &error_binding, handler, line)]
}

/// `FAIL error(TEST_ABORT_CODE, <detail>)` — raise the reserved assertion-abort
/// error carrying the failure detail.
fn fail_test(detail: HirExpression, line: usize) -> HirStatement {
    let error = HirExpression::Call {
        callee: "error".to_string(),
        arguments: vec![
            HirCallArg::Positional(num(TEST_ABORT_CODE)),
            HirCallArg::Positional(detail),
        ],
        line,
        column: 1,
    };
    HirStatement::Fail { error, line }
}
