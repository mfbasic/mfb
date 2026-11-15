# bug-1529: `thread::transfer` of a resource-union binding, or of a `List OF RES` element, leaks the sender's 112-byte tombstone record on every successful transfer (a bare `RES` binding's transfer frees it)

> **Cause (coordinator, phase 29; the doc's hypothesis is NOT confirmed).** Rule: a transferred resource's sender record is freed exactly once by the sender's cleanup (bug-623 D: `moved_record_only` -> `emit_moved_resource_record_free`), for every binding shape.
> Place: `src/codegen/resource/cleanup/builder_resource_cleanup.rs:deactivate_resource_arguments_with` -> `retire_moved_resource_cleanup` is the only path that switches a binding to `moved_record_only`; the resource-union binding and `List OF RES` element shapes never reach it (the doc lists the ordered hypotheses).
> Fix: first CONFIRM by reading the NIR of `thread::transfer` of a union binding and of a list element (the doc says how, `live_bytes 22400` after 200 transfers is the measurement); then route those shapes through the same retire step (extend what `deactivate_resource_arguments_with` accepts as a transferred resource to the union/element forms), never a second free path. Measure `live_bytes 0` and no double free (`double_free_skips 0`) at -O0..-O3.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: MED
Class: Memory-safety (leak; unbounded in a transfer loop)

Status: Fixed
Regression Test: tests/runtime/rt_thread_transfer_tombstone_free.rs (6 shapes under `--debug` at -O0..-O3: `main`/`worker` `live_bytes 0`, `double_free_skips 0` in every arena)

Found by: bug hunt 2026-11-11 (c7)

A `RES s AS Stream = fs::open(…)` where `Stream` is a `UNION` of resource types, handed to another
thread with `thread::transfer(t, s)`, leaves the sender's resource record (the `moved|closed`
tombstone, `RESOURCE_RECORD_SIZE` = 112 bytes on this build) allocated in the sender's arena for ever:
the binding's scope exit frees nothing. The leak is one record per successful transfer, so a
server that wraps every accepted connection in a union and hands it to a worker grows without bound.
The same program with a bare `RES f AS fs::File` leaks nothing, and a union binding that is never
transferred is reclaimed in full, so this is specific to the union + successful-transfer drop path.

**The single correct behavior a fix produces:** after a successful `thread::transfer` of a resource
union, the sender binding's scope exit frees the sender's tombstone record (and nothing else), exactly
as the bare-resource drop does; `arena.0.live_bytes` is 0 at exit for the program below.

References:

- `mfb spec language resource-management` §15 "A close that runs as part of an implicit lexical drop…":
  "Nor is a handle `thread::transfer` moved to another thread: the scope drop recognizes the record's
  `moved|closed` flag and closes nothing, **frees only the sender's tombstone where the binding owns the
  record** … Every drop path — a binding's, an owned-list drain, **a resource union's**, a discarded
  result's … — treats … the same way."
- `mfb spec language resource-management` §15 transfer table, "Successful continuation": "Reclamation of
  eligible sender-side tombstone records can remain scheduled."
- `src/codegen/resource/cleanup/builder_resource_cleanup.rs:retire_moved_resource_cleanup` (bug-623 D
  doc comment: "nothing else will ever free it").
- `mfb man thread transfer` — "after a successful transfer the sending binding is closed and cannot be
  used again".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Project
`/tmp/bughunt/thrmove/pU2` (`mfb init` shape, single `src/main.mfb`):

```
IMPORT io
IMPORT thread
IMPORT fs
IMPORT tcp

UNION Stream
  fs::File
  tcp::Listener
END UNION

ISOLATED FUNC work(worker AS ThreadWorker OF String RES Stream TO Integer, n AS Integer) AS Integer
  MUT total = 0
  FOR i = 1 TO n
    RES s AS Stream = thread::accept(worker, 5000)
    MATCH s
      CASE fs::File(f)
        total = total + len(fs::readAll(f))
      CASE tcp::Listener(l)
        total = total + 1000
    END MATCH
  NEXT
  RETURN total
END FUNC

FUNC main() AS Integer
  LET p = fs::tempDirectory() & "/thrmove_pU2.txt"
  fs::writeText(p, "hello")
  RES t = thread::start(work, 20)
  FOR i = 1 TO 20
    RES s AS Stream = fs::open(p, "read")
    thread::transfer(t, s, 5000)
  NEXT
  io::print(toString(thread::waitFor(t)))
  RETURN 0
END FUNC
```

`mfb build -q -O1 --debug pU2 && ./pU2/build/pU2.out 2>err; grep -E 'arena.0.(kind|live_bytes)' err`:

- Observed: stdout `100` (correct), stderr `arena.0.kind main`, **`arena.0.live_bytes 2240`** (= 20 × 112).
  With `FOR i = 1 TO 200` (and `work, 200`; project `pU6`): `arena.0.live_bytes 22400` — one record per
  transfer, unbounded. Same at `-O0` and `-O3`.
- Expected: `arena.0.live_bytes 0` (every other probe in this hunt that transfers bare resources ends at 0).

Contrast cases (same build, all `-O1`, all print the right total):

| project | shape | `live_bytes` at exit |
| --- | --- | --- |
| `pU5` | identical program with `RES f = fs::open(…)` / `Thread OF String RES fs::File` (bare resource, 20 transfers) | main 0 |
| `pU3` | 20 × `RES s AS Stream = fs::open(…)` + `MATCH`, never transferred | main 0 |
| `pU4` | the worker opens 20 union-typed files and `thread::transfer(worker, s)` them to the parent, which accepts and reads them | **worker 2240**, main 0 — the leak follows the sender |
| `pU7` | `Stream STATE Cursor` (`ThreadWorker OF String RES Stream STATE Cursor TO Integer`), 20 transfers, `s.state.pos = i` before each | main 2240 |
| `pU8` | queue of capacity 1, three `thread::transfer(t, s, 0) TRAP(e) … RECOVER END TRAP` per round, 10 rounds: 10 succeed, 20 fail (`fs::close(f)` in the handler on one) | main 1120 = 10 × 112 — only the **successful** transfers leak; the failed ones are reclaimed |

### Second symptom, same drop-side gap: a `List OF RES` element

Project `/tmp/bughunt/thrmove/pP2` (bare `fs::File`, no union): three `RES f = fs::open(p, "read")` are
appended to `MUT pool AS List OF RES fs::File` per round (the resource floats to the list's scope), then
two are transferred — one as `thread::transfer(t, collections::get(pool, 0), 5000)`, one through an
alias `RES second = collections::get(pool, 1)` / `thread::transfer(t, second, 5000)` — and the worker
accepts and reads them. 10 rounds, stdout `100` (correct), **`arena.0.live_bytes 2240`** = 20 × 112.
`pP` is the same with `List OF RES Thread OF Integer TO Integer` elements handed to a coordinator
thread (`thread::transfer(c, collections::get(pool, 0))`): stdout `300`, `live_bytes 2240`.

Contrast: `pC` transfers the same `Thread` handles from plain `RES w = thread::start(sq, …)` bindings —
`live_bytes 0`; `pP3` transfers through a record's RES field (`thread::transfer(t, h.f)` and
`RES alias = h2.f`) — `live_bytes 0`. The record is owned by a binding in both; only a
collection-owned record leaks.

## Root Cause

The shared reclaim helper `src/codegen/resource/cleanup/builder_resource_cleanup.rs:emit_resource_block_reclaim`
branches to `resource_reclaim_skip` whenever the record carries `RESOURCE_MOVED_BIT` ("A moved record's
blocks belong to the receiver now … A moved record took the skip above and is not freed here"), so it
frees neither the receiver's blocks (correct) nor the sender's own record (the leak). The only path that
compensates is the bare-binding one: `deactivate_resource_arguments_with` → `retire_moved_resource_cleanup`
switches the binding's cleanup to `moved_record_only`, whose drop `emit_moved_resource_record_free` frees
the tombstone (bug-623 D). Both leaking shapes never reach that compensation:

- **Union binding.** Hypothesis (ordered; not yet confirmed by a NIR read):

1. `src/codegen/resource/cleanup/builder_resource_cleanup.rs:deactivate_resource_arguments_with` is the
   transfer-site hook that switches the sender binding's cleanup to `moved_record_only` via
   `retire_moved_resource_cleanup`. Its first step is
   `let Some(close) = crate::codegen::builtins::resource_close_function(&local.type_) else { continue; }`.
   For a local whose type is the union `Stream` there is no single close function (the close is chosen by
   the variant tag at drop time, `resource_union_cleanup`), so the loop `continue`s and the union binding
   is never retired. The same early-`continue` is why `pU8`'s failed transfers are fine: nothing was
   changed either way and the full drop closes and frees them.
2. The union drop path then runs the normal per-variant close (`emit_resource_cleanup_call` →
   `resource_union_cleanup` tag dispatch). The close helper sees `RESOURCE_MOVED_BIT` and skips, and the
   reclaim block (`builder_resource_cleanup.rs` ~1290–1345, "A moved record took the skip above and is not
   freed here") frees neither the variant's record nor its STATE block — the bare-binding case is covered
   by `emit_moved_resource_record_free`, which the union path never reaches.

The bare-resource contrast (`pU5`) is immune because `resource_close_function(&fs::File)` resolves and
the binding is retired; the never-transferred union (`pU3`) is immune because the moved bit is clear and
the ordinary reclaim runs.

- **Collection element.** The element has no binding cleanup to retire (`collections::get(pool, 0)` is
  a temporary; `RES second = …` is a non-owning alias, bug-375), so `deactivate_resource_arguments_with`
  finds nothing to switch and the record stays the owned list's. The owned-list drain
  (`src/codegen/cleanup/owned/builder_owned_cleanup/drain.rs:emit_owned_list_walk`, `OwnedListDrop::Concrete`
  arm) closes via the skip-unless-owned check and then calls `emit_resource_block_reclaim`, which takes
  the moved skip above — so the node's record is never freed. The record-field contrast (`pP3`) is
  immune because the field is a reference to a record a `RES` binding owns, and that binding is retired.

The one-line fix shared by both shapes is in `emit_resource_block_reclaim`: when the record is moved and
`free_record` is set, still free the record itself (never its blocks or STATE, which the receiver owns),
as `emit_moved_resource_record_free` already does for the bare binding.

## Goal

- `pU2` prints `100` and ends with `arena.0.live_bytes 0`; `pU6` (200 transfers) likewise.
- `pU4` ends with the worker arena at `live_bytes 0`; `pU7` (STATE) and `pU8` (mixed success/failure) at 0.

### Non-goals (must NOT change)

- A failed transfer must keep closing and freeing the union (the `pU8` failure arm is correct today).
- The receiver's copy and its STATE block are the receiver's; the fix must free only the sender's
  tombstone record (and the sender's own STATE block if the transfer deep-copied it — check bug-650's
  rule in `emit_moved_resource_record_free`).
- Do not "fix" by making the union drop ignore the moved bit and close: the handle belongs to the
  receiver.

## Blast Radius

- `builder_resource_cleanup.rs:deactivate_resource_arguments_with` — fixed by this bug (union type has
  no `resource_close_function`, so the retirement is skipped).
- `builder_resource_cleanup.rs:emit_resource_cleanup_call` union arm — needs a moved-tombstone free
  equivalent to `emit_moved_resource_record_free` keyed on the variant.
- `List OF RES fs::File` / `List OF RES Thread …` element transferred via `collections::get` (directly or
  through a `RES` alias) — fixed by this bug (`pP2`, `pP`: measured 112 bytes per transfer).
- `List OF RES Stream` (union element) transferred with `FOR EACH s IN pool / thread::transfer(t, s)` —
  fixed by this bug (`pU9`: 10 rounds × 2 elements, stdout `100`, `live_bytes 2240`; the
  `OwnedListDrop::Union` arm of `drain.rs:emit_owned_list_walk` dispatches by tag into the same reclaim).
- `emit_resource_block_reclaim` — the shared skip; the fix lands here and covers every drop path that
  calls it (binding, owned-list drain, union, discarded result).
- `thread::start`/`thread::send` of a record carrying a union RES field — unaffected (resources may not
  travel on the message channel; `TYPE_*` rejects it).

## Fix Design

Teach the transfer-site retirement to recognise a resource-union local (`is_resource_union_type`) and
retire it to `moved_record_only`; give the union drop a tombstone free that reads the active variant's
record pointer at `+8`, checks `RESOURCE_MOVED_BIT`, frees the variant's STATE block per bug-650's rule
and then the record, and nulls the slot. Alternative rejected: freeing the tombstone inside
`thread_queue_write_helper` right after the copy commits — the sender may still read the flags
(`ErrResourceMoved` reporting) until its scope ends.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add `tests/rt-behavior/threads/thread-transfer-union-tombstone-free-rt` (program above, `--debug`,
      golden asserts `arena.0.live_bytes 0`); confirm it reads 2240 today.
- [ ] Audit the owned-list drain for a transferred union element.

Acceptance: the test fails with `live_bytes 2240`.
Commit: —

### Phase 2 — the fix

- [ ] Retire union locals at the transfer site; add the union tombstone free at drop.

Acceptance: Phase 1 test passes; `pU3`, `pU5`, `pU8` unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Run `scripts/test-accept.sh` and the thread rt-behavior goldens; expected delta: none in stdout.

Acceptance: gates green.
Commit: —

## Validation Plan

- Regression test(s): the rt-behavior program above.
- Runtime proof: `mfb build -q --debug pU6 && ./pU6/build/pU6.out 2>&1 >/dev/null | grep arena.0.live_bytes` → `0`.
- Doc sync: none expected (spec §15 already states the union drop frees the tombstone).
- Landing gate: `scripts/test-accept.sh` plus the thread fixtures under `tests/rt-behavior/threads/`.

## Open Decisions

- Whether the sender's STATE block of a transferred union is deep-copied (then free it) or shared (then
  not) — read `copy_union_to_current_arena` before freeing it.

## Summary

The sender-side retirement that turns a transferred binding's drop into "free the tombstone only" is
keyed on a per-type close function, which a resource union does not have, so a transferred union is
never retired; its drop sees the moved bit, skips the close, and skips the free. 112 bytes leak per
successful transfer, in whichever thread sent it.

## Resolution (bs48 agent A, 2026-11-15)

**Confirmed, by the NIR and the drop code; the Cause note's Place is incomplete.**
`mfb build -nir` of `pU2`: `bind s : Stream = unionWrap(fs.open …)` then
`eval runtimeCall thread.transferResource(local t, local s, 5000)`. The argument is a
`Local` of the union type, and `deactivate_resource_arguments_with` `continue`s on it
(`resource_close_function(Stream)` is `None`), so no static retire. But the static retire
cannot be the fix for the measured shapes: an inline-`TRAP` transfer is deliberately never
retired statically (bug-899) and still leaked (`pU8` shape, all 20 succeed: `live_bytes
2240`), and a `List OF RES` element has no binding cleanup to retire at all (`pP2`). For a
concrete `RES` binding the drop already retires a moved record at run time (bug-854: a
`moved|closed` record frees only the tombstone). The two shapes that leaked are the two drops
that did not: the resource-union drop's variant-record free skipped a moved record
(`emit_union_tag_dispatch_drop`), and the owned-list drain reclaimed a node's record through
`emit_resource_block_reclaim`, which skips a moved one.

Fix (one retire step, no second free path):

- `emit_moved_record_retire` (`builder_resource_cleanup.rs`) is bug-854's drop-time step
  factored out of `emit_resource_cleanup_call` (byte-identical there): a `moved|closed` record
  frees only its tombstone (`emit_free_moved_tombstone_at`: `STATE` then record, bug-650) and
  skips the close and the reclaim.
- The owned-list drain's concrete arm runs it before its reclaim (`drain.rs`).
- The union dispatch's variant-record free no longer skips a moved record: the reclaim above it
  already skipped the moved record's buffers and freed its `STATE`, so freeing the record is the
  same tombstone retirement.

Measured (worktree release compiler, `mfb build -q --debug -O<n>`, n = 0..3; `main`,
`thread_block`, `worker` `live_bytes`, all `double_free_skips 0`):

| probe | shape | before (-O1) | after (every level) |
| --- | --- | --- | --- |
| pU2 | union binding, 20 transfers | main 2240 | main 0, worker 0 |
| pU8 | union, inline-`TRAP` transfer | main 2240 | main 0 |
| pU7 | `Stream STATE Cursor` | main 2240 | main 0 (prints 210) |
| pP2 | `List OF RES fs::File` element, direct + alias | main 2240 | main 0 |
| pU9 | `List OF RES Stream`, `FOR EACH` transfer | main 2240 | main 0 |
| pU4 | worker sends unions to the parent | worker 2240 | worker 0 |
| pU5 | bare `RES f` (control) | main 0 | main 0 |

Every program prints the same total as before. RED/GREEN: the table's "before" column is
the worktree compiler at d93f018a39; `cargo test --release --test
rt_thread_transfer_tombstone_free` (6 passed).

Not fixed here, filed: bug-2101 — a union transfer also leaves 128 B per transfer in the
`thread_block` (queue) arena (27648 after 200; the bare twin stays at 2048), on the
pre-bug-1515 compiler too. The regression test does not assert that arena.

Not measured: the doc's `pU8` failure arm (queue capacity 1, `timeoutMs` 0). A failed transfer
never sets the moved bit (the flag store is success-gated), so it takes the unchanged
close-and-reclaim path; the change only touches records that read `moved|closed`.

Spec: `mfb spec memory arenas` (who frees a transferred record's tombstone). `mfb spec
language resource-management` §15 already says "a resource union's" drop frees the tombstone.

Goldens expected to move: `tests/byte-identity/http/golden/http_codegen_cover_rt.*.ncodesum`
(all 5 targets) — the http companion's resource-union drop owns its variant record, and its
record free lost the moved-bit skip (six instructions per variant). Localized by A/B: with
only that hunk reverted the macOS dump's sha256 equals the golden
(`e33a5695…`). `artifact-gate.sh <mfb> <b>` for thread, fs, tcp, net, tls, udp, process, io,
audio, os, term, resource-xfer-slots: 0 diffs each. Not run: `artifact-gate all`, so any other
`.ncodesum` whose program drains a `List OF RES` of a concrete resource or drops a resource
union owning its record (the drain gains the retire branch; the union drop loses the skip) is
expected to move for the same two reasons.
