# 11. Operators

| Category | Operators |
|----------|-----------|
| Arithmetic | `+  -  *  /  DIV  MOD  ^` |
| Comparison | `=  <>  <  >  <=  >=` |
| Logical | `AND  OR  NOT  XOR` (`AND`/`OR` short-circuit; `XOR` always evaluates both sides) |
| String | `&` (concat) |
| Field access | `.` |
| Pipeline | `\|>` with `_` placeholder |

Precedence, highest to lowest:

| Precedence | Operators / forms |
|------------|-------------------|
| 1          | Primary expressions, calls, constructors, list/map literals |
| 2          | Field access and enum member access: `.` |
| 3          | Unary `-`, `WITH` record update |
| 4          | Exponentiation: `^` |
| 5          | Multiplication, division, modulo: `*`, `/`, `MOD`, `DIV` |
| 6          | Addition, subtraction: `+`, `-` |
| 7          | String concatenation: `&` |
| 8          | Comparisons: `=`, `<>`, `<`, `>`, `<=`, `>=` |
| 9          | `NOT` |
| 10         | `AND` |
| 11         | `OR`, `XOR` |
| 12         | Pipeline: `\|>` |

`XOR` has the same precedence as `OR` and evaluates both operands. Both `XOR` and `OR` are parsed at the same level (one `parse_or` loop), left-associative.

Operator edge cases:

- All binary operators except `^` are **left-associative**: each level is a `while`/loop in the recursive-descent parser, so `a - b - c` is `(a - b) - c`.
- Comparison operators do **not** chain specially. `a < b < c` parses left-associatively as `(a < b) < c`; since `a < b` is `Boolean` and `Boolean` is not orderable, this is normally a type error (`TYPE_BINARY_OPERATOR_MISMATCH`). There is no Python-style chained-comparison sugar.
- `&` has lower precedence than `+` and `-`, so `a & b + c` parses as `a & (b + c)`.
- `&` requires both operands to already be `String`; there is no implicit `toString` coercion. `1 & "x"` is a type error — call `toString` explicitly.
- `^` is right-associative: `2 ^ 3 ^ 2` parses as `2 ^ (3 ^ 2)`. It is the only right-associative operator (the parser recurses on its right operand). [[src/ast/expr/mod.rs:parse_power]]
- `WITH target { ... }` is parsed at the unary level, at the same depth as unary `-`; its `target` is parsed as a member-access chain, so `WITH` binds looser than `.`, calls, and constructors but is part of the unary tier rather than a primary expression. [[src/ast/expr/mod.rs:parse_unary]] [[src/ast/expr/mod.rs:parse_member_access]]
- Unary `-` has higher precedence than `^` in MFBASIC, so `-2^2` parses as `(-2) ^ 2`. Write `-(2 ^ 2)` when the negation should apply after exponentiation. (The exponentiation parse takes a unary expression as its left operand, so the `-` binds first.)
- `AND`/`OR`/`XOR` require `Boolean` operands; there is no truthiness coercion from numbers or other types. These are **logical** (Boolean) operators only; the operator set intentionally omits *integer* bitwise operations. Bitwise AND/OR/XOR/NOT, shifts, rotates, and the bit-counting/byte-swap operations on a 64-bit `Integer` live in the built-in `bits` package (`bits::band`, `bits::bor`, `bits::bxor`, `bits::bnot`, `bits::sl`/`sr`/`sra`, `bits::rl32`/`rr32`/`rl64`/`rr64`, `bits::clz`/`ctz`/`popCount`, `bits::bswap16`/`bswap32`/`bswap64` — see `./mfb man bits`), because `AND`/`OR`/`XOR`/`NOT` are reserved logical-operator keywords and so cannot also name the bitwise members.
- `NOT` is a prefix unary operator that binds tighter than `AND`/`OR`/`XOR` but looser than the comparison operators, so `NOT a = b` parses as `NOT (a = b)`.
- Checked numeric failures from operators are ordinary failures and therefore auto-propagate unless handled by a `TRAP`. An inline `TRAP` may protect an operator-only expression directly (`LET d = a / b / c TRAP(e)`); it covers the whole expression, and a `Float` keeps the observation boundaries it has untrapped (`mfb spec language error-model` rule 11).
- `/`, `MOD`, and `^` use the numeric promotion table in §4.1. `DIV` always returns `Float`.
- `MOD` is available for every dimensionless numeric operand pairing and uses a truncation-toward-zero quotient to compute the remainder. A `Float`-result `MOD` lowers to an in-tree exact `fmod` kernel (the IEEE bitwise remainder over GPRs, bit-identical to libm, no platform `fmod` call), guarded by an `ErrFloatDomain` (`77050012`) pre-check on a zero divisor. Like every `Float` operator it propagates a non-finite intermediate operand to the next observation boundary: a dividend that is ±infinity or NaN, or a NaN divisor, yields NaN (so the boundary raises `ErrFloatNaN`), and `x MOD ±infinity` is `x`, as IEEE `fmod` defines. [[src/codegen/builtins/math/gen_fmod.rs:emit_float_fmod]] A `Fixed`-result `MOD` computes the remainder directly on the raw signed Q32.32 representation with an integer divide plus multiply-subtract, failing with `ErrInvalidArgument` (`77050002`) on a zero divisor. [[src/codegen/engine/operators/builder_numeric/binary_emit.rs:emit_fixed_binary]]

## Numeric edge cases

After promotion, Byte exponentiation uses checked integer power and requires a
result in `0..255`; a larger result raises `ErrOverflow`. A Fixed exponent must
be whole and non-negative, otherwise `ErrInvalidArgument` is raised. The `^`
operator's domain is distinct from `math::pow`; do not infer its domain from
that function. For Byte, Integer, Fixed, and Float results, `0 ^ 0` is `1` in
the result type. Negating a runtime Byte other than zero raises `ErrUnderflow`
(`77050011`); negating Byte zero returns Byte zero. A negative Byte literal is
instead rejected statically as described in `./mfb spec language types`.
[[src/codegen/engine/operators/builder_numeric/numeric_kernels.rs:emit_integer_pow]]
[[src/codegen/engine/operators/builder_numeric/numeric_kernels.rs:emit_fixed_pow]]
[[src/codegen/engine/operators/builder_numeric/numeric_kernels.rs:emit_float_pow]]
[[src/codegen/engine/operators/builder_numeric/operator_lowering.rs:lower_numeric_unary_negation]]

`MOD`'s quotient is mathematical truncation toward zero, independent of the
rounding applied by `/`. Money permits only `Money MOD Money`; its exact raw
remainder and exceptional minimum/-1 case are specified in
`./mfb spec stdlib money`.

## Float contraction

The eligible direct Float forms are `(a * b) + c`, `c + (a * b)`,
`(a * b) - c`, and `c - (a * b)`. Grouping parentheses do not observe an
intermediate value. Each eligible fused operation rounds the exact product and
add/subtract together once; it does not round a product and then add.
Contraction runs at every optimization level.
[[src/codegen/compiler/opt/fma_fusion.rs:fuse_scalar_fma]]

- Eligibility is determined after numeric conversion: a Float product with an
  Integer or Byte factor can fuse; a Fixed or Integer product does not become
  a Float product merely because an enclosing addition returns Float.
- A separately bound product is an observation boundary, even if the binding
  is read only once. Passing the product to a conversion is also an observation
  boundary. Neither form contracts across that boundary. Conversions on the
  factors before multiplication do not themselves prohibit fusion.
- Nested expressions are not algebraically reassociated to seek a fusion.
  The current recognizer scans the lowered multiplies in order; once an add or
  subtract has been replaced with a fused instruction, a second multiply cannot
  fuse into that same instruction. Thus `a*b + c*d` does not promise one exact
  sum of two unrounded products. The precise current selection conditions and
  target requirements are in `./mfb spec architecture native`.
[[src/codegen/compiler/opt/fma_fusion.rs:fuse_scalar_fma]]

Pipeline (`|>`) notes:

- The right-hand side of each `|>` **must** contain the `_` placeholder, or the parser reports `MFB_PARSE_PIPELINE_PLACEHOLDER_MISSING`. The placeholder is the literal identifier `_`.
- `|>` is the lowest-precedence operator and is left-associative; `a |> f(_) |> g(_)` is `g(f(a))`. It is purely syntactic sugar: the parser substitutes the left expression into the `_` placeholder at parse time, producing an ordinary call AST with no pipeline node remaining.

```basic
LET result = nums |> collections::filter(_, isEven) |> collections::transform(_, square) |> collections::sum(_)
```

## See Also

* ./mfb spec language types — the numeric promotion table `/`, `MOD`, and `^` follow
* ./mfb spec language error-model — checked numeric operator failures that auto-propagate
* ./mfb man bits — the integer bitwise, shift, and rotate operations the logical keywords exclude
