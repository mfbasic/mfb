# bug-2101: each `thread::transfer` of a resource UNION leaves 128 bytes in the `thread_block` arena

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: MED
Class: Memory-safety (leak; unbounded in a transfer loop)

Status: Open
Regression Test: (proposed) the bug-1529 union program under `--debug` with 20 and 200 transfers, asserting the `thread_block` arena's `live_bytes` does not grow with the transfer count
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
