# bug-2251: a successful inline `TRAP` on a call returning `MapEntry OF K TO V` leaks the returned entry (its `Result` wrapper is freed as a flat block)

Last updated: 2026-11-16
Effort: small (<1h) once 2200/1974's classification is decided
Severity: MED
Class: Memory (leak per evaluation)

Status: Open
Regression Test: `tests/runtime/rt_inline_trap_map_entry.rs` — flip the `succeeded` and `alternating`
cases to balanced
Found by: bug-2201 fix (phase 36, agent B)

With bug-2201 fixed, `LET r = first(m) TRAP … END TRAP` (where `first` returns a map loop's
`MapEntry OF String TO Integer`) builds and prints the right value, but every successful evaluation
leaks the entry the callee returned: its 16-byte block and its owned `String` key. Measured with
`/tmp/bs55-b-target/release/mfb build --debug -O0` (`/tmp/bs55b-probe/me2`, a 32-byte key):
`alloc_calls 8, free_calls 6, live_bytes 64`; the same program without the `TRAP` is `5/5/0`. Under
`/tmp/main-dbg-target/release/mfb dbg` with `bp _mfb_arena_alloc list reg x0; bt 2; finish; run` and the
matching `_mfb_arena_free` breakpoint, the two leaked blocks are the ones `first` allocates for its
returned copy (`first+660`, 16 B; `first+776`, the key); `main` frees the 24-byte `Result` wrapper
(`{tag, size, payload}`) and its own copy for `r`, never the payload entry.

## Root cause (traced)

`MapEntryOf` falls to `flatness_of_model_type` in
`collection/layout/builder_collection_layout/type_predicates.rs:flatness_walk` and is "memcpy-copyable"
by inheritance (the arm's comment says so), so `is_freeable_flat_value(Result OF MapEntry …)` is true.
`engine/control/builder_control/bind_op.rs` then gives `$trap_resN` a plain owned-value cleanup (a flat
free of the wrapper) instead of `ResultWrapperDrop::OkGraphPayload`, and
`memory/arena/graph_drop.rs:emit_ok_result_payload_edges_drop` has no `MapEntry` arm either (its
`Func` arm is the bug-781 twin). The delivery `Bind r = $trap_valN` copies (a `MapEntry` owns a graph,
so `trap_delivery_moves` does not move), so the wrapper is the payload's only owner and drops none of it.

This is the same "a value holding a `MapEntry` is classified flat" root as bug-2200 (a record field),
which waits on the bug-1974 decision; fix the two together.

## Fix direction

Either classify `MapEntryOf` as flat in neither mode (as `Func` is, bug-781) — the 2200/1974 decision —
or, narrowly, give a trapped `Result OF MapEntry` the `OkGraphPayload` wrapper drop with a `MapEntry` arm
in `emit_ok_result_payload_edges_drop` (`emit_map_entry_drop` on the word at +16).
