# bug-1973: `RECOVER v` inside a `FOR`/`FOR EACH`/`WHILE`/`DO` loop of an inline `TRAP` handler does not leave the handler — the loop keeps running and the recovered value is silently overwritten by a later `RECOVER`

> **Cause (coordinator, phase 27).** Rule: spec error-model "inline TRAP": `RECOVER v` leaves the handler with `v`; nothing after it in the handler runs (the shape rule "every path ends in RECOVER or a diverging statement" already assumes it).
> Place: `src/ir/lower/inline_trap.rs:treeify_handler`: RECOVER is lowered as an assignment that falls through, and "no jumps" is kept by pushing the continuation into IF/MATCH branches. A loop is not restructured, so a RECOVER in a loop body is a plain assignment that neither exits the loop nor skips the rest of the handler.
> Fix: handle a loop whose body can terminate the way IF/MATCH are handled, in `treeify_handler`: the RECOVER in the loop leaves the loop and the handler through the loop-exit mechanism the IR already has (an exit plus a "recovered" guard on the continuation), not by a handler-specific jump. Find the existing early-exit op first (EXIT FOR/WHILE lowering) and reuse it; do not add a second mechanism. `block_can_terminate`/`statement_terminates` must agree with it.
> Deletes: nothing; RECOVER outside a handler stays `TYPE_RECOVER_OUTSIDE_INLINE_TRAP`.

Last updated: 2026-11-14
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (silent wrong result)

Status: Fixed (bug-staging-46, phase 27)
Regression Test: tests/runtime/rt_inline_trap_expression_boundary.rs:recover_inside_a_handler_loop_leaves_the_loop_and_the_handler (the program below plus the `DO` form, a loop nested in a loop with the `RECOVER` under an `IF`, a zero-iteration loop and a discarded trapped statement, at `-O0`..`-O3`)

Found by: bug hunt 2026-11-11 (g4)

`mfb spec language error-model` §8.4: on error the inline handler "must either `RECOVER` a value
(bound into the binding, then continue at the statement after END TRAP) or diverge". A
`RECOVER` written inside a loop in the handler does neither: it assigns the binding and falls
through, so the loop continues its iterations, the statements after the loop run, and the
handler's trailing `RECOVER` (which the "every path ends in RECOVER or a diverging statement"
rule forces the user to write) overwrites the value. The program builds with no diagnostic and
prints the wrong value at every `-O` level measured (`-O0`, `-O1`).

**The single correct behavior a fix produces:** `RECOVER` anywhere in an inline handler —
including inside a loop — binds its value and continues at the statement after `END TRAP`
(or, if the owner prefers, a `RECOVER` inside a handler loop is a located compile error;
silently continuing is never correct).

References:

- `./mfb spec language error-model` §8.4 and rule 13 (`RECOVER` is valid only inside an inline
  `TRAP` handler; its value is assignable to the trapped expression's success type).
- `src/ir/lower/inline_trap.rs:treeify_handler` doc comment: "a `RECOVER` (which is lowered as an
  assignment that falls through to the post-trap continuation)".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
FUNC main() AS Nothing
  LET k = toInteger("z") TRAP(e3)
    FOR i = 1 TO 2
      io::print("iter " & toString(i))
      RECOVER i
    NEXT
    io::print("after loop")
    RECOVER 9
  END TRAP
  io::print(toString(k))
  MUT c = 0
  LET w = toInteger("q") TRAP
    WHILE c < 3
      c = c + 1
      io::print("w " & toString(c))
      IF c = 2 THEN RECOVER 20
    END WHILE
    RECOVER 99
  END TRAP
  io::print(toString(w))
  LET d = toInteger("r") TRAP
    FOR EACH x IN [7, 8]
      RECOVER x
    NEXT
    RECOVER 0
  END TRAP
  io::print(toString(d))
END FUNC
```

| | observed (exit 0) | expected |
| --- | --- | --- |
| FOR | `iter 1`, `iter 2`, `after loop`, `9` | `iter 1`, `1` |
| WHILE | `w 1`, `w 2`, `w 3`, `99` | `w 1`, `w 2`, `20` |
| FOR EACH | `0` | `7` |

Contrast (correct, same HEAD): `RECOVER` directly in the handler, in `IF`/`ELSEIF`/`ELSE` arms,
and in `MATCH` arms of the handler leaves the handler with that value
(`/tmp/bughunt/gfuzz/n/rc1.mfb` prints `2` and `6`).

Program: `/tmp/bughunt/gfuzz/n/rc2.mfb` (found while hand-probing nested handler forms for the
grammar fuzzer; `rc1.mfb` is the first sighting).

## Root Cause

`src/ir/lower/inline_trap.rs:treeify_handler` makes `RECOVER` work without jumps by pushing the
statements that follow a branching statement (`IF`/`MATCH`) into its fall-through branches, so
each leaf path ends in one terminator, and lowers `RECOVER` "as an assignment that falls
through to the post-trap continuation". A loop is not a branching statement it restructures:
the `RECOVER` inside the loop body becomes a plain assignment to the binding with nothing that
exits the loop or skips the handler's remaining statements. The shape rule "every path ends in
RECOVER or a diverging statement" (`src/ir/shape/statements.rs`, "Inline TRAP handler must end
every path in RECOVER …") does not count a loop body's `RECOVER` as ending the path, so it
demands the trailing `RECOVER`, which then wins.

## Goal

- The program prints the Expected column at every `-O` level.

### Non-goals (must NOT change)

- `RECOVER` outside a handler stays `TYPE_RECOVER_OUTSIDE_INLINE_TRAP`.
- Existing IF/MATCH distribution (bug-401's no-2^N-clone guarantee).

## Blast Radius

- `src/ir/lower/inline_trap.rs:treeify_handler` / RECOVER lowering — fixed by this bug.
- `DO … LOOP UNTIL` bodies: same — `DO` / `c = c + 1` / `RECOVER c` / `LOOP UNTIL c >= 3` /
  `RECOVER 50` prints `50` (expected `1`; `/tmp/bughunt/gfuzz/n/rc3.mfb`).
- Without the trailing `RECOVER`, the handler is rejected with
  `TYPE_INLINE_TRAP_FALLS_THROUGH` (`rc4.mfb`) — so the user is forced into the overwriting form.

## Fix

Measured cause: the Cause note holds (HEAD prints the Observed column; see RED below).

`src/ir/lower/inline_trap.rs`: the handler is normalized by `normalize_handler` (the old
`treeify_handler` entry), which threads a `HandlerExit` through `treeify_handler` /
`distribute_continuation` / `treeify_statement`. The exit mechanism is the IR's existing
loop exit: a `RECOVER` inside a handler loop becomes `RECOVER v` + `$trap_recoveredN = TRUE`
+ `EXIT <innermost loop's kind>` (an `HirStatement::Exit` with no target, lowered by the
ordinary `IrOp::ExitLoop` path, exactly what a source `EXIT FOR`/`EXIT WHILE`/`EXIT DO`
lowers to). The statements after a loop that can recover are wrapped in
`IF $trap_recoveredN THEN <leave> ELSE <rest>`, where `<leave>` is an exit of the enclosing
handler loop (or nothing at the handler's own level, whose end is the post-trap
continuation); so a nested loop passes the exit outward, and the continuation is kept once,
never cloned (bug-401). The flag is a `MUT $trap_recoveredN AS Boolean = FALSE` bound ahead of
the handler, and only when some handler loop can `RECOVER` (`block_recovers_in_loop`), so
every other handler lowers exactly as before.

Agreement: `loop_can_recover` is the loop form of `statement_can_terminate` (a loop can
terminate a handler path iff its body can), and `statement_terminates` still answers false for
every loop, which is what the shape rule (`ir/shape/statements.rs:walk_handler`,
`TYPE_INLINE_TRAP_FALLS_THROUGH`) also assumes: a loop never ends a path by itself, so the
trailing `RECOVER` is still required, and it is the value only on the path that did not recover
in the loop (the zero-iteration row of the test prints `5`).

RED (HEAD via `MFB_TEST_EXE`): the test fails with HEAD's output `iter 1, iter 2, after loop,
9, w 1, w 2, w 3, 99, 0, 50, ...`. GREEN with the fix: 1 passed (`-O0`..`-O3`).

Spec: `mfb spec language error-model` §8.6 rule 12; man: `mfb man errors` (the inline-TRAP
paragraph).

Goldens expected to move: none. A heuristic scan of every `.mfb` in the tree for a `RECOVER`
inside a loop inside an inline handler (`/tmp/bs46a/scan1973.py`, validated on the regression
program: 7 of 7 found) reports 0 hits, and a handler with no recovering loop allocates no flag
and lowers byte-identically.
