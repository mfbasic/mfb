# bug-1511: reading a closed (moved) resource in a MATCH `WHEN` guard, a `CASE` value or a `LOOP UNTIL` condition is not `TYPE_USE_AFTER_MOVE` — it builds and fails at run time with 7-703-0004

> **Cause (coordinator, phase 29).** Rule: a read of a closed (moved) resource is `TYPE_USE_AFTER_MOVE` wherever the read occurs; `check_resource_moves` collects every op's reads through `collect_local_reads_op`.
> Place: `src/ir/verify/mod.rs:collect_local_reads_op` lists an op's own values by hand and misses `IrOp::Match` guards and `Literal`/`OneOf` pattern values and `IrOp::DoUntil`'s condition.
> Fix: make `collect_local_reads_op` complete for every op (the guard and pattern values of each case, the `DoUntil` condition), and add a test that walks the op kinds so a future op without reads fails there; do not special-case the three repros. (bug-1509 did the same for the fallibility oracle's pattern values in `ir/fallible.rs`: reuse its way of enumerating pattern expressions if one exists.)
> Deletes: nothing.

Last updated: 2026-11-15
Effort: small (<1h)
Severity: MED
Class: Correctness (invalid program accepted; compile-time ownership rule bypassed)

Status: Fixed
Regression Test: tests/syntax/resources/use-after-close-in-guard-case-value-and-until-invalid (guard, CASE value, LOOP UNTIL before and after the body, plus a valid control) + `src/ir/verify/tests/op_value_reads.rs` (every `IrOp` kind)

Found by: bug hunt 2026-11-11 (a5)

After `fs::close(f)` the binding `f` is moved, and any later read of it is the compile error
`TYPE_USE_AFTER_MOVE` ("Binding `f` was moved and cannot be used again."). The verifier
enforces that for an `IF` condition, but not when the read is in a `WHEN` guard, a `CASE`
value, or a `DO … LOOP UNTIL` condition: those programs build, and the read fails only at
run time with `Error: 7-703-0004 Resource handle is already closed.` For a resource moved by
something other than `fs::close` (a transfer, a `RETURN`, a container insert) the run-time
closed-flag check is the only remaining guard.

**The single correct behavior a fix produces:** each program below is rejected at build time
with `TYPE_USE_AFTER_MOVE` naming `f`, exactly like the `IF` twin.

References:

- `mfb spec language resource-management` §15 (a closed / transferred resource binding is
  moved; using it again is `TYPE_USE_AFTER_MOVE`).
- Contrast program below: the rule exists and fires for the `IF` position.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

Guard (`/tmp/bughunt/walkers/c/m2`):

```
IMPORT io
IMPORT fs
FUNC main() AS Nothing
  RES f = fs::open("/tmp/bughunt/walkers/m2.txt", "write")
  fs::close(f)
  LET n = 1
  MATCH n
    CASE 1 WHEN fs::isBuffered(f) : io::print("buffered")
    CASE ELSE : io::print("else")
  END MATCH
END FUNC
```

- Observed: builds; running it prints
  ```
  Thread:   0x00000000
  Error:    7-703-0004
  Message:  Resource handle is already closed.
  Location: src/main.mfb:8:17
  ```
  (exit 255).
- Expected: build fails: `./src/main.mfb:8 error[2-203-0055 TYPE_USE_AFTER_MOVE] … Binding `f` was moved and cannot be used again.`

`LOOP UNTIL` (`/tmp/bughunt/walkers/c/m3`): `fs::close(f)` / `MUT i = 0` / `DO` / `i = i + 1` /
`LOOP UNTIL fs::isBuffered(f)` — builds; run reports 7-703-0004 at `src/main.mfb:9:14`.

CASE value (`/tmp/bughunt/walkers/c/m4`): `fs::close(f)` / `MATCH b` /
`CASE FALSE, fs::isBuffered(f) : …` — passes the verifier and then stops at the bug-1508
symbol error (`internal relocation target '_mfb_rt_fs_fs_isBuffered' is not defined`); it
must be `TYPE_USE_AFTER_MOVE` before codegen is reached.

Contrast (`/tmp/bughunt/walkers/c/m1`): `fs::close(f)` / `IF fs::isBuffered(f) THEN` —
`./src/main.mfb:6 error[2-203-0055 TYPE_USE_AFTER_MOVE]: binding is used after move /
Binding `f` was moved and cannot be used again.`

## Root Cause

`ir/verify/resources/mod.rs:check_resource_moves` collects each op's reads with
`ir/verify/mod.rs:collect_local_reads_op` and flags any read of a name already in `moved`.
`collect_local_reads_op` enumerates an op's own values by hand and misses three:

- `IrOp::Match { value, .. } => v(value, out)` — scrutinee only; `case.guard` and the
  `Literal`/`OneOf` pattern values are not read;
- `IrOp::DoUntil` — absent (falls into `_ => {}`), so its `condition` is not read;
- (`IrOp::If`/`While` conditions, `For` bounds, `ForEach` iterable are listed.)

## Goal

- The three repros fail to build with `TYPE_USE_AFTER_MOVE` at the reading line.

### Non-goals (must NOT change)

- Reads inside nested bodies keep being checked by the recursion, not by this collector
  (its documented contract: "not its nested bodies").

## Blast Radius

- `verify/mod.rs:collect_local_reads_op` — fixed by this bug (`Match` guard + patterns,
  `DoUntil` condition).
- `verify/mod.rs:op_carries_closure` — same `Match` omission: bug-1510.
- The `DoUntil` condition is evaluated after the body: the check must see moves made in the
  body (the moved set after the body), not only before the op.

## Fix Design

Add the guard and pattern values to the `Match` arm and a `DoUntil` arm. For `DoUntil`,
check the condition's reads after the body has been walked (its evaluation point), or the
`DO … fs::close(f) … LOOP UNTIL fs::isBuffered(f)` shape is still missed.

## Summary

Small collector fix; the only subtlety is the `LOOP UNTIL` evaluation order.

## Resolution (bs48 agent A, 2026-11-15)

- `IrOp::own_values` (`src/ir/op.rs`): the values an op evaluates itself, each with
  the location it is reported at, as an exhaustive `match` (no `_` arm), so a new
  `IrOp` variant does not compile until it lists them. A `MATCH` contributes its
  scrutinee and every case's pattern values and guard (at the case's line).
- `collect_local_reads_op` (`src/ir/verify/mod.rs`) is now just that list's local
  reads; the hand list and its `_ => {}` are gone.
- `check_resource_moves` (`src/ir/verify/resources/mod.rs`) reports each read at its
  own line (`report_moved_reads`), and for `DO … LOOP UNTIL` checks the condition a
  second time after the body against the names the body moved (the first check at
  the op covers what was moved before the loop; a name is never reported twice).

Location: a `CASE` value or `WHEN` guard is reported at its `CASE` line (m2, m4 →
line 8). The `LOOP UNTIL` condition is reported at the loop's `DO` line, not the
`LOOP UNTIL` line: the IR carries no location for the trailing condition, and the
verifier's established convention ("The trailing condition is reported at the
loop's own line", `ir/verify/ops.rs` `DoUntil` arm) places every `LOOP UNTIL`
condition diagnostic there (m3 → line 7).

Measured (worktree release compiler, `mfb build -q`): m2 line 8, m4 line 8, m3 line
7 `TYPE_USE_AFTER_MOVE`; the before-close control (`DO … LOOP UNTIL
fs::isBuffered(f)` then `fs::close(f)`) builds. RED before the fix (same build
without it): the fixture reported only line 45 (the loop-carried close) of its five.
GREEN: `cargo test --release --bin mfb -- op_value_reads` (2 passed), the fixture's
golden (5 diagnostics: 15, 25, 34, 45, 43).

The `op_carries_closure` `Match` omission named in the Blast Radius is bug-1510's,
not touched here.

Goldens expected to move: none. The 5 fixtures/examples that hold a `LOOP UNTIL` or
`WHEN` and a resource close/transfer/`RES` (`grep -rlE 'LOOP UNTIL| WHEN ' tests
examples --include='*.mfb' | xargs grep -lE 'close\(|transfer\(|RES '`) report the
same `TYPE_USE_AFTER_MOVE` count under `mfb build -ast -ir` as their goldens. Only a
program that reads a moved name in one of the three positions changes, and those
failed at run time before.
