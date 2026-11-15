# bug-1961: a lambda nested inside a `collections::forEach` action captures an outer `MUT` by value — an escaping one is not rejected, and a nested forEach action's writes are silently lost

> **Cause (coordinator, phase 27; hypothesis to CONFIRM first).** Rule: TYPE_LAMBDA_CAPTURE_UNSUPPORTED: a lambda may not capture an outer `MUT` (only a direct `collections::forEach` action may, by reference).
> Place: `src/ir/verify/compat.rs:check_closure_captures` inspects only `IrValue::Local`/`LocalRef` captures and `continue`s on the rest; inside the action the outer `MUT` is an environment slot of the outer closure, so the inner closure's capture of it is skipped.
> Fix: confirm by dumping the inner `Closure`'s capture list for the repro; then resolve an environment-slot capture back to the binding it came from and apply the same rule to it. The direct forEach action's by-reference capture and capture of an outer `LET` stay legal.
> Deletes: nothing.

Last updated: 2026-11-14
Effort: small (<1h)
Severity: HIGH
Class: Correctness (invalid program accepted; nested forEach writes to a MUT silently lost)

Status: Fixed (bug-staging-47)
Regression Test: tests/syntax/functions/lambda-nested-in-foreach-captures-mut-invalid (both repro lambdas: TYPE_LAMBDA_CAPTURE_UNSUPPORTED for `m`, lines 13 and 15) and tests/rt-behavior/collections/foreach-nested-action-mut-rt (nested action `28`, direct action `3`, outer LET inside an action `8`/`9`, nested append over `acc` `8`)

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

## Fix

**Hypothesis measured, and corrected.** The inner `Closure`'s capture list for the repro
(`mfb build -ir`, base compiler) is `[{ "kind": "local", "name": "m" }, { "kind": "local",
"name": "x" }]` — a plain `Local`, not an environment-slot value, so
`check_closure_captures` does NOT skip it at its `_ => continue`. The environment slot is
one step back: in the action's body `m` is bound by `bind mutable:true m = capture[1]
byRef`, and `check_ops` deliberately left a mutable capture bind OUT of `muts`
(bug-877's "would report that same capture twice"). `muts.get("m")` was therefore `None`
→ not mutable → no diagnostic. Same rule, same place one level back: the environment-slot
binding is now entered with its origin binding's mutability (the bind's `mutable` is the
origin's since bug-877), so the inner by-value `Local(m)` capture is the ordinary
TYPE_LAMBDA_CAPTURE_UNSUPPORTED. The "twice" never happens: a by-value MUT capture is
already rejected at its own lambda, and a by-ref one (the forEach action) is legal, so
the only new report is the inner lambda's own capture.

- `src/ir/verify/ops.rs:check_ops` (`Bind` arm): `muts.insert(name, mutable)` for every
  bind, capture binds included.

**Second symptom (nested forEach action loses its writes, then double frees).** Not the
same mechanism. Each nested lambda IS a direct forEach action (legal by-ref), and the
inner closure's env value is `LocalRef(m)` of the outer action's `m` — itself a reference
local (its slot holds the pointer to `main`'s slot). Codegen's `LocalRef` took the
address of that reference slot, so the inner action wrote its sum over the outer
action's pointer instead of through it (`m` stayed 5; with a `List` the overwritten
reference was freed twice: `double_free_skips 2`, `live_bytes 160`). Rule: a reference to
a reference local is the reference it holds (resolved to the origin binding).

- `src/codegen/engine/value/builder_values/lower_inner.rs:lower_value_inner`
  (`NirValue::LocalRef`): a `by_ref` local loads its slot (the origin address) instead
  of taking the slot's address. Every target (the `abi::` ops are arch-neutral).

Runs:

- RED (base compiler): the invalid fixture built and printed `6`/`7`; the rt fixture
  printed `nested 5`. `--debug -O0` probe `/tmp/bs47b/p1961d` (nested append over `acc`):
  `acc 2`, `double_free_skips 2`, `live_bytes 160`.
- GREEN: the invalid fixture gives two TYPE_LAMBDA_CAPTURE_UNSUPPORTED (lines 13, 15);
  the rt fixture prints `nested 28`, `direct 3`, `let 8`, `let 9`, `acc 8`; the probe
  prints `acc 8` = `1 2 11 12 21 22 31 32`, `double_free_skips 0`, `live_bytes 0`.
- Every project whose source calls `forEach(` (15 with a project.json), `mfb build
  -ncode -ir`, before vs after this bug: log, exit, IR and ncode identical for 13
  (incl. tests/byte-identity/collections); only the two new fixtures differ. No other
  source nests a lambda in a forEach action (`grep -rnE
  'forEach\(.*LAMBDA.*(forEach|LAMBDA)'` over tests, examples, packages, repository,
  benchmark, src: no other hit).
- `bash scripts/test-fast.sh --accept lambda-nested-in-foreach-captures-mut-invalid --accept
  foreach-nested-action-mut-rt`: ok (accept: 2 fixtures). The man example (nested forEach
  over `[[1, 2], [3]]`) builds and prints `6`.

Goldens expected to move: none existing (the sweep above); the two new fixtures' goldens
are created here.
