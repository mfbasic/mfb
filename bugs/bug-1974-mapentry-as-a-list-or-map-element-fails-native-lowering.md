# bug-1974: a map loop's `MapEntry` value cannot be stored in a `List` or as a `Map` value — `[kv]`, `collections::append([kv], kv)`, `Map OF … TO (MapEntry OF …) {…}` die unlocated in native lowering

> **Cause (coordinator, phase 32; hypothesis NOT confirmed).** Rule: any value that a `FOR EACH` over a map hands out (`MapEntry OF K TO V`) is an ordinary value that can be stored in a list or as a map value.
> Place (hypothesis): `src/codegen/collection/layout/builder_collection_layout/access.rs` (the payload read match), the matching writer in `payload_copy.rs` and comparer in `compare/builder_collection_compare/payload_match.rs`: all three know scalars, enums, `Func`, `String`, pointer payloads, `inline_collection_payload_size` records and nested collections, but not `ParameterType::MapEntryOf(_, _)` (bug-1567 made a MapEntry an owned aggregate in a closure environment: reuse its copy/free helpers).
> Fix: CONFIRM which of the three sites errors first; then teach each ONE shared payload classification about `MapEntryOf` (as an inline two-word aggregate, or a pointer to the owned entry, whichever bug-1567's representation makes the existing helpers handle), not three separate arms. Tests: `[kv]`, `append([kv], kv)`, `Map OF .. TO (MapEntry OF ..)`, read back, compare, free: `live_bytes 0`.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; unlocated internal error)

Status: Open
Regression Test: (proposed) tests/rt-behavior/collections/list-and-map-of-mapentry-rt (the loop bodies below; golden: the expected column)

Found by: bug hunt 2026-11-11 (g4)

`mfb spec language types` §4 lists `MapEntry OF K TO V` among the built-in templates whose
"concrete use … has a fully known type", and `mfb spec language collections` describes it as a
"compiler-owned record" (fields `key`, `value`) like `Pair`/`Partition`, which "are constructed
and field-accessed like ordinary records". The checker accepts a `MapEntry` as a list element or
map value (the inferred type `List OF MapEntry OF String TO Integer` is printed in the error),
a user record field (`Box[kv]`), a lambda parameter, and a plain `LET`. But the native
collection layout has no payload case for it: every list/map holding one fails the build with
`error: native collection packed payload does not support type 'MapEntry OF String TO Integer'`
and no file or line.

**The single correct behavior a fix produces:** a `MapEntry` is stored in a collection like
any other record value (copied), so each program below builds and prints its result.

References:

- `./mfb spec language types` §4 (built-in templates; `MapEntry OF K TO V` "is the
  compiler-owned record shape used when iterating a map").
- `./mfb spec language collections` (`Pair`/`Partition`/`MapEntry` are compiler-owned records).
- Related: bug-1567 (a lambda capturing a `MapEntry` loop variable dangles) — the same value
  kind, a different seam (closure capture, not collection payload).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64). Each is

```
IMPORT io
IMPORT collections
FUNC main() AS Nothing
  FOR EACH kv IN Map OF String TO Integer {"a" := 1}
    <body>
  NEXT
END FUNC
```

| `<body>` | observed (exit 1, unlocated) | expected |
| --- | --- | --- |
| `LET l = [kv]` / `io::print(toString(len(l)) & typeName(l))` | `error: native collection packed payload does not support type 'MapEntry OF String TO Integer' while lowering bind l AS List OF MapEntry OF String TO Integer while lowering for each kv` | `1List OF MapEntry OF String TO Integer` |
| `LET l = collections::append([kv], kv)` / `io::print(toString(len(l)))` | same | `2` |
| `LET m2 = Map OF String TO (MapEntry OF String TO Integer) {"x" := kv}` / `io::print(toString(len(m2)))` | same, `while lowering bind m2 AS Map OF String TO MapEntry OF String TO Integer` | `1` |
| `io::print(toString(len(collections::take([kv], 1))))` | same, `while lowering eval call io.print` | `1` |

Contrast (build and run, same HEAD): `LET e2 = kv` / `io::print(e2.key)` prints `a`;
`LET b = Box[kv]` (user `TYPE Box OF T` / `v AS T`) / `io::print(b.v.key)` prints `a`;
`LAMBDA(z AS MapEntry OF String TO Integer) -> z.key` called with `kv` prints `a`.

Programs: `/tmp/bughunt/gfuzz/n/tm.mfb` variants, `/tmp/bughunt/gfuzz/n/tq.mfb` (map-loop
variant); found while probing which list-literal element kinds reach a source-generic
`collections` member for the grammar fuzzer.

## Root Cause

`src/codegen/collection/layout/builder_collection_layout/access.rs` (the payload read match)
handles scalars, enums, `Func`, `String`, pointer payloads, `inline_collection_payload_size`
(inlined record/union slot blocks) and nested collections, and errors for anything else. A
`ParameterType::MapEntryOf(_, _)` is none of these — hypothesis: `inline_collection_payload_size`
(and the matching writer in `payload_copy.rs` and comparer in
`compare/builder_collection_compare/payload_match.rs`, which carry the same error text) know
user records and `Pair`/`Partition` through the record table but not the compiler-owned
`MapEntryOf` shape.

## Goal

- The table's programs print the expected column; a list/set/map of `MapEntry` compares and
  copies like a list of records.

### Non-goals (must NOT change)

- `MapEntry` stays read-only (no `WITH` on it, no user constructor).

## Blast Radius

- `access.rs`, `payload_copy.rs`, `payload_match.rs` payload matches — fixed by this bug.
- `Set OF MapEntry …` — not measured (guess: same error, or rejected as non-comparable first).

## Stopped: no rule fits as scoped (bug-staging-51, agent B)

**Which site errors first (measured).** The eight sites that raise the identical message were
tagged temporarily (`access.rs` ×1, `construct.rs` ×2, `payload_match.rs` ×3) and the compiler
rebuilt: all four table forms (`[kv]`, `append([kv], kv)`, `Map OF String TO (MapEntry …)`,
`take([kv], 1)`) fail first in `construct.rs` #1,
`src/codegen/collection/layout/builder_collection_layout/construct.rs:emit_payload_length_to_stack`
(the list/map build sizing the payload), not in `access.rs`, `payload_copy.rs` or
`payload_match.rs` as the hypothesis had it. The tags were reverted.

**Why it stops.** The Cause note's fix is to teach "the ONE shared payload classification"
about `MapEntryOf`. There is none to teach. Every payload site enumerates payload kinds in its
own `match`: `emit_payload_length_to_stack`, `emit_copy_payload_to_collection` (`construct.rs`),
`emit_load_payload_with_stride` (`access.rs`), the three compare branches in `payload_match.rs`,
`collection_payload_alignment` (`payload_copy.rs`), and the graph-drop / cross-arena paths
(`graph_drop.rs`, `collection_transfer.rs`). The nearest existing payload, `Func` (an 8-byte
pointer to an owned object with type-specific copy and drop), is special-cased at 24 places in
12 files (`grep -rn "ParameterType::Func(" src/codegen/collection src/codegen/cleanup src/codegen/memory | grep -v /tests/ | wc -l`).
bug-1567 made a `MapEntry` an 8-byte pointer to an owned 16-byte `{key word, value word}` block
(`transfer.rs:copy_map_entry_to_current_arena`, `drain.rs:emit_map_entry_drop`), so the two
designs that fit are:

1. **An owned pointer payload, like `Func`.** Introduce one shared classifier first (a refactor
   of the ~8 match sites so `Func` and `MapEntryOf` share one arm that dispatches copy/drop by
   type), then give the runtime graph-drop walker a kind for the 16-byte block
   (`graph_drop_kind` keys on `TypeModel.graph_drop_kinds`, seeded from the program's types),
   plus a key-then-value compare in `payload_match.rs` (`Func` has none: it is not comparable).
2. **Register each `MapEntryOf(K, V)` as a two-field record** (`key`, `value`) in
   `TypeModel.record_fields`, so the existing record payload machinery takes it. This changes
   more than collection payloads: `record_field_is_pointer` / `named_field_is_pointer` (a
   record field of MapEntry type), `type_is_memcpy_copyable` for a `MapEntry OF String TO
   Integer` (a flat record), and with it how a MapEntry LOCAL (the loop's stack slot) is
   copied, freed and captured. It also assumes the record copy routines work field by field on
   a block whose String word points outside the block (the map's data region), which is not
   measured.

Either is a design change across the collection layout, larger than this doc's "small"
estimate, and (2) changes the classification of MapEntry values outside collections. Owner
choice needed; nothing landed. Probe: `/tmp/bs51b-p1974` (four forms, one at a time).
