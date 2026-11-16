# bug-1687: an out-of-range numeric literal used as an operator operand is never range-checked — `1 + 9223372036854775808` builds and prints `-9223372036854775807`, `1F + 4294967296F` / `1m + 99999999999999999m` die in lowering with an unlocated `error: … constant … is out of range`, and `1.0 + 1e999` builds and traps at run time

> **Cause (coordinator, phase 32; ONE fix with bug-1891).** Rule: a numeric literal outside its type's range is a located error wherever it appears (`check_literal_range_errored` already reports it for a binding / assignment / return / user-call argument); the minimum Integer as an operand stays accepted.
> Place: `src/ir/verify/values.rs:check_literal_range` matches only a top-level `IrValue::Const` (or a negated one) in the slot, so a literal nested in `Binary` falls into `_ => {}`; `check_value_depth` judges `Const{Byte}` by range, Fixed only for exactness and Money only for precision, and Integer/Float get no check; the built-in call-typing path never calls `check_literal_range_errored` (bug-1891).
> Fix: ONE literal-range check applied by the recursive value walk (`check_value_depth`) to EVERY `Const` it visits, with its negation context (`-9223372036854775808` as an operand stays legal), so operands (1687) and built-in call arguments (1891) are both covered by the same visit; the slot-level `check_literal_range` becomes redundant for what the walk covers: delete that overlap. Fixed/Money out-of-range literals get the same located rule instead of the unlocated `src/numeric.rs` text.
> Deletes: the duplicate top-level-only check path where the walk now covers it.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (an invalid program is accepted and prints a wrong value; unlocated internal-style error for a source mistake)

Status: Open
Regression Test: (proposed) `tests/syntax/lexical/literal-operand-range-invalid` — one FUNC per form below; each must report its `TYPE_*_LITERAL_OVERFLOW` rule located at its line, with no unlocated `error:` line
Found by: bug hunt 2026-11-11 (g5)

The literal-range rules (`TYPE_INTEGER_LITERAL_OVERFLOW`, `TYPE_FIXED_LITERAL_OVERFLOW`,
`TYPE_MONEY_LITERAL_OVERFLOW`, `TYPE_FLOAT_LITERAL_OVERFLOW`) are applied only to a
literal that **is** the whole value of a slot (a `LET`/assignment/`RETURN`/user
argument). A literal that is an **operand of a binary operator** is never judged:

| Source (in `FUNC main`) | Observed | Expected |
| --- | --- | --- |
| `LET a AS Integer = 1 + 9223372036854775808` | builds; prints **`-9223372036854775807`** | `TYPE_INTEGER_LITERAL_OVERFLOW` at the line |
| `LET a AS Integer = 9223372036854775808 - 1` | builds; run-time `7-705-0010` overflow | same |
| `LET a AS Fixed = 1F + 4294967296F` | `error: Fixed constant \`4294967296\` is out of range while lowering bind a AS Fixed` (no rule, no location) | `TYPE_FIXED_LITERAL_OVERFLOW` at the line |
| `LET a AS Money = 1m + 99999999999999999m` | `error: Money constant \`99999999999999999\` is out of range while lowering bind a AS Money` | `TYPE_MONEY_LITERAL_OVERFLOW` at the line |
| `LET a AS Float = 1.0 + 1e999` | builds; run-time `7-705-0015` "overflowed to infinity" | `TYPE_FLOAT_LITERAL_OVERFLOW` at the line |
| `LET b AS Boolean = 1F < 4294967296F` | the unlocated lowering error | `TYPE_FIXED_LITERAL_OVERFLOW` |

The first row is the dangerous one. The literal is silently wrapped to `i64::MIN` and the
program computes with that value. The same happens inside a TESTING case
(`LET a AS Fixed = 1F / 4294967296F` in a TCASE gives the unlocated lowering error under
`mfb test`), which is how this was found.

**Correct behavior:** a numeric literal is range-checked against the type it takes in
every position, operator operands included. Each row above reports its
`TYPE_*_LITERAL_OVERFLOW` rule, located at the line (`mfb spec language lexical-structure`
§2.1: "`1e400`, which parses to a non-finite f64, is TYPE_FLOAT_LITERAL_OVERFLOW").

References:

- `mfb spec language lexical-structure` §2.1 (literal range rules), `mfb spec language
  types` §4.1/§4.12 (Integer, Fixed and Money ranges).
- bug-1891 (open): the same missing check for a literal passed **directly to an
  overloaded built-in** (`toString(9223372036854775808)`). This bug is the
  operator-operand position, a different branch of the same checker. A fix for one
  will not cover the other unless the check moves to the value walk (see Fix Design).
- bug-1890 (open): decimal literals above `u64::MAX` are not lexer errors. That is a
  separate lexer bug. The rows above are all below `u64::MAX`.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q`), macOS aarch64.

```basic
IMPORT io
FUNC main() AS Nothing
  LET a AS Integer = 1 + 9223372036854775808
  io::print(toString(a))
END FUNC
```

```
$ mfb build -q . && ./build/fx.out
Wrote executable to ./build/fx.out
-9223372036854775807
```

Replace line 3 with each other row of the table to reproduce it. The Fixed and Money rows
print only the single unlocated `error:` line and exit 1.

Contrast (correct today):

- `LET a AS Integer = 9223372036854775808` → `TYPE_INTEGER_LITERAL_OVERFLOW`.
- `LET a AS Fixed = 4294967296F` → `./src/main.mfb:3 error[2-203-0017
  TYPE_FIXED_LITERAL_OVERFLOW]`.
- `LET a AS Byte = 1b + 300b` → `TYPE_BYTE_LITERAL_OVERFLOW` at line 3. A Byte literal is
  judged by its own type wherever it appears (`check_value_depth`), so the operand
  position works for Byte only.

## Root Cause

`src/ir/verify/values.rs:check_literal_range` matches only a top-level
`IrValue::Const` (or a negated one) in the slot. It is called with the slot's whole
value, so for `Binary { lhs: Const 1, rhs: Const 9223372036854775808 }` it falls into
`_ => {}`. The recursive value walk `src/ir/verify/values.rs:check_value_depth` judges
`Const { type_: Byte }` by range, `Const { type_: Fixed }` only for **exactness**
(`check_fixed_literal_exact`), and `Const { type_: Money }` only for **precision**
(`check_money_literal_precision`). Integer and Float constants get no check at all. The
out-of-range text therefore reaches lowering. `src/numeric.rs` (`"Fixed constant …
is out of range"`, `"Money constant … is out of range"`) rejects Fixed/Money there
without a location. The Integer text is parsed with wrapping somewhere in lowering or
const-folding (guess: an `i64` parse of the digit string that saturates or wraps, as
bug-1891 saw for `toString(-9223372036854775809)`).

## Goal

- Every row of the table reports its literal-overflow rule at line 3 and builds nothing.
- The contrast cases are unchanged, and `-9223372036854775808` as an operand (the
  Integer minimum) is still accepted.

### Non-goals (must NOT change)

- Run-time overflow semantics of in-range operands (`9223372036854775807 + 1` stays a
  run-time `ErrOverflow`).
- `TYPE_FIXED_LITERAL_INEXACT` / Money precision diagnostics.

## Blast Radius

- `src/ir/verify/values.rs:check_value_depth` `Const` arms — fixed here (add the range
  check for Integer/Fixed/Money/Float constants, keyed on the constant's own type).
- `check_negated_const_literal` — the negated operand (`0 - -9223372036854775809`,
  `1 + -9223372036854775808`) must use the same rule; audit.
- bug-1891's built-in-argument position — would also be covered if the check runs in
  the value walk. Coordinate.

## Fix Design

Judge every numeric `Const` by its own type in the value walk, as the Byte arm already
does, with a negation-aware wrapper for `Unary(Negate, Const)` so `-9223372036854775808`
stays legal. Keep `check_literal_range`'s contextual check for the untyped-literal-into-
typed-slot case. Suppress the follow-up check when the literal errored (the bug-342 A10
pattern) so one literal makes one diagnostic.

## Validation Plan

- Regression golden named above.
- Doc sync: none. The spec already states the rules.

## Stopped for an owner choice (bug-staging-51, agent B, with bug-1891)

The Cause note's fix (one literal-range rule run by `check_value_depth` on EVERY `Const` in
its own type, with the negation context; the slot check keeps only cross-type cases) was
built and works for every row of this doc and of bug-1891 (fixture
`tests/syntax/lexical/literal-operand-range-invalid`: ten rows, one located diagnostic each,
`1 + -9223372036854775808` legal). It was NOT landed, because it rejects one constant the
compiler itself writes into the IR:

- `default_argument_padding` (`src/ir/lower/expression.rs`) pads an omitted `timeoutMs` with
  `IrValue::Const { Integer, TIMEOUT_UNBOUNDED_SENTINEL }`, and
  `src/codegen/error/constants/error_constants.rs:TIMEOUT_UNBOUNDED_SENTINEL` is
  `"9223372036854775808"`, the i64::MIN bit pattern spelled unsigned for the u64 immediate
  encoder. Every `io::readLine()`, `thread::receive(ch)`, `tcp::read(s)`, … without a
  timeout then reports `TYPE_INTEGER_LITERAL_OVERFLOW` at the call. Measured: test-fast's
  unit step failed 61 tests; every out-of-range literal in their output is that one
  (`grep -o 'literal \`[^\`]*\` is outside' tests.log | sort | uniq -c` → 50 ×
  `9223372036854775808`, nothing else).
- The fix that fits the rule re-spells the padded value as the signed IR value
  `-9223372036854775808` (a second constant beside the immediate spelling, which the
  `abi::move_immediate` sites keep). Native code is unchanged
  (`type_utils.rs:native_immediate_value` maps a negative Integer Const to the same u64
  pattern), but it changes the IR form: 60 `.ir` goldens and 2 native goldens carry the
  sentinel (`grep -rln 9223372036854775808 tests --include='*.ir' | wc -l` → 60;
  `--include='*.mfp' --include='*.nir' --include='*.nplan' --include='*.mir'` → 2), the
  `.mfp` bytes of every package that pads a timeout, and a package built before the change
  would fail verification on decode with `TYPE_INTEGER_LITERAL_OVERFLOW` until rebuilt.
- Owner question: accept that re-spelling (and the package-rebuild consequence), or keep
  the unsigned sentinel and decide another way for the verifier to know it.

Work preserved (not in the tree): `/tmp/bs51b-1687-1891-wip.patch` (values.rs rule,
fixed_literal.rs comment, unit test, spec §4.12 + money citations, fixture),
`/tmp/bs51b-1687-doc-with-resolution.md` (the resolution write-up incl. the expected golden
move `tests/syntax/types/literal-range-field-and-match-invalid` line-18 reorder), the
fixture at `/tmp/bs51b-literal-operand-range-invalid-fixture`, and bug-1891's fixture source
`/tmp/bs51b-1891-fixture-main.mfb`.
