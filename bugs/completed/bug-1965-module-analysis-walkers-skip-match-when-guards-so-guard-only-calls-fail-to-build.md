# bug-1965: the codegen module-analysis walkers never visit a MATCH `WHEN` guard — a Float `^`/`MOD`, `math::sqrt`, `collections::get`, or `io::readLine`/`io::input` that appears only in a guard fails the build unlocated ("string literal … has no data object", "data relocation target '_mfb_rt_stdin_log' …")

> **Cause (coordinator, phase 43).** The module-analysis walkers in `src/codegen/engine/analysis/module_analysis/` (`ops_may_emit_float_arithmetic_error`, `ops_use_call`, `ops_use_type_name`) have `NirOp::Match` arms that visit the scrutinee, value patterns and bodies but never `case.guard` (nor `OneOf` lists). Fix: visit guards and `OneOf` lists in every one of those match arms, ideally through one shared match-children iterator so a fourth walker cannot forget again.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; unlocated internal codegen error)

Status: Fixed (bug-staging-62, agent A)
Regression Test: `tests/runtime/rt_match_guard_only_features.rs` (`cargo test --release --test rt_match_guard_only_features`: nine tests, one per row of the guard table plus three `CASE a, b` list rows; each builds at `-O0` and `-O2` and must report the same error code and message, located at the CASE line, as its `IF`/`LET` twin) and the `visit` unit test `match_case_values_cover_pattern_forms_and_guard`

Found by: bug hunt 2026-11-11 (g4)

A module whose only Float domain-checked operation (Float `^`, Float `MOD`) sits in a
`CASE ... WHEN <guard>` clause does not build. The native lowering emits the
`ErrFloatDomain` (77050012) check for the guard and refers to that error's message string,
but the module's string data pre-pass never registered it, so codegen stops with
`error: native code string literal '...' has no data object while lowering match`, a
diagnostic with no file or line. The same expression in an `IF` condition, a `LET`, or a
MATCH scrutinee builds and runs correctly (and raises 7-705-0012 at run time, as the spec
says for a non-whole exponent).

**The single correct behavior a fix produces:** a guard's Float operations register the
Float error messages exactly as any other expression does, so every program below builds
at every `-O` level and fails at run time with `ErrFloatDomain` located at the guard.

References:

- `./mfb spec language types` — "^ for a Float result requires a whole, non-negative exponent
  and fails with ErrFloatDomain (77050012) otherwise".
- `./mfb spec language pattern-matching` — guards: `CASE Rect(r) WHEN r.w = r.h`.
- Same class as bug-762 / bug-363 / bug-118 (completed): a pre-pass that does not walk a
  position the lowering emits code for.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64; any of
`-O0`, `-O1`, `-O2`).

```
IMPORT io
FUNC main() AS Nothing
  LET n = 3
  LET f = 2.0
  MATCH n
    CASE 3 WHEN f ^ 1.5 > 1.0 : io::print("hello")
    CASE ELSE : io::print("no")
  END MATCH
END FUNC
```

- Observed (exit 1, no file:line):
  ```
  error: native code string literal 'Floating-point operation domain is invalid (negative `sqrt`, non-positive `log`/`log10`, out-of-range `asin`/`acos`, a non-whole or negative `^` exponent, or a `Float MOD 0`). Divide-by-zero is not reported here — `x / 0` produces `±Inf`/`NaN` caught at the observation boundary as `ErrFloatOverflow`/`ErrFloatNaN`.' has no data object while lowering match
  ```
- Expected: builds; at run time the guard raises `Error: 7-705-0012` at `src/main.mfb:6`.

Same failure with the guard `(f MOD 0.0) > 1.0`.

The gap is not Float-specific. With `LET n = 3` / `MATCH n` / `CASE 3 WHEN <guard> : io::print("hello")` /
`CASE ELSE : io::print("no")` (imports `io`, `collections`, `math`):

| `<guard>` | observed (exit 1, unlocated) | same expression as `IF <guard> THEN …` |
| --- | --- | --- |
| `collections::get([1], 5) > 0` | `error: native code string literal 'List or string index/range is outside valid bounds.' has no data object while lowering match` | builds; run reports 7-705-0001 |
| `math::sqrt(-1.0) > 0.0` | `error: native code string literal 'Floating-point arithmetic overflowed to infinity.' has no data object while lowering match` | builds; run reports 7-705-0012 |
| `len(io::readLine()) > 0` | `error: native code data relocation target '_mfb_rt_stdin_log' is not a data object or defined symbol` | builds; run (stdin `/dev/null`) reports 7-702-0003 |
| `len(io::input("p")) > 0` | same `_mfb_rt_stdin_log` relocation error | — |

Guards that do build (their data is registered unconditionally or by a walker that does visit
guards): `toByte(300) > 0b`, `toFloat("x") > 0.0`, `len(strings::left("abc", -1)) > 0`,
`fs::exists("/nope")` (bug-118's string walker), `typeName(n) = "Integer"`,
`toString(n) = "3"`. Programs: `/tmp/bughunt/gfuzz/n/gd.mfb`, `gd2.mfb`, `gi.mfb` variants.

Contrast (build and behave correctly today, same HEAD):

- `IF f ^ 1.5 > 1.0 THEN io::print("hello")` — builds; run reports 7-705-0012 at 4:8.
- `MATCH f ^ 1.5 > 1.0` (scrutinee) — builds; run reports 7-705-0012.
- Integer guards that fail (`f ^ -1 > 1` with `f = 2`, `f * 9223372036854775807 > 1`,
  `toInteger("x") > 1`) — build; those messages are registered unconditionally.

Found by the grammar fuzzer under `/tmp/bughunt/gfuzz/` (seed 439, reduced by hand to the
program above: `/tmp/bughunt/gfuzz/c/a1.mfb`, `/tmp/bughunt/gfuzz/c/a5.mfb`).

## Root Cause

Codegen decides which runtime data a module needs by walking its NIR with per-feature
predicates in `src/codegen/engine/analysis/module_analysis/`. Their `NirOp::Match` arms all
visit the scrutinee, each `NirMatchPattern::Value` pattern and each case body — and never
`case.guard`:

- `float_errors.rs:ops_may_emit_float_arithmetic_error` → `module_may_emit_float_numeric_error`,
  which gates the four Float error messages in
  `src/codegen/memory/data/data_objects/mod.rs` (the `^`/`MOD`/`sqrt` rows);
- `mod.rs:ops_use_call` → `module_uses_call` / `module_uses_any_call`, which gates per-call
  messages (index-out-of-range for `collections::get`) and the stdin log object for
  `io.readLine`/`io.input` (the relocation rows);
- `mod.rs:ops_use_type_name` (same omission; not observed failing, because `typeName` in a
  guard folds to a literal the string walker registers).

(`NirMatchPattern::OneOf` lists are also skipped by these arms.) A feature that is used only in
a guard therefore leaves its predicate false, the data object is not emitted, and the guard's
lowering refers to a symbol that does not exist. The sibling string walker
`data_objects/string_values.rs:collect_string_values_from_ops_with_constants` already walks
the guard (comment cites bug-118), which is why string literals in guards work.

## Goal

- Every program above builds at `-O0..-O3` and behaves as its `IF` twin; failures are located at the guard.

### Non-goals (must NOT change)

- Do not intern the Float messages unconditionally in every module (the predicate exists to
  keep unrelated modules' data sections unchanged; artifact gates pin that).

## Blast Radius

- `float_errors.rs:ops_may_emit_float_arithmetic_error`, `mod.rs:ops_use_call`,
  `mod.rs:ops_use_type_name` `NirOp::Match` arms — guard and `OneOf` — fixed by this bug.
- Every other `NirOp::Match` arm in `src/codegen/engine/analysis/` (e.g. `ops_bind_type_in`,
  `ops_may_record_cleanup_failure`) should be audited for the same omission; one shared NIR
  visitor would remove the class.

## Fix (bug-staging-62)

The omission was in how each walker spelled a case's expressions, so the rule now lives in one place:
`NirMatchCase::values` / `values_mut` (`src/target/shared/nir/mod.rs`) iterate the pattern's value or every
`OneOf` entry, then the guard, with an exhaustive match. Every `Match` arm of the module-analysis walkers takes
its expressions from it: `ops_use_call`, `ops_use_type_name`, `ops_may_emit_float_arithmetic_error`
and `ops_use_unicode_runtime_tables` (that one skipped only `OneOf`), and so do the shared traversal seam
(`walk_op`, `walk_ops_values_mut`, whose private pattern helper is gone) and two arms that already walked both
(`collect_string_values_from_ops_with_constants`, the `view_shape` visitor; same visiting order, so data order is
unchanged). The three bodies-only arms (`op_requires_empty_string_constant`, `ops_bind_type_in`,
`ops_may_record_cleanup_failure`) evaluate no value and stay as they are. RED: all nine rows failed to build before
the change (`string literal ... has no data object` / `_mfb_rt_stdin_log` relocation); all pass after.

Existing goldens expected to move: none. A guard or list entry that needs this data did not build before, so no
building program can change, and the predicates only widen for programs whose feature sits solely there. Measured:
`grep -rlE --include='*.mfb' 'WHEN.*typeName|CASE.*typeName' tests examples` finds nothing; the only fixtures with a
native golden that have a `WHEN` guard or a `CASE a, b` list are `tests/rt-behavior/control-flow/match-jump-table`
and `match-sparse-switch`, whose guards and lists hold no feature (`n > 0`, integer literals).

Audit of the other hand-written `Match` arms (not fixed here, not shown wrong): `src/optimizer/opt1/globals.rs:substitute_op`
skips the pattern values (a global read in a `CASE` pattern stays a `Global` read: a missed fold, still correct), and
`promotion_analysis.rs:scan_loop_locals` scans the guard but not the pattern values; a `CASE total` read inside a
nested `FOR` gave the right answer at `-O0..-O2` in the one shape tried, so no failing program is known.
Spec: `architecture native-ir` (Traversal seam).
