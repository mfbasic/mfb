> **Cause (agent A, bug-staging-71; unmeasured).** `collections::add` on a `Set` takes `copy = copy_collection_tight(..)` and runs `lower_map_set_in_place` on it (`builtins/collections/func_add.rs`); the core's grow raises `ErrOutOfMemory` (`collection/map/map_mutate/set_in_place.rs`, the value-grow and entry-grow sites) with nothing dropping that copy, the shape bug-1543 fixed for `collections::repeat`. Not reproduced.

# bug-2550: `collections::add` on a `Set` whose grow fails with `ErrOutOfMemory` may leak the set-sized copy it took

Last updated: 2026-12-06
Severity: LOW
Class: Memory-safety (leak on an error path), unreproduced

Status: Open
Regression Test: (proposed) a `--debug` build that traps an `ErrOutOfMemory` raised by the grow of `collections::add` on a copy and asserts `arena.0.live_bytes` unchanged; needs a way to make the grow, not the copy, fail

Found by: bug-1543's blast-radius audit (`raise_error_bare("ErrOutOfMemory")` sites that follow a caller's private copy), agent A of bug-staging-71.

bug-1543 fixed `collections::repeat`: the value path took a tight copy and handed it to a core that
raised `ErrOutOfMemory` with nobody owning the copy. `lower_add` (`func_add.rs`) has the same shape for a
`Set`: `copy_collection_tight` (capacity equal to count) then `lower_map_set_in_place`, which must grow
the copy to hold one more key and raises `ErrOutOfMemory` at `mapset_grow`'s allocation (and the checked
size arithmetic) without freeing it. `collections::set` on a fixed-width list is not affected (its
index range check precedes the copy, bug-782, and it never grows), and the map `set`/`merge` paths
were not audited.

Not reproduced. Probe (`/tmp/bs71a/pset`, main compiler, `maxArenaMemoryMiB` 16, a 30,000-element
`Set OF Integer` of ~2.16 MB, a 7-9 MiB ballast string, 20 trapped `collections::add(s, ...)`): every
call failed with `ErrOutOfMemory` and `arena.0.live_bytes` read 0 at exit, so the failure landed at the
copy's allocation (nothing yet owned), not at the grow after it. With a ballast above 9.2 MiB the build
of the set itself fails. No ballast size placed the failure between the copy and the grow, so whether
the copy leaks is a guess from the code.

Expected: a trapped `ErrOutOfMemory` from `add` leaves `live_bytes` where it was.

Fix direction: the rule bug-1543 used — a private-buffer flag on the core that frees the block on the
`ErrOutOfMemory` raise — or size-check before the copy. Settle the measurement first (an allocation
failure injected between the two allocations, or a debugger breakpoint at the grow's `_mfb_arena_alloc`
returning failure) so the fix has a RED test.
