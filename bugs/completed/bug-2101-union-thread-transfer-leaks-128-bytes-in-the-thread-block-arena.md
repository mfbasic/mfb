# bug-2101: each `thread::transfer` of a resource UNION leaves 128 bytes in the `thread_block` arena

> **Cause (coordinator, phase 31; guess in the doc, NOT traced).** Rule: a `thread::transfer` leaves nothing behind in the queue (`thread_block`) arena: the sender's copy of what it queued is handed to the pending-free list the bare transfer uses once the receiver's `accept` has copied it out.
> Place (hypothesis): `src/codegen/memory/arena/builder_arena_transfer/transfer.rs` (the transfer-copy dispatch for a resource UNION: the variant record 112 B + the 16 B union box) and `emit_thread_send_runtime_helper_call` in `builder_thread_cleanup.rs`.
> Fix: confirm which of the two blocks (record or box) is never queued for the pending free (bug-1529's `rt_thread_transfer_tombstone_free` shows the sender-side arena; this one is the QUEUE arena); then queue it through the SAME pending-free mechanism the bare transfer uses. Measure the doc's table: the union column constant in N, main and worker stay 0.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: MED
Class: Memory-safety (leak; unbounded in a transfer loop)

Status: Fixed (bug-staging-50, agent A)
Regression Test: tests/runtime/rt_thread_block_arena.rs `accepted_union_transfers_leave_nothing_in_the_block_arena` (the bug-1529 union program under `--debug` at 20 and 200 transfers: the `thread_block` `live_bytes` equal, no double free in any arena) and `an_unaccepted_union_transfer_is_closed_when_the_thread_is_freed` (200 unaccepted union transfers inside 64 descriptors)
Found by: bs48 agent A while measuring bug-1529 (2026-11-15)

A parent that hands a `RES s AS Stream` (a `UNION` of `fs::File` and `tcp::Listener`) to a
worker with `thread::transfer(t, s, 5000)` leaves 128 bytes per transfer in the
`thread_block` arena (the per-thread queue arena), on top of the constant the bare-resource
twin shows there. Both the sender's (`main`) and the receiver's (`worker`) arenas end at 0
once bug-1529 is fixed, so this is a third site: the queue.

**Correct behavior:** the `thread_block` arena holds the same constant whatever the number of
transfers, as it does for a bare `RES f AS fs::File` transfer.

References:

- `mfb spec language resource-management` §15 transfer table ("Reclamation of eligible
  sender-side tombstone records can remain scheduled"; the queue's copy is the receiver's to
  take).
- `.ai/resources-packages.md` "Thread transfer move-flag is success-gated" (the queue's
  pending-free list), "Resource-union value layout" (a union value is a 16-byte box).

## Failing Reproduction

Worktree compiler with bug-1529 (`mfb build -q --debug .`, macOS aarch64), the program of
`tests/runtime/rt_thread_transfer_tombstone_free.rs` `a_transferred_union_binding_frees_its_tombstone`
(bug-1529's `pU2`), with `work, N` / `FOR i = 1 TO N`:

| N | union `Stream` (`thread_block` `live_bytes`) | bare `fs::File` twin (`pU5`) |
| --- | --- | --- |
| 20 | 4608 | 2048 |
| 200 | 27648 | 2048 |

(27648 − 4608) / 180 = 128 B per transfer. The pre-bug-1515 `/tmp/bughunt-target` compiler
shows the same 27648 at N = 200, so it predates bug-1529. A union list element sent with
`FOR EACH s IN pool / thread::transfer(t, s, 5000)` (100 rounds × 2) shows 27648 too.

## Root Cause

Not traced (guess): 128 B is a resource record (112 B) plus the 16-byte union box. The union
transfer copies the variant record and its box into the queue (`thread_block`) arena, and the
receiver's `accept` copies them into its own arena, but the queue's copy of one of them is
never handed to the pending-free list the bare transfer uses
(`emit_thread_send_runtime_helper_call`, `builder_thread_cleanup.rs`; the transfer-copy dispatch
in `memory/arena/builder_arena_transfer/transfer.rs`).

## Goal

- The table's union column is constant in N; `main` and `worker` stay at 0.

## Fix

**Mechanism confirmed — both blocks, and the close too.** `--debug` at N = 20 / 200: the union
program's `thread_block` arena makes `44 / 404` allocations and **0** frees (2 per transfer:
the 16-byte union box and its variant's 112-byte record), the bare `fs::File` twin `24 / 204`
allocations and `20 / 200` frees. So neither union block reaches the pending free. The cause is
the message type's **drop function** (`lower_thread_value_function`, `ThreadValueFn::Drop`),
which the read helper runs on the previous message one read behind and the final release runs
on every unreceived one: it handled a resource record and a flat value/graph, and left "a
resource-carrying union" to the block arena's destruction. The same gap left an UNACCEPTED
union transfer's handle open (the bare record's drop closes it): 200 unaccepted union
transfers under `ulimit -n 64` exit 255 before the fix.

**Fix.** The drop function gains a resource-union arm through the same per-record drop the bare
record uses (`emit_drop_queued_record`, factored out of the concrete arm): read the box's tag
and record, close the record by the active variant's close op if still open, free its `STATE`
and the record, then the box (`inline_collection_payload_size`, 16). The concrete arm's emitted
code is unchanged: the bare-transfer program's `-ncode` is byte-identical to main's compiler
(md5 `ab0bc24b…` both); the union program's changes, as expected.

Spec: `mfb spec threading control-block` (the per-type drop function now names the union).

Measured after (`--debug`, -O0 and -O3):

| N | union `Stream` (`thread_block` `live_bytes`) | bare `fs::File` twin |
| --- | --- | --- |
| 20 | 2048 | 2048 |
| 200 | 2048 | 2048 |

`main` and `worker` 0, `double_free_skips` 0 in every arena, output `100` / `1000`. The bug-1529
programs, probed the same way: the stateful union (`Stream STATE Cursor`) `thread_block` 2048,
output `210`; the union list element (`FOR EACH s IN pool`) 2048, `100`; the worker-to-parent
direction 2128 (one retired message, the read-behind), `100`; `main`/`worker` 0 in all.

Tests: `cargo test --release --test rt_thread_block_arena --
accepted_union_transfers_leave_nothing_in_the_block_arena
an_unaccepted_union_transfer_is_closed_when_the_thread_is_freed` (RED 2 failed, GREEN 2 passed);
`bash scripts/test-fast.sh --test rt_thread_block_arena --test file_size_budget --artifact
thread` (all steps ok; `artifact-gate [thread]: 7 golden(s) checked, 0 diff(s)`).

RED: both new tests failed before the fix (`4608 -> 27648`; `exit 255`); GREEN after.

Goldens expected to move: none of the AST/IR goldens. Native dumps of a program that
transfers a resource UNION across a thread change (the union's drop function now has a body);
a bare-resource transfer's do not (measured above). Of the native-golden fixtures, two transfer
a resource (`tests/byte-identity/thread`, `tests/byte-identity/resource-xfer-slots`; `grep -rl
thread::transfer` over the native-golden fixture dirs) and neither declares a `UNION`
(`grep -n UNION` over their `src/`: none), so none is expected to move; `--artifact thread`
below checks the first.
