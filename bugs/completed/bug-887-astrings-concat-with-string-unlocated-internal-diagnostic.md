# bug-887: `AttributedString & String` fails with an unlocated diagnostic naming the internal helper `#astrings_concat`; `String & AttributedString` gives a different, generic error

Last updated: 2026-11-08
Effort: small (<1h)
Severity: LOW
Class: Other (diagnostic quality)

Status: Fixed (bs37-agent-a, 2026-11-08)
Duplicate report: bug-1116 (withdrawn 2026-10-31, `bugs/completed/`) filed the `a & "y"` half again on 2026-10-26 and recorded that `"y" & a` then gave the right diagnostic; recheck that order when fixing.

Regression Test: tests/syntax/astrings/concat-mixed-string-invalid

The spec says `AttributedString & AttributedString` concatenates and "There is no
mixing with `String`". The mix is rejected, but the diagnostic depends on operand
order, and the left-attributed form is broken:

- `a & "x"` (and `a & 5`) prints `error: TYPE_CALL_ARGUMENT_MISMATCH: Argument 2 for
  `#astrings_concat` has type String, expected AttributedString.` It has **no file or
  line**, and it names a compiler-internal helper the user never wrote.
- `"x" & a` prints a located but generic `TYPE_UNKNOWN_VALUE … Initializer for binding
  `v` does not have a known type.`

Correct behavior: both orders give the same located diagnostic at the `&`, naming the
operand types. For example: "`&` cannot mix `AttributedString` and `String`; wrap the
text with `astrings::fromString`".

References:

- src/docs/spec/stdlib/15_astrings.md §"Attribute-aware strings:: overloads": "`AttributedString & AttributedString` concatenates … There is no mixing with `String`."

## Failing Reproduction

```
IMPORT astrings
IMPORT io
FUNC main AS Integer
  LET a AS AttributedString = astrings::fromString("ab")
  LET v = a & "x"
  io::print(toString(v))
  RETURN 0
END FUNC
```

`cd /tmp/hardening/B06/as3 && /tmp/hardening/mfb build`

- Observed: `error: TYPE_CALL_ARGUMENT_MISMATCH: Argument 2 for `#astrings_concat` has type String, expected AttributedString.` (no `./src/main.mfb:5` prefix, no source excerpt)
- Expected: `./src/main.mfb:5 error[...]` at the `&`, naming both operand types.

Contrast: `"x" & a` → `./src/main.mfb:5 error[2-203-0043 TYPE_UNKNOWN_VALUE]`; `a & a` → builds, prints `abab`.

## Root Cause

`src/ir/lower.rs` `expression_type` (the `BinaryOp::Concat` arm) returns
`AttributedString` whenever the **left** operand is an `AttributedString`, and does not
look at the right operand. The value lowering of `HirExpression::Binary` then routes
the expression to `IrValue::Call { target: "__astrings_concat", … }`. The call
verifier later rejects argument 2 of that synthetic call. The synthetic call reports
under the internal name, and in this path the diagnostic loses the `loc`. With
`String` on the left, the same arm returns `String`, and the binary verifier
(`src/ir/verify/values.rs`, `Concat => string(&lt) && string(&rt)`) fails differently.

## Goal

- Mixed `AttributedString`/non-`AttributedString` `&` is rejected in the front end with one located diagnostic in both operand orders.

### Non-goals (must NOT change)

- `AttributedString & AttributedString` concatenation semantics.

## Blast Radius

- Only the `&` operator with an `AttributedString` operand. The self-update arm (`src/codegen/collection/assign/self_update.rs`, `#astrings_concat`), which handles `s = s & t`, needs the same check (not run).

## Cause (coordinator, bug-staging-37)

Rule: `&` concatenates two Strings or two AttributedStrings; any mix is rejected with one located diagnostic in
either operand order (`mfb spec stdlib astrings`: "There is no mixing with `String`"). The decision lives in
the `BinaryOp::Concat` arm of `expression_type` (`src/ir/lower.rs`), which picks AttributedString from the
left operand alone, and the binary verifier's Concat check (`src/ir/verify/values.rs`). The fix: the type of
`&` is decided from both operands in one place; a mix is reported there, located at the `&`, naming both
operand types (and suggesting `astrings::fromString`), before any `__astrings_concat` call is formed. The
self-update path (`s = s & t`, `src/codegen/collection/assign/self_update.rs`) asks the same function. No
internal name may reach the message.

## Fix (bs37-agent-a, 2026-11-08)

`concat_operands` (`src/ir/lower/typing.rs`) decides what `&` is from both operand types:
two Strings, two AttributedStrings (an unknown operand stands for either), or a mix.
`expression_type`'s Concat arm types AttributedStrings as `AttributedString` (which the value
lowering routes to `__astrings_concat`, unchanged) and anything else as `String`, so a mix
lowers to a plain `&`. The verifier's Concat operand check (`src/ir/verify/values.rs`) asks the
same function, and its message now reads "requires two String or two AttributedString
operands, got X and Y", with "`astrings::fromString` makes an AttributedString from a String."
when an operand is an AttributedString. Deleted: the left-operand-only test. `s = s & t` lowers
through the same arm. Spec: `mfb spec stdlib astrings`.

RED (main `/tmp/main-dbg-target/release/mfb build`): only line 9 (`"x" & a`) was reported;
`a & "x"`, `a & 5` and `s = s & "y"` got nothing located (the full build's first error stops
the run before the unlocated `#astrings_concat` message). GREEN: all four are one located
`TYPE_BINARY_OPERATOR_MISMATCH` at the `&`, in both orders, followed by the existing cascade
(`TYPE_UNKNOWN_VALUE` for an untyped binding, as every operator mismatch already gives;
`TYPE_ASSIGNMENT_MISMATCH` for the self-update). No internal name reaches a message.

Existing goldens expected to move: none (`grep -rln 'Operator `&`' tests` finds no golden
with the `&` message; the IR of valid programs changes only for `<unknown> & AttributedString`,
which now routes to the concat body as `AttributedString & <unknown>` already did).
