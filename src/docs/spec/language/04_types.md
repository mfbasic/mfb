# 4. Types

## 4.1 Primitives

| Type | Description |
|------|-------------|
| `Integer` | 64-bit signed |
| `Float` | 64-bit IEEE float |
| `Fixed` | 64-bit binary fixed-point, signed 32/32 split |
| `Money` | 64-bit signed base-10 fixed-point, 5 decimal places, exact |
| `Boolean` | `TRUE` / `FALSE` |
| `String` | UTF-8, immutable |
| `Byte` | unsigned 8-bit |
| `Scalar` | 32-bit Unicode scalar value, register-carried |

`Float` is IEEE 754 binary64. Converting text to `Float` — `toFloat(String)`,
and every parser built on it, including `json` and `csv` — is **correctly
rounded**: the result is the representable value nearest the one the text
denotes, with ties resolved to even. This holds over the entire range, subnormals
included, and for a decimal of any length: every digit is read, rather than the
leading few. Two consequences a program may rely on are that text denoting an
exactly representable value converts exactly, and that a value written with
enough digits to identify it converts back to the same `Float` under any other
correctly-rounded reader. Magnitude beyond the range raises `77050010`; magnitude
below it converts to zero rather than failing.
[[src/codegen/string/format/float_parse.rs:lower_string_to_float_helpers]]

`Fixed` is a binary fixed-point number with an integer part and a `1 / 2^32` fractional part (the 8-byte runtime storage layout is specified by `./mfb spec memory scalar-storage`). Its range is approximately `-2147483648.0` through `2147483647.9999999998`. Fixed-point arithmetic is deterministic across targets, but it is not exact decimal currency arithmetic because most decimal fractions are rounded to binary fixed-point values. Overflow produces an error result with code `77050010`; divide-by-zero and invalid numeric domains produce an error result with code `77050002`.

The name `Fixed` is retained for deterministic binary fixed-point arithmetic. For exact base-10 financial arithmetic, use `Money` (see below), whose decimal scale, rounding, and overflow rules are specified separately.

Numeric literals are initially untyped. Integer-looking literals default to `Integer` when there is no expected type. Decimal-looking literals default to `Float` when there is no expected type. When the expected type is `Fixed`, a decimal literal is rounded exactly to the nearest representable `Fixed` value, ties away from zero (§4.12 range-checks the rounded value). [[src/numeric.rs:fixed_raw_from_decimal]] The suffix `F` makes a literal intrinsically `Fixed` (`1.25F`); lowercase `f` selects `Float`. An `f`-suffixed literal stays a `Float` even when the expected type is `Fixed`; it is then converted as `toFixed(Float)` converts (below), so `0.1f` stores the `Fixed` nearest the binary64 `0.1`, not the one nearest the decimal `0.1`. [[src/numeric.rs:fixed_constant_from_float_literal]] An annotation or conversion also supplies the type. [[src/lexer/literals.rs:lex_number]]

```basic
LET x = 1.25             ' inferred Float
LET y AS Fixed = 1.25    ' Fixed
LET z = toFixed("1.25")  ' Fixed, fallible parse
```

`toFixed(String)` converts the decimal text exactly, as a `Fixed` literal does: the nearest representable `Fixed`, ties away from zero, then the range check (`ErrOverflow` only when the rounded value is outside the `Fixed` range, `ErrInvalidFormat` for text that is not a decimal number); there is no `Float` step, so `toFixed("2147483647.99")` stores the same value as the literal `2147483647.99`. [[src/codegen/engine/convert/builder_fixed_parse.rs:emit_parse_decimal_string_to_fixed_raw]]

`Byte` is an unsigned 8-bit integer with range `0` through `255`, meant for data rather than arithmetic. A `Byte` literal carries the `b`/`B` suffix (`3b`, `0b`; `./mfb spec language lexical-structure` §2.1) and is statically range-checked (§4.12). An untyped `Integer` literal never becomes a `Byte`, in any slot — argument, binding, field, `WITH`, `RETURN`, collection element, or `MATCH` pattern: `LET b AS Byte = 3` is that slot's type mismatch, whose detail names the Byte literal to write (`3b`). [[src/ir/verify/compat.rs:expression_compatible]] [[src/ir/shape/compat.rs:expression_compatible]] Runtime conversion to `Byte` uses `toByte`; out-of-range conversion fails with `77050010`.

### `Scalar`

`Scalar` is a single 32-bit Unicode scalar value — a code point in `U+0000..U+D7FF` or `U+E000..U+10FFFF` (surrogates are excluded). It is register-carried like `Byte`, never heap-allocated (the 4-byte storage layout is specified by `./mfb spec memory scalar-storage`; the `.mfp` wire type id is in `./mfb spec package`). A `Scalar` is written with a **backtick literal** `` `x` `` (see `./mfb spec language lexical-structure`), holding exactly one scalar — a raw source scalar or an escape (`` `\n` ``, `` `\\` ``, `` `\`` ``, `` `\u{1F600}` ``). The name is `Scalar`, deliberately not `Char`, because it is one Unicode scalar, not a grapheme.

`Scalar` is **comparable** and **orderable** by code-point value (§4.11) but **not numeric**: it does not participate in the numeric promotion table (§4.1 above), and `+ - * / ^ MOD` reject it. Code-point arithmetic goes through the conversions: `toInteger(Scalar)` (infallible) yields the code point, `toScalar(Integer)` (fallible — surrogate/range traps `ErrInvalidArgument`) goes back, `toScalar(Byte)` widens infallibly, `toByte(Scalar)` narrows (fallible past 255), `toString(Scalar)` is the one-scalar UTF-8 string, and `toScalar(String)` is the single scalar of a one-scalar string. The `strings::` package bridges whole strings: `toScalars`/`fromScalars` iterate and rebuild, and `isLetter`/`isDigit`/`isWhitespace`/`isUpper`/`isLower` classify a `Scalar`.

### `Money`

`Money` is a 64-bit signed integer carrier interpreted as an **exact** base-10 fixed-point value scaled to **5 decimal places** (one unit = `0.00001`; `1.00000` is raw `100000`). Its range is `-92233720368547.75808` through `92233720368547.75807`. Because the scale is base-10, every decimal amount within range with at most five fractional places is represented exactly — this is the type for auditable cent accounting, where `Fixed`'s binary fractions would drift. The 8-byte storage layout is specified by `./mfb spec memory scalar-storage`; the `.mfp` wire type id is in `./mfb spec package`. A decimal literal acquires type `Money` from an expected `Money` type (`LET a AS Money = 1.25`) or from an `m`/`M` suffix (`1.25m`), mirroring `f`=Float / `F`=Fixed. An `f`- or `F`-suffixed literal is a `Float` or `Fixed` value, so it is a type error in a `Money` slot (`LET a AS Money = 1.25f`), like any other implicit conversion into `Money`. A literal outside the range is `TYPE_MONEY_LITERAL_OVERFLOW`/`UNDERFLOW`; a literal with more than 5 fractional digits whose extra digits change the stored value warns `TYPE_MONEY_LITERAL_PRECISION` and is rounded half-away-from-zero.

`Money` represents a **monetary amount**, distinct from a dimensionless quantity. It does not encode or enforce a currency identity. Its algebra is dimensional:

| Operator | Valid → result | Compile error |
|----------|----------------|---------------|
| `+`, `-` | `M , M → M` | `M , k` and `k , M` |
| `*` | `M , k → M` ; `k , M → M` | `M , M` |
| `/` | `M , k → M` ; `M , M → Float` | `k , M` |
| `DIV` | `M , M → Float` ; `M , k → Float` | `k , M` |
| `MOD` | `M , M → M` | `M , k` and `k , M` |
| `^` | — | any `M` operand |
| unary `-` | `M → M` | — |
| `= <> < > <= >=` | `M , M → Boolean` | `M , k` and `k , M` |

where `k` is any dimensionless numeric (`Integer`, `Byte`, `Float`, `Fixed`). Every disallowed pairing is rejected at compile time with `TYPE_MONEY_OPERATION_INVALID`; there is **no implicit conversion** into or out of `Money` — every crossing is an explicit `toMoney(...)` / `to*(money)` call.

Three framing points:

- **The dimension is monetary amount versus dimensionless quantity.** Nothing stops a program from adding a USD amount to a EUR amount. Tracking currency identity and exchange rates is the program's job.
- **`DIV` is the explicit Float escape.** `M DIV k` and `M DIV M` return `Float` like every other numeric pair (`DIV` is fractional division language-wide); writing `DIV` against a `Money` is a deliberate dimension exit, exactly parallel to calling `toFloat`. `M / M` likewise returns `Float`: a ratio of two amounts is dimensionless and inherently non-terminating (`100.00m / 3.00m` has no exact finite value in *any* type), so the only choice is which inexact type — `Float` wins because it is what margins/growth/percentages feed into and it has the dynamic range.
- **Division drift & the allocation idiom.** `M / k` rounds to the 5th decimal, so the shares of a split need not re-sum to the total. The standard idiom gives the remainder to the last share: `last = total - share * (n - 1)`. `money::round(value, decimals)` settles an amount to fewer places under the current rounding mode.

`Money` rounding state is per-thread: the main thread starts in `Commercial`
(round half away from zero); workers inherit their parent's mode at spawn and
subsequently change independently. `Banker` rounds ties to even. `M / k`,
`M * Fixed`, `M / Fixed`, `toMoney(Fixed)`, and `toFixed(Money)` compute the
exact ratio of the carriers and round it once under the mode before checking the
destination range; `M * Float` and `M / Float` round a binary64 result. The
operation formulas and overflow checks are specified in `./mfb spec stdlib money`. Exact representation of a
stored amount does not imply exact representation of a `Float` or `Fixed` rate.
[[src/codegen/runtime/thread/runtime_helpers/start.rs:lower_thread_start_helper]]
[[src/codegen/builtins/money/gen_money_math.rs:emit_money_multiply]]

Fixed > Float > Integer > Byte

| Left operand | Right operand | `+`, `-`, `*`, `^`, `/`, `MOD` | `DIV`   |
|--------------|---------------|--------------------------------|---------|
| `Byte`       | `Byte`        | `Byte`                         | `Float` |
| `Byte`       | `Integer`     | `Integer`                      | `Float` |
| `Byte`       | `Fixed`       | `Fixed`                        | `Float` |
| `Byte`       | `Float`       | `Float`                        | `Float` |
| `Integer`    | `Byte`        | `Integer`                      | `Float` |
| `Integer`    | `Integer`     | `Integer`                      | `Float` |
| `Integer`    | `Fixed`       | `Fixed`                        | `Float` |
| `Integer`    | `Float`       | `Float`                        | `Float` |
| `Fixed`      | `Byte`        | `Fixed`                        | `Float` |
| `Fixed`      | `Integer`     | `Fixed`                        | `Float` |
| `Fixed`      | `Fixed`       | `Fixed`                        | `Float` |
| `Fixed`      | `Float`       | `Fixed`                        | `Float` |
| `Float`      | `Byte`        | `Float`                        | `Float` |
| `Float`      | `Integer`     | `Float`                        | `Float` |
| `Float`      | `Fixed`       | `Fixed`                        | `Float` |
| `Float`      | `Float`       | `Float`                        | `Float` |

This promotion table applies only to the four dimensionless numerics. `Money` does **not** promote against them — it obeys the dimensional algebra table in §4.1's `Money` section instead (same-dimension add/subtract, scalar scaling, `M/M` ratio), and every off-table pairing is a compile error.

Numeric comparisons (`=`, `<>`, `<`, `>`, `<=`, `>=`) return `Boolean`. They convert both operands to the arithmetic promotion type of the table above (the `+` column) and compare in that type, so a `Float`/`Fixed` comparison compares as `Fixed` in either operand order: `1F = 1.00000000001` is true, because the Float rounds to `1F`, exactly as `1F + 1.00000000001` would. [[src/codegen/engine/operators/builder_numeric/comparison.rs:lower_numeric_comparison_binary]] `=` and `<>` also accept any two compatible comparable operands. The ordering operators `<`, `>`, `<=`, and `>=` additionally accept two `String` operands, which are ordered lexicographically by Unicode scalar value (see §4.11); mixed `String`/numeric ordering is a type error.

### Promotion failures and equality

Arithmetic promotion selects a representation, not a superset of both ranges.
Converting an `Integer` to `Fixed` checks `-2147483648..2147483647` and raises
`ErrOverflow` (`77050010`) outside it. Converting a finite `Float` to `Fixed`
checks the Fixed range, scales by `2^32`, and rounds to nearest with ties away
from zero; the Money rounding mode has no effect. A non-finite input to that
conversion raises `ErrInvalidFormat` (`77050003`). Promotion can therefore fail
before the arithmetic operator runs, even when its mathematical result would
fit. Integer/Fixed and Float/Fixed comparisons promote the same way and can
fail for the same reasons, including `ErrInvalidFormat` for a transient
non-finite Float compared with a Fixed. Because such a comparison can raise, it
is a raise site for an inline `TRAP` and for the function-level `TRAP`
initialization rule (§8). [[src/ir/fallible.rs:comparison_can_raise]]
[[src/codegen/engine/convert/builder_conversions/mod.rs:emit_integer_to_fixed_value]]
[[src/codegen/engine/convert/builder_conversions/mod.rs:emit_float_bits_to_fixed_value]]

A promotion-generated error receives the binary expression's source location,
not a location selected from the converted operand. An error while evaluating
an operand retains that operand expression's location. Lowering saves and
restores the enclosing location around recursive operand evaluation.
[[src/codegen/engine/value/builder_values/pending_temps.rs:lower_value]]

Numeric equality compares converted values, not exact mathematical values of
the original operands. For example, an Integer `9007199254740993` compares equal
to Float `9007199254740992.0`, because Integer-to-Float conversion loses that
unit. Two Integers with those respective values remain unequal.
[[src/codegen/engine/operators/builder_numeric/numeric_kernels.rs:load_numeric_as_double]]

| Context | Equality relation for Float values | `+0.0` versus `-0.0` |
| --- | --- | --- |
| `=` / `<>` | IEEE numeric equality after operand conversion | equal |
| `=` / `<>` on records, a `MATCH` literal or record arm | IEEE equality, field by field | equal |
| Map lookup | key bytes | distinct |
| Set deduplication and membership | key equality | distinct |
| List `collections::contains` | collection element matching, bitwise for Float | distinct |

These collection operations require compatible element/key types; they do not
apply cross-numeric operator promotion. The collection layout and matching rules
are owned by `./mfb spec memory collections`.
A record's `Float` field compares as a `Float` does under `=`, so `P[-0.0] = P[0.0]`
is `TRUE`, and a `MATCH` arm matches exactly when the scrutinee `=` the pattern, so
`CASE 0.0` matches `-0.0`. Collection element matching (the rows above) compares a
record element's `Float` fields bitwise, as it compares a `Float` element.
[[src/codegen/collection/compare/builder_collection_compare/mod.rs:emit_comparable_values_match_branch]]
[[src/codegen/collection/compare/builder_collection_compare/mod.rs:emit_comparable_keys_match_branch]]
[[src/codegen/collection/compare/builder_collection_compare/payload_match.rs:emit_collection_payload_match_branch]]
[[src/codegen/builtins/collections/func_contains.rs:lower_contains]]

### Checked arithmetic

- `Integer` arithmetic is checked. Overflow in `+`, `-`, `*`, unary `-`, exponentiation (`^`), and the minimum-integer `MOD -1` case fails with `ErrOverflow` (`77050010`). Integer operations never wrap.
- `Byte` arithmetic that returns `Byte` is checked. Results above `255` fail with `ErrOverflow` (`77050010`); results below `0` fail with `ErrUnderflow` (`77050011`). Byte operations never wrap.
- `/` uses the promoted result type from the table above. When `/` promotes to `Byte` or `Integer`, it truncates the quotient toward zero. `DIV` is fractional division and always returns `Float`. Division by zero in a `Float`-result `/` or `DIV` is not pre-checked: `x / 0` yields `±Inf` and `0.0 / 0.0` yields `NaN`, which are caught at the next observation boundary (`ErrFloatOverflow` (`77050015`) / `ErrFloatNaN` (`77050013`); see the `Float` finiteness rule below). Division by zero for a non-`Float` result fails with `ErrInvalidArgument` (`77050002`).
- `MOD` uses the promoted result type from the table above and is available for every numeric operand pairing in the table. `a MOD b` fails when `b = 0`, with `ErrFloatDomain` (`77050012`) for `Float` results and `ErrInvalidArgument` (`77050002`) otherwise. Otherwise the remainder has the same sign as `a`, and `a = (truncTowardZero(a / b) * b) + (a MOD b)` in the promoted numeric domain.
- `^` for `Integer` requires a non-negative integer exponent and fails with `ErrInvalidArgument` (`77050002`) for negative exponents. Overflow fails with `ErrOverflow` (`77050010`). `^` for a `Float` result requires a whole, non-negative exponent and fails with `ErrFloatDomain` (`77050012`) otherwise; overflow to infinity is caught at the observation boundary (below), not at the operator.
- `Float` follows IEEE 754 binary64 representation. MFBASIC guarantees that **no user-accessible `Float` is non-finite**, enforced at *observation boundaries* rather than after each operation: a finiteness check fires only where a `Float` becomes observable — bound to a named local/global, assigned, stored into a collection element or record field, returned, passed as an argument, or printed/converted. An anonymous intermediate expression result may be non-finite transiently and may recover to finite without trapping (for example `1.0 / (1e200 * 1e200)` evaluates to `+0.0`). At a boundary a `NaN` fails with `ErrFloatNaN` (`77050013`) and an infinity fails with `ErrFloatOverflow` (`77050015`, "arithmetic overflow to infinity"), stamped at that statement's location. Built-in math functions that have a genuine domain error still fail at the call: a negative `sqrt`, a non-positive `log`/`log10`, or an out-of-range `asin`/`acos` fail with `ErrFloatDomain` (`77050012`), and a math kernel that produces an infinity (such as `exp` overflow) fails with `ErrFloatInf` (`77050014`). A built-in that folds `Float` values raises at the call as well: `collections::sum` fails with `ErrFloatOverflow` when its total overflows, even as an operand whose expression would otherwise recover. "Passed as an argument" includes every built-in's argument: `math::abs(x * x)` fails when `x * x` overflows. Native `CDouble` results that are NaN or infinity fail with `ErrFloatNaN` (`77050013`) or `ErrFloatInf` (`77050014`), respectively. [[src/codegen/link/thunk/link_thunk/mod.rs:emit_link_support]] A **single-use** `a * b (+|-) c` chain is *contracted* into one fused multiply-add, rounding once from the exact product rather than twice, so the intermediate product is never materialized and cannot itself overflow: with `a = 1.5e308`, `LET r AS Float = a * 2.0 - a` yields a finite `1.5e308` rather than trapping, whereas a product that is separately *observed* still overflows at its own boundary. Contraction is part of this contract, not an optimization — it is not affected by `-O` (see ./mfb spec tooling cli-reference).
- Float comparisons follow IEEE 754, including for the non-finite intermediates the boundary rule permits (a comparison is not an observation boundary, so comparing a transient non-finite with a `Float`, `Integer`, or `Byte` never traps; compared with a `Fixed`, it is first converted to `Fixed` and raises `ErrInvalidFormat`, as above). Any ordered comparison (`<`, `<=`, `>`, `>=`) involving `NaN` is `false`; `=` with a `NaN` operand is `false` (so `NaN = NaN` is `false`) and `<>` is `true`; `+Inf` is greater than every finite value and `-Inf` is less than every finite value. Value equality is IEEE, so `+0.0 = -0.0` is `true`. Map-key equality is a separate, **bitwise** comparison (`+0.0 ≠ -0.0`; NaN bit patterns match only identical bit patterns) and is unchanged by this rule.
- `toInteger` of a `Float` fails with `ErrOverflow` (`77050010`) when the value is outside the `Integer` range, and `toByte` of an `Integer` outside 0–255 fails the same way. A `Fixed` always fits an `Integer` (its range is about ±2³¹), so `toInteger` of a `Fixed` cannot overflow, and `toByte` accepts `Integer`, `Money`, and `Scalar`, but no direct `Float` or `Fixed` conversion. [[src/codegen/builtins/general/mod.rs:resolve_call]] Converting text to a numeric type fails with `ErrInvalidFormat` (`77050003`) when the text is malformed or names a non-finite value such as `NaN` or `Infinity`. [[src/codegen/builtins/general/func_to_integer.rs:register]] [[src/codegen/builtins/general/func_to_byte.rs:register]] [[src/codegen/builtins/general/func_to_float.rs:register]]

## 4.2 Records (product types)

Pure data, no attached behavior.

```basic
TYPE Vec3
  x AS Float
  y AS Float
  z AS Float
END TYPE

LET v  = Vec3[1.0, 2.0, 3.0]                 ' positional
LET w  = Vec3[x := 0.0, y := 1.0, z := 0.0]  ' by field
LET v2 = WITH v { x := 99.0 }                ' functional update, v unchanged
io::print(toString(v.x))                      ' field read
```

Field access uses `.`: `value.fieldName`. It is compile-time checked, and the right side is a field identifier, not a variable or string.

Only a value whose type has fields can be field-accessed: a record, a resource, `Error`/`ErrorLoc`, and a map loop's `MapEntry`. A field access on any other value — a scalar, a collection, a union, an enum, an opaque built-in, a `Thread`/`ThreadWorker` handle, a `FUNC` value, a C ABI type — is `TYPE_FIELD_ACCESS_REQUIRES_RECORD`, reported at the access, so no field read is ever left untyped. A thread handle's removed `result` field keeps its own rule, `TYPE_THREAD_RESULT_REMOVED` (§16); a thread's outcome is read with `thread::waitFor`. An enum member is addressed from the type name, `EnumType.Member` (§4.5), never off a value: `c.Blue` on an enum value `c` is that rule, and its detail names `C.Blue` when the member exists. The same classification ([[src/ir/verify/members.rs:fieldless_class]]) is what `ir::shape` asks to leave its own `TYPE_UNKNOWN_VALUE` cascade out of a binding of such a read, so the access reports once. [[src/ir/verify/members.rs:fieldless_reason]]

A field may carry the `RES` ownership marker and hold a resource handle:

```basic
TYPE Holder
  name   AS String
  handle AS RES fs::File     ' the marker is required for a resource field
END TYPE
```

The field holds a reference: one handle slot for a concrete resource, the tag and
the handle for a resource union. Copying the record copies the
reference and aliases the same resource — it never duplicates it — so the record stays
ordinary copyable data, and the close obligation floats to the record binding's
scope (§15.6). A bare `handle AS fs::File` is rejected for the missing marker
(`TYPE_RESOURCE_REQUIRES_RES`), and `RES` on a non-resource field is rejected as
meaningless (`TYPE_RES_REQUIRES_RESOURCE`). A record carrying a resource is not
comparable, so it cannot be a `Map` or `Set` key, and it cannot cross a thread's
data plane (§16).

Record fields may have visibility. An `EXPORT` field can be read, constructed, and updated anywhere the record type is visible. A `PUBLIC` field can be used only by files in the declaring package. A `PRIVATE` field can be used only in the declaring source file. Outside code that cannot see a field also cannot set it in a constructor, read it with `.`, or update it with `WITH`; such records are opaque across that boundary and must be constructed or modified through exported package functions. The three access paths ask one question, and each refusal is `TYPE_MEMBER_NOT_VISIBLE`: a `.` read names the field, a constructor (positional or by-field) names every field of the record the constructing code cannot see, and a `WITH` names each updated field it cannot see. A declaration's home is the pair (package, file): the package identity is assigned when a compiled package is merged into the program, so a package file and an importer's file that share a path (`src/main.mfb`) are still two files. A builtin package's injected source (its companion `builtins/<package>.mfb` and each gated helper chunk) is homed in that builtin package whichever unit compiled the copy — the program or any package it links — so every copy of it keeps access to the builtin's own non-`EXPORT` records (`astrings.AttrSpan`), and no other code, a program's own included, can construct or see into them. [[src/ir/package.rs:home_declarations]] [[src/codegen/registry/mod.rs:injected_source_package]] A field with no marker takes its type's visibility — `EXPORT`, `PUBLIC` or `PRIVATE` — and an explicit marker always wins (`./mfb spec language modules-and-packages`). An importer's violation is found on the merged program, so it is reported when the program links the package, by both a `local://` source dependency and an installed `.mfp`. [[src/ir/verify/env.rs:visible_from_here]] [[src/ir/verify/members.rs:hidden_from_here]] [[src/ir/verify/compat.rs:check_constructor]] [[src/ir/package.rs:prefix_package_symbols]]

Constructors use square brackets: `TypeName[...]`. Brackets are never used for indexing, so constructor syntax does not conflict with collection access.

A **by-field** constructor (`TypeName[field := expr, …]`) may name only some of the fields: every field it does not name takes its default, the value an uninitialized `MUT x AS T` holds (§4.4, the defaultable types), so `Ck[name := "a"]` equals a `MUT d AS Ck` whose `name` is then set to `"a"`. `Ck[]` names no field, so it is the by-field form with no names: every field takes its default, so `Point[]` is the all-defaults `Point` and equals `Point[x := 0, y := 0]` (owner ruling 2026-11-09). A constructor is the by-field form exactly when none of its arguments is positional, so an empty one is. [[src/ir/lower/construct.rs:is_by_field]] A field whose type has no default (a function, a `Result`, a resource, a thread, a union, or a record holding one) cannot be left out: the constructor is refused by its own rule, `TYPE_CONSTRUCTOR_OMITS_UNDEFAULTABLE_FIELD` (the uninitialized-`MUT` rule, `TYPE_MUT_REQUIRES_DEFAULTABLE_TYPE`, keeps meaning only a `MUT` binding), reported once at the constructor; the message names the constructor and the field ("constructor `Held[...]` leaves out field `f`, whose type `RES fs.File` has no default; name it") and never speaks of a binding. A **positional** constructor (`TypeName[a, b]`) still needs every field. Every name a by-field constructor writes must be a field of the type: a name it does not have is `TYPE_UNKNOWN_FIELD` ("record `Pt` has no member `z`."), reported at that argument's line, the diagnostic a `.` read and a `WITH` update of it get. It is asked of every name before arity, so `Pt[x := 1, y := 2, z := 3]` (every field plus a stray one) is refused, and a stray name never lowers into the fields it was meant to fill. [[src/ir/shape/expressions.rs:walk_expression]] [[src/ir/lower/construct.rs:constructor_fields]] A field set twice is still `TYPE_DUPLICATE_FIELD`. The same rule holds for a union-variant constructor, a generic record, and an imported record; a field the constructing file cannot see is still refused (`TYPE_MEMBER_NOT_VISIBLE`). The omitted field's value is the one definition of a type's default, the one an uninitialized `MUT` gets, reached through a synthesized function that declares and returns such a binding. That binding is the compiler's own: the lowered constructor lists the fields it left out, the verifier asks the defaultability rule about each at the constructor, and the synthesized binding never meets the user-binding rules (`TYPE_RESOURCE_REQUIRES_RES`, the uninitialized-`MUT` rule). [[src/ir/lower/construct.rs:omitted_field_default]] [[src/ir/verify/compat.rs:check_constructor]] [[src/ir/verify/env.rs:is_field_default_binding]]

List literals use bare square brackets, such as `[1, 2, 3]`, and are parsed separately from constructors. A constructor always begins with a visible type name before the opening bracket.

`WITH value { field := expr, ... }` creates a copy of a record with the named fields replaced. The original value is unchanged. Each name must be a field of the record: a name the record does not have is `TYPE_UNKNOWN_FIELD` ("record `Pt` has no member `z`."), the diagnostic a `.` read of it gets, reported at the `WITH` before field visibility is asked; a field set twice is `TYPE_DUPLICATE_FIELD`. [[src/ir/verify/values.rs:check_value_depth]] A resource is not a record: `WITH` over a resource — a bare `RES` binding (`WITH f { … }`) or a record's `RES` field (`WITH h.handle { … }`) — is `TYPE_READ_ONLY_RECORD_UPDATE`, reported at the `WITH`; a resource's `STATE` is written in place through a `RES` binding (§15).

A `WITH` over any other value known to have no fields — a scalar, `String`, a collection, a `FUNC` value, a union, an enum — is `TYPE_FIELD_ACCESS_REQUIRES_RECORD` ("`WITH` requires a record value, got `Integer`."), reported once at the `WITH`, the classification a `.` read asks ([[src/ir/verify/members.rs:fieldless_class]]); the update then has no value type, so a binding or argument it feeds gets no `TYPE_UNKNOWN_VALUE`, `TYPE_BINDING_MISMATCH` or argument-mismatch cascade, and nothing reaches native lowering. A target whose type is unresolved stays silent; it has its own report. [[src/ir/verify/values.rs:check_value_depth]] [[src/ir/verify/env.rs:infer_type_depth]] [[src/ir/shape/calls.rs:with_update_typed]]

A constructor's `[ … ]` and a `WITH` update's `{ … }` may span lines, with a trailing comma before the closer, like every bracketed list (`./mfb spec language lexical-structure` §2.6).

`WITH` is the only way to update a record field. There is no field-assignment statement: `value.field = expr` in statement position is rejected with `MFB_PARSE_RECORD_FIELD_ASSIGNMENT`. Because `=` spells both assignment and equality, such a statement would otherwise parse as an equality comparison whose Boolean result is discarded, silently losing the write. The one exception is a `RES` binding's `STATE` payload — `resource.state = value` and `resource.state.field = value` — described in §15. A comparison in expression position, such as `IF value.field = expr THEN`, is unaffected. [[src/rules/table/mod.rs:rules]] The diagnostic's remedy is the nested `WITH` that assigns the copy back to the root binding; when the chain reaches a `.state` member through a field (`h.handle.state.pos = v`), the parser cannot tell a resource's `STATE` from a record field named `state`, so the remedy names both: bind the holder with `RES` and write through it (§15), or the nested `WITH` if it is a record. [[src/ast/stmt.rs:state_through_field_hint]]

A record type may not contain itself, directly or transitively, except through a `List`, `Map`, or `UNION`. A field is a mandatory owned value with no null or absent form, so a record whose field cycles back to the same record only through other plain records has no base case and can never be constructed. Such a declaration is rejected with `TYPE_RECURSIVE_RECORD_REQUIRES_INDIRECTION`: [[src/rules/table/type_check.rs:TYPE_RECURSIVE_RECORD_REQUIRES_INDIRECTION]]

```basic
TYPE Node          ' rejected: `child` always demands another Node
  value AS Integer
  child AS Node
END TYPE
```

Mutually recursive records with no intervening `List`, `Map`, or `UNION` are rejected for the same reason. Recursion is legal when every cycle passes through a `List`, `Map`, or `UNION`, because those supply a terminating base case — an empty collection, or a non-recursive union member:

```basic
TYPE Tree                       ' allowed: cycle passes through List
  value    AS Integer
  children AS List OF Tree
END TYPE
```

See §4.3 for the recursive-union form and §14.5 for the related value-cycle rule.

## 4.3 Unions (sum types)

User-defined unions are closed sums over existing concrete member types. A union declaration does not define payload fields inline; it names concrete `TYPE` declarations that already exist and groups them into one closed domain.

```basic
TYPE Circle
  radius AS Float
END TYPE

TYPE Rect
  w AS Float
  h AS Float
END TYPE

TYPE Point
END TYPE

UNION Shape
  Circle
  Rect
  Point
END UNION

LET s AS Shape = Circle[radius := 2.0]
```

A union value's payload is reached with `MATCH` (§9) and by no other means. Reading a
field off the union itself — `s.radius` above — is `TYPE_FIELD_ACCESS_REQUIRES_RECORD`:
the value may be any member, and members need not share a field, so there is nothing
the access could denote.

A `List`, `Set` or `Map` value is not a record either: a field access on one (`xs.size`) is
`TYPE_FIELD_ACCESS_REQUIRES_RECORD`, reported at the access (bug-846). The one collection-shaped
value with fields is the `MapEntry OF K TO V` a map loop binds, whose only fields are `key` and
`value` (`mfb spec language control-flow`); any other is `TYPE_UNKNOWN_FIELD`.
[[src/ir/verify/members.rs:check_member_access]]

**A member is accepted where its union is expected, and never the reverse.** A
value of a member type is a value of the union: `LET s AS Shape = Circle[radius :=
2.0]`, a `Circle` passed to a `Shape` parameter, returned from a `Shape` function,
stored in a `Shape` field or assigned to a `Shape` binding. The value may be any
expression of the member type — a constructor, a variable, a call result, a field
read — and it is tagged as the union at that position.

The same holds for a collection of members where the collection of the union is
expected: a `List OF Circle` is accepted as a `List OF Shape`, and a `Map OF K TO
Circle` as a `Map OF K TO Shape`, at every position a single member is accepted,
and at every nesting level (`List OF List OF Circle` as `List OF List OF Shape`).
The value the position receives is a converted copy in which each element is
tagged as the union; the original collection is unchanged, and still a `List OF
Circle`. A collection that already has the union type is used as it is, with no
copy. There is no `Set` form: a union is not comparable (§4.11), so no `Set OF
<union>` type exists.

The direction is one way. A `Shape` is not a `Circle`, and a `List OF Shape` is
not a `List OF Circle`: each is a type mismatch at its position
(`TYPE_BINDING_MISMATCH`, `TYPE_ASSIGNMENT_MISMATCH`, `TYPE_CALL_ARGUMENT_MISMATCH`,
`TYPE_RETURN_MISMATCH`, `TYPE_CONSTRUCTOR_ARGUMENT_MISMATCH`). A union value
becomes a member only through `MATCH`. A sibling member is not accepted either: a
`Circle` is not a `Rect`. Callable types do not convert: a `FUNC() AS Circle` is
not a `FUNC() AS Shape`.
[[src/ir/lower/construct.rs:union_conversion]] [[src/ir/shape/compat.rs:compatible]]

A union may include the members of another concrete union:

```basic
IMPORT shape

TYPE Triangle
  a AS Float
  b AS Float
  c AS Float
END TYPE

UNION ExtraShape INCLUDES shape::Shape
  Triangle
END UNION

LET c AS ExtraShape = Circle[radius := 10.0]   ' member included from shape::Shape
LET t AS ExtraShape = Triangle[a := 3.0, b := 4.0, c := 5.0]
```

`INCLUDES` creates a new closed union whose member set is the included union's members plus the members declared locally. It does not modify the included union, does not create subtyping, and does not make `ExtraShape` accepted where `shape::Shape` is expected. This is package layering, not polymorphism: the new package owns the larger domain and the free functions that operate on it.

A union that reaches itself through `INCLUDES` — `UNION X INCLUDES X`, or `X INCLUDES Y` with `Y INCLUDES X`, through any number of unions, with or without local members — has no such member set and is `TYPE_UNION_INCLUDE_CYCLE`, reported once per cycle at its first-declared union, naming the unions it passes through. The member a cycle re-reaches is not also reported as a duplicate. [[src/ir/union_includes.rs:expand_union]] [[src/ir/verify/types.rs:check_type_declarations]]

A package may extend a closed domain by defining a new union that includes another package's union members, then forwarding or wrapping the included domain's operations through its own package functions:

```basic
FUNC area(s AS ExtraShape) AS Float
  MATCH s
    CASE Triangle(t)
      RETURN triangleArea(t.a, t.b, t.c)

    CASE ELSE
      FAIL error(77050004, "shape member not handled")
  END MATCH
END FUNC
```

Included members are reintroduced as members of the new union for construction and matching. In the declaring package they are addressed like local types; importers address them through the declaring package namespace, such as `extras::Circle[radius := 10.0]`. Member name conflicts are compile-time errors.

A member included from an **imported** package's union keeps that package's identity (`shape.Circle`): `CASE shape::Circle(c)` and `CASE Circle(c)` name the same member and bind `c` as `shape::Circle`. Its bare name is accepted in each file of the declaring package that imports the member's package — where the qualified name resolves too — and is rewritten to the qualified identity right after parsing, before anything resolves it [[src/ast/included_members.rs:alias_included_members]]. The bare name stays the package's own when the package declares a type of that name, and is not introduced when two included members from different packages share it; the qualified spelling reaches the member in both cases. A union's members, local and included, come from one expansion over the package's own unions and the imported ones (an imported union's row is already expanded) that lowering's variant table, the verifier, the shape pass, native codegen's tag order and the bare-name aliases all share [[src/ir/union_includes.rs:expand_union]].

Recursive concrete unions are allowed by defining recursive member types:

```basic
TYPE JsonNull
  value AS Nothing
END TYPE

TYPE JsonBool
  value AS Boolean
END TYPE

TYPE JsonNum
  value AS Float
END TYPE

TYPE JsonStr
  value AS String
END TYPE

TYPE JsonArr
  items AS List OF Json
END TYPE

TYPE JsonObj
  fields AS Map OF String TO Json
END TYPE

UNION Json
  JsonNull
  JsonBool
  JsonNum
  JsonStr
  JsonArr
  JsonObj
END UNION
```

A non-template user-defined union introduces one concrete type name, even when it includes another union.

A member, or an included union, may be a template instantiation, and a union may take template parameters of its own (§3) that its members and includes use:

```basic
TYPE Some OF T
  value AS T
END TYPE

TYPE Box OF T
  value AS T
END TYPE

TYPE None
END TYPE

UNION Opt OF T
  Some OF T
  None
END UNION

UNION Slot
  Box OF Integer
  None
END UNION
```

Each use of a template union (`Opt OF Integer`) monomorphizes to one concrete union over the substituted members (`Some OF Integer`, `None`) [[src/monomorph/lower/instantiate.rs:lower_type]]. A `MATCH` arm names a template member by its template's name, `CASE Some(s)`, and the arm binds the instantiation the scrutinee's union carries (§9) [[src/monomorph/lower/types.rs:union_pattern_type]]. Because the name alone selects the member, a union may carry at most one instantiation of each template: two declared members that instantiate one template are `TYPE_DUPLICATE_VARIANT` [[src/resolver/resolution/mod.rs:resolve_type_decl]], and a `CASE` naming a template that the scrutinee's union carries more than once through `INCLUDES`, or not at all, is `TYPE_MATCH_PATTERN_MISMATCH`. A `DOC` block's `PROP` likewise names a template member by its template's name.

## 4.4 `Error` and absence (built in)

The error model is built on two built-in read-only types, `Error` and
`ErrorLoc`:

```basic
TYPE ErrorLoc
  filename AS String
  line     AS Integer
  char     AS Integer
END TYPE

TYPE Error
  code    AS Integer
  message AS String
  source  AS ErrorLoc
END TYPE
```

Both are compiler/runtime-generated **read-only** record shapes. A program may
read their fields, but may **not** construct them with `[...]`, update them with
`WITH`, or assign to their fields. [[src/rules/table/type_check.rs:TYPE_READ_ONLY_RECORD_CONSTRUCTOR]] [[src/rules/table/type_check.rs:TYPE_READ_ONLY_RECORD_UPDATE]] User-authored errors are created with the
`error` built-in function:

```basic
FUNC error(code AS Integer, message AS String) AS Error
```

`error(...)` is always in scope like `toString`. The returned `Error.source`
records the source location of the `error(...)` call expression. `Error.source`
records where the error *originated*; it is not rewritten as the error
propagates.

The mental model is simple: **a function call either produces its value or fails
with an `Error`.** On success the value is delivered directly (auto-unwrapped); on
failure the `Error` auto-propagates to the nearest `TRAP` or to the caller (see
§8). Users never write a wrapper type around the result — there is nothing to
name, construct, or match.

- **A function may fail.** `FUNC F(...) AS T` yields a `T` on success and an
  `Error` on failure; a function declared `AS Nothing` yields `NOTHING` on success
  and may still fail.
- Failure always carries the single public `Error` type — no per-function error
  types, no coercion. Users create errors with `error(code, message)`, read
  `e.code` / `e.message` / `e.source`, and bind the error in `TRAP(e)`.
- A runtime-generated error (divide-by-zero, overflow, a failing built-in or
  package helper) carries the source location of the failing expression. A
  propagated error keeps the original origin, not the propagation point. An error
  raised inside an imported package carries the package's own source location.
  An error raised where no source position applies — `ErrStackOverflow`, raised
  in the entry check before any statement of the callee runs, or a `LINK`
  wrapper's failure — takes the location of the first call it propagates
  through: the call that could not complete. Only an unset location (line `0`, or
  no `ErrorLoc`) is filled in this way; a located error is never re-stamped.
  [[src/codegen/error/emission/builder_error_emission/locate.rs:emit_locate_call_error]]
  [[src/codegen/error/emission/builder_error_emission/locate.rs:emit_locate_error_body]]
- There is no built-in `Option`/`Maybe`. Absence is represented by an
  `error(code, message)`; use semantic error-code constants such as
  `errorCode::ErrNotFound` for not found.

> **Implementation note.** Internally every fallible outcome is a private
> success-or-`Error` form that is not nameable, constructible, or matchable in
> user code; it exists only in compiler IR and is never observable in user
> syntax. The native register-level result ABI (success/error/exit tags) is
> specified by `./mfb spec memory fallible-call-abi`.

## 4.5 Enums

```basic
ENUM Color
  Red, Green, Blue
END ENUM
```

Enum members are addressed as `EnumType.Member`, not as package names and not as bare globals:

```basic
LET c = Color.Red

MATCH c
  CASE Color.Red   : io::print("red")
  CASE Color.Green : io::print("green")
  CASE Color.Blue  : io::print("blue")
END MATCH
```

The `.` token is used for both enum member access and record field access. `EnumType.Member` is resolved from a type name on the left; `value.field` is resolved from a value expression on the left.

A type name is not a value. A bare `TYPE`, `UNION`, `ENUM` or `RESOURCE` name in value position — a binding initializer, an expression statement, a call argument, a `MATCH` scrutinee, an operand — is `SYMBOL_TYPE_NAME_AS_VALUE`, reported once at the identifier with the form to write (`Color.Member`, `Circle[...]`); a local of the same spelling shadows the name and is a value, and a package-qualified type name (`pkg::Color`, under any import binding) is the same. The one position that takes a type name is a `CASE` pattern naming a payload-less union variant (`CASE Quit`, `CASE json::JsonNull`), where it is the pattern, not a value. The same name called with parentheses (`P(1)`) is `SYMBOL_NOT_CALLABLE`, naming the constructor form `P[...]`. Both rules ask one lookup, the visible top-level type declaration of that name. [[src/resolver/mod.rs:visible_type_kind]] [[src/resolver/resolution/body.rs:report_type_name_as_value]] [[src/resolver/resolution/body.rs:resolve_case_pattern]]

An enum has a default value, its first declared member, so `MUT c AS Color` with no initializer holds `Color.Red` (§4.10).

A member's `toInteger` is its 0-based declaration index: `toInteger(Color.Red)` is `0` and `toInteger(Color.Blue)` is `2`, and its `toString` is its name as declared, without the type: `toString(Color.Blue)` is `"Blue"` (§18.1).

## 4.6 `Nothing`

`Nothing` is the unit type. It has one value, written `NOTHING`. It is the
success type of an effect-only function (`FUNC … AS Nothing`, §6), and it is used
for marker union members and for `FUNC(...) AS Nothing` callback values.

A `FUNC … AS Nothing` is an ordinary `FUNC`: its call is a value expression that
yields `NOTHING`, so it may be bound (`LET y = f(1)`, `LET y AS Nothing = f(1)`),
passed, compared, stored in a record field, or returned. The same holds for a call
through a `FUNC(...) AS Nothing` value and for a built-in declared `AS Nothing`.
No call is barred from value position. [[src/ir/verify/values.rs:check_value_depth]]

```basic
FUNC log(msg AS String) AS Nothing
  IF msg = "" THEN RETURN       ' bare RETURN: early exit, succeeds with NOTHING
  io::print(msg)
END FUNC
```

## 4.7 Collections

```basic
List OF T                          ' owned sequence
Set OF T                           ' owned unordered, deduplicated collection
Map OF K TO V                      ' owned map
MapEntry OF K TO V                 ' map iteration entry
Pair OF (A, B)                       ' two-value product
Partition OF T                     ' predicate split result
```

`List`, `Set`, `Map`, `MapEntry`, `Pair`, and `Partition` are built-in templates. Each concrete use, such as `List OF Integer`, `Set OF String`, `Map OF String TO Float`, `MapEntry OF String TO Float`, `Pair OF (Integer, String)`, or `Partition OF Integer`, is monomorphized before binary representation generation. There is one sequence type, `List`. `Set OF T` is an unordered, deduplicated collection of comparable elements (§4.11); its element type `T` must be comparable exactly as a `Map` key must be, and a `Set` is not itself comparable. There are no fixed-size arrays and no `DIM`. See §12.

`MapEntry OF K TO V` is the compiler-owned record shape used when iterating a map. It has public read-only fields `key AS K` and `value AS V`.

`Pair OF (A, B)` and `Partition OF T` are compiler-owned, always-in-scope generic records (used by `collections::zip` and `collections::partition`). They are ordinary records — public, constructible (`Pair[a, b]`, `Partition[matched, unmatched]`), copyable when their members are copyable, and sendable across threads when their members are sendable.

```basic
TYPE Pair OF (A, B)
  first  AS A
  second AS B
END TYPE

TYPE Partition OF T
  matched   AS List OF T
  unmatched AS List OF T
END TYPE
```

Unlike `MapEntry`, `Pair` places no comparability constraint on `A` or `B`. `Partition OF T` is **always** defaultable (two empty lists), regardless of `T`, because both of its fields are `List`s (see §4.10); `Pair OF (A, B)` is defaultable when both `A` and `B` are. The names `Pair` and `Partition` are reserved: a user `TYPE` may not redeclare them. More generally, no top-level `TYPE`, `UNION`, `ENUM` or `RESOURCE` may take the name of a built-in type — a primitive (§4.1), `Error`, `ErrorLoc`, `AttributedString`, a built-in constructor (`List`, `Set`, `Map`, `MapEntry`, `Thread`, `ThreadWorker`) or a prelude template (`Pair`, `Partition`): such a declaration is `SYMBOL_DUPLICATE_TOP_LEVEL` at its own line, since the name would otherwise denote two types. The bare leaf of a package-qualified built-in (`File` for `fs::File`, `Address` for `net::Address`) is only reachable qualified, so it stays an ordinary user name. [[src/resolver/mod.rs:insert_top_level_type]] [[src/resolver/mod.rs:BUILTIN_TYPES]] [[src/types.rs:BUILTIN_TYPE_CONSTRUCTORS]]

A `List` element type or a `Map` value type may be a **function value**
(`FUNC(...) AS T`), including nested compositions such as `List OF List OF
FUNC(...)` and `Map OF String TO FUNC(...)`. A function value has **reference
semantics** (`./mfb spec memory closures`): a collection stores, copies, iterates,
and reads it as an 8-byte pointer to one shared closure object, never a deep copy,
so a stored element is retrievable and directly callable. A function value is not
comparable, so it may not be a `Map` **key**. (A function value is still
non-defaultable as a *bare* type — see §4.10 — but a **collection** of function
values is defaultable to its empty form like any other collection: `MUT fs AS List
OF FUNC(...) AS T` needs no initializer, since the empty list materializes no
element.)

Runtime collection storage is specified by the memory spec
(`./mfb spec memory collections`).

## 4.8 Threads

```basic
Thread OF Msg TO Out                 ' isolated running or completed thread
ThreadWorker OF Msg TO Out           ' worker-side view of the same thread
Thread OF Msg RES Res TO Out         ' with a resource plane (thread::transfer/accept)
Thread OF RES Res TO Out             ' resource plane only (message slot is Nothing)
Thread OF Msg TO Out STATE S         ' a view carrying its own STATE (§16)
```

`Thread` and `ThreadWorker` are built-in templates for opaque handles to the same underlying package worker. `Thread` is the parent-side handle. `ThreadWorker` is the worker-side handle passed into the thread entry function. `Msg` is the message type used by `thread::send` and `thread::receive`; `Out` is the thread entry function's success type. A completed parent `Thread`'s outcome is retrieved only through `thread::waitFor(t)`, which auto-unwraps the `Out` value or auto-propagates the `Error`, and may be called again for the same outcome. Both handles are resources and both are bound with `RES` only: the parent `Thread` closes when it is dropped, and the `ThreadWorker` has no close op — the runtime closes it when the worker function returns (§16). A trailing `STATE S` belongs to the handle, never to `Out`. [[src/types.rs:with_state]]

## 4.9 Type Inference

`LET` and `MUT` infer when initialized; explicit `AS` otherwise required. The full inference, coercion, and assignability rules — including how untyped numeric literals acquire a type from the expected type — are specified by `./mfb spec architecture type-inference`. The canonical text spelling of each type used in diagnostics is specified by `./mfb spec architecture type-name-encoding`.

```basic
LET name = "world"        ' inferred String
MUT i AS Integer          ' explicit, uninitialized (defaults 0)
```

## 4.10 Default Values

A `MUT` binding may omit its initializer only when its type has a defined default value.

| Type | Default |
|------|---------|
| `Integer`, `Byte` | `0` |
| `Float`, `Fixed` | `0.0` |
| `Money` | `0.00000` |
| `Boolean` | `FALSE` |
| `String` | `""` |
| `Scalar` | `` `\u{0}` `` (U+0000) |
| `Nothing` | `NOTHING` |
| `List OF T` | `[]` (always, for any `T`) |
| `Set OF T` | Empty set (always, for any `T`) |
| `Map OF K TO V` | Empty map (always, for any `K`, `V`) |
| `ENUM` type | Its first declared variant. |
| Record type | A record with every field set to its default, if every field type has a default. |

A collection is defaultable **unconditionally** — its default is the empty collection, which materializes no element, so the defaultability of `T`, `K`, or `V` is irrelevant. Only records recurse: a record is defaultable when every one of its fields is, and recursive record cycles (legal only through `List`, `Map`, or `UNION`; see §4.2) terminate at the collection field without recursing into the element, so a record reachable only through a collection is defaultable. An `ENUM` defaults to the variant declared first: an enum value is its ordinal at run time, the first variant is ordinal 0, and that is the value a defaulted enum holds — bare or as a record's field. [[src/codegen/memory/value/builder_value_semantics/default_value.rs:lower_default_value_inner]] So a record whose fields are scalars, strings, collections, enums and records of those is defaultable, and can be built by declaring it with no initializer and refining it with `WITH` (§4.2). Unions, functions, lambdas, threads, and resource handles do not have default values as *bare* types. A `MUT` binding of one of those bare types must have an initializer — but a `MUT` binding of a *collection* of them does not (it defaults to empty).

The exact defaultability predicate is defined as follows. A type is defaultable when it is one of the scalars `Integer`, `Byte`, `Float`, `Fixed`, `Money`, `Scalar`, `Boolean`, the built-in record shapes `Error` and `ErrorLoc`, `String`, `Nothing`, or `Unknown` (the last is treated as defaultable so a prior type error does not cascade). A `List OF T`, a `Set OF T`, and a `Map OF K TO V` are **always** defaultable — their default is the empty collection (`[]` / empty set / empty map), independent of `T` / `K` / `V`, because an empty collection materializes no element. `AttributedString` defaults to empty text and an empty overlay. An `ENUM` is defaultable; its default is its first declared variant. A user record `TYPE` is defaultable when every one of its fields is defaultable. Everything else is **not** defaultable: function/lambda types, the internal fallible-result type, resource-plane types (`RES`), `Thread`, `ThreadWorker`, any `TYPE` wrapped as a resource handle, and any `UNION`. Defaultability is computed with a recursion guard keyed by type name: when a record type is re-entered while still being evaluated, the re-entered occurrence is treated as non-defaultable, which gives recursive record cycles no base case and therefore no default value. This predicate is enforced on the IR by the semantic verifier. [[src/ir/verify/resources/defaultability.rs:is_defaultable]]

## 4.11 Comparable and Orderable Types

Some standard functions require a type to be comparable. Comparable types are `Integer`, `Float`, `Fixed`, `Money`, `Boolean`, `String`, `Byte`, `Scalar`, `Nothing`, enum types, and records whose fields are all comparable. [[src/ir/verify/operands.rs:is_comparable_seen]] `Money` is comparable and orderable **only against another `Money`**: a `Money`-vs-scalar comparison (`money = 5`, `money < 3`) is a compile error (`TYPE_MONEY_OPERATION_INVALID`) — use `money = toMoney(5)`. The built-in `Error` and `ErrorLoc` record shapes are comparable (their fields are all comparable). `List`, `Set`, `Map`, unions, functions, lambdas, threads, resource handles, and the internal fallible-result type are not comparable. Record comparability is computed structurally with a recursion guard: a record that reaches itself only through non-comparable members (a cycle through `List`/`Map`/`UNION`) is not comparable, and a resource-wrapped `TYPE` is never comparable.

`Map` keys must be comparable, and a `Set OF T` element type `T` must be comparable — a `Set` is itself not comparable, so it cannot be a `Set` element, a `Map` key, or an operand of `=`. List helpers such as `find`, `contains`, and `replace` require comparable element types.

A narrower set of types is **orderable** — for these a total order is defined and the ordering operators apply. Orderable types are `Integer`, `Float`, `Fixed`, `Money`, `Byte`, `String`, and `Scalar`. `Boolean`, `Nothing`, enums, and records of comparable fields are comparable but not orderable; unions are neither. (`Money` orders only against `Money`, as above.) `Scalar` is orderable **only against another `Scalar`**, by code-point value; it is non-numeric, so a `Scalar`-vs-numeric or `Scalar`-vs-`String` comparison is a type error. Helpers such as `collections::sort` and `collections::sortBy` require an orderable element or key type.

| Property | Types |
|----------|-------|
| Comparable (`=`, `<>`) | `Integer`, `Float`, `Fixed`, `Money`, `Boolean`, `String`, `Byte`, `Scalar`, `Nothing`, enums, records of comparable fields |
| Orderable (`<`, `>`, `<=`, `>=`) | `Integer`, `Float`, `Fixed`, `Money`, `Byte`, `String`, `Scalar` |

For the purpose of these operators, "numeric" means `Integer`, `Float`, `Fixed`, `Money`, `Byte`, or `Unknown` — `Unknown` is admitted as numeric so a prior type error does not cascade into a second one. [[src/numeric.rs:is_numeric]] Equality operators `=` and `<>` accept any two numeric operands directly, with **no** compatibility requirement between them: any cross-numeric pairing such as `Integer = Float`, `Byte <> Fixed`, or `Float = Fixed` is accepted and returns `Boolean`. **`Money` is the one exception**: because it is dimensioned, a comparison with a `Money` operand requires *both* operands to be `Money` — `money = 5` is `TYPE_MONEY_OPERATION_INVALID` (§4.1). Equality also accepts any two compatible comparable operands. Ordering operators `<`, `>`, `<=`, and `>=` require two numeric operands, two `String` operands, or two `Scalar` operands (two `Scalar`s order by code-point value; `Scalar` is non-numeric and never orders against `String` or a numeric type). Two `String` operands are ordered **lexicographically by Unicode scalar value**: the strings are compared scalar by scalar, the first differing position decides, and if one string is a prefix of the other the shorter compares less. This order is deterministic and identical across all targets — it does not depend on host locale, collation, or libc. It is not a locale or human collation and is not grapheme-cluster aware; callers needing locale-aware or case-insensitive ordering normalize or `strings::caseFold` first and sort the result. Mixed `String`/numeric ordering is a compile-time type error.

## 4.12 Compile-time numeric-literal range checks

Numeric **literals** are range-checked statically, as a separate phase from the runtime numeric conversions described in §4.1. This static phase rejects a literal whose value cannot be represented in the type it is being stored into, before any code runs; it is distinct from `toByte`/`toInteger`/`toFixed` runtime conversions, which fail with runtime error codes. A static literal-range violation is a compile error in the `TYPE_*_LITERAL_*` family, not a runtime `Err*`. The check applies to a bare numeric literal and to a literal under a unary `-`, in every typed slot: a binding, assignment, return, call argument, record-constructor field, `WITH` update, collection element, and `MATCH` literal pattern (checked in the scrutinee's type). It does not constant-fold larger expressions. It runs on the typed IR in the semantic checker, so it guards decoded package IR too. [[src/ir/verify/values.rs:check_literal_range]] [[src/ir/verify/values.rs:check_const_literal]]

**Integer.** An integer-looking literal (no `.`) above `u64::MAX` never reaches this check (it is `MFB_LEX_NUMBER_OUT_OF_RANGE` in the lexer, `mfb spec language lexical-structure` §2.1); one that is within `u64` but does not parse as `i64` is rejected with `TYPE_INTEGER_LITERAL_OVERFLOW`. A negated integer literal `-N` is accepted when `N` parses as `u64` and `N <= i64::MAX + 1`; that is, `-9223372036854775808` (the most-negative `Integer`) is accepted even though `9223372036854775808` on its own overflows, because the minus sign is folded into the range check. A negated literal outside that bound is also `TYPE_INTEGER_LITERAL_OVERFLOW`. [[src/ir/verify/values.rs:check_const_literal]] [[src/ir/verify/values.rs:check_negated_const_literal]]

**Byte.** A `Byte` literal (`3b`) is checked against `0..=255` by its own type, wherever it is written — a `Byte` slot, an inferred binding (`LET x = 300b`), or a generic argument (`toString(256b)`): a value above `255` (or one too large to parse as `u16`) is `TYPE_BYTE_LITERAL_OVERFLOW`. A Byte has no sign, so a negated literal is never a Byte literal: `-3b` anywhere, and any negated integer literal in a `Byte` slot (`-0` and `-3` alike), is `TYPE_BYTE_LITERAL_UNDERFLOW`. An unsuffixed integer literal in a `Byte` slot is not a Byte literal — it is that slot's type mismatch (§4.1) — except that one above `255` is reported by its range, as `TYPE_BYTE_LITERAL_OVERFLOW`, in place of the mismatch. Decimal-looking literals are not range-checked here (they are not valid `Byte` literals). [[src/ir/verify/values.rs:check_value_depth]] [[src/ir/verify/values.rs:check_negated_const_literal]]

**Float.** A literal stored into a `Float` is parsed as `f64` and checked for finiteness: a value that parses to a non-finite `f64` is rejected. A non-finite negated literal is `TYPE_FLOAT_LITERAL_UNDERFLOW`; a non-finite positive literal is `TYPE_FLOAT_LITERAL_OVERFLOW`. A finite `f64` always passes. [[src/ir/verify/values.rs:check_const_literal]]

**Fixed.** A literal stored into a `Fixed` is validated by the same exact decimal converter that materializes it — there is no `f64` step, so validation and the stored value cannot disagree. The sign is applied first (a negated literal `-N` is converted as the signed text `-N`, so the minimum `-2147483648` needs no unrepresentable positive intermediate); the exact decimal value, scientific notation included, is rounded to the nearest Q32.32 carrier (`value * 2^32`) with ties away from zero; then the **rounded** carrier is checked against the i64 range. A carrier above `i64::MAX` is `TYPE_FIXED_LITERAL_OVERFLOW` and one below `i64::MIN` is `TYPE_FIXED_LITERAL_UNDERFLOW` (a signed constant, such as one in decoded package IR, is judged by its own sign). So the exact maximum `2147483647.99999999976716935634613037109375F` (carrier `i64::MAX`) and minimum `-2147483648.0F` are accepted, as is any spelling that rounds to them, while the half-quantum tie just past either end (`2147483647.999999999883584678173065185546875`, `-2147483648.000000000116415321826934814453125`) rounds out of range and is rejected. Rounding is decided on the first 33 fractional digits, which is exact: a half quantum (`2^-33`) has 33 decimal places, and later digits cannot cross a tie. A literal whose magnitude is below half a quantum — including a scientific exponent too extreme to expand, such as `1e-1000000000` — is `0`; a too-extreme positive exponent, or a whole part too long to convert at all (`1e400`), is out of range. An `f`-suffixed `Float` literal in a `Fixed` slot is checked on its binary64 value instead of its spelling (§4.1), so `2147483647.99999994f`, whose binary64 is `2^31`, is out of range. The `.mfp` constant-pool encoder uses the same converter. A `Fixed` constant (an `F` suffix, or a decimal that took `Fixed` from its slot) whose spelling is not exactly the carrier it rounds to warns `TYPE_FIXED_LITERAL_INEXACT`, naming the exact stored value; exact spellings, trailing zeros included, are silent, a `Float` never warns, and injected builtin source and decoded package IR are exempt. [[src/ir/verify/fixed_literal.rs:check_fixed_literal_exact]] [[src/numeric.rs:fixed_literal_stored_inexactly]]
[[src/ir/verify/values.rs:check_const_literal]]
[[src/ir/verify/values.rs:check_negated_const_literal]]
[[src/numeric.rs:fixed_conversion_from_decimal]]
[[src/numeric.rs:fixed_raw_from_decimal]]

**Money.** A literal stored into a `Money` is converted with the **exact** base-10 converter (no `f64` bound — `Money` is exact decimal), sign applied, and checked against the i64 raw range: a positive magnitude outside `92233720368547.75807` is `TYPE_MONEY_LITERAL_OVERFLOW`; a negated magnitude past `-92233720368547.75808` is `TYPE_MONEY_LITERAL_UNDERFLOW` (the most-negative `Money` has no positive-magnitude literal and is folded from `-92233720368547.75808`). A literal with more than 5 fractional digits whose extra digits change the stored value additionally warns `TYPE_MONEY_LITERAL_PRECISION` (the value is rounded half-away-from-zero), once, wherever it is written — a binding, an operand, a builtin argument; a negated literal warns with its operand's text. It is a property of the literal alone, judged by its own type rather than against a slot, like `TYPE_FIXED_LITERAL_INEXACT`, and like it is not raised for injected builtin source or a decoded package. [[src/ir/verify/fixed_literal.rs:check_money_literal_precision]] Trailing zeros and exactly-representable literals are silent. A scientific exponent too extreme to expand is decided without expanding it: a negative one (`1e-1000000000`) is a nonzero magnitude that rounds to `0` with the precision warning, a positive one is out of range. [[src/ir/verify/values.rs:check_const_literal]] [[src/numeric.rs:money_conversion_from_decimal]]

**Scalar.** A backtick scalar literal `` `x` `` is validated at **lex** time: it must contain exactly one Unicode scalar. An empty literal is `TYPE_SCALAR_LITERAL_EMPTY`, more than one scalar is `TYPE_SCALAR_LITERAL_TOO_MANY`, and an unterminated literal or an invalid escape is `TYPE_SCALAR_LITERAL_INVALID`; a `\u{...}` escape naming a surrogate or a value above `U+10FFFF` reuses the shared `MFB_LEX_INVALID_UNICODE_ESCAPE`. For source programs the lexer is the sole rejecter. A merged package decoded from a `.mfp`, however, never passes through the lexer, so `verify_semantics` independently range-checks every `Scalar` const: a value that fails to parse, exceeds `U+10FFFF`, or is a UTF-16 surrogate (`0xD800..=0xDFFF`) is `TYPE_SCALAR_LITERAL_INVALID`, mirroring the `Byte`/`Money` literal-range checks. [[src/lexer/literals.rs:lex_scalar]] [[src/ir/verify/values.rs:check_const_literal]]

## See Also

* ./mfb spec memory scalar-storage — runtime scalar payload sizes
* ./mfb spec memory fallible-call-abi — native result register ABI
* ./mfb spec memory collections — runtime `List`/`Map` storage
* ./mfb spec language collections — collection operations and semantics
* ./mfb spec architecture type-inference — inference, coercion, and assignability rules
* ./mfb spec architecture type-name-encoding — canonical text spelling of types in diagnostics
* ./mfb man types — type-related built-in help
