# bug-1567: a lambda that captures a map `FOR EACH` entry variable (`MapEntry OF K TO V`) holds a pointer to the loop's per-iteration stack slot, so calling it after the loop segfaults

> **Cause (coordinator, phase 27).** Rule: a closure captures its values by copy WITH ownership (`closure_env_word`): what the environment holds outlives the capturing scope and is freed with the environment.
> Place: `src/codegen/engine/value/builder_values/ownership.rs:closure_env_word`: a captured `MapEntryOf(_, _)` is neither a freeable flat value nor an owning graph, so it is `ClosureEnvWord::Plain` (copied verbatim, never freed); the word is the address of the loop's per-iteration `for_each_map_entry` stack slot (`for_each.rs:lower_for_each`, map arm), so the closure reads a dead or aliased frame slot.
> Fix: capture a `MapEntry` as the owned aggregate it is: copy the entry (key and value, each with their own ownership) into the environment and free it with the environment, through the same environment copy/free routines every other owned capture uses; do not special-case the loop or the map arm, and do not heap-allocate the loop's slot.
> Deletes: the `Plain` classification for `MapEntryOf`.

Last updated: 2026-11-14
Effort: medium (1h–2h)
Severity: HIGH
Class: Memory-safety (dangling pointer captured by value; crash)

Status: Fixed (bug-staging-46, phase 27)
Regression Test: tests/runtime/rt_closure_single_owner.rs:a_captured_map_entry_is_owned_by_the_closure_environment (`String` key/`Integer` value (the repro), `Integer` key/`String` value, record value with the closures built in an outer loop and the list of closures copied; each `--debug`, output exact, `alloc_calls = free_calls`, `live_bytes 0`, no double frees)

Found by: bug hunt 2026-11-11 (D)

`mfb spec language functions` §6: "Closures capture copyable `LET` bindings by value." A map
loop "binds the loop variable as `MapEntry OF K TO V`" (`mfb spec language control-flow`), and
a `FOR EACH` element is an ordinary immutable local. A list or set element captured in a loop
and called after it works (`LAMBDA() -> p.x` over a `List OF Pt`, `LAMBDA() -> nm & "!"` over a
`List OF String`, both verified). A `MapEntry` element does not: the closure stores the
*address* of the loop's 16-byte `for_each_map_entry` stack slot rather than a copy of the
entry, so every closure from the loop aliases one slot, and after the loop the slot is dead
and the first field read faults.

**The single correct behavior a fix produces:** capturing a `MapEntry` copies the entry (its
key word and value word, with the same ownership the list/set element path gives a captured
record) into the closure environment, so a closure created in iteration *i* reads iteration
*i*'s key and value, during and after the loop.

References:

- `mfb spec language functions` §6 — closures capture by value.
- `mfb spec language control-flow` — map loop binds `MapEntry OF K TO V`; `entry.key`/`entry.value`.
- `mfb spec memory closures` — environment words; "a by-value capture owns exactly the blocks
  that call handed it" (`closure_env_word` doc comment).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
IMPORT collections
FUNC main AS Integer
  MUT fs AS List OF FUNC() AS String = []
  LET m = Map OF String TO Integer { "x" := 1, "y" := 2 }
  FOR EACH e IN m
    fs = collections::append(fs, LAMBDA() -> e.key)
  NEXT
  io::print("built " & toString(len(fs)))
  FOR EACH f IN fs
    io::print(f())
  NEXT
  RETURN 0
END FUNC
EOF
```

- Observed: builds clean; prints `built 2` then `Segmentation fault: 11` (exit 139).
- Expected: `built 2`, `x`, `y` (in the map's iteration order).

Same with `LAMBDA() -> e.key & toString(e.value)` (segfault after two closures from a prior
loop printed correctly).

Contrast (works today):

- Copy the fields first: `LET k = e.key` / `LET v = e.value` /
  `LAMBDA() -> k & toString(v)` → `x1`, `y2`.
- Call inside the loop body: `LET f = LAMBDA() -> toString(e.value)` / `io::print(f())` in the
  same iteration → `1`, `x`, `2`, `y`; passing `e` to a named function inside a lambda called in
  the same iteration also works.
- A record element of a `List` captured and called after the loop → correct per-iteration
  values (`12`, `34` for `Pt[1,2]`, `Pt[3,4]`).

## Root Cause

- `src/codegen/engine/control/builder_control/for_each.rs` (`lower_for_each`, the map arm):
  the loop allocates one `for_each_map_entry` stack object (16 bytes), rewrites its key and
  value words each iteration, and binds the loop local to the slot's *address*
  (`add_immediate(payload_off, sp, entry_payload_slot)` → `store_u64(payload_off, sp,
  local_slot)`). The local's value is therefore a pointer into the current frame that is only
  valid for the iteration.
- `src/codegen/engine/value/builder_values/ownership.rs:closure_env_word`: a captured
  `MapEntryOf(_, _)` is neither `is_freeable_flat_value` nor `owns_graph`, so the word is
  `ClosureEnvWord::Plain` — "copied verbatim and never freed". The copied word is the slot
  address, not the entry, and no environment routine copies the 16 bytes behind it.
- After the loop the slot is reused by later allocations (or holds the last entry), so the
  closure's `e.key` load reads garbage → fault. Within the loop, every closure from every
  iteration aliases the same slot (latent: all would report the last entry).

The list/set arms are immune because the loop local *is* the element value (a record pointer
or scalar), which the environment copies with ownership.

## Goal

- The reproduction prints `built 2`, `x`, `y`; two closures from different iterations give
  different keys/values after the loop.
- A captured `MapEntry` is freed with the closure environment like any other owned capture
  (no leak of the copied key/value blocks).

### Non-goals (must NOT change)

- Non-captured `MapEntry` use inside the loop (the slot scheme is fine for that).
- List/set element capture.

## Blast Radius

- `closure_env_word` / the environment-copy routine — fixed by this bug (`MapEntryOf` becomes an
  owned 16-byte copy whose key/value are copied under their own types).
- Any other place that stores a `MapEntry` local beyond the iteration: appending `e` to a
  `List OF MapEntry OF K TO V` (if the type is permitted there), returning `e` from a function,
  storing it in a record field — audit in Phase 1; each is the same dangling-slot hazard.
- `src/codegen/engine/analysis/handover.rs:is_captured_or_address_taken` — unaffected.

## Fix Design

Either (a) materialize a captured `MapEntry` as an owned heap copy at capture time (copy the
16 bytes, then copy key/value under their types, exactly as a record capture is deep-copied),
treating `MapEntryOf` as owned in `closure_env_word`; or (b) make the map loop allocate a fresh
entry object per iteration when the body captures the loop variable
(`is_captured_or_address_taken`). (a) is local to the capture path and also covers the other
escape sites found in the audit; prefer it.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the rt fixture (repro + per-iteration distinct values + a value-typed capture).
- [ ] Audit every escape of a `MapEntry` local beyond its iteration.

Acceptance: fixture segfaults today.
Commit: —

### Phase 2 — the fix

- [ ] Owned `MapEntry` capture; free with the environment.

Acceptance: fixture passes; `tests/rt-behavior/collections/*` map-loop fixtures unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`; leak check on the fixture.

Acceptance: only the new fixture's goldens are added; no cleanup-failure audit lines.
Commit: —

## Validation Plan

- Regression test(s): the fixture above.
- Runtime proof: repro prints `built 2 / x / y`.
- Doc sync: `mfb spec memory closures` if `MapEntry` gets its own environment-word rule.
- Landing gate: functions and collections rt harnesses, artifact gate.
- Full tier: scheduled background run.

## Open Decisions

- (a) owned copy at capture vs (b) per-iteration allocation when captured. Recommend (a).

## Summary

The risk is ownership of the copied key/value (a `String` key must be copied, not aliased,
and freed exactly once with the environment); the dangling pointer itself is a one-arm change.

## Fix

Measured cause: the Cause note holds. At HEAD (`/tmp/bs46-a-head-mfb`) all three regression
programs die with SIGSEGV after building their closures.

Fix design (a): a captured `MapEntry` is an owned aggregate.

- `ownership.rs:closure_env_word`: `MapEntryOf` is `ClosureEnvWord::Owned` (the `Plain`
  classification is gone). `map_entry_word_is_owned` is the class a key/value word belongs to
  (`is_freeable_flat_value || owns_graph`, the class every owned capture is in).
- Copy, `transfer.rs:copy_map_entry_to_current_arena` (the `MapEntryOf` arm of
  `emit_thread_copy_real`, so `copy_value_to_current_arena` and the environment routine's copy
  reach it): a fresh `MAP_ENTRY_BLOCK_SIZE` (16) block, each owned word copied under its own type,
  every other word verbatim.
- Drop, `drain.rs:emit_map_entry_drop` (reached from `emit_owned_value_drop`, so the environment
  routine's drop reaches it): each owned word dropped as an owned value of its type, then the
  block freed and the slot nulled.
- Capture, `lower_construct.rs`: `lower_value_owned` hands a `MapEntry` local over as the loop
  slot's address, so the capture copies it with the same copy, next to the resource-union box's
  capture copy. The loop arm and its slot are unchanged (the slot's literal `16` is now the shared
  `MAP_ENTRY_BLOCK_SIZE`, same value).

Other escapes of a `MapEntry` beyond its iteration (doc Phase 1), measured with this fix:
appending `e` to a `List OF MapEntry OF String TO Integer` fails native lowering ("packed payload
does not support type", already bug-1974); `RETURN e` from an `AS MapEntry OF String TO Integer`
function builds and the caller dies with SIGSEGV, filed as bug-2060 (not fixed here).

RED (HEAD via `MFB_TEST_EXE`) / GREEN: see the report commands. Also measured at `-O0`, `-O2`,
`-O3` for the record case: same output, `live_bytes 0`, no double frees.

Spec: `mfb spec memory closures` ("The Environment Routine").

Goldens expected to move: none for programs that capture no `MapEntry` (the only codegen
change elsewhere is the `for_each_map_entry` slot size spelled by a constant of the same value).
A program capturing one crashed or read a dead slot, so no runtime golden can carry it; a
compile-only native dump of one would gain the capture copy and the routine's copy/drop arms.
None identified (not swept: a guess).
