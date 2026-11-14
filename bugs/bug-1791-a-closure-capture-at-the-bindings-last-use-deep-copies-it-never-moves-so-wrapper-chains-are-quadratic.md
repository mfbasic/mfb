# bug-1791: a lambda capture is always a deep copy, even at the captured binding's last use — a closure over a 1M-element list copies 8 MB per creation, and a `prev = f` / `f = LAMBDA … prev(…)` wrapper chain costs O(depth) per link (quadratic to build)

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: LOW
Class: Other (run-time performance)

Status: Open
Regression Test: (proposed) tests/rt-behavior/memory/closure-capture-last-use-moves-rt — a `--debug` build of repro B below at k < 300 and k < 1200, asserting `perf.mfb_alloc.sum` (or `arena.0.alloc_calls`) grows ≤ ~4.5× for the 4× step and output `7`; plus repro A asserting `arena.0.peak_live_bytes` stays below 2 × the 8 MB list

Found by: bug hunt 2026-11-11 (e8)

`mfb spec language memory-semantics` §14.4: "Closures capture `LET` bindings by value when
the closure is created. Capturing a copyable value copies it into the closure environment
**unless the compiler can move it without changing later validity**." §14.2 says the same
about bindings: "If the value's type is copyable and the binding is not used again, the
compiler may move it." The move is done for bindings: `LET prev = xs` / `xs = …(prev …)`
over a 1M-element list runs in 0.01 s. It is never done for a capture.
`lower_closure_value` puts every capture through `lower_value_owned`, which deep-copies
any aliasing source. That holds even when the lambda is the binding's last use and the
binding dies right after.

Two shapes make this visible:

- A closure over a large value copies it once more than needed every time the closure is
  built. Building is 2× the work of the value itself.
- A wrapper chain (`LET prev = f` then `f = LAMBDA(x) -> prev(x) …`, the usual way to
  stack middleware or decorators on a `MUT` function value) copies the entire previous
  chain into each new link. Each closure's environment holds the previous closure, so
  building N links costs O(N²). The equivalent list chain is linear.

No program can observe the difference (§14.4: "no program can tell a copy from the
original"), so this is purely a performance bug.

**The single correct behavior a fix produces:** a capture of a local `LET` binding that
is not used again after the lambda moves the value into the environment, as a `LET`/`MUT`
initializer already does. The repros below then run in time linear in the iteration
count, close to their list counterparts.

References:

- `mfb spec language memory-semantics` §14.2, §14.4; `mfb spec memory closures`.
- `src/codegen/engine/analysis/last_use.rs` / `handover.rs`: the last-use and handover facts
  the `Bind` path already uses for moves.

## Failing Reproduction

mfb at HEAD f9945411b3, `mfb build -q .` (default -O1), macOS aarch64,
`/usr/bin/time -p ./build/<exe>`.

A. Wrapper chain over a closure that captures a 1M-element list (300 links):

```
IMPORT io
IMPORT collections
FUNC main() AS Nothing
  LET big = collections::repeat([0], 7, 1000000)
  MUT f AS FUNC(Integer) AS Integer = LAMBDA(i AS Integer) -> collections::get(big, i)
  MUT k AS Integer = 0
  MUT t AS Integer = 0
  WHILE k < 300
    LET prev = f
    f = LAMBDA(i AS Integer) -> prev(i)
    k = k + 1
  END WHILE
  io::print(toString(t + f(1)))
END FUNC
```

- Observed: `7`, `real 0.61 user 0.16 sys 0.18`. Each link deep-copies the 8 MB list
  inside `prev`'s environment.
- Expected: `7` in about the time of the contrast cases below (≤ 0.01 s), because `prev`
  is never used after the lambda that captures it.

Contrast cases, with the same program shape and the same 300 iterations:

| Loop body | Time |
| --- | --- |
| `LET prev = f` / `t = t + prev(k)` / `f = prev` (binding copy at last use) | `real 0.01` |
| `t = t + f(k)` (no copy) | `real 0.00` |
| list analogue: `MUT xs = big` … `LET prev = xs` / `xs = collections::set(prev, 0, k)` | `real 0.01` |

So the cost is in the capture alone.

B. Quadratic chain build with small captures (`IIFi(c, a, b)` is a three-line helper FUNC returning `a` when `c` else `b`; the full program is
`/tmp/bughunt/closures/t43.mfb`):

```
  MUT g AS FUNC(Integer) AS Integer = LAMBDA(x AS Integer) -> x
  MUT k AS Integer = 0
  WHILE k < N
    LET kk = k
    LET pg = g
    g = LAMBDA(x AS Integer) -> IIFi(x > 100000, x, pg(x) + 0 * kk)
    k = k + 1
  END WHILE
  io::print(toString(g(7)))
```

| N | `user` |
| --- | --- |
| 1,000 | 0.03 s |
| 2,000 | 0.11 s |
| 4,000 | 0.47 s |

That is ×4 per doubling, so the build is quadratic. The output is `7` at every N, and
`--debug` reports `arena.0.live_bytes 0`, so nothing leaks.

C. One copy too many per creation: 300 iterations of
`LET big = collections::repeat([0], k, 1000000)` / `f = LAMBDA() -> len(big)` take
`user 1.04 s`. The same loop capturing `LET nn = len(big)` takes `user 0.86 s`. The
difference is one 8 MB copy per iteration.

## Root Cause

`src/codegen/engine/value/builder_values/lower_construct.rs:lower_closure_value` lowers
each capture with `self.lower_value_owned(capture)`. The comment there says: "The closure
env outlives the capturing scope, so it must own each captured value independently". The
code never asks whether the captured local is dead after this point.
`src/codegen/engine/value/builder_values/ownership.rs:lower_value_owned` moves only in its
bug-778 inline-TRAP special cases (`unboxed_trap_read_moves`, `trap_delivery_moves`).
Every other aliasing source gets a graph copy. The `Bind` path gets its move from the
last-use / handover analyses (`src/codegen/engine/analysis/last_use.rs`, `handover.rs`),
and those analyses already visit `NirValue::Closure` captures
(`last_use.rs`, the `NirValue::Closure { captures, .. }` arm). The fact the capture
needs therefore exists, but the closure builder does not use it. This is a hypothesis
from reading the code: I have not traced the exact `Bind` move call site.

## Goal

- Repro A runs in ≤ 0.05 s and repro B's `user` time grows ≤ ~2.5× per doubling of N.
  Outputs are unchanged, and `--debug` still reports `arena.0.live_bytes 0`.

### Non-goals (must NOT change)

- A capture of a binding that is used again later, of a parameter (borrowed), of a loop
  variable, of a `MapEntry` (bug-1567), or of anything by-ref (a `forEach` MUT capture)
  must still copy or alias exactly as it does today. Only a provably dead local `LET` may
  move.
- Resource captures (alias, cleanup scope raise, §14.4/§15.6) are out of scope.

## Blast Radius

- `lower_construct.rs:lower_closure_value`: fixed by this bug.
- The same "owned store never consults last use" pattern may exist for record/union
  constructor fields and collection literal elements. Not measured here; check while
  fixing.
