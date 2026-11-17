# bug-1721: every `general` predicate (`isPositive`, `isNegative`, `isZero`, `isEven`, `isOdd`, `isEmpty`, `isNotEmpty`, `isNumeric`) under an inline `TRAP` fails the build with "native runtime call '<name>' has no return type"

> **Cause (coordinator, phase 37).** `lower_call_result_value` has no arm for the eight predicates (`isEven/isOdd/isPositive/isNegative/isZero/isEmpty/isNotEmpty/isNumeric`) that `lower_call` dispatches inline, so they reach the generic helper route with no return type. Same rule as 1565: the raw path mirrors `lower_call`'s dispatch (add the arms, deliver the `Ok` tag as `lower_inline_infallible_raw` does).

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; internal error with no location reaches the user)

Status: Fixed (2026-11-16)
Regression Test: tests/rt-behavior/trap/inline-trap-general-predicates-rt (every predicate over every argument type it accepts, nested under `NOT`, and in a `FOR EACH` body)

Found by: bug hunt 2026-11-11 (L)

`mfb spec language error-model` §8 rule 11 says an inline `TRAP` "is legal on **any**
well-typed expression ... so whether a program compiles never depends on how precisely
fallibility is inferred", and that trapping a provably infallible built-in only draws the
advisory `TYPE_INLINE_TRAP_DEAD_HANDLER` while "the program still compiles and runs,
returning the call's value". Every `general` predicate breaks this: the front end emits the
advisory warning and then native lowering aborts with an unlocated internal error. `len`
and `typeName`, the other always-in-scope infallible builtins, compile and run under the
same `TRAP` (measured below), so the predicates are the odd ones out.

**The single correct behavior a fix produces:** `LET p = isPositive(k) TRAP(e) RECOVER
FALSE END TRAP` builds (with the dead-handler advisory), and `p` holds the predicate's
value.

References:

- `mfb spec language error-model` §8 rule 11 (quoted above; `[[src/ir/lower/inline_trap.rs:lower_inline_trap]]`).
- `mfb man general isPositive`: "`isPositive` never fails and changes nothing."
- Same message family, different route: bugs/bug-1565-inline-trap-on-top-level-function-value-call-internal-error.md
  ("native raw result call 'g' has no return type" for a FUNC-value call).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q -O<n> .`, macOS aarch64;
same at `-O0`..`-O3` and with `--target linux-x86_64`, `linux-riscv64`, `windows-x86_64`):

```
IMPORT io
FUNC fi(x AS Integer) AS Integer
  RETURN x + 0
END FUNC
FUNC main() AS Nothing
  LET k = fi(3)
  LET p = isPositive(k) TRAP(e)
    RECOVER FALSE
  END TRAP
  io::print(toString(p))
END FUNC
```

- Observed (after the `TYPE_INLINE_TRAP_DEAD_HANDLER` advisory; no executable written):
  `error: native runtime call 'isPositive' has no return type while lowering bind $trap_res0 AS #Result OF Boolean`
- Expected: builds; prints `TRUE`.

Measured matrix, same shape with `LET p AS <T> = <expr> TRAP(e) RECOVER <default> END TRAP`
(`z` a Float from a call, `fx` a Fixed, `s` a String, `k` an Integer):

| expression | result |
| --- | --- |
| `isPositive(z)`, `isPositive(k)`, `isPositive(fx)`, `isNegative(z)`, `isNegative(k)`, `isZero(k)`, `isZero(z)` | fails ✗ (`'isPositive'`/`'isNegative'`/`'isZero'` has no return type) |
| `isEven(k)`, `isOdd(k)` | fails ✗ |
| `isEmpty(s)`, `isNotEmpty(s)`, `isEmpty([k])`, `isEmpty(Set OF Integer { k })` | fails ✗ |
| `isNumeric(s)` | fails ✗ |
| `len(s)` | works ✓ (prints `1`) |
| `typeName(k)` | works ✓ (prints `Integer`) |
| `isPositive(z)` with no `TRAP`; `NOT isPositive(k)` with no `TRAP` | works ✓ |

The predicate need not be the trapped expression's root: `LET b = NOT isPositive(k) TRAP(e) …`
and `acc = … TRAP` inside `FOR EACH` fail the same way (sweep positions `nest`, `self`, `loop`).

## Root Cause

`src/codegen/engine/value/builder_values/lower_call.rs:lower_call` dispatches the
predicates to their inline emitters before anything else (`lower_integer_parity_predicate`
for `isEven`/`isOdd`, `lower_numeric_filter_predicate` for `isPositive`/`isNegative`/`isZero`,
`lower_empty_filter_predicate` for `isEmpty`/`isNotEmpty`), so an untrapped call never
reaches the generic machinery. The inline-`TRAP` desugar wraps the call in
`IrValue::CallResult`, which lowers through
`lower_call.rs:lower_call_result_value` instead — and that function has **no** predicate
arm: it tries `lower_inline_conversion_raw`, `inline_builtin_raw_supported`,
`inline_builtin_is_infallible` (the predicates are not in that proven-total set), then
`runtime::helper_for_call(target)` matches and routes into
`inline_calls.rs:lower_runtime_helper_call_copied`, whose return-type resolver
(`builtins::call_return_type` / `alias_call_return_type` / `runtime::spec_for_call`)
knows nothing about a bare `isPositive` and errs with "native runtime call '{target}' has
no return type". `len`/`typeName` are immune because they are in the
`inline_builtin_is_infallible` set and take the `lower_inline_infallible_raw` arm.
(`isNumeric` has its own fast-path arm in `lower_call` — `target == "isNumeric"` — and is
likewise missing from `lower_call_result_value`.) `src/target/shared/runtime/usage.rs`
lists `isEmpty`/`isPositive`/`isNumeric`/… among the names a runtime-helper route accepts,
which is why `helper_for_call` claims them on the raw path.

## Goal

- Every row of the matrix above builds and prints the predicate's value.

### Non-goals (must NOT change)

- Do not make the predicates "fallible" to dodge the raw path; they are total and the
  advisory warning is correct.
- Do not touch `lower_call`'s untrapped dispatch.

## Blast Radius

- `lower_call.rs:lower_call_result_value` — fixed by this bug (add the same predicate
  dispatch `lower_call` has, finishing with the `Ok`-tag delivery `lower_inline_infallible_raw`
  uses, or add the eight predicates to the proven-total set so the existing infallible arm
  takes them).
- `lower_call.rs:lower_call` — unaffected (already dispatches).
- bug-1565's FUNC-value route — separate resolver (`"native raw result call"`), separate fix.

## Fix Design

Mirror `lower_call`'s three predicate arms at the top of `lower_call_result_value`
(after the FUNC-value branch), wrapping each result the way `lower_inline_infallible_raw`
wraps an infallible member's value (`RESULT_VALUE_REGISTER` + `RESULT_OK_TAG`, or the
unboxed-trap finish when `unboxed_trap_active` is set — see `.ai/codegen-invariants.md`,
"A `$trap_resN` temp is usually not a heap `Result`"). Rejected alternative: registering
the predicates as runtime helpers with return types — they are inline emitters, not
helpers.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the rt fixture with one trapped call per predicate and argument type; confirm it
      fails with the message above.

Acceptance: fixture fails for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Add the predicate dispatch to `lower_call_result_value`.

Acceptance: fixture passes at every `-O` level and target; `len`/`typeName` rows unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

Acceptance: gates green.
Commit: —

## Validation Plan

- Regression test: the fixture above.
- Runtime proof: the repro prints `TRUE`.
- Doc sync: none expected (the spec already promises this).
- Landing gate: the rt-behavior suite plus the artifact gate.

## Open Decisions

- None.

## Summary

A missing dispatch arm on the inline-`TRAP` (`CallResult`) lowering route; the untrapped
route is untouched.

## Resolution (bug-staging-56)

The eight predicates' inline dispatch moved from `lower_call_value` into one helper,
`try_inline_general_predicate`, that both the plain call and `lower_call_result_value` consult. The
trapped route delivers the value through `finish_infallible_raw` (the tail `lower_inline_infallible_raw`
already used): `Ok` tag, `materialize_current_result`, unboxed-trap handling included. The proven-total
census was not widened (see bug-2260: the predicates draw no dead-handler advisory; the report's
claim that they do was wrong, measured with `grep -c DEAD_HANDLER` on the fixture's build.log).

Goldens expected to move: none (the plain-call dispatch order is unchanged; the trapped route was a
build failure).
