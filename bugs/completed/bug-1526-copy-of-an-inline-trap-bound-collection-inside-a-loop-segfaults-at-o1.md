# bug-1526: `MUT w = v` inside a loop, where `v` is a String/collection bound by an inline `TRAP`, segfaults on the second iteration at `-O1` (the default level) — the trap delivery slot is MOVED once per iteration

> **Cause (coordinator, phase 27; measured by the doc).** Rule: bug-778's move of a `$trap_valN` block is valid only when the single read executes at most once per store (the read's last-use is a real last use).
> Place: `src/codegen/engine/function/trap_analysis.rs:trap_delivery_moves`: the census counts syntactic reads (`reads.get(name) == Some(&1)`) and never asks whether that read sits inside a loop that does not contain the store; at -O1 placefwd forwards `LET v = $trap_valN` into the loop, so iteration 2 moves from the emptied slot.
> Fix: a read inside a loop the store is outside of is not a last use: the delivery copies (the existing non-move path) instead of moving. Use the loop nesting the function analysis already has; do not special-case placefwd or -O levels. The same-scope bug-778 move keeps its saved allocation (doc non-goal).
> Deletes: nothing.

Last updated: 2026-11-14
Effort: medium (1h–2h)
Severity: HIGH
Class: Memory-safety (use-after-move / double free; SIGSEGV in a program that is correct at -O0)

Status: Fixed (bug-staging-46, phase 27)
Regression Test: tests/runtime/rt_inline_trap_success_alloc.rs:a_trap_bound_value_copied_inside_a_loop_is_copied_every_iteration (seven programs: the repro `List`, `String` in a `WHILE` (h8), `Map` in a `FOR EACH` (h3/t8), record (t6), the assignment form `b = a` (a6), the inner-loop copy (t5), the closure capture (t9); each at `-O0`..`-O3` under `--debug`, output equal to `-O0`, `live_bytes` 0 and `double_free_skips` 0)

Found by: bug hunt 2026-11-11 (b5) — oracle fuzzer `/tmp/bughunt/oracle/gen2.py`, seed 323, minimized

A value-semantic local (`String`, `List`, `Set`, `Map`) bound by a `LET … TRAP(e) … RECOVER … END TRAP`
and then copied into a fresh `MUT` (or, after forwarding, any binding) inside a loop body is read correctly
on the first iteration and the process dies with SIGSEGV on the second. The same program prints the
right value three times at `-O0`. `-O1` is `mfb build`'s default level (`src/optimizer/mod.rs:OptLevel::default`
is `OptLevel(1)`), so this hits an unflagged build. The success path triggers it as well as the `RECOVER`
path (the call below does not fail).

**The single correct behavior a fix produces:** the loop prints the bound value on every iteration; a
copy of a trap-bound binding inside a loop is an ordinary deep copy (or a sound alias), never a move of
the delivery slot.

References:

- `mfb spec language error-model` §8.4 — the inline handler "RECOVER a value (bound into the binding, then
  continue at the statement after END TRAP)"; the binding is an ordinary `LET` from there on.
- `mfb man variable` — "A record is a value like any other, so it is copied on assignment"; `LET`/`MUT`
  copies of a collection are independent values.
- `src/codegen/engine/function/function_lowering/trap_analysis.rs:trap_delivery_moves` (bug-778 doc
  comment: "When that store is the slot's ONLY read in the function … the read is its last use").
- `src/optimizer/opt1/placefwd.rs:forward` (Level-1 row, plan-149).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Project `/tmp/bughunt/oracle/probe/r1526`
(`mfb init` shape, single `src/main.mfb`):

```
IMPORT io
IMPORT collections

FUNC main() AS Nothing
  LET v AS List OF Integer = collections::get([[1]], 0) TRAP(e)
    RECOVER [7]
  END TRAP
  FOR i = 1 TO 3
    MUT w AS List OF Integer = v
    io::print(toString(i) & ":" & toString(collections::get(w, 0)))
  NEXT
END FUNC
```

`for lv in 0 1 2 3; do mfb build -q -O$lv r1526; ./r1526/build/prog.out; echo rc=$?; done`:

| level | observed (verbatim) | expected |
| --- | --- | --- |
| `-O0` | `1:1` `2:1` `3:1` rc=0 | same |
| `-O1` (default, also `mfb build -q r1526`) | `1:1` then rc=139 (SIGSEGV) | `1:1` `2:1` `3:1` rc=0 |
| `-O2`, `-O3` | `1:1` then rc=139 | same as -O0 |

Variants measured (all in `/tmp/bughunt/oracle/probe/`, each `-O0` correct, `-O1` rc=139 after the first
iteration unless stated):

- `h8`: same shape with `String` (`RECOVER "seven"`, `MUT v31 AS String = v21` in a `WHILE`) — crashes.
- `h3`: `Map OF String TO Integer` — crashes; `h9`: `RECOVER d` where `d` is a `LET` list — crashes.
- `h10`: the trapped call succeeds (`collections::get([[1]], 0)`) — crashes: not a `RECOVER`-path problem.
- `t6`: record `P` (`MUT w AS P = v`) — crashes after `P(1,a)`; the union case (`LET u AS U = collections::get(us, 0) TRAP … MUT w2 AS U = u`) is reached only after the record loop, so it is covered by the same program at -O0 (`B(4)` ×3) and untested alone.
- `t5`: the trap-bound `LET` itself sits in an outer `FOR` and the `MUT` copy in an inner `FOR j = 1 TO 2` — crashes on the inner loop's second iteration (`[1]` then rc=139); -O0 prints `[1] [1] [2] [2] [3] [3]`.
- `t1`–`t4`: the trap-bound value returned through `LET b = v; RETURN b`, iterated by `FOR EACH`, captured by a closure, concatenated in place, or appended in place (`xs = collections::append(xs, i)`) — all correct at every level.
- `h11`: the `MUT` copy is then assigned (`v31 = collections::append(v31, i)`) — works at every level.
- `h5`: `LET v31 = v21` instead of `MUT` — works (placefwd/aggcopy forward it and no second move happens).
- `t9`: `LET w AS List OF Integer = v` inside the loop **and `w` captured by a closure** appended to a
  list (`LAMBDA(k AS Integer) -> collections::get(w, k) + i`) — rc=139 at `-O1` and `-O3` with no output
  (`-O0` prints `12`); same with a `String` and a closure over the per-iteration `LET t = s`. The capture
  gate stops placefwd from forwarding `w`, but `v` itself was already forwarded, so the per-iteration
  `LET w = $trap_val2` is the single read that gets moved.
- `t8`: `MUT mm AS Map OF String TO Integer = m` inside a `FOR EACH` over a two-element list — second
  iteration rc=139 at `-O1`.
- `m8`: loop runs once (`FOR i = 1 TO 1`) — works; `m9`: two copies outside any loop — works.
- `m1`–`m7`: the source is an ordinary `MUT a = [7]` (no `TRAP`), copied inside a loop — works at every
  level. The inline `TRAP` binding is what is special.

## Root Cause

Two pieces, each sound alone, compose into a per-iteration move of a block that exists once.

1. The inline-`TRAP` desugar (`src/ir/lower/inline_trap.rs`) stages the value in `MUT $trap_val2`
   (bound `value: null`, assigned in both arms of the `resultIsOk` `if`) and delivers it with
   `bind v21 = local $trap_val2`. `-O0` NIR (`mfb build -O0 --nir`, `prog.nir`, function `main`) shows
   exactly this, with the loop body doing `bind mutable v31 = local v21`.
2. At `-O1` the place-copy-forwarding row (`src/optimizer/opt1/placefwd.rs:forward`) sees
   `LET v21 = $trap_val2` with no later write of the owner and deletes the binding, repointing the
   reader: the `-O1` NIR body is `bind mutable v31 = local $trap_val2` **inside the `for` body**. That is
   semantically fine (a copy of the slot each iteration).
3. Codegen then runs `trap_analysis.rs:trap_delivery_moves`, which decides a `$trap_valN` slot's single
   textual read "is its last use" and MOVES the block instead of copying it ("When that store is the
   slot's ONLY read in the function … the read is its last use"). The census counts syntactic reads
   (`reads.get(name) == Some(&1)`) and never asks whether that read sits inside a loop that the store
   does not. Iteration 1 moves the block out of `$trap_val2` (and `v31`'s scope-end frees it);
   iteration 2 moves from the now-empty/freed slot → SIGSEGV.

The contrast cases confirm the mechanism: with `LET v31` the row forwards again (aggcopy/placefwd) and
no `MUT` copy remains to be moved; with a `MUT` that is later assigned, placefwd declines (W1) so the
read stays on `v21`, a normal local, and the one move stays where the desugar put it; with a source
that is not a `$trap_val` slot there is no move at all.

Fix options (either closes it): (a) `trap_delivery_moves` must also require that the single read is not
nested in a loop (`For`/`ForEach`/`While`/`Do`) deeper than the slot's bind — a textual single read
inside a loop is not a dynamic last use; (b) `placefwd` (and `aggcopy`) must decline to forward a read
of an inline-`TRAP` delivery slot (`is_inline_trap_delivery_slot`) into a nested body, since the slot's
codegen is not an ordinary local. (a) is the load-bearing invariant and should be done regardless.

## Goal

- The reproduction prints `1:1`, `2:1`, `3:1` and exits 0 at `-O0` through `-O3`.
- Every variant above (`h3`, `h8`, `h9`, `h10`) matches its `-O0` output at `-O1`.

### Non-goals (must NOT change)

- The bug-778 move itself where the single read is in the same (non-loop) scope as the store — keep the
  saved allocation.
- placefwd forwarding of ordinary locals into loop bodies (plan-149 benchmark shape).
- Do not fix by making `MUT w = v` a deep copy only at `-O0`; the fix is in the move analysis / the
  forwarding gate, not in the level dial.

## Blast Radius

- `trap_analysis.rs:trap_delivery_moves` — fixed by this bug (loop-blind read count).
- `placefwd.rs:forward` — forwards a `$trap_valN` read into a loop body; latent sibling of the same
  hazard if any other codegen seam treats a `$trap_*` slot read as a move (grep
  `is_inline_trap_delivery_slot(` callers: `bind_op.rs:446` is a bind-time default-skip, not a move).
- `aggcopy.rs:propagate` (Level 3) — gates on `mutable: false`, so it does not reach the `MUT` copy; it
  does forward `LET` copies of a trap-bound local — the `h5` case works today because the chain ends in
  no second copy, but the same loop-blindness in `trap_delivery_moves` would bite if the forwarded read
  were the only one and inside a loop. Audit when fixing.

## Fix Design

Make `trap_delivery_moves` loop-aware: record, for each `$trap_valN`/`$trap_errN`, the loop depth at
which its `Bind`/`Assign` store occurs and the loop depth of the single read; qualify only when the read
is not inside a loop body that the store is outside of. Independently, have placefwd treat a
`$trap_*` delivery-slot owner as non-forwardable into nested bodies (cheap and keeps the NIR the codegen
seams were written against).

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add `tests/rt-behavior/control-flow/trap-bound-value-copied-in-loop-rt` (program above) and a
      `String` variant; confirm SIGSEGV at `-O1`.
- [ ] Audit every `is_inline_trap_delivery_slot` consumer for read-count assumptions.

Acceptance: the new test fails (rc=139) at `-O1`, passes at `-O0`.
Commit: —

### Phase 2 — the fix

- [ ] Loop-aware qualification in `trap_delivery_moves`.
- [ ] placefwd gate on delivery-slot owners (or confirm not needed after the above).

Acceptance: the Phase 1 tests pass at `-O0`..`-O3`; `h11`, `h5`, `m1`–`m7` unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Run the codegen/opt golden gates; the only expected delta is in programs whose `$trap_val` read sits
      inside a loop (should be none in the goldens if the gate is placefwd-side).

Acceptance: gates green.
Commit: —

## Validation Plan

- Regression test(s): the two rt-behavior programs above.
- Runtime proof: `mfb build -q -O1 r1526 && ./r1526/build/prog.out` prints three lines, exit 0.
- Doc sync: none expected (no contract change; `mfb man variable` already states copy semantics).
- Landing gate: `scripts/test-accept.sh` plus the optimizer unit tests (`placefwd`, `aggcopy`).

## Open Decisions

- Fix in the analysis (a) or the forwarding gate (b) — recommended: both, (a) being mandatory.

## Summary

A loop-blind "single read = last use" move in the inline-`TRAP` delivery path is exposed by the Level-1
place-forwarding row, which legitimately moves that single read into a loop body. Default-level builds
of a common pattern (bind a collection with a fallback, copy it per iteration) crash on the second
iteration; `-O0` is unaffected.

## Additional symptom (bug hunt 2026-11-12, agent a6)

The assignment form also crashes: `b = v5` inside a loop, where `v5` is bound by an inline TRAP, segfaults at
-O1 (move-fuzzer seed 1116, `/tmp/bughunt/hangs/mg/`). Same root cause.

## Fix

Measured cause: the Cause note holds (option (a), the load-bearing invariant). At HEAD
(`/tmp/bs46-a-head-mfb`) every one of the seven shapes prints its first iteration and dies with
SIGSEGV (rc -11) at `-O1`, `-O2` and `-O3` (the `String`/`WHILE` shape survives `-O3` only);
all are correct at `-O0`. The `-O1` NIR shows `bind mutable w = local $trap_val1` inside the `for`
body, as the doc says.

`src/codegen/engine/function/function_lowering/trap_analysis.rs:trap_delivery_moves`: the
census now also records, from the NIR's own loop structure, the loops enclosing the slot's
`Bind` and the loops enclosing each store-read of it, and qualifies a slot only when its one
store-read sits in exactly the bind's loops. A read in a loop the bind is outside of runs once
per iteration and is not a last use, so the delivery takes the existing copy path. No
optimizer row or `-O` level is named; a same-scope delivery (the bug-778 shape) still moves.
placefwd's gate (option (b)) is not needed after (a): every shape is correct at every level.

RED (HEAD via `MFB_TEST_EXE`): the test fails `list -O1 failed (ExitStatus(unix_wait_status(11)))`.
GREEN with the fix (all seven shapes, four levels, balanced arenas).

Audit of `is_inline_trap_delivery_slot` consumers: `trap_delivery_moves` (fixed here) and the
bind-time default skip in `bind_op.rs` (no read count; unaffected).

Spec: `mfb spec memory heap-values` (the delivery move is a last-use move).

Goldens expected to move: any native dump (`.nir` unaffected; `.ncode`/`.mir`/byte-identity
`.ncodesum`) of a function whose `$trap_valN`/`$trap_errN` delivery read sits in a loop the slot's
bind is outside of, at the default `-O1`: the delivery gains the copy (`copy_flat_block` /
string copy) and loses the slot-nulling store. A program that ran such a loop more than once
crashed, so a golden can carry it only if the loop runs once or not at all (doc case m8) or the
fixture is compile-only. None identified (not swept: a guess).
