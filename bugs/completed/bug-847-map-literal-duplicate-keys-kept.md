# bug-847: a `Map OF K TO V { … }` literal with a repeated key builds a map holding that key twice

Last updated: 2026-10-31
Effort: small (<1h)
Severity: MEDIUM
Class: Correctness

Status: Fixed (bug-staging-25)
Regression Test: tests/syntax/collections/map-literal-duplicate-constant-key-invalid (constant keys); tests/rt-behavior/collections/map-literal-runtime-duplicate-key-rt and tests/runtime/rt_map_literal_collision_frees.rs (run time)

## Cause (coordinator, bug-staging-24)

- Rule: a map never holds two entries with equal keys; a map literal naming the same constant key twice is a located compile error (owner decision 2026-10-05, done on bug-staging-24). OWNER RULING 2026-10-18: non-constant keys that turn out equal at run time RAISE `ErrInvalidArgument` (77050002) at the literal, and no map is built (not last-wins).
- Where: no verifier rule checks constant-key uniqueness (`src/ir/verify/values.rs:check_value_depth`, `IrValue::MapLiteral` arm), and `builder_collection_layout.rs:lower_map_literal` writes one entry per slot with no equality test.
- Fix (remaining half): `builder_collection_layout.rs:lower_map_literal` inserts each entry through the map's own key lookup (as `lower_set_literal` does) and raises `ErrInvalidArgument` when a key is already present, freeing what it built; `mfb spec memory`/language map-literal text and the literal's declared errors state it.

**Owner decision (2026-10-05):** a map literal with a repeated key is a compile error. Insert/last-wins semantics is
rejected. Where keys are compile-time constants, equal keys are a located diagnostic. The
fix must also define (and the spec state) what happens when keys are non-constant
expressions that collide at run time. Raise this with the owner before picking a runtime
behavior; do not silently collapse.

A map literal that names the same key more than once is lowered entry-by-entry
into the packed collection block with no de-duplication, so the resulting `Map`
holds duplicate keys. `len` counts every copy, `FOR EACH` yields the key twice
with both values, `collections::keys`/`values` return both, `collections::get`
returns the FIRST copy's value, and a later `collections::set` of that key
updates only one of the copies (the other keeps its stale value). The `Set OF T`
literal, by contrast, inserts each element so duplicates collapse. The bug is
silent: no diagnostic, and every reader reports a different "truth" about the
map.

The single correct behavior a fix produces: a map never holds two entries with
equal keys. Either the literal is rejected at compile time when two constant keys
are equal (owner decision), or — matching `collections::set` and the set literal
— each entry is inserted so a repeated key collapses to one entry (last value
wins, as a sequence of `collections::set` calls would give). Recommended: insert
semantics (keys may be non-constant expressions, so a compile-time check cannot
catch every case anyway).

References:

- `src/docs/spec/language/12_collections.md` (Collections) — the example
  `LET m = Map OF String TO Integer { "a" := 1, "b" := 2 }` and "`Set OF Integer
  { 1, 2, 3 }` ' literal (duplicates collapse)"; the spec says nothing about a
  repeated Map key, but a Map with duplicate keys contradicts the `Map` type
  itself (`src/docs/spec/language/04_types.md` §4 collection type forms) and the
  map-key equality rule in `src/docs/spec/memory/05_collections.md`.
- Found during hardening batch B03, topic `language/12_collections`.

## Failing Reproduction

```
mfb init d2   # then replace src/main.mfb with:
IMPORT io
IMPORT collections
FUNC main() AS Nothing
  MUT m = Map OF String TO Integer { "a" := 1, "a" := 2 }
  io::print("len=" & toString(len(m)))
  m = collections::set(m, "a", 9)
  io::print("after set len=" & toString(len(m)))
  FOR EACH e IN m
    io::print(e.key & "=" & toString(e.value))
  NEXT
  LET vs = collections::values(m)
  io::print("values=" & toString(len(vs)))
END FUNC
```
`/tmp/hardening/mfb build && ./build/d2.out`

- Observed:
  ```
  len=2
  after set len=2
  a=9
  a=2
  values=2
  ```
- Expected (insert semantics): `len=1`, `after set len=1`, one line `a=9`, `values=1`.

Also observed (same build): `Map OF String TO Integer { "a" := 1, "b" := 2, "a" := 3 }`
gives `len=3`, `get(m,"a")=1`, FOR EACH `a=1 b=2 a=3`, `keys` length 3, and
`collections::removeKey(m, "a")` then leaves `len=1`.
`Map OF Integer TO Integer { 1 := 1, 1 := 2 }` gives `len=2`;
`Map OF Boolean TO Integer { TRUE := 1, FALSE := 0, TRUE := 5 }` gives `len=3`, `get(TRUE)=1`.

Contrast (works): `Set OF Integer { 3, 1, 2, 3, 1 }` has `len=3`;
`collections::set` on an existing key replaces in place (len unchanged).

## Root Cause

`src/codegen/collection/layout/builder_collection_layout.rs:lower_map_literal`
lowers each `(key, value)` into a `CollectionValueSlot` and hands the whole vector
to `lower_collection_values`, which sizes and writes one entry per slot
(`count = slots.len()`) — there is no equality test between keys. The sibling
`lower_set_literal` instead starts from an empty set and calls
`lower_map_set_in_place` per element, which is why sets collapse duplicates. No
verifier rule (`src/ir/verify/values.rs:check_value_depth`, `IrValue::MapLiteral`
arm) checks constant-key uniqueness either.

## Goal

- After the fix, every Map literal yields a map whose `len` equals the number of
  distinct keys, and `get`/`FOR EACH`/`keys`/`values` agree.

### Non-goals (must NOT change)

- Layout of a map literal with distinct keys (byte-identical goldens).
- The bitwise key-equality rule for `Float` keys (`+0.0` and `-0.0` stay distinct).

## Blast Radius

- `builder_collection_layout.rs:lower_map_literal` — fixed by this bug.
- `lower_set_literal` — unaffected (already inserts).
- Module-level `LET G AS Map OF String TO Integer = Map OF String TO Integer { "a" := 1, "a" := 2 }`
  (data-object path, `src/codegen/memory/data/data_objects.rs`, `NirValue::MapLiteral`
  arm) — same bug, measured: prints `len=2 a=1`. Fixed by this bug too.

## Fix Design

Either route the map literal through the same per-entry in-place insert as the
set literal (simplest, last-wins) or de-duplicate equal constant keys at lowering
and keep the packed fast path for the distinct case. Rejected: silently keeping
first-wins — it disagrees with `collections::set` semantics.

## Validation Plan

- Regression test: rt fixture printing len/FOR EACH/get for duplicate String,
  Integer, Boolean, record keys.
- Doc sync: state the repeated-key rule in `language/12_collections.md`.

## Open Decisions

- Repeated key: last-wins insert (recommended) vs. compile-time error for equal
  constant keys.

## Partial fix (constant keys only; the doc stays open)

Done: `src/ir/verify/values.rs:check_value_depth`, `IrValue::MapLiteral` arm, now refuses a
literal that names the same constant key twice with the new rule `TYPE_DUPLICATE_MAP_KEY`
(`2-203-0146`, registered in `src/rules/table.rs` and `mfb spec diagnostics rule-codes`). A key
is a constant when it is a literal or a negated numeric literal (`constant_key`); `Float` keys
compare bitwise (`0.0` and `-0.0` stay distinct), `-0` equals `0` for the other numeric types.
It applies to a local and to a module-level `LET G AS Map ... { "a" := 1, "a" := 2 }` alike
(measured: both report). Spec: `src/docs/spec/language/12_collections.md` (the bullet naming the
rule; it states that a run-time collision of non-constant keys is not yet specified).

Limits: the diagnostic is located at the literal's statement line, not at the second key (the IR
carries a line per statement, not per key). One report per repeated key occurrence.

NOT done (waits on the owner, asked 2026-10-17): the run-time collision of non-constant keys
(`ErrInvalidArgument` recommended, or last-wins). `lower_map_literal`
(`src/codegen/collection/layout/builder_collection_layout.rs`) still writes one entry per slot
with no equality test; nothing there was changed. The rt-behavior fixture in the Validation Plan
belongs to that half.

Test: fixture `tests/syntax/collections/map-literal-duplicate-constant-key-invalid` (String,
Integer, Boolean and negated-Integer duplicates, plus distinct-key literals that must build).
RED on the pre-fix compiler: all five duplicate literals built with no diagnostic. GREEN: five
reports, one per literal, none for the distinct ones. Ran `bash scripts/test-fast.sh --accept
'map-literal-duplicate-constant*'`.

Goldens expected to change: none existing (a repeated constant key never compiled in a passing
fixture except by mistake; the new fixture's own `golden/build.log` only).

## Fix — run-time half (bug-staging-25)

Owner ruling 2026-10-18: non-constant keys that turn out equal raise `ErrInvalidArgument`
(77050002) at the literal and no map is built.

- **One predicate.** `src/ir/map_keys.rs` is the single definition of a constant map key
  (`constant_map_key`, the identity the verifier already used, moved out of
  `ir/verify/values.rs`) and of a literal whose keys can collide at run time
  (`map_literal_keys_can_collide`: two or more keys, not all of them distinct constants). Each
  tree projects its key nodes onto `MapKeyForm` (`IrValue::map_key_form`,
  `NirValue::map_key_form`, `fallible.rs:hir_map_key_form`) and asks it; nobody keeps a second
  notion of "constant".
- **Codegen.** `lower_map_literal` keeps its packed one-allocation layout when the keys cannot
  collide — byte-identical for every constant-key, single-key and empty literal. Otherwise
  `lower_checked_map_literal` (`builder_collection_layout/map_literal.rs`) evaluates every key
  and value in source order, inserts the entries in order through `lower_map_set_in_place`
  (the `Set` literal's insert), and records a collision when an insert leaves `count` unchanged.
  It inserts every entry even after a collision, so each value is owned by the map exactly as on
  success, then drops the map and raises `ErrInvalidArgument`; on success it ends with the
  shared `emit_shrink_collection_to_fit` (bug-1009/1010/1011), so the literal stays exact. A
  module-level literal goes through the same `lower_map_literal` (`data_objects` only collects its
  strings), so it needs nothing separate.
- **Fallibility is taught everywhere a raising operator is.** The HIR census
  (`fallible.rs:expression_escapes`, so an enclosing function is fallible), the inline-`TRAP`
  desugar (`trap_hoist_kind`, the lift in `rewrite_trap_call`, the checked-root tests in
  `hoist_trap_calls` and `lower_inline_trap` — the literal is wrapped in `Checked` like a raising
  operator), the dead-handler check (`flow.rs:checked_value_can_raise`; the
  `TYPE_INLINE_TRAP_DEAD_HANDLER` warning no longer fires on such a literal) and the
  function-TRAP definite-initialization census (`trap_init.rs:value_may_fail`). This follows from
  the ruling plus the existing error model (§8.6 rule 11: a `TRAP` covers every raise site in its
  expression); no new contract was needed. `mfb audit`'s census follows only calls, so like
  raising operators the literal is not an audit raise site.
- **Spec.** `language collections` (the bullet now states the run-time rule), `language
  error-model` (the literal is a raise site in §8.6 rule 11's list and in the "can fail" census),
  `memory collections` (*Capacity Headroom and Growth*: how the checked literal is built and that
  it stays exact).

Tests:

- `tests/rt-behavior/collections/map-literal-runtime-duplicate-key-rt`: String, Integer (also
  colliding with a constant key, raised inside a helper and caught by the caller's `TRAP`) and
  Float (`+0.0`/`-0.0` do NOT collide, `1.5`/`1.5` do, caught by a function-level `TRAP`)
  collisions print `77050002`; distinct non-constant keys build normally, in order. RED on the
  pre-fix compiler: every collision built a 3-entry map (`String collide len=3`, `Integer collide
  len=3`, `Float 1.5/1.5 len=2`) and the String case drew `TYPE_INLINE_TRAP_DEAD_HANDLER`. GREEN
  after; goldens seeded for this new fixture only (`sync-goldens.sh … map-literal-runtime-duplicate-key-rt`
  over placeholder files), then `test-accept.sh … 'map-literal-*'` → 2 passed.
- `tests/runtime/rt_map_literal_collision_frees.rs`: 2,000 raises with fresh `String` keys and
  values under an inline `TRAP`, and 1,000 raises with recursive-record values (one collision
  then a pending entry); both end with `alloc_calls == free_calls` and `live_bytes 0`. The
  first draft dropped the not-yet-inserted graph values itself and double-freed their top block
  (21,001 frees for 20,001 allocs, `double_free_skips 1000`), which is why every entry is now
  inserted before the raise.
- `src/ir/map_keys.rs` unit tests (3).

Goldens expected to move (the coordinator regenerates): none measured. A non-constant-key
literal with two or more keys changes its `.ncode` (checked path) and, under an inline `TRAP`,
its `.ir` (the `Checked` wrap). Scanned with `rg` over `tests/`: only
`rt-behavior/types/types-behavior`, `rt-behavior/arena/flat-record-string` and
`rt-error/types/types-map-key-comparable-valid` have such literals, none under a `TRAP`, and
they carry no native-code golden; `test-accept.sh` on the three → passed. `artifact-gate` on
`general` and `process` (constant-key literals) → 0 diffs; `http` → 5 `.ncode` diffs, localized
to the bug-1011 shrink step in the http package's `collections::transform` (5 `shrink_fit`
labels, 0 `map_lit` labels in its `.ncode`).

Found while fixing, filed: bug-1134 (an inline `TRAP` over a collection literal of recursive
values leaks, pre-existing — the list-literal path does not touch this change) and bug-1135 (the
collision's `ErrorLoc` is `0:0`: a map literal carries no source location; fixing it changes the
IR encoding).

## Follow-up (bug-staging-25 review): constant keys compared by value, not spelling

Coordinator finding on staging: `Map OF Float TO Integer { 1.0 := 1, 1.00 := 2 }` built a
two-entry map — `constant_map_key` keyed a constant on its TEXT, and a Float/Fixed/Money
literal's text is not canonical (Integer text is, so `16`/`0x10` was caught). Neither
`TYPE_DUPLICATE_MAP_KEY` nor the run-time check ran.

Fix: `MapKeyIdentity` is now `(type, MapKeyValue)`, the value under the map's key equality,
parsed by the parsers the constant lowers through: `numeric::expand_scientific_notation` +
binary64 bits for `Float`, `fixed_raw_from_decimal` / `money_raw_from_decimal` for
`Fixed`/`Money`, `i64` for `Integer`/`Byte`, the (lexer-decoded) text for every other type
(a `String`'s escapes are already resolved: `"A"` and `"\u{41}"` were already one key).
Negation applies to the value — arithmetic for integers and carriers, the sign bit for a
`Float` — so the old zero special case is gone. A spelling a parser refuses keeps its text
(the verifier's range check reports it). Both the diagnostic and the run-time path read this
one identity. Spec: `language collections` states keys compare by value.

Tests: `map_keys` unit test `keys_are_compared_by_value_not_spelling`; the syntax fixture gains
`f` (Float `1.0`/`1.00`), `g` (Fixed `1.50`/`1.5`), `h` (Money `2.10`/`2.1`) — each now
`TYPE_DUPLICATE_MAP_KEY` — and `ok5` (Float `1.0`/`1.5`/`-1.0`) which builds; `ok3`
(`0.0`/`-0.0`) still builds. RED: the main-branch compiler (`/tmp/main-dbg-target`) on the
extended fixture reports only the five old literals (lines 11–15), none of 16–18. GREEN: eight
reports (`grep -c TYPE_DUPLICATE_MAP_KEY` on the actual build.log), none for `ok1`–`ok5`.

Golden changed: this fixture's own `golden/build.log` only — every old report moves down one
line (the header comment gained a line) and the three new reports are added; no other golden
is expected to move (a literal whose constants were distinct by text and value is unchanged;
only literals with two equal-valued, differently spelled constants change, and those no longer
compile).
