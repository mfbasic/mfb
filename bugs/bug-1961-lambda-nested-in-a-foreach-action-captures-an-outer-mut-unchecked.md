# bug-1961: a lambda nested inside a `collections::forEach` action captures an outer `MUT` by value — an escaping one is not rejected, and a nested forEach action's writes are silently lost

> **Cause (coordinator, phase 27; hypothesis to CONFIRM first).** Rule: TYPE_LAMBDA_CAPTURE_UNSUPPORTED: a lambda may not capture an outer `MUT` (only a direct `collections::forEach` action may, by reference).
> Place: `src/ir/verify/compat.rs:check_closure_captures` inspects only `IrValue::Local`/`LocalRef` captures and `continue`s on the rest; inside the action the outer `MUT` is an environment slot of the outer closure, so the inner closure's capture of it is skipped.
> Fix: confirm by dumping the inner `Closure`'s capture list for the repro; then resolve an environment-slot capture back to the binding it came from and apply the same rule to it. The direct forEach action's by-reference capture and capture of an outer `LET` stay legal.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: HIGH
Class: Correctness (invalid program accepted; nested forEach writes to a MUT silently lost)

Status: Open
Regression Test: tests/syntax/lambda-capture/nested-lambda-in-foreach-captures-mut (expects TYPE_LAMBDA_CAPTURE_UNSUPPORTED at the inner lambda)

Found by: bug hunt 2026-11-11 (Y)

`mfb spec language functions` §6: "Capturing MUT is a compile error
(TYPE_LAMBDA_CAPTURE_UNSUPPORTED) because an ordinary closure would observe a frozen
copy, never the live cell. ... The one exception ... is a lambda passed directly into a
compiler-proven non-escaping callback position — the collections::forEach action
argument". `mfb spec language memory-semantics` §14.8 lists "Capturing MUT bindings
outside the direct collections::forEach callback exception" as a required diagnostic.

A lambda written *inside* the forEach action's body is not the direct action. It is
an ordinary (escaping) closure, yet it may name the outer `MUT` and the program
builds. It then shows exactly the hazard the rule exists to prevent: the closure holds
the value the `MUT` had when the inner lambda was created, and later writes to the
`MUT` are invisible to it.

**The single correct behavior a fix produces:** the inner lambda's capture of `m` is
`TYPE_LAMBDA_CAPTURE_UNSUPPORTED` ("Lambda captures mutable local `m`; mutable captures
are invalid."), the same diagnostic the same lambda gets when it is written outside the
forEach action.

References:

- `mfb spec language functions` §6 (closures; the forEach exception).
- `mfb spec language memory-semantics` §14.4, §14.8.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
IMPORT collections
FUNC main() AS Nothing
  MUT m = 5
  MUT fs AS List OF FUNC() AS Integer = []
  collections::forEach([1, 2], LAMBDA(x AS Integer) -> fs = collections::append(fs, LAMBDA() -> m + x))
  m = 100
  FOR EACH f IN fs
    io::print(toString(f()))
  NEXT
END FUNC
```

- Observed: builds; prints `6` and `7` (the frozen `m = 5`).
- Expected: compile error `TYPE_LAMBDA_CAPTURE_UNSUPPORTED` at line 6 for `m`.

Also accepted: `collections::forEach([1, 2], LAMBDA(x AS Integer) -> m = m + collections::reduce([x], 0, LAMBDA(a AS Integer, b AS Integer) -> a + b + m))`
(the `reduce` callback captures `m`; prints `24`).

Contrast (correctly rejected): `LET r = collections::transform([1, 2], LAMBDA(x AS Integer) -> x + m)`
→ `error[2-203-0019 TYPE_LAMBDA_CAPTURE_UNSUPPORTED] ... Lambda captures mutable local `m``; and
`LET f = LAMBDA() -> m` (same).

## Root Cause

Hypothesis (likely): `src/ir/verify/compat.rs:check_closure_captures` inspects only
captures shaped `IrValue::Local` / `IrValue::LocalRef` and `continue`s on everything
else. Inside the forEach action, `m` is not a local of the lambda body but a slot of
the outer closure's environment (the by-reference `LocalRef` the exception granted), so
the inner closure's capture of it reaches the checker as an environment-slot value
(`IrValue::Capture`-like) and is skipped. The front end then copies the current value
into the inner closure (by value), producing the frozen snapshot. To confirm: dump the
inner `Closure`'s capture list for the repro.

## Goal

- The repro is rejected with `TYPE_LAMBDA_CAPTURE_UNSUPPORTED` naming `m`, at line 6.

### Non-goals (must NOT change)

- The direct forEach action's by-reference capture (`collections::forEach(xs, LAMBDA(x AS Integer) -> m = m + x)`) stays legal.
- Capturing an outer `LET` from inside the action stays legal.

## Blast Radius

- Second symptom, same mechanism, silent wrong result: a forEach action nested
  directly inside another forEach action (each lambda is itself a direct forEach
  action, so the by-reference exception applies to both) loses every write:

  ```
  IMPORT io
  IMPORT collections
  FUNC main() AS Nothing
    MUT m = 5
    collections::forEach([1, 2], LAMBDA(x AS Integer) -> collections::forEach([x, 10], LAMBDA(y AS Integer) -> m = m + y))
    io::print(toString(m))
  END FUNC
  ```

  Observed: `5`. Expected: `28` (5 + 1 + 10 + 2 + 10). The inner action writes into
  its own copy of `m`, not into the outer cell. Contrast: the single-level
  `collections::forEach([1, 2], LAMBDA(x AS Integer) -> k = k + x)` from `k = 0`
  prints `3` (correct). Either the nested by-reference capture must reach the
  live cell (preferred: each lambda is a direct action) or it must be rejected;
  silently dropping the writes is not an option.
- `src/ir/verify/compat.rs:check_closure_captures` — the checker that skips the
  environment-slot capture; fixed by this bug.
- Front-end capture lowering for a lambda nested in a closure body (`captured_locals`
  / `LocalRef` decision) — fixed by this bug.

## Additional symptom (bug hunt 2026-11-12, agent f4)

The nested-forEach capture also double frees:
`collections::forEach(acc, LAMBDA(v) -> collections::forEach(acc, LAMBDA(w) -> acc = collections::append(acc, …)))`
reports `arena.0.double_free_skips 2` and `live_bytes 160` under `--debug` (one double free per outer
iteration; same at -O0). Repro probes: `/tmp/bughunt/alias2/`.
