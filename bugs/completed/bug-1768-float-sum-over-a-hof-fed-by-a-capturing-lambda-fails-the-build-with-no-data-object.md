# bug-1768: a HOF result whose lambda captures anything is untyped by the module-analysis census, so `RETURN collections::sum(collections::transform(xs, LAMBDA(x AS Float) -> y))`, `1.0F + get(transform(…), 0)`, `2.0m * get(…)` and `-get(…)` fail the `-O0` build unlocated ("string literal '…' has no data object while lowering return")

> **Cause (coordinator, phase 43).** `static_nir_value_type` (`src/codegen/engine/types/type_utils.rs`) answers `None` for `NirValue::Closure`, so a HOF whose lambda captures is untyped and the Float-error census (`value_may_emit_float_arithmetic_error`) never sees `sum`/Fixed-Float/Money promotions over it. Fix: type a `Closure` as the function it is (or type the HOF result from the closure's declared result), so the census matches what lowering emits; no per-builtin special case.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; unlocated internal codegen error; `-O0` and `-O1` disagree)

Status: Fixed (bug-staging-62, agent A)
Regression Test: `tests/runtime/rt_capturing_lambda_hof_census.rs` (`cargo test --release --test rt_capturing_lambda_hof_census`: nine rows, one per consumer in the contrast table: `sum` over a capturing `transform` and `filter`, Fixed + Float, Money * Float, Fixed > Float, unary minus, `MOD`, `^`, `DIV`; each builds at `-O0`..`-O3` and must print what the same expression prints with the HOF result first bound to an annotated local) and the unit test `a_hof_over_a_capturing_lambda_types_like_one_over_a_plain_lambda` (`src/codegen/engine/tests/type_oracle.rs`)
Found by: bug hunt 2026-11-11 (f6)

The Float-error-message pre-pass decides whether a module needs the
`ErrFloatOverflow` message literal ("Floating-point arithmetic overflowed to
infinity.") by typing every value statically. `collections::sum` is recognised as a
raise site only when its argument types as `List OF Float`. When that argument is a
`collections::transform`/`filter` call whose lambda **captures** a local or parameter,
the lambda lowers to a `NirValue::Closure`, which the static typer answers `None` for;
the HOF's result is then untyped, `sum` is not recognised, and the literal is never
registered. If nothing else in the module registers it (no Float operator, no
`math::` call, no Float binding of the result), native lowering later emits the
`sum`/return overflow check and fails with an unlocated internal error. The
same program builds and runs at `-O1`/`-O3` (the optimizer rewrites the shape), so
the result also differs by `-O` level.

The same untyped HOF result breaks every census keyed on the Float type, not only `sum`:
`1.0F + get(transform(…, -> y), 0)` (Fixed + Float promotion), `2.0m * get(…)` (Money × Float)
and `1.0F > get(…)` (Fixed-vs-Float comparison) fail for the `ErrInvalidFormat` literal
("Text parse or non-finite numeric representation conversion failed."), `get(…) MOD 2.0` and
`get(…) ^ 2.0` fail for the `ErrFloatDomain` literal, and `-get(…)` / `get(…) DIV 2` fail for
the `ErrFloatOverflow` literal — all measured, all `-O0`, all in a module with no other Float
raise site.

A non-capturing lambda (`-> x`, `-> 1.5`), a lambda body with any Float operator
(`-> x + y`), binding the result (`LET s AS Float = …`) before returning it, a
`List OF Fixed` sum, or any other Float arithmetic anywhere in the module all build.

**The single correct behavior a fix produces:** the program builds at every `-O`
level and `f(2.5)` prints `2.50`; the pre-pass types a `Closure` as the
`FUNC(…) AS R` it is (or the module-analysis walker visits the closure's body), so
`sum` over any HOF result is recognised exactly as the lowering recognises it.

References:

- `mfb man collections sum` — the `List OF Float` overload "uses IEEE-754 double addition,
  and a total that overflows raises ErrFloatOverflow" (that raise is the message consumer).
- `mfb spec tooling cli-reference` (`-O` row): "Every level is behavior-preserving".
- `.ai/compiler.md` runtime completion gate: a literal the lowering emits must be registered
  by the module analysis; "has no data object" is the gate's failure.
- Siblings fixed before: bug-675 (global Float read untyped), bug-762 (untyped call operand),
  bug-363 (record field); open: bug-1965 (walkers skip MATCH `WHEN` guards) — same census,
  different blind spot.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q -O0 .`, macOS aarch64).

```
IMPORT io
IMPORT collections

FUNC f(y AS Float) AS Float
  RETURN collections::sum(collections::transform([1.0], LAMBDA(x AS Float) -> y))
END FUNC

FUNC main() AS Nothing
  io::print(toString(f(2.5)))
END FUNC
```

- Observed at `-O0`:
  ```
  error: native code string literal 'Floating-point arithmetic overflowed to infinity.' has no data object while lowering return
  ```
  (no source location; no executable). Measured on the variant whose `main` only prints
  `"ran"` and never calls `f`: same error — an uncalled function is enough.
- Observed at `-O1` and `-O3`: builds; prints `2.50`.
- Expected: builds at every level and prints `2.50`.

Measured contrast matrix (each a separate project, `-O0`; `FUNC f(...) AS Float RETURN <expr>`
unless noted):

| Shape | Result |
| --- | --- |
| `sum(transform([1.0], LAMBDA(x AS Float) -> y))`, `y` a Float parameter | fails ✗ |
| `sum(transform([1.0], LAMBDA(x AS Float) -> toFloat(n)))`, `n AS Integer` | fails ✗ |
| `sum(filter([1.0], LAMBDA(x AS Float) -> m > 0m))`, `m AS Money` | fails ✗ |
| `sum(transform([1.0], LAMBDA(x AS Float) -> k(x)))`, `k AS FUNC(Float) AS Float` (fuzzer seed 1355) | fails ✗ |
| `toString(sum(transform(..., -> k(x))))` returned as String | fails ✗ |
| `sum(transform([1.0], LAMBDA(x AS Float) -> x))` (no capture) | builds ✓ |
| `sum(transform([1.0], LAMBDA(x AS Float) -> 1.5))` (no capture) | builds ✓ |
| `sum(transform([1.0], LAMBDA(x AS Float) -> x + y))` (Float operator in body) | builds ✓ |
| `LET s AS Float = sum(transform(..., -> y))` then `RETURN s` | builds ✓ |
| `sum(transform([1.0F], LAMBDA(x AS Fixed) -> y))`, Fixed | builds ✓ |
| `sum(collections::sort([1.0]))`, `sum(collections::append([1.0], 2.0))` | builds ✓ |
| `collections::get(transform(..., -> k(x)), 0)` (no `sum`) | builds ✓ |
| `1.0F + get(transform([1.0], LAMBDA(x AS Float) -> y), 0)` (Fixed + Float promotion) | fails ✗ — literal `'Text parse or non-finite numeric representation conversion failed.'` |
| `2.0m * get(transform([1.0], -> y), 0)` (Money × Float scaling) | fails ✗ — same `ErrInvalidFormat` literal |
| `1.0F > get(transform([1.0], -> y), 0)` (Fixed-vs-Float comparison) | fails ✗ — same `ErrInvalidFormat` literal |
| `-get(transform([1.0], -> y), 0)` (unary negate of the untyped Float) | fails ✗ — `ErrFloatOverflow` literal |
| `get(transform([1.0], -> y), 0) MOD 2.0` and `… ^ 2.0` | fails ✗ — `ErrFloatDomain` literal (`'Floating-point operation domain is invalid …'`) |
| `get(transform([1.0], -> y), 0) DIV 2` | fails ✗ — `ErrFloatOverflow` literal |
| `1.0F + get(transform([1], LAMBDA(x AS Integer) -> n), 0)` (Fixed + Integer) | builds ✓ |
| `math::round/floor/abs(get(…))`, `toFixed/toMoney/toInteger(get(…))`, `[get(…)]`, `g(get(…))` | builds ✓ (nominally typed consumers) |
| `toString(get(transform([1.0], -> y), 0))` | builds ✓ |
| `reduce(transform([1.0], -> y), 0.0, LAMBDA(a, b) -> b)` | builds ✓ |

Found by the oracle fuzzer (`/tmp/bughunt/oracle2/gen4.py`, seed 1355; minimized program at
`/tmp/bughunt/oracle2/min/s1355`).

## Root Cause

`src/codegen/engine/analysis/module_analysis/float_errors.rs:module_may_emit_float_numeric_error`
→ `value_may_emit_float_arithmetic_error`: the `Call` arm treats `collections::sum` as a Float
raise site only when `static_nir_value_type(value, …) == Some(Float)` (the bug-754 clause). That
typer, `src/codegen/engine/types/type_utils.rs:static_nir_value_type`, types a call by typing
every argument (`args.iter().map(...).collect::<Option<Vec<_>>>()`) and asking
`builtins::resolve_call_return_type_typed`; its last arm is
`NirValue::UnionWrap { .. } | NirValue::Closure { .. } => None`. A capturing lambda is a
`Closure`, so `transform`'s argument list fails to type, the `.or_else(call_return_type(...))`
fallback has no static nominal for a generic `List OF U`, `sum`'s argument is `None`, and the
module is judged unable to raise a Float error. The lowering
(`src/codegen/string/...` / the `sum` builtin's overflow check) then asks for the literal and
hits the "has no data object" gate. A non-capturing lambda lowers to a `FunctionRef`, which the
typer resolves, hence the contrast rows; a Float operator anywhere registers the literal by the
operator path, hence the `x + y` row; a `LET s AS Float` binding registers it from the bind's
declared type (`ops_may_emit_float_arithmetic_error`'s `Bind` arm). `-O1` builds because the
optimizer's rewrites change the NIR shape before the census (not stepped; measured only).

## Goal

- The repro builds at `-O0`..`-O3` and prints `2.50`; the `filter` twin likewise.

### Non-goals (must NOT change)

- The set of literals registered for modules that genuinely cannot raise (do not regress
  the gate to "always register" — the owner's completion gate exists to keep that honest).
- `sum`'s runtime semantics.

## Blast Radius

- `type_utils.rs:static_nir_value_type` `Closure` arm — fixed by this bug (type the closure
  as its `FUNC` signature; the closure's parameter and return types are on the NIR node or the
  closure body function's signature).
- Every consumer of `static_nir_value_type` that gates a literal or helper by type —
  `float_errors.rs` (this bug), the `ErrInvalidFormat` gate fallback named in the bug-762
  comment — same hazard with any HOF fed a capturing lambda; latent, not observed, in scope
  for the audit.
- `collections::reduce`/`reduceRight`/`sortBy` with a capturing lambda feeding `sum` or a
  Float boundary — same hazard; `reduce` returning Float directly built in the probe
  (`RETURN reduce([1.0], 0.0, LAMBDA(a, x) -> k(x))`) because its return is nominally typed.

## Fix Design

Give `static_nir_value_type` a `Closure` arm that returns `ParameterType::Func(params, ret, false)`
from the closure's signature, so HOF results type as the lowering types them. Rejected
alternative: registering the Float messages unconditionally when any `sum` appears — it
hides the census gap for the next consumer.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add tests/rt-behavior/collections/sum-over-capturing-lambda-hof-rt (repro + `filter` twin);
      confirm `-O0` fails with the message above and `-O1` passes.
- [ ] Grep every `static_nir_value_type` consumer and record which gate each feeds.

Acceptance: the test fails at `-O0` for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Type `NirValue::Closure` in `static_nir_value_type`.

Acceptance: the Phase 1 test passes at every level; contrast rows unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all` (string-pool goldens may gain the literal only for
      modules that now correctly need it).

Acceptance: gates green; golden deltas are exactly the newly-needed literal.
Commit: —

## Validation Plan

- Regression test(s): the rt-behavior test above.
- Runtime proof: the repro prints `2.50` at `-O0`..`-O3`.
- Doc sync: none expected.
- Landing gate: landing tier plus the collections rt-behavior scope.

## Open Decisions

- Whether the "has no data object" gate should report a source location (the function and
  `RETURN` line) instead of a bare `error:` line — recommended yes, as a separate diagnostics
  improvement.

## Summary

Risk is confined to the module-analysis static typer; the fix is one arm. The audit of its
other consumers is where the remaining value is.

## Fix (bug-staging-62)

One arm, as designed: `static_nir_value_type` (`src/codegen/engine/types/type_utils.rs`) now answers a
`NirValue::Closure` with the `type_` it carries, exactly as it does for the `FunctionRef` a non-capturing lambda
lowers to (`lower_expression` builds both from the same `ParameterType::Func(params, returns, false)`). Its two sibling
oracles already did this (`static_type_name_with_types` in `static_names.rs`, `static_eval.rs`), so this was the
one walk out of step. No per-builtin case: `sum`, the Fixed/Money promotions, `-`, `MOD`, `^` and `DIV` are all
recognised through the same call/Binary typing once the HOF's argument list types. RED: all nine rows failed at
`-O0` before the change with the unlocated `string literal '...' has no data object while lowering return`
(measured by `cargo test --release --test rt_capturing_lambda_hof_census -- sum_over_a_capturing_filter`); all nine
pass at `-O0..-O3` after.

Audit of the consumers (non-goal kept: no literal is registered unconditionally): the oracle feeds the Float-error
pre-pass (`value_may_emit_float_arithmetic_error`, `module_may_emit_float_numeric_error`) and the `ErrInvalidFormat`
fallback it names; a local bound to a capturing lambda now also types as its `FUNC`, so a call through it answers the
lambda's declared return, as a call through a `FUNC` parameter already did.

Existing goldens expected to move: none. Measured: the only fixture with a native/NIR golden that contains a
`LAMBDA` is `tests/byte-identity/collections` (`grep -rl --include='*.mfb' LAMBDA tests examples packages`, then
`ls golden | grep -E 'ncode|nplan|nobj|mir'`), and `bash scripts/test-fast.sh --artifact collections` is green with this change.
A program this widens did not build (or already registered the literal elsewhere), so no other golden can move.
No spec topic names the oracle; none changes.
