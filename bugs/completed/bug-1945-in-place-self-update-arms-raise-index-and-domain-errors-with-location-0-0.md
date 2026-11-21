# bug-1945: an in-place self-update arm (`xs = collections::removeAt(xs, 0)`, `s = strings::mid(s, 5, 1)`, …) raises its index/domain error with `Location: src/main.mfb:0:0`

> **Cause (coordinator, phase 41).** An in-place self-update arm (`xs = collections::removeAt(xs, 0)`, `mid`, `set`, `insert`, `repeat`) is lowered outside a `lower_value` frame, so the error origin (line/column of the right-hand call) is never set and the runtime reports `0:0`. Fix: give the in-place arm lowering the same origin frame the copying form gets (find where the in-place rewrite builds its call and set the origin there), at the local, global, record-field and `FOR EACH` sites alike — one mechanism, not four.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (diagnostics: a runtime error loses its origin; the same call in copying form is located)

Status: Fixed (bug-staging-60, agent B)
Regression Test: tests/rt-behavior/collections/inplace-error-location-rt (every `arm` row of `tests/runtime/inplace_self_update/cases.tsv` that can raise, at the local, global, record-field and `FOR EACH` sites; the failed-thread report's `Location` names the statement's line and column)

Found by: bug hunt 2026-11-11 (f4)

`mfb spec language error-model` (failed-thread report): "`Location` is the original
source file, line and column; propagation preserves that origin. A null origin (for
example, a native startup failure) omits the Location line." A `collections::removeAt`
on an empty list, written as `ys = collections::removeAt(xs, 0)`, reports
`Location: src/main.mfb:13:8` — the call. The same call written as the self-update
`xs = collections::removeAt(xs, 0)`, which `mfb man collections` promises is "identical,
only the cost differs", reports `Location: src/main.mfb:0:0`: neither the real origin
nor the omitted line a null origin gets. Every in-place arm that can raise does this —
list `removeAt`, `set`, `insert`, `mid`, `repeat`; `String` `mid`, `left`, `repeat`,
`padLeft` — at every site that serves it (a local, a module global, a record field
through `WITH`, a local inside a `FOR EACH`). The user cannot find the failing
statement from the report, and a handler that prints the error's location prints a
line that does not exist.

**The single correct behavior a fix produces:** an error raised by an in-place
self-update arm carries the line and column of the assignment's right-hand call, the
same origin the copying lowering of that call stamps (`removeAt_copy` → `13:8` below).

References:

- `mfb spec language error-model`, "An error escaping a thread's entry function writes
  this report" — `Location` is the original source line and column.
- `mfb man collections`, Description: "Writing the result back to the same MUT variable
  … lets the compiler update that variable in place; the result is identical, only the
  cost differs."
- `.ai/collections.md`, "In-place mutation: one table, four sites" — the arms and
  their failure-atomicity contract (`tests/runtime/rt_inplace_failure_atomic.rs`), which
  pins the value but not the location.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64;
identical at `-O0`, the default level and `--debug`).

```
IMPORT io
IMPORT collections
FUNC main() AS Integer
  MUT xs AS List OF Integer = []
  xs = collections::removeAt(xs, 0)
  io::print("ok")
  RETURN 0
END FUNC
```

- Observed (exit 255):
  ```
  Thread:   0x00000000
  Error:    7-705-0001
  Message:  List or string index/range is outside valid bounds.
  Location: src/main.mfb:0:0
  ```
- Expected: the same report with `Location: src/main.mfb:5:8` (the `collections::removeAt`
  call on line 5), as the copying form below prints.

Contrast (located correctly): the copying forms of the same calls —
`ys = collections::removeAt(xs, 0)` → `Location: src/main.mfb:13:8`;
`LET ys = collections::removeAt(xs, 0)` → `12:12`; `ys = collections::set(xs, 3, 1)` →
`13:8`; `ys = collections::insert(xs, 3, 1)` → `13:8`; `t = strings::mid(s, 5, 1)` →
`13:7`. Also located: an error raised by a *callback* inside an in-place arm
(`xs = collections::transform(xs, LAMBDA(v AS Integer) -> 10 / v)` → `12:62`, the lambda
body) and a self-update written as the action of a `collections::forEach` by-reference
lambda (`collections::forEach([1, 2], LAMBDA(z AS Integer) -> xs = collections::removeAt(xs, 0))`
→ `5:3`), because those are lowered inside a `lower_value` frame.

Matrix measured (one `mfb init` project per row, statement at line 12 or 13 of
`src/main.mfb`, every row exits 255 with the error shown):

| self-update statement | site | Location |
| --- | --- | --- |
| `xs = collections::removeAt(xs, 0)` (empty) | local | `0:0` |
| `gl = collections::removeAt(gl, 0)` (empty) | global | `0:0` |
| `r = WITH r { list := collections::removeAt(r.list, 0) }` | record field | `0:0` |
| `FOR EACH v IN [1]` / `xs = collections::removeAt(xs, 0)` | FOR EACH body | `0:0` |
| `xs = collections::set(xs, 3, 1)` (empty) | local | `0:0` |
| `r = WITH r { list := collections::set(r.list, 2, 1) }` | record field | `0:0` |
| `xs = collections::insert(xs, 3, 1)` (empty) | local | `0:0` |
| `xs = collections::mid(xs, 3, 1)` (`[1]`) | local | `0:0` |
| `xs = collections::repeat(xs, 1, 0 - 1)` | local | `0:0` (ErrInvalidArgument) |
| `s = strings::mid(s, 5, 1)` (`"ab"`) | local | `0:0` |
| `s = strings::left(s, 0 - 1)` | local | `0:0` (ErrInvalidArgument) |
| `s = strings::repeat(s, 0 - 1)` | local | `0:0` (ErrInvalidArgument) |
| `s = strings::padLeft(s, 5, "")` | local | `0:0` (ErrInvalidArgument) |

A fallible statement *before* the self-update (`LET q = 10 / d` on the line above) does
not change the result: still `0:0`, because `lower_value` restores the saved location
after each statement.

## Root Cause

`src/codegen/error/emission/builder_error_emission/raise.rs:emit_error_return` stamps
the `ErrorLoc` from `self.current_loc` (the `c_arg(1)`/`c_arg(2)` line and column
moves). `current_loc` is installed only by
`src/codegen/engine/value/builder_values/pending_temps.rs:lower_value` ("Track the
source location of the node being lowered so that any error freshly created while
lowering it … stamps a real `ErrorLoc`"), which saves and restores it around every
value frame.

The self-update seam bypasses that frame. `src/codegen/engine/control/builder_control/assign_op.rs:lower_assign_op`
(and the `StoreGlobal` lowering in `store_global.rs`) builds a `SelfUpdateSite` and
calls `src/codegen/collection/assign/self_update/mod.rs:try_inplace_self_update` with the
right-hand call *value*; the arm that accepts lowers the statement itself and never
passes the call node through `lower_value`, so when the arm reaches its
`raise_error("collections.removeAt", "ErrIndexOutOfRange")`
(`src/codegen/collection/list/list_mutate/remove.rs`, also `set.rs`, `insert.rs`, and
the `String` arms under `src/codegen/collection/assign/string_self_update/`) the
builder's `current_loc` is still the function-entry default — line 0, column 0. The
operands the arm does lower (the index, the item) go through `lower_value`, but each
frame restores `saved_loc` on exit, so nothing is left behind. The copying lowering
of the same call runs inside the call node's own `lower_value` frame, which is why it
is located; a callback's error is located for the same reason (the lambda body is a
value frame of its own). `bulk_append.rs:84` already sets `current_loc = mid_loc`
by hand for one arm, which is the pattern the fix generalises (or, better, the seam
installs the call's `value_loc` once before dispatching the arms).

To confirm: print `self.current_loc` at `remove.rs` line 289 for the repro.

## Goal

- Every arm in `SELF_UPDATE_ARMS` and `resolve_string_self_update` that can raise
  stamps the right-hand call's `value_loc` on the error, at every site
  (`Direct`, `Global`, `Inlined`/field, `Ref`); the repro prints `Location: src/main.mfb:5:8`.
- The copying lowering's location is unchanged.

### Non-goals (must NOT change)

- Failure atomicity (`rt_inplace_failure_atomic`): the old value stays intact; this
  bug is about the report only.
- The error code and message.
- Declining the arm to get a located error — in-place self-update is a cost bound
  (`.ai/collections.md`, owner decision bug-652), not an optimization.

## Blast Radius

- `src/codegen/collection/assign/self_update/mod.rs:try_inplace_self_update` — the one
  dispatch point every list/map/set arm goes through; install `value_loc(update)`
  there (save/restore like `lower_value`) and every arm is fixed at once.
- `src/codegen/collection/assign/string_self_update/` (`resolve_string_self_update`,
  `grow.rs:316` `raise_error(label, "ErrInvalidArgument")`, the `StrWindow` bounds
  checks) — same hazard, same fix.
- `src/codegen/engine/control/builder_control/store_global.rs` (S2) and the
  `FieldContainer::{Record, State, Global}` openers — reach the same seam; covered by
  fixing the seam, each needs a matrix row.
- `src/codegen/collection/list/list_mutate/bulk_append.rs:84` — already sets
  `current_loc` by hand; unify rather than keep a second mechanism.
- `src/codegen/collection/list/list_mutate/remove.rs:289` and `:525`, `set.rs:475`,
  `insert.rs:442` — the raising sites observed above; unchanged by the fix if the
  seam installs the location.
- Errors raised by a callback inside an arm (`transform`, `filter`, `sortBy`,
  `mapValues`) — unaffected: they are stamped inside the lambda's own value frame.

## Fix (bug-staging-60, agent B)

One mechanism, one place: `CodeBuilder::try_inplace_self_update`
(`src/codegen/collection/assign/self_update/mod.rs`), the single dispatch every site reaches
(`assign_op`, `store_global`, `field_replace`, `element_update`, `builder_emit_helpers`). It now
installs `value_loc(value)` (the right-hand call's line and column, the frame `lower_value`
sets for the copying form) before the arms run and restores the caller's after, so every arm
(list `removeAt`/`set`/`insert`/`mid`/`repeat`, `String` `mid`/`left`/`repeat`/`padLeft`)
at every site (local, global, record field through `WITH`, `FOR EACH` body) stamps it.
`bulk_append.rs`'s hand-set `mid_loc` stays: it is the location of an INNER `mid` call, a
different node.

Regression test: `tests/rt-behavior/collections/inplace-error-location-rt` (15 in-place rows
plus the copying form; each prints `name line:column` through a function-level `TRAP`). Before
the fix every in-place row printed `0:0`; after, each names its own statement line and the call's
column (the matrix of this doc: local 8, String arms 7, record field 24 inside `WITH`, `FOR EACH`
body 9-10, global 8; the copying row is unchanged at 8).

Existing goldens expected to move: native `.ncode` goldens (and their sha forms) of fixtures
holding an in-place self-update that can raise, whose `mov_imm x1/x2` for the error line/column
change from `0`/`0` to the call's. NIR is identical (measured:
`diff` of `-nir` between this tree and the main debugger build for `tests/byte-identity/collections`
is empty; the `-ncode` diff is 587 lines, all `mov_imm` line/column values). Measured:
`scripts/artifact-gate.sh target/release/mfb collections` reports 5 diffs
(`collections_codegen_cover_rt.{linux-aarch64,linux-riscv64,linux-x86_64,macos-aarch64,windows-x86_64}.ncode`);
`... strings` reports 0. The full set across tests/ was not swept (the coordinator proves and regenerates).

Also moves (measured, `scripts/test-accept.sh target/release/mfb <dir> 'func_collection_*'`): the two `rt-error` goldens that
pinned the bug, `rt-error/collections/func_collection_insert_inplace_out_of_range/golden/build.log`
(`Location: src/main.mfb:0:0` -> `src/main.mfb:15:8`) and
`rt-error/collections/func_collection_removeAt_inplace_out_of_range/golden/build.log`
(`src/main.mfb:0:0` -> `src/main.mfb:12:8`); each new line is the right-hand call's line and column in that fixture.
