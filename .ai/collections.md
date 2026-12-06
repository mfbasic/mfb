# Collections codegen (List/Map/Set) invariants

Invariants and hard-won lessons for the MFB compiler's native collection codegen — memory management, in-place mutation, presizing, optional-param lowering, HOF rewrite economics, and read-only borrows.

## List memory management: headroom + amortized-O(1) append

Collection mutation codegen is rewritten for amortized-O(1) append.

- **In-place MUT append**: `try_inplace_append_assign` (`collection/assign/builder_inplace_assign/mod.rs`) detects `name = collections::append(name, item)` for a single element on a non-`by_ref` owned MUT list local and routes to `lower_list_append_in_place` (`collection/list/list_mutate/append.rs`): write into the spare slot + bump count/dataLength when there's room, else realloc with geometric headroom. Soundness rests on value semantics + copy-insertion (no live alias); a `FOR EACH` whose body writes its iterable walks a copy (see "In-place mutation" below). transform/filter use the same helper on their private accumulator.
- **GOTCHA — the in-place arms assume one owner and never check it; copy-insertion is what makes that true** (bug-601). For a flat value `lower_value_owned` copies an aliasing source with `copy_flat_block`. For a value whose type reaches a type cycle it copies with the graph walker (`needs_graph_copy`, plan-134-D) at the five owning stores — bind, assign, global, return (`lower_returned_value`) and closure capture — unless plan-134-C's analysis says the store is the source's last read, which moves. Before that, `MUT ys = xs` over a `List OF Tree` shared `xs`'s block, and an in-place `append` on `ys` grew it under `xs` (`ys=6 xs=112`, a read of freed memory). Construction stores aliased until plan-134-E: a constructor argument and the in-place list/map arms' item operand were lowered with plain `lower_value`, so `xs = collections::append(xs, Node[kids := xs, tag := 1])` stored `xs`'s own block (SIGSEGV at the next `get`). They now go through `lower_value_stored`. Adding a drop for the class before every owner held a distinct graph would have double-freed. plan-134-G added the owner drops (`owns_graph`) only after that, and plan-134-H the in-place element drops (`emit_drop_list_element` / `emit_drop_entry_value`) — see bug-536 shape C. The helper-built pointer-`String` records (`net::Address`, `udp::Datagram`, `audio::AudioDevice`) were in this class and left it by being flattened onto the ordinary record layout (plan-132, bug-599/601), not by adding copy-insertion. `json::parse` depends on the in-place `append` over `List OF Json`, so declining the arms for the class is not free.
- **Headroom**: `emit_write_collection_header_full` sets capacity/dataCapacity > count/dataLength. Growth shape (`emit_geometric_step`): lookup 4→1024 then ×1.5; data 32→64KiB then ×1.5. Literals/splices stay tight.
- **Every in-place grow tries `arena_extend` first** (plan-183-D, `collection/buffer/extend_in_place.rs:emit_list_try_extend`): append (plain, bulk, self-slice, inline-field), insert/prepend, repeat, map set (value grow and capacity grow), map reserve, string self-append. On success it rewrites the header, moves the data region up when the table grew (`emit_block_copy_backward` — the regions overlap) and zeroes the uncovered table bytes, then jumps to the site's **post-install label** (`write`/`vwrite`/`fits`), skipping copy, free and install — the block never moves. A NEW grow arm: pass the same new size the allocation would use (maps include the `capacity × 16` bucket region via `is_map`), and jump to a point that reloads the block from its slot. The variable-width `set` repack stays allocate-copy-free on purpose (entry order ≠ data order). Only huge chunks (≥ 32 MiB) usually extend — medium grows down, so a medium chunk has only a free run above it; expect `extend_hits` to count the huge-tier steps.
- **GOTCHA — a fixed-width payload's data capacity is NOT an independent counter** (bug-621). For a fixed-width list element (`list_element_is_fixed_width`) or a map entry whose key and value are both fixed-width, every in-place grow sets `dataCapacity = newCapacity × stride` (`emit_fixed_width_data_capacity`), still clamped to at least the bytes needed. Stepping data on its own step — even on the grows the *count* triggered — froze the reservation at ≈19 bytes per slot whatever the width: a 16 MiB append-built `List OF Byte` peaked at 982 MB RSS, byte-identical to a `List OF Integer`. Only variable-width payloads (whose data need is independent of the count) keep the independent data step. A new grow arm must make the same split; `tests/runtime/rt_list_append_growth_bounds.rs` pins each existing arm against the rule.
- **GOTCHA — data base uses capacity, never count**: with headroom the data region is at `header + capacity*ENTRY`. Always use `emit_collection_data_pointer`. Two hand-written runtime helpers (`_mfb_rt_fs_path_join`, `_mfb_rt_sort_string_list` in mod.rs) had count-based bases → read garbage from a grown list; fixed to load COLLECTION_OFFSET_CAPACITY. Any NEW hand-rolled collection reader must do the same. (Note: `_mfb_*` helper calls clobber all caller-saved registers x0-x17 — spill live scratch such as x14/x15 to stack slots.)
- **Shrink-to-fit copies**: `copy_collection_tight` re-tightens every collection value copy (copy_flat_block routes collections to it) so headroom never leaks into a snapshot or across a thread boundary.
- Removal leaves lazy holes (bug-732), bounded without liveBytes tracking: see "Dead bytes" under In-place mutation.
- Result: benchmark/append 44ms→5.3ms (4× faster than CPython, ~C -O2). Runtime proof: tests/collection-memory-grow-rt.


## In-place mutation: one table, four sites (plan-121-A, plan-142), every field (plan-145), and every `String` builtin (plan-146)

`x = OP(x, …)` — a *self-update* of a `List`/`Map`/`Set` (and, since plan-146, of
a `String`: `s = s & t` and every `String` builtin whose result is derived from
`s`) — mutates `x`'s own block instead of building a new one, at every
binding site that can hold one: a function local (S1), a module-level global
(S2), a local inside a `FOR EACH` over itself (S7), and a `MUT` captured by
reference in a `collections::forEach` lambda (S9). A **field** of a record or of a
`RES … STATE` payload is a site of the same seam (plan-145): `r = WITH r { f :=
OP(r.f, …) }` and `h.state.f = OP(h.state.f, …)` build a `SelfUpdateSite` whose
`field` names the owner (`FieldContainer::{Record, State, Global}`), the field, and
any nested path, and every arm serves it (see "Field sites" below). The seam is
`src/codegen/collection/assign/self_update/mod.rs`:

* `SELF_UPDATE_ARMS` — the dispatch list, `(ArmId, fn)`. The `NirOp::Assign` and
  `NirOp::StoreGlobal` lowerings in `engine/control/builder_control/` (`assign_op.rs`,
  `store_global.rs`) build a
  `SelfUpdateSite` and call `try_inplace_self_update`, which tries each arm; the
  first to accept lowers the statement, and if none does the statement takes the
  general copying reassignment. **Declining is correct only where the spec says a
  copy is required** (the old value is still read — a live snapshot, `FOR EACH`,
  or a callee that can store to it). In-place `MUT` self-update is a guaranteed
  cost bound, not an optimization (owner decision, bug-652): an arm that declines
  anywhere else, or accepts but costs O(size of `x`) where the call adds, removes
  or moves fewer elements, is a bug. An arm that cannot prove its gates must still
  decline having emitted nothing (`O-order-1`) — and that decline is then the bug
  to fix, not a safe default. bug-732 closed the last measured offenders (`mfb
  spec memory collections`, Self-updates, "Cost", now lists none); pin any new
  one's fix with a CPU-time scaling test like
  `tests/runtime/rt_self_update_cost.rs` (equal total work as `R` runs of `n` vs
  one of `R·n`; wall time is useless on a loaded box — measured 4.61 s wall for
  0.71 s CPU).
* **Shrink compaction cost (bug-652, bug-732).** `lower_list_compact_in_place`'s
  probe and slide walk every entry; that is the call's work for `KeepSource::Marks`
  (`filter`/`distinct`) and for a range with `start > 0` (every kept element
  moves), but not for a `start == 0` range. So a range first tries
  `emit_compact_range_truncate`: `len == count` is a no-op, `len == 0` resets,
  otherwise it walks the REMOVED entries from the last down, retracting
  `dataLength` over each payload that ends (aligned) at it and leaving any other
  (list reordered by `sort`/`prepend`/`insert`/relocating `set`) as dead bytes.
  The dropped-element (graph-free) pass jumps its index over a range's kept run.
  `removeAt` likewise shifts only the later entries and retracts or leaves a hole.
* **Dead bytes: leave them at the removal, reclaim them at every grow — including
  a COPYING grow (bug-732).** Counting live bytes to decide on a repack is an
  O(count) walk, which is the whole cost bug-732 removed from removals. It moved
  to the grows, where the entry copy already costs O(count):
  `emit_list_reclaim_before_grow` runs at the realloc label of every in-place
  variable-width grow (`append`, bulk `append`, `insert`/`prepend`, and the
  record-field forms) and repacks (`emit_repack_list_data`, then retries the room
  check) when dead > live; `lower_list_insert_collection` (the copying
  append/insert/prepend, which is also the rebuild at a non-last record field)
  packs A's live payloads instead of copying its data verbatim when dead > live.
  **Missing either is unbounded memory, not a slow path**: without the in-place
  reclaim a pop/insert churn of 64 strings went 1.1 MB → 8.7 MB for 8× the rounds;
  without the copying pack, `removeAt` in place + `append` rebuilt at a non-last
  field went 75 KB → 537 KB → 4.2 MB (and each copy copied the growing dead
  region, so it was quadratic too). **The reclaim's trigger has two traps, both shipped once (bug-732 C6, C7):** (1) never compute `dataLength - live` — `live` counts ENTRY-order alignment pads and an out-of-order region can hold fewer, so it underflows; the map reclaim then "repacked" forever (`list-set-shared-offset-rt` hung). Compare `dataLength > 2 * live` instead. (2) A repack keeps `capacity` and SHRINKS the data region to step(live), while a verbatim grow steps BOTH `capacity` and `dataCapacity` — so a small list whose data keeps overflowing alternated repack/grow and doubled its entry capacity every cycle (two strings: 1 KB → 933 KB for 8× rounds; records 3.1 GB; an insert shape never finished). The list reclaim therefore also repacks on ANY dead bytes while `count < capacity`. `a_small_list_under_length_changing_churn_stays_small` pins it. A NEW path that grows a list's data region,
  in place or by copying, must do one of the two; `rt_self_update_cost`'s churn
  test (peak live bytes flat for 8× the rounds) is the instrument, and it goes
  red only if the churn actually reaches your path — prove it red with the
  reclaim disabled. A plain copy (`copy_collection_tight`) still carries dead
  bytes (it does not grow, so it cannot accumulate them).
* `SELF_UPDATE_TABLE` (tests only, `self_update/tests/census/self_update_table.rs`) — one row per self-update-shaped registry
  function: `Arm(&[ArmId])` or `Exempt { reason, proof }` (the result is not built
  from `x`'s block, and `proof` cites the lowering that shows `x` is only read).
  **There is no third kind** — `Deferred(plan)` exists only for the
  `AttributedString` rows a named follow-up plan owns (plan-146-A Open Decision 1).
  Since plan-146 the census counts a `String`/`AttributedString` first parameter
  too, and a second source (`TIER_B_TRANSFORMS`) covers the 19 `AttributedString`
  transforms `mfb man` renders no overload for. A new builtin with a self-update form needs a row, or
  `self_update_census_covers_every_registry_overload` fails naming it; and it needs
  a line in `tests/runtime/inplace_self_update/cases.tsv`, or
  `tests/guards/inplace_self_update_census.rs` fails naming it. The matrix test
  (`every_arm_row_fires_at_every_enabled_site`) compiles every `Arm` row's probe at
  every site and requires its marker; `tests/runtime/rt_inplace_self_update.rs`
  requires every line's allocation count to stay flat in `N` at every site.
* **Failure atomicity.** Every error an arm can raise — a callback's, an index or
  domain error, `ErrOutOfMemory` from a grow — is raised before its first write,
  so a failed self-update leaves `x` exactly as it was
  (`tests/runtime/rt_inplace_failure_atomic.rs`). Per-element state lives in the
  function's self-update scratch (`emit_reserve_self_update_scratch`), not in a
  per-statement allocation.
* **The `String` half** (plan-146, `collection/assign/string_self_update/`) is a
  second resolver, `resolve_string_self_update`: plan-142's gates on a
  `CollectionTypeLayout` (G10), which no `String` has. Four arms —
  `StrIdentity` (`toString`), `StrWindow` (13 rows whose result is a run of `s`'s
  bytes), `StrGrow` (6 rows that add bytes) and `StrRewrite` (6 rows built in the
  scratch and copied back) — plus the concat arm. Three things a new `String` arm
  must respect:
  - **The capacity shadow is the rule, not the exception.** A block whose length
    changed in place is no longer `byteLength + 9`, so its drop would free the
    wrong size. `is_string_self_update` is the ONE predicate that decides which
    bindings get a shadow, and both prescans (`prescan_string_self_appends`,
    `add_global_string_capacities`) ask it; `STRING_SHADOW_ARMS` is the list of
    arms that need one. An arm that changes the length and is not in that list is
    a silent wrong-sized free.
  - **A by-ref capture shares its OWNER's shadow** through a closure-environment
    word (`string_shadow_captures`), as a lambda already shares its creator's
    scratch. Every store through the reference — including a plain reassign — must
    size its free by that shadow and reset it. The word is read into a frame slot
    at first use: `%closure_env` is a call-boundary token, not a pinned register,
    so an arm that calls a helper (`os::appResourcePath`) cannot re-read it
    afterwards. `closure_env_free_types` must count every extra word, or the env
    free is short.
  - **A `String` arm serves no field site** (`FieldReach::None`): a `String` record
    field is `deferred:string` until the follow-up plan. Each such arm needs its
    `FIELD_NEVER` row at all 15 field sites.

Where the destination lives is `InPlaceDest`
(`src/codegen/collection/assign/inplace_dest.rs`):

* `Direct { slot }` — a local; the slot holds the block pointer and a realloc
  repoints it.
* `Inlined { block_slot, field_index, write_back }` — a record or `STATE` field; the
  collection lives *inside* the owning record's block, so a realloc grows the
  **record** block. `write_back` is `Some` only for `STATE`, whose block pointer is
  shared with the resource record and is republished through
  `RESOURCE_OFFSET_STATE` after the mutation (§15).
* `Ref { ref_slot, block_slot }` (S9) and `Global { name, block_slot }` (S2) — the
  arm works on a frame copy of the block pointer (read through the reference, or
  out of the global), and `close_inplace_dest` stores it back.
* plan-145: `Inlined`'s `write_back` is `WriteBack::{None, State, Global, Ref}`
  and it carries the field's `path` (the inlined records above it). The unopened
  `StateField`, `GlobalField` and `RefField` emit nothing until the arm calls
  `open_inplace_dest` after its gates (`O-order-1`), which loads the owner's block
  pointer into a working slot and turns them into `Inlined`; `close_inplace_dest`
  publishes it back (the STATE slot, the global, or through the reference).

`InPlaceGate` holds the aliasing proofs, with `admits_with` a pure predicate over a
borrowed `LiveIterables` view so the decline conditions are unit-testable. The
`G*` names are plan-121's (`planning/completed/plan-121-gate-inventory.md` is that
plan's history; the code and its comments are the current list). Rules that are
easy to get wrong:

* **`O-order-1`: every gate runs before the first `lower_value`.** An arm that
  lowers a value and then declines emits dead code and leaks a stack slot, and
  because vreg/stack-slot allocation order is observable in the emitted bytes, it
  also breaks byte-identity for every unrelated fixture in the function.
* **Nothing may still read the block an arm rewrites.** A live `FOR EACH` holds the
  block pointer and count, so a loop whose body writes its iterable local walks a
  copy made once at entry (`lower_for_each`, plan-142-F) and the body's
  self-updates are free; `G7` still declines under a loop that borrows (a
  graph-typed local the copy cannot take). A call argument rooted at a local that
  a sibling closure captures by reference (`forEach(acc, LAMBDA … acc = …)`) is
  likewise a snapshot (`operand_snapshot.rs`), as a global argument whose callee
  can store to it is (bug-665). At S2, `G-global-operand` declines when an operand
  — or the call itself, through a callback — can store to the global.
* **A `String`'s capacity shadow must describe the live buffer.** The concat arm
  keeps `s`'s spare bytes in a frame slot (a global's in a hidden `$strcap$g`
  global), and every other store to `s` resets it. A by-ref-captured `String` gets
  no shadow at all: a callback could replace the buffer without seeing it
  (`rt_byref_string_capture_capacity`).
* **There is a SECOND aliasing surface, and only payload-relocating ops hit it.**
  The `FOR EACH` rule above is about what an *iterator* sees; it is not the whole
  question. Ask also: **what else holds a reference into the bytes this operation
  moves?**

  | op | what it moves |
  |---|---|
  | `append`, bulk `append` | writes only *past* the live data |
  | `insert`, `prepend` | shift the 40-byte *lookup entries*; new payload goes at the data *tail* |
  | `set` (same-size) | overwrites one payload in place |
  | `removeAt` | shifts the later *entries*; since bug-732 the data region is untouched (a hole, or `dataLength` retracts) |
  | **a grow that reclaims dead bytes** (bug-732) | **repacks every live payload into a new block** |

  Relocating a payload is safe only while nothing refers into it, and for a
  **recursive** element type something used to. `type_participates_in_cycle`
  (`collection/layout/builder_collection_layout/type_predicates.rs`) marks that class:
  such a value is a *pointer-linked graph* that inline copy codegen cannot
  reproduce, so it needs a per-type runtime copy function. Until bug-538 an
  ordinary `collections::get` of one was therefore **not** the independent deep
  copy a `String`, record or nested-list element gets. Read an element, remove one
  in place, and the value you read followed moved bytes.

  `try_inplace_remove_at_assign` declined on that predicate (gate `G24`) until
  plan-134-H lifted it. `get` has returned an owned deep copy since bug-538, and
  the compaction now frees the removed element's graph. **The rule it encoded still
  stands for any value that can alias a buffer:** an arm that relocates existing
  payloads is safe only while nothing refers into them — including a
  length-changing `set`, which shifts the data tail by design. An arm that shifts
  only *entries* does not: `insert` on the same recursive-union shape was measured
  byte-identical to the pre-change compiler. The failure signature is worth
  recognising: every element wrong except the last, because at `count == 1` the
  shift length is zero.

  **`append`'s GROW arm was the hole in that table, and the alias — not the
  relocation — was the actual defect (bug-538).** The row above says `append`
  "writes only past the live data", which is true of the in-capacity arm and false
  of the grow arm: `lower_list_append_in_place` reallocs the data region and
  `emit_free_pre_grow_buffer`s the old block, so it does not merely relocate a
  payload, it **frees** it. A value fetched before the growth then dangled and the
  next read of its recursive field was an uncatchable SIGSEGV. Widening `G24` to
  `append` would have been the wrong fix twice over: it treats the symptom, and it
  would have depended on bug-536's leak (a copying reassignment leaves the old
  storage alive only because recursive values were never freed).

  The fix removes the ALIAS instead, which is what
  `mfb spec language memory-semantics` §14.6 has always required — *"Reads produce
  owned values, not aliases into the buffer"* — and what
  `materialize_owned_element` exists to provide (plan-02 Phase 8). It now routes
  the class through the per-type runtime deep copy (`copy_value_to_current_arena`
  → bug-391's `thread_copy_symbol`, which is emitted for every recursive type in
  the module whether or not the program has a thread in it). Since plan-134-B each
  of those symbols is a shim into the module's non-recursive walker
  `_mfb_rt_graph_copy`, so the copy succeeds at any depth.

  Two details worth carrying forward:

  * The copy gate is **`type_reaches_cycle`, not `type_participates_in_cycle`** —
    a record like `TYPE Rep { child AS Tree, lo AS Integer }` over a recursive
    `Tree` owns a pointer to a `Tree` graph without being a cycle member itself,
    so the narrower predicate does not describe it. `G24` used the narrow one,
    which was a second latent hole (`List OF Rep` + `get` + in-place `removeAt`).
    The `get` copy closed it at the source, because after the copy nothing refers
    into the payload at all. The same distinction bit plan-134-H: the drop walker's
    kinds had to be widened to reaching types (`graph_drop_kind_names`), or a
    `List OF Rep`, a `Map OF String TO Node` or a record holding one was never
    freed.
  * A value with a **resource** anywhere inside it is excluded
    (`type_contains_resource`). A handle is move-only — §14.6's own carve-out for
    a `List` element holding a resource pointer — so an alias is both the existing
    and the correct behaviour there.

  Blast radius, measured with `artifact-gate all`: 1900 goldens checked, 10
  diffs — `byte-identity/json` and `byte-identity/regex` on all five targets, the
  only two cover fixtures that `get` an element of a cycle-reaching type
  (`json::Json`, `__regex_Node`). Every other fixture byte-identical.
* **Every collection ALLOCATION must reserve the bucket region, and only one
  function knows the formula.** `emit_inlined_block_size_from_ptr_slot`
  (`collection/layout/builder_collection_layout/records.rs`) is the single authority for
  "how big is this block": `HEADER + capacity*entryStride + dataCapacity`, plus
  `capacity << 4` **for a `Map` or a `Set`**. Every allocator either calls it or
  calls `emit_reserve_map_buckets` (`map_mutate`, `gen_mutate`, `func_merge`,
  `copy_collection_tight`).

  Exactly one did neither: `copy_collection_to_current_arena`
  (`memory/arena/builder_arena_transfer/collection_transfer.rs`), the **thread-transfer deep copy for
  a non-flat collection**, computed the size inline and left the bucket region
  out — then byte-copied the source block over it, so the destination inherited
  `BUCKETS_READY = 1` while owning no bucket region. The first probe read past the
  block; the lazy `build_buckets` rebuild WROTE past it. That is bug-02's exact
  failure mode (`regex prog.names` corrupting the arena free list), and it sat
  latent because only a **non-flat** map reaches this path — a flat one goes
  through `copy_flat_block` → `copy_collection_tight`, which reserves and marks
  not-ready. Found reproducing bug-538: `thread::waitFor` of a `json::Json` parsed
  from `{"u":{"n":"A"}}` stringified correctly and then answered `{}` for
  `json::get(v, ["u"])`. Pinned by `tests/rt_recursive_map_transfer.rs`.

  Two rules fall out. **Size a collection block through the authority, never by
  hand** — the hand-rolled copy also hardcoded `COLLECTION_ENTRY_SIZE` where the
  authority picks the stride by element type. And **a copy must clear
  `BUCKETS_READY`**: the index is rebuilt on first probe, so no copy can ever
  depend on the source's being current, and the block's validity stops depending
  on what the bucket words happen to contain.
* **A fixed-width list is entry-FREE, and the two are the same predicate.**
  `list_entry_stride` returns 0 for exactly `list_element_is_fixed_width`
  (`collection/layout/builder_collection_layout/mod.rs`), so inside any
  `if let Some(payload) = list_element_is_fixed_width(..)` branch, **every
  `if entry_stride != 0` is dead**. Element `i` is found at `i * payload` by
  arithmetic; there is no 40-byte entry record to maintain, shift or rebuild.

  Two loops "writing the identity mapping over entries `0..count`" lived inside
  such a branch — in `lower_list_splice_in_place` (`prepend`/`insert`) and in the
  out-of-place `lower_list_insert_collection`, which `collections::set` also
  reaches. Each ran `count` iterations per call and wrote **nothing**: 20
  instructions per element whose only effects were a spill slot overwritten three
  times and never read, and an `add_imm x8, x8, 0`. Removing them made
  `list (Fixed) insert` 2.3× faster (0.754 → 0.329 ms) and left `removeAt`, which
  never had one, unchanged.

  **The general lesson: dead work is invisible to every behavioural test, by
  construction.** No fixture, golden or spike could go red, because the loop
  changed no observable value — a spike comparing two programs cannot see waste
  present in both. It is findable only by reading the emitted instruction stream,
  and it stays gone only if a codegen-inspection test asserts the label's
  *absence* (`a_fixed_width_splice_emits_no_identity_entry_loop`), paired with one
  asserting the variable-width entry shift survives so the deletion cannot later
  widen into a miscompile.
* **A collection inlined in a record: the container decides who holds a pointer,
  and that is the whole question (plan-121-C, plan-145-D/E).** A record/`STATE`
  field's collection is *bytes inside the owner's block*, not its own allocation,
  so every arm splits by whether it can **reallocate** — a line that cuts across
  every other way of grouping them. Each `SELF_UPDATE_ARMS` entry carries its
  class (`FieldReach`):

  | class | arms | how the mutation reaches the field |
  |---|---|---|
  | `NoRealloc` | `filter take drop mid distinct math replace transform sort sortBy intersection difference mapValues` (and, of `Existing`, `removeKey removeAt` Set `remove`, fixed-width `set`) | the inlined **sub-block address** (`inplace_collection_slot`) — the plain-local lowering, unchanged — at ANY inlined field, last or not (a shrink keeps the collection's capacity, and the owner's size reads stored offsets) |
  | `Realloc` / a growing route | `union symmetricDifference merge`; `append insert prepend add`, Map `set`, `splice`; the variable-width kinds of the `NoRealloc` list/map arms (their repack or reserve) | grow the **record** block and repoint it (`InlineGrow`), only at the owner's **last** inlined field and with no pointer operand read from the owner (`field_realloc_admitted`; the variable-width list `set` admits an item that reads the owner only through a `Binary`/`Unary` node, which always builds a new value — bug-759) |
  | `None` | the `String` concat (plan-145-A Open Decision 1) | no field site; `FIELD_NEVER` and a `deferred:` line say so |

  **GOTCHA — a registry record's field ORDER is a performance contract when a growing arm accumulates into it** (bug-1662). `http::PendingState.raw` is grown by `__http_pump` on every read; adding `method AS String` AFTER it (bug-986) made `raw` no longer the last inlined field, the grow declined, and every 64 KiB read copied the whole response (O(n²)). Nothing fails: the output is identical, only slower, and no golden sees it. `raw` is last again, with a comment on the record, and `rt_res_state_inplace_mutation::http_pump_accumulates_raw_in_place` pins `append_inplace_realloc` in `__http_pump`. A new field on such a record goes BEFORE the accumulating collection.

  Read the lowering, do not assume: `lower_map_remove_key_in_place` touches its
  slot four times and **every one is a load**, so it can be handed a sub-block
  address and never learns it is not looking at a plain local.
  `lower_map_set_in_place` **stores a fresh block pointer back into that slot**
  and calls `emit_free_pre_grow_buffer` on the old one — given a sub-block address
  that is a `free()` of a pointer **into the middle of a live allocation**. Not a
  slow path: heap corruption.

  For the growing half, `Option<InlineGrow>` redirects the lowering's own realloc
  sites to (1) request `fieldOffset + collectionSize`, (2) treat the allocation as
  the new **record** and copy the prefix `[0, fieldOffset)` verbatim, and (3) free
  the whole old record. The field's offset is read **once, before** the grow — the
  prefix is copied verbatim so the offset survives, while the sub-block *address*
  does not.

  Two further rules that are easy to get wrong:
  - **The whole-record rebuild is elided by the arm returning `true`**, and
    `updates.len() == 1` (`G14`) is what makes that sound. Match a two-field
    `WITH` and the sibling field's new value is silently dropped — a wrong answer,
    not a slow one, so it needs a test asserting the *decline*.
  - **`set` splits by element width, not collection kind.** A fixed-width list
    element is always replaced by one of exactly its own size, so
    `lower_list_set_in_place`'s rebuild branch is *unreachable* (its own comment
    says so) and the sub-block route is sound. A variable-width element makes that
    branch reachable, so the arm must decline.
  - **Read `COUNT` from the sub-block base before adding `COLLECTION_HEADER_SIZE`.**
    Reading it past the header gives a garbage count, a huge entry copy and arena
    corruption. Byte lists hide it (no entry array); String and entry lists show it.
  - **`FOR EACH x IN rec.field` is an alias nothing tracks.** `for_each_iterable_locals`
    tracks only a plain `Local` iterable, so growing that field inside the loop (or the
    plain rebuild freeing the old block) frees the buffer mid-iteration — wrong results,
    no crash. plan-145-H: when the body writes the owner, the loop walks a copy made once
    at entry (`owns_owner_field_iterable`) and joins no tracking list, so the arms run
    and nothing leaks; only a loop whose writes go through a callee still takes the
    tracking lists' decline-and-skip-the-free route.
* **Field sites beyond the arms (plan-145-C, -F, -G, -H).** One routine,
  `try_inplace_scalar_fields`, stores a `WITH` whose every update is a scalar (its
  slot), a pointer field (the new owned pointee stored, the old one dropped), or a
  record of compile-time fixed size (`record_field_is_inlined_fixed`: its bytes
  copied over the sub-block; a register-native vector's lanes stored directly). It
  computes every value first, in source order, so a failing value leaves the owner
  unchanged; a borrowed overwrite source is copied only when another store of the
  same `WITH` could change it first. `try_inplace_mixed_with` runs one collection
  arm beside scalar updates: the scalars are evaluated at the arm's first emission
  (`field_pre_emit`), and a scalar after the arm in source order runs early only
  when it has no effect and cannot fail differently. A nested path (`o = WITH o {
  inner := WITH o.inner { … } }`) is peeled by `peel_field_path` — inlined levels
  for the arms (their offsets summed by `emit_path_field_offset`, read once before
  any grow), inlined or pointer levels for the store routine. A module-level record
  (`gR = WITH gR { … }`, `StoreGlobal`) is the same site with its block pointer in
  the global (`G-global-operand` over every update value). A record captured by
  reference writes through `WriteBack::Ref`.
  bug-784: an **element-bound** owner (a span of a list's data region) replaces a
  variable-width field only at the EXACT old size — the list entry records the
  payload's exact length, so the 16-byte granule rule does not transfer. On a size
  mismatch the route has already evaluated every value, so it must not re-run the
  `WITH`: it lowers the element's write-back with each value replaced by a hidden
  local bound to its spill slot (`element_write_back_item`), with
  `element_updates.field_owner` cleared for that nested lowering exactly as
  `lower_element_update`'s own fallback runs.
* **`LET cur = rec.xs` reaches the seam through the Level-1 "Place copy forwarding"
  row (plan-149), not through codegen.** Every arm matches only when the operand
  *is* the field expression; `LET cur = rec.xs; rec = WITH rec { xs := set(cur, …) }`
  would copy the field and then rebuild the record. `src/optimizer/opt1/placefwd.rs`
  rewrites the NIR to the direct form when every read of `cur` precedes the next
  write of the owner (`Assign` / `StoreGlobal` / `StateAssign`), so no arm changes.
  It declines — and the copy plus rebuild stays, which is correct, only slow — when
  the owner is written before a later read of `cur` (W1), when that write is nested
  in the op holding the last read (W2: `FOR … get(cur) … rec = … NEXT`), when a read
  is in a `TRAP` handler (W3), for a global / `STATE` / by-ref owner when the window
  holds a user or indirect call or any function value (W4), and for `STATE` when the
  handle itself is passed anywhere in the window (W5). It is off at `-O0`, so a
  performance test of this shape must build at the default level.
* **The third container is `RES … STATE`, and it differs from a record field by
  exactly one obligation (plan-121-D).** The reallocation split above transfers
  unchanged — it is a property of the operation, not of who owns the block — so
  every arm takes the same route as at a record field. What a STATE block adds is that it
  has a **second holder**: the resource record's `RESOURCE_OFFSET_STATE` slot,
  which every alias of the handle reads through, so a reallocated block must be
  republished (`close_inplace_dest`, obligation `O4`). A record local has no such
  holder, which is why its arms end without one.

  No cross-thread decline is needed, and that is measured: `thread::transfer`
  copies the resource into the receiving arena and closes the transferring
  binding, so two threads never hold live handles to one STATE at once.

  **Do not read a green artifact gate as coverage for this container** — no
  `.ncodesum` fixture contains a STATE collection update at all, so it reports 0
  diffs either way. See `.ai/resources-packages.md` for the full rule and the
  instruments that can see it.
* **A length-changing `set` on a variable-width element touches no other element
  (plan-121-F, then bug-627).** A same-length replacement was always O(1). **Any**
  length change used to take the `removeAt` + `insert` rebuild (three allocations,
  two full copies, measured **O(N^1.6)**). plan-121-F replaced that with an
  in-block shift of every byte after the written element plus an offset fixup of
  every later entry — still **O(N) per write**, so widening every element of a
  list front to back was O(N²): 6.69 s for 100,000 writes (bug-627). The arm
  (`set_inplace_resize` in `lower_list_set_in_place`) is now:

  - **shorter** — overwrite where it lies; the unused bytes become a hole;
  - **longer, last payload in the data region** (`valueOffset + oldLen ==
    dataLength`) — grow where it lies;
  - **longer, elsewhere** — write at the *aligned* data tail and repoint the
    entry; the old span becomes a hole;
  - **a tail write that does not fit** — `emit_repack_list_data`: copy every live
    payload, by its own entry, packed in entry order into a block of
    `step(live + need + count)` data bytes, then write at the new tail. The
    written element's `valueLength` is zeroed first so its old bytes are not
    carried.

  Three things about it are easy to get wrong:

  - **Holes are legal only because no reader locates a payload by position.**
    Every consumer — copy, `=`/`contains`, slice, join, sort, `FOR EACH`, thread
    transfer, graph copy — goes through each entry's `(valueOffset, valueLength)`
    (audited for bug-627). A new hand-rolled reader that walks the data region
    linearly, or sizes live data by `dataLength`, is wrong for a kind-0 list.
    Kind-2 (fixed-width) lists never reach the arm, and keep index order.
  - **Size the repack from LIVE bytes, never from `dataCapacity`.** A loop that
    keeps rewriting one element with alternating lengths overflows repeatedly
    while the live data stays tiny; stepping the old capacity would grow the block
    geometrically forever. The `+ count` term is what pays for the O(count) repack
    pass when the payloads are mostly empty.
  - **The overflow must stay GEOMETRIC** (plan-121-F Correction F1): a tight
    rebuild overflows again on the next widening, which is how an earlier version
    of the shift measured no faster at all (72 → 828 → 11619 → 122465 ns/set over
    N = 50…3200).

  The plan-121-F measurements that follow predate the bug-627 arm.
  With both halves: **37× and 41× faster at N = 3200**, with the same-length path
  flat at ~10 ns throughout as the control.

  **Testing rule this path imposes:** the failure mode of a partial offset fixup
  is a list that reads correctly up to the written index and returns **garbage
  after**. A folded checksum can miss that. `p121f-string-set-readback-rt` reads
  back **every** element and reports the **first** mismatching index. And because
  the old path was *correct* and merely slow, an unchanged runtime result proves
  nothing about which path ran — `tests/codegen_string_set_shift.rs` is what
  distinguishes them.
* **A String-accumulating `reduce` is rewritten into the loop it is sugar for
  (plan-121-G).** `collections::reduce` over a `List OF String` with a
  concatenating reducer was **O(N²)** — the reducer is called N times and each
  call returns a fresh tight `len(acc) + len(x)` string. The identical fold as a
  hand loop is O(N), because `a = a & x` on a `MUT String` local is matched by
  `try_inplace_concat_assign`. At N = 8000 the two spellings were **790× apart
  for the same answer**.

  **The fix could not live in the fold's lowering**, and that is the reusable
  lesson: at `lower_collection_reduce_impl` the reducer is a function **pointer**
  called indirectly, so its body cannot be inspected — and the cost is *inside*
  the reducer, so no way of threading the accumulator removes it. A callee-side
  "append into `acc` in place" is unsound too: a caller does not give up ownership
  of a `String` argument. The only sound move is to stop calling the reducer and
  emit the loop, where the existing concat arm applies unchanged.

  It is a post-pass (`rewrite_concat_folds`, `src/ir/lower/concat_fold.rs`) over the ops
  `lower_statement` (`src/ir/lower/statement.rs`) produces,
  mirroring `hoist_trap_calls` — the expression lowerer returns an `IrValue` and
  has no statement sink.

  **The condition is deliberately narrow, and one part of it is not about the
  reducer at all:** because the fold is hoisted to the front of its statement, it
  is rewritten only when it is the **first effectful node** there. Anything
  evaluated before it must be effect-free or the hoist reorders observable work.
  Note a call's *arguments* evaluate before the call, so a fold inside
  `len(reduce(...))` — the benchmark's own spelling — still qualifies.

  **This is the third time in plan-121 that a correct-looking optimization did
  nothing and only measurement noticed.** The first version of this pass compiled,
  kept all fifteen semantic fixtures green, and never fired: it declined
  `len(reduce(...))` by treating the enclosing `len` as the first effectful node.
  Because the old path was *correct* and merely slow, an unchanged runtime result
  proves nothing — `tests/codegen_reduce_concat_fold.rs` uses the absence of
  `reduce_call_loop` to tell "fired" from "never ran".

  Result: `reduce` tracks the hand loop within 3% (219 µs vs 212 µs at N = 8000),
  both linear — 145×, and 79× for `reduceRight`.
* **When a shift-based op looks slow, compare it against its sibling before
  theorising.** `insert` sat at 10× worse per byte moved than `removeAt`; that gap
  is what exposed the dead loop. Afterwards, two plausible explanations for the
  remainder were both **measured and refuted**: a descending word copy is *not*
  slower than an ascending one on Apple silicon (46.2 vs 45.7 GB/s, and chunking
  it is 2.12× *worse*), and the `sub`-before-`ldr` ordering in
  `emit_block_copy_backward` costs nothing (1.00×). `insert` runs its shift at
  7.0 GB/s against a `-O0` C word loop's 7.36 — it is at the rate of the loop it
  emits, and what is left is that it shifts *while growing* into fresh buffers
  where `removeAt` shifts inside one that only gets hotter.

## An accumulator threaded through a helper is handed over, not copied

A self-update is in place at a function local, a module-level `MUT` global (S2, plan-142-H), a local inside a `FOR EACH` over itself, and a `MUT` captured by a `forEach` lambda. Since plan-147 it is **also** in place when the collection goes through a helper's parameter and back out as its return: the caller's `acc = helper(acc, …)` **hands `acc`'s block over** instead of lending it, and the helper's `RETURN collections::set(xs, …)` updates that block in place.

Three sites carry it: **S11** `RETURN OP(x, …)` on an owned local at its last use (plan-147-B), **S12** the same inside an owned parameter's variant (plan-147-E), and **S11F** the field form `RETURN WITH r { f := OP(r.f, …) }` for record accumulators (plan-147-F) — plus (bug-766 C) `RETURN WITH r { <scalar / pointer / fixed-inlined / last variable-width field> }`, served by `try_inplace_scalar_fields` over `r`'s block then the move (`handover.rs:returned_field_store_local` must mirror that arm's field classification, or a variant is emitted that only moves a free). A field READ argument (`step(h.inner, …)`) is never handed over; inside an element-bound `WITH` it is instead served by a **destination variant** `<base>$into<j>` (bug-784, `analysis/into_dest.rs`): the lent parameter already points at the element's bytes, the variant's `RETURN WITH w { … }` writes there at the exact size and returns `w`'s address, and the caller frees the result only when it differs from the destination. GOTCHA: the write happens while the caller's `WITH` values are still being evaluated, so `element_into_call` must refuse a later update that reads the destination (or any alias of the element), and a later failable update unless no `TRAP`/result capture can observe the half-done update — both gates were proved load-bearing by disabling them (wrong checksum; half-updated element). `collect_borrow_gets` reasons about THE binding of a name; since bug-784 it runs on a copy whose re-bound names are renamed per binding (`rename_ops`, scoping = the resolver's: no shadowing, nested blocks), maps keys/templates back with `pair_ops`, and reports re-bound names per `Bind` in `BorrowGets::rebound`, which the builder applies AT each bind (`apply_rebound`) — any new name-keyed borrow fact must either go through that switch or stay per-name-conservative (last_use only excludes, so a name in `names` if ANY binding borrows is safe there). Mechanically, codegen emits an extra internal symbol per `(function, owned-parameter mask)` — `<base>$own<mask>` — which is the same NIR function lowered with those parameters owned; at an approved site the caller nulls its own slot and calls the variant. The base symbol and its ABI are untouched, so function values, `LINK` and `.mfp` packages see no change.

Measured on `/tmp/owned` at N = 20,000 (2026-09-23, quietest of two runs), against the same program before plan-147:

| Shape | Inline, before | **Through a helper**, before | Inline, now | **Through a helper**, now |
|---|---|---|---|---|
| `append` to `List OF Integer` | 1 ms | 19,224 ms | 530 µs | **440 µs** |
| `set` into `Map OF Integer TO Integer` | 51 ms | 372,079 ms | 4,382 µs | **3,295 µs** |
| recursive `fill` (N = 5,000) | — | 1,252 ms | — | **247 µs** |
| `s & "x"` — hand-over REFUSED | 0 ms | 841 ms | 210 µs | 82,760 µs |

The helper is now *faster* than the inline form for the first two — the hand-over skips the caller's own drop of the old value — so **write whichever reads better**. What used to be a 4,000× penalty is gone. The `String` row is in the table to show where it is NOT: that one is still O(n²) through a helper, because a bare `String` is refused (below). Its `before` column was recorded on a busy machine, so read the row as "still quadratic", not as a 10× win.

**When it is refused.** The analysis is `collect_handover_args` / `consumable_params` (`src/codegen/engine/analysis/handover.rs`), and every condition is a refusal:

- **H1** the argument is not an owned local of the caller — a parameter the caller does not own, a `by_ref` or captured local, an address-taken local, a `FOR`/`FOR EACH` variable;
- **H2** the type is not a collection, or a record all of whose fields qualify — anything carrying a resource is excluded outright, and so is a bare `String` (below);
- **H3** the value is read again: more than once in the statement (`x = pair(x, x)`), live after it, or read by any `TRAP` handler (`RECOVER x`). This is what keeps `mfb spec language memory-semantics` §14.2's "the old value remains live" true on a failure path;
- **H4** it is a global — structural: a global argument keeps the value the global had at the call (§14.3);
- **H5** the call is not a direct call to a user function — a builtin, a `LINK` function, a call through a function value, or an `ISOLATED` thread entry;
- **H6** the callee only *reads* the parameter, so handing it over would move a free and nothing else.

**`String` is the one shape this does not help, and a bare `String` parameter is now REFUSED outright.** Two independent reasons. (1) It would be unsound: `MUT x AS String = "abc"` binds the literal's static symbol, not an arena block, and the callee's owned-parameter free is a bus error — measured as exit 138, and as four `rt_inplace_self_update` case/site pairs (plan-147-F Corrections). (2) It would buy nothing anyway: a `String` block must be TIGHT to leave its frame (`arena_free` is caller-sized and bins by size class, and a caller frees a returned `String` by `byteLength` alone — bug-560), while every in-place `String` update leaves capacity spare, so the variant's `RETURN s & t` has to copy tight — exactly the allocation the copying helper would have made. Measured with the hand-over forced: identical, 2003 blocks at N = 2000 either way. A `String` FIELD of a record is a different thing and IS handed over: it sits by value inside the record's own block (`record_field_is_pointer`), so it moves with the record.

So `out = out & piece` on the same local is still amortized O(1) (`try_inplace_concat_assign`), but through a helper it is still O(n²) — a recursive helper copied `packages/mustache`'s accumulator at every level, over 120 s versus 0.18 s once each level returned only its own output. **Keep a `String` accumulator in the function that owns it.** (And `out = out & ch` in a loop still beats `List OF String` plus one `strings::join` by ~3.5×, so don't switch to the list form out of O(n²) habit.)

A call as the written item used to miss the in-place gate too: `static_item_type` (`src/codegen/memory/value/builder_value_semantics/static_eval.rs`) knew user and package return types plus `static_type_name`'s hand-written list of builtins, so `keep = collections::append(keep, fs::readText(p))` copied the whole list per element (bug-626: 5,000 appends of a 5,000-byte file mapped 63 GB). It now falls back to the registry resolver `resolve_call_return_type_typed`, typing the arguments through itself. **Do not "fix" a gate miss by adding a row to `static_type_name`'s table** — that table also feeds numeric typing and the slice specialisation, and it covers only the names someone thought of.

**The written item may be any expression over a call, not just the call itself** (bug-681). Until that fix the widening applied only at the item's own top level: a `Binary`, `Unary`, `MemberAccess` or `ResultValue` around the call was handled by `static_type_name`, whose composite arms recurse into *itself*, so the call underneath fell back to the hand-written table and answered `None`. One `* 2` was the difference between `xs = collections::append(xs, f(i))` (in place, 1 ms at n=16000) and `xs = collections::append(xs, f(i) * 2)` (rebuild per element, 2798 ms and quadratic; a 259,920-element GRIB2 decode was killed by the OOM killer). It was never `append`-specific — `add`, `remove` and `removeKey` all lost the path the same way, and `MemberAccess` loses it on the bulk `append(list, sublist)` arm too, being the only composite that yields a `List`. The composite arms now live once in `static_composite_type`, parameterized by the query used for the operands: `static_type_name` passes itself and keeps its exact answers (it also gates float-arithmetic lowering and `is_function_value`), `static_item_type` passes itself and so reaches the call lookups at every leaf. If you add a composite `NirValue`, add it there — adding it to only one of the two queries is how this drifted apart. Pinned by `tests/runtime/rt_inplace_item_operand.rs`, which measures every `G11` call site against a control that hands the same item to a no-op `AS Nothing` function.

## In-place map mutation: branch arg order, dead slack, BUCKETS_READY

Facts for native map-mutation lowerings (`src/codegen/collection/map/map_mutate/`), from landing in-place `removeKey` (mapchurn churn 161→22 ms, ~7.3×):

- **`emit_collection_payload_matches_value_branch(key_type, "", coll, key_off, key_len, query_key, ARG7, ARG8)`: ARG7 is the on-MATCH label, ARG8 is on-NO-MATCH.** Getting this backwards silently removes/keeps the WRONG entry (a swap made removeKey delete entry 0 regardless of the key — output looked plausible but was wrong). The authority is `lower_map_remove_key`'s scan: it passes `(…, scan_next, scan_keep)` where scan_next (skip/advance) is the removed-key MATCH path and scan_keep (retain) is NO-MATCH. Byte-identical parity vs the `.mfb` out-of-place path is the only real check.
- **In-place map mutation leaves DEAD DATA SLACK, and that's the accepted pattern — NOT a leak.** `lower_map_set_in_place` already leaves "old value becomes dead slack, tightened on copy" when overwriting a value; an in-place removeKey that compacts only the ENTRY TABLE (shift `[i+1..count)` down one 40-byte slot, COUNT-=1) and leaves the removed key/value bytes as slack is consistent with it. No data-tail shift / offset fixup is needed for correctness. The "tight" copy does NOT reclaim it (`copy_collection_tight` drops only the headroom past `dataLength`, not dead bytes inside it — an earlier version of this note said it dropped them; its data copy is `dataLength` bytes verbatim). The GROWS reclaim it — see the bug-733 note below.
- **A key's home slot has ONE definition, and all five index sites splice it in (bug-770).** `collection::map::map_hash`: an 8-byte key (Integer/Float/Fixed — and a String that happens to be 8 bytes) is one little-endian word, home = `umulh(k * 0x9E3779B97F4A7C15, 2*capacity)` (Fibonacci hash + multiply-high range reduction: no `udiv`, and arithmetic progressions spread instead of clustering); any other length keeps FNV-1a `mod 2*capacity`. The dispatch is on the key's BYTE LENGTH, never its static type, because the runtime helpers only see `(ptr, len)`. The sites are the inline probe (`emit_map_probe_into`), `_mfb_rt_map_probe`, `_mfb_rt_map_build_buckets`, `_mfb_rt_map_bucket_put` and `map_bucket_remove::home_slot` (delete + compact renumbering) — a site that computes a different slot makes a present key silently unreachable (`hasKey = FALSE`, no crash), and only the differential `every_hash_site_agrees_across_grows_and_removals` catches it. A String key's bytes can sit at any address, so the word is loaded whole only when 8-aligned (riscv64 may trap-emulate an unaligned load) and assembled from bytes otherwise; the inline probe sends an 8-byte String to the helper rather than inlining that. Measured before choosing: `k*C` alone is ~1.0 probes/hit on `i`/`2i`/`MAX-i` (a Weyl sequence) but up to 3.65 on `toFixed(i)` (`i<<32`, the golden multiplier's low bits are a poor fraction) — splitmix is a flat ~1.45 everywhere but costs a second multiply and loses the sequential-key spread; `z ^= z >> 29` AFTER the multiply is a no-op under `umulh`, which reads only the high bits. A `set` miss inserts at the empty slot that ended its own probe run: valid only while `bucketsReady` stays 1, which every grow and every entry-moving reclaim clears.
- **A map build is bound by the arena's free scrub, not the hash (bug-770).** Every grow frees the old block, and `arena_free` scrubs every freed byte (`mfb spec memory arenas`, *Zero Fill* — always on; a PCG64 fill when this was measured, a zero fill since, which is cheaper per byte but still per byte). A map slot is 72 bytes (40 entry + 16 fixed-width data + 16 buckets) against a `List OF Integer`'s 8, so with the same ×1.5 schedule a map frees ~9× the bytes per element: building a 20,000-key `Map OF Integer TO Integer` spent 73% of its samples in `_mfb_arena_fill_random` (macOS `sample`, after the word hash landed). So "map `set` within ×3.5 of a `List` append" is not reachable by probe/hash work alone; a C model without the scrub will mislead you. The same term dominates any ratio test whose large side pays more grows (`rt_map_fifo_removal_flat`'s W=4000 side).
- **The map hash index IS repaired incrementally after a delete (bug-732) — by backward-shift deletion, not a tombstone.** The earlier note here said it could not be ("no DELETED sentinel, probe halts on empty", so every delete set `BUCKETS_READY=0` and the next probe rebuilt the whole index — which made every `set`/`removeKey` loop O(n²)). Linear probing needs no tombstone: after emptying the slot, each later slot of the run moves back into the gap unless its key's home lies cyclically in `(gap, slot]` (`_mfb_rt_map_bucket_delete`). Entries sliding down after the removed one have their bucket values renumbered (`_mfb_rt_map_compact_from`, which hashes each moved key). Order matters: delete the removed entries' buckets FIRST, while every entry still sits where the index says (the delete hashes keys through their entries), mark them `COLLECTION_ENTRY_FLAG_REMOVED`, then compact from the lowest marked index — renumbering in increasing order keeps every bucket value unique. `difference`/`symmetricDifference` use the same claim-then-compact pair over `t`'s hits.
- **Map/Set tombstones (bug-760 B1): `count` is entries IN USE, not the length.** At a binding (local, global, by-ref capture) with a probe-eligible key, in-place `removeKey`/`remove`/`difference` delete the bucket, flag the entry `REMOVED` and leave it there (`_mfb_rt_map_retire`: truncate at the back, else `deadEntries += 1`, one no-hash compaction pass once `2*dead > count`); a FIFO removal went from moving + re-hashing every entry (O(n), ×8 for 8× the window) to O(1) amortized (`rt_map_fifo_removal_flat`, 93× faster at W=500). `deadEntries` is the upper 24 bits of the `u32` at header offset 4 (`COLLECTION_OFFSET_MAP_STATE`); **every header construction must write that whole u32 as 0** (a `store_u8` of `BUCKETS_READY` leaves garbage in bytes 5..7 — arena blocks are not zeroed), while an index invalidation of a live map writes only the u8. The invariant that keeps the ~300 `COUNT` readers untouched: **only tombstone-aware consumers ever see `dead != 0`** — `lower_value` settles (`_mfb_rt_map_settle`, in place, block unmoved) every map/set `Local`/`Global` read unless the consumer armed `map_settle_exempt_armed` (`len`/`isEmpty` → `count - dead`; `get`/`getOr`/`hasKey`/`contains` → probe, and a tombstone has no bucket and the lazy build skips it). Missing an exemption only costs a settle; a NEW reader that loads a binding's block without `lower_value` (a drop walker, an arm reading its dest slot) must skip `REMOVED` or settle. Field sites tombstone too since bug-768: a field read and a whole-owner read (`Local`/`Global` of a record holding an inlined map) settle through `emit_tombstone_holder_settle`, while a scalar field read (`rec.before`) arms `map_settle_exempt_armed` and does not — so a NEW path that reads a record's bytes without `lower_value` must settle its inlined maps or skip `REMOVED`. Scanned key types never tombstone (a scan would match a dead key). A reclaim/grow drops tombstones first (a grow's fresh header zeroes `dead`) and rewrites a caller-held entry index (`set`'s value-grow passes `&found_index`) — forgetting that wrote a grown value into the wrong entry in the fuzz, silently.
- Header offsets: BUCKETS_READY +4 (u8), COUNT +8, DATA_LENGTH +24; entry stride 40 (`error_constants.rs:984-1019`). In-place assign hooks live in `builder_inplace_assign/`, dispatched through `SELF_UPDATE_ARMS` (`collection/assign/self_update/mod.rs`) from `try_inplace_self_update` in `builder_control/` (`assign_op.rs`, `store_global.rs`, `element_update.rs`, `field_replace.rs`); keep the `by_ref` + live-FOR-EACH guards (a compaction shift IS observable to a live iterator).
- Entry-table-only compaction (vs a full data-tail rebuild) is what gave removeKey ~7.3× (churn 161→22ms).
- **Map dead slack is reclaimed at every in-place map grow (bug-733).** Until then no map grow reclaimed it, so a 64-key map under `set`-new/`removeKey`-oldest churn peaked at 421 KB after 2,000 rounds and 3.3 MB after 16,000. `emit_map_reclaim_before_grow` now calls `_mfb_rt_map_reclaim` at the three grow sites (`lower_map_set_in_place`'s entry grow and value grow, `emit_map_reserve`) and retries the room check when it repacked. Unlike the list repack it ALLOCATES NOTHING: it slides payloads down within the same data region, so the block address, capacity and `dataCapacity` never change — no `InlineGrow`, and a record field's sub-block address is fine. **An allocating version (scratch block, copy back) was tried first and failed `rt_inplace_self_update`'s allocation bound for `remove`/`removeKey`/`symmetricDifference` (e.g. 1,000 extra blocks per 2,000 runs on a 2-element set): a small map reclaims every few statements, so a scratch alloc is a per-statement allocation, which the spec forbids.** Sliding in place requires visiting payloads in increasing offset: keys are always in entry order (written once, at the tail), values too unless an in-place `set` relocated one to the tail; those "out of sequence" values are heap-sorted by offset in the BUCKET REGION (≤ count ≤ capacity of its 2·capacity slots) and merged, after which `BUCKETS_READY = 0`. A transient mark in entry byte 1 (reserved) flags them and is cleared before return; if keys are ever found out of order the helper does nothing (returns 0). A new map grow site must call it too; `rt_self_update_cost::a_churning_map_or_set_does_not_grow_without_bound` is the instrument. **bug-760 B2: its cost was the byte-at-a-time payload copy, not the O(count) trigger walk** — a `Map OF Integer TO List OF Integer` append-into-bucket loop (every `set` relocates its value, so every repack sorts all 64 values) ran ×2.09 the `List OF List` form; word copies (skipping payloads already in place) made it ×0.84 (`rt_map_list_value_grow_cost`). The helper is register-starved (~40 vregs live across its loops), so its inner loops spill on every iteration under the current allocator; a byte loop multiplies that by 8, and unrelated edits that perturb allocation moved the ratio by ±40% — measure it, don't infer it. No dead-byte header counter was added: the walk runs only at a grow that copies O(count) anyway, and header bytes 5..7 now hold the tombstone count.

## A literal never inlines an insert per element (bug-1547)

One `lower_map_set_in_place` is ~700 machine instructions, so a literal that inlines it per element makes a 1,000-element `Set` a 3 MB executable. A `Map`/`Set` literal is either laid out packed (distinct constants, or fewer than two elements: `ir::map_keys::{map_literal_keys_can_collide, distinct_set_literal_positions}`) or evaluates every operand into one run of frame words and runs ONE emitted insert in a loop (`builder_collection_layout/map_literal.rs`). A new way of building a literal by inserting goes through that loop. The run is addressed through `add_imm sp`, which turns stack-slot promotion and frame merging off for the function (as the insert's own reclaim call already does); `tests/codegen/codegen_collection_literal_budget.rs` bounds the instructions per element.

## Map copy-then-bulk-insert pays grows: presize instead

`copy_collection_tight` (`builder_collection_layout/payload_copy.rs`) always sizes the copy **tight**: `capacity == count`, `dataCapacity == dataLength`, buckets sized for `count`. So a builtin that copies a map and then bulk-inserts NEW keys (the `merge` shape: `MUT result = a; FOR EACH e IN b: result = set(result, e.key, e.value)`) forces a geometric grow (entry+data realloc + bucket re-reserve) on the first inserted new key — even though the total size is known up front.

Measured cost (`mapchurn iterate`, 1000-entry map + 10 new keys): the tight copy is ~2µs but the 10 inserts add ~5µs (~500ns each) — dominated by the grow/rehash, NOT the inserts themselves. `x = set(x, k, v)` on a from-scratch map (built by repeated `set`) IS cheap/in-place; the cost is specific to inserting into a **copy** of a populated map.

A plain owning copy (`MUT r = a`) MUST stay tight (value semantics — the caller may never insert), so this can't be fixed in `copy_collection_tight`. The fix is builtin-specific: **presize**. Write a `copy_collection_with_capacity(a, extraEntries, extraData)` variant — alloc `HEADER + (count+extraEntries)*ENTRY + (dataLength+extraData) + buckets(count+extraEntries)`, copy a's entries+data verbatim, but store `COLLECTION_OFFSET_CAPACITY := count+extraEntries` and `COLLECTION_OFFSET_DATA_CAPACITY := dataLength+extraData` EXPLICITLY (the tight header write sets `capacity==count`; `emit_write_collection_header` is compile-time-count only). Then the bulk inserts hit no grow. Same principle as the list `sortBy` reserve (`reserve_integer_index_list`) and A1's index buffers.

**The one copy that is a working buffer (bug-770 C).** `MUT b = getOr(m, k, d)` followed IMMEDIATELY by `b = collections::append(b, item)` (the `listagg` bucket update) used to pay two allocations and two copies: the tight owned copy, then `append_inplace_realloc` because a tight copy is always full. `analysis::append_headroom` approves exactly that adjacent pair (op-keyed; builder adds single-element item, flat element, not address-taken) and the `Bind` arm ARMS `headroom_copy_armed` — frame-scoped like `borrow_get_armed`, so only the `get`/`getOr` node's own `materialize_owned_element` sees it — which then calls `copy_list_with_append_headroom` (`capacity = step(count)`, fixed-width `dataCapacity = capacity × width`, else `step(dataLength)`). After the append the block has the shape tight-copy + grow would have produced, so nothing downstream changes. Do not generalize it into `copy_flat_block`/`lower_value_owned`: a plain owning copy must stay tight. Note the `set` that stores the bucket back embeds it with `emit_flat_block_size` (capacity-based), so whatever headroom the appended bucket has is stored in the map too — that was already true before this change.

## Native collection lowering: optional params arrive pre-padded

When adding a native codegen fast-path for a source-generic collection builtin (the `#collections_<name>$<types>` prefix gates in `builder_values/inline_calls.rs`, `try_mfb_fast_path`, consulted from `lower_call_value` in `builder_values/lower_call.rs`), the NIR `Call.args` already has the **optional/default parameters filled in**, so gate on the FULL arity, not the source-visible one.

Example: `csv::stringify(rows, delimiter)` lowers with its `quote`/`newline` defaults already appended, so a gate written on the source-visible arity never fires — use the FULL arity and have the lowering evaluate the padded argument generally rather than special-casing the default shape. This mirrors the Fill/`default_argument_padding` side.

The one shape padding CANNOT express is a default that depends on another argument. `collections::findLastIndex(xs, pred)` scans from the last element, and no `Integer` constant means "the last element" without also being writable by a caller — which is the `-1` bug-527 removed when it made a negative index out of range everywhere. So that member is split by ARITY instead: two source bodies, `#collections_findLastIndexFromEnd$T` (2 args, computes `len(value) - 1`) and `#collections_findLastIndex$T` (3 args, the fast-path target), routed by `registry::rewrite_target_for_arity` at the monomorph seam. A native fast path on the 3-arg body therefore still sees exactly 3 args, and a negative one is a bounds trap, not an offset from the end. Also: in a predicate-scan lowering, test the callback's boolean (RESULT_VALUE_REGISTER) BEFORE calling `free_collection_loop_item` — its `bl _mfb_arena_free` clobbers that caller-saved register.

## Native String-HOF rewrites are marginal/capped (except groupBy)

The interpreted `.mfb` collection HOF bodies (`__collections_chunks`/`window`/`zip`/`groupBy` in `src/builtins/collections_package.mfb`) already build their results out of **native** primitives — `__collections_slice` (itself native, `lower_list_slice_range`), `collections::append` (native in-place), `collections::get`. So a native-codegen rewrite of one of these only removes the interpreted per-iteration dispatch overhead; the dominant cost — copying variable-length String bytes — is unchanged.

Measured (aarch64, `--run 10`): native String `chunks` 13.4 → **12.98 ms**, native String `window` 88.66 → **84.53 ms** — correct, non-regressing, but **marginal (~3–5%) and NOT a full row clear** (Python's C-backed slicing shares string refs; mfb value-copies every byte, so `chunks` py=1.69 / `window` py=8.68 are unreachable). So these rows are **structurally capped**, like the transcendental band.

Two hard lessons:
1. **A per-element materialize+append+free rewrite REGRESSES** vs the `.mfb`'s per-chunk native `slice` — the first native `chunks` attempt was 2.3× SLOWER (30.5 ms) despite byte-identical output. Build tight inners with one `slice`-alloc per sub-list (`emit_string_list_slice_block`), not growable reserve+append per element.
2. **Byte-identical output does NOT prove a native path is worthwhile — only the benchmark does.** Always re-measure with the same `--run 10` before claiming a win (cf. the sortBy gotcha where the `.mfb` fallback silently ran with correct output).

**Big exception — groupBy.** The rule above holds only when the `.mfb` body is built on *efficient* native primitives. `__collections_groupBy` is NOT: it inserts into a `Map OF K TO List OF V` with `bucket = get(result,k); append; result = set(result,k,bucket)` per element — each get/set copies the WHOLE bucket (O(bucket)). Native groupBy (Integer key, String value) reusing the fixed-width inline hash table — buckets as top-level lists appended in place, no per-element map copy — took **groupby 162 → 0.366 ms (~445×), COMPLETE**. So before dismissing a HOF as "marginal", check whether its `.mfb` does a per-element whole-container copy (map set/get, whole-record STATE rebuild) — those are the big wins.

**Next constant factor: bytes handed to the allocator (bug-771).** Every freed byte is also scrubbed by the arena's fill (≈0.26 ns/byte measured for the old PCG64 fill; the zero fill that replaced it is cheaper, but still per byte), so a native HOF that reserves, grows or copies input-sized scratch pays three times per byte. The current shapes:
- **groupBy** (`func_group_by.rs`): the two projections are kept whole-list (keyFn, then valFn — fusing is forbidden, it changes error order). A distinct-key open-addressing table starts at 16 slots and doubles past half full, recording per bucket its key, count and String bytes; one pass overwrites the private `keys` scratch with bucket ids. The result map is allocated once at its exact size and laid out directly — each entry's value is its bucket as a tight list, at the offsets a `set` into an empty map would give, hash index unbuilt (built on first probe, as for a map literal) — then one pass over `vals` copies each value into its bucket. Exact bucket blocks `set` into a presized map measured 396,880 B/call on 2000 Strings → 4 keys, over budget; the direct layout is 307,808.
- **partition** (`func_partition.rs`): a predicate pass records one flag byte per element (String arguments go through ONE reused `[len][bytes][nul]` block — a packed String payload has no header to pass in place, and a callee never owns its argument), then the `Partition` record is allocated once with two tight lists and filled by copying entries/payloads straight from the source.
- `rt_hof_transient_bytes` holds both to per-call byte budgets.

Practical upshot: the constant-factor-only rewrites (chunks/window/zip) don't clear their rows; the band-clearers are groupBy-class O(bucket)→O(N) fixes and the E/F/G/H sub-plans (E borrow-element, F memchr, G bounds-check-elim, H vector-inline).

## get read-only borrow: pending-temp trap + MATCH-desugar chain

Making `collections::get` return an aliasing borrow (no copy) for a read-only MATCH scrutinee (dispatch union 160→43 ms, ~3.7×) surfaced two non-obvious traps:

1. **`lower_value` registers every freeable-flat call result as a pending temp** (`builder_values/pending_temps.rs`: `lower_value` → `register_pending_temp`) — a statement-scope `arena_free`. A bare `String` additionally needs provenance: bug-536 shape B's freshness mark from a native producer (for `get`/`getOr`, set at the JOIN label by `mark_fresh_element_result`, because `getOr`'s miss-path default copy overwrote the found path's mark — bug-592), bug-576's mark from a runtime helper whose result block is the CALLING thread's (`runtime_result_is_caller_owned`), or shape B-2's `function_returns_fresh_string` promise from a `.mfb`-bodied callee (see "Bare `String` temps" and "A `.mfb` callee's `String`" in `.ai/codegen-invariants.md`). The `location` field of a `PendingTemp` is the IDENTITY token this claim matches on, so an identity lowering that returns its argument's block under a new operand must `retarget_pending_temp` or the claim silently misses and the owner reads freed memory. `lower_value_owned` claims it (`claim_pending_temp:70`) to transfer ownership to the binding. If you make a `get` return an ALIAS (skip `materialize_owned_element`'s `copy_flat_block`) and bind it with plain `lower_value` (no claim), the alias stays registered → the statement-scope free `arena_free`s a pointer INTO the container's data region → garbage reads + free-list corruption that surfaces as a LATER "Allocation failed". **Fix: gate `register_pending_temp` to early-return while the borrow flag is set — the alias is not a fresh block.** The flag belongs to the borrowed `get` node's OWN `lower_value` frame, not the whole initializer (bug-592): the `Bind` arm arms `borrow_get_armed`, `lower_value` takes it for that frame and clears it for every operand frame. Covering the whole initializer suppressed the frees of the call's operands too — a `String` key built by `getOr` inside a borrowed map read leaked 64 B per evaluation. Both readers (`materialize_owned_element`, `register_pending_temp`) see the same narrowed flag, so a nested operand is copied exactly when it is freed; the borrowed read's own `.ncode` is byte-identical before and after. (This cost the most debugging; the symptom looked like the alias pointer was wrong, but the alias was fine — it was being freed.)
2. **`MATCH e` desugars to `$matchN = e; MATCH $matchN`, and the MATCH reads the scrutinee once as its `value` PLUS once per case via `UnionExtract`** (the variant bindings `n = UnionExtract($matchN)`). So a "used only as a MATCH scrutinee" classifier must (a) follow the copy chain `e → $matchN`, and (b) count `UnionExtract` reads as MATCH-internal, not as escapes. A naive `reads == scrutinee_reads` check sees `$matchN` read 4× (1 scrutinee + 3 UnionExtracts) and rejects it. BOTH `e` and `$matchN` must borrow, or the copy just moves from the `get` to the `$matchN` bind (net zero win).

Soundness gates (a freed/dangling borrow is a UAF into the container): the element must be freeable-flat-**non-String** (a String `get` returns an OWNED fresh block — skipping its cleanup leaks; skipping its copy dangles), and nothing may write the container while the borrow is live. Gate the copy-skip AND the cleanup-skip (`owns_freeable_value` exclusion) on the SAME set. Verify with negatives (e RETURNED / container reassigned must fall back to copy) + a churn stress with interleaved allocations — matching output does NOT prove the borrow fired (the copy path is also correct); only an allocation count that stays flat as the iteration count doubles does (`tests/runtime/rt_list_element_record_borrow.rs`).

## bug-689: the borrow widened — field reads, `MUT`/global containers, element updates

`src/codegen/engine/analysis/borrow_get/mod.rs` (`collect_borrow_gets`) replaced plan-86 E's MATCH-only classifier. Three things it learned, each with a trap:

1. **"Nothing writes the container" is a WINDOW, not the whole function.** plan-86 E's immutability gate (bound ≤1, never assigned) refused every `MUT` and module-level container — exactly where `get` lives in a hot loop. The windowed form admits a binding whose reads all lie between its bind and the last statement of the SAME block that reads it, when no statement there rebinds a local container or reads it other than as `get`/`getOr`/`len`'s first argument or a `FOR EACH` iterable. **The read restriction is load-bearing, not the write check alone:** a local handed to a user function can be handed over (plan-147) and mutated in the callee, `helper(append(xs, …))` updates `xs` in place at its last use, and `LET m = xs` can move the block — none of those is an `Assign xs`. A global container instead needs `ops_reach_store(window, StoreLeaf::Global(g))` false. **The window must include the bind itself:** `LET e = get(g, f())` where `f` stores to `g` makes bug-496 snapshot `g` into a statement temporary, and the borrow then points into memory freed at the end of the bind.
2. **`last_use`/`handover` recompute the set without a builder** (no call graph), so they answer "no call writes a global" — a SUPERSET of the lowering's borrows. That is safe only because they use the set purely to EXCLUDE names. Only *pinned* borrows (the plan-86 E form) exclude their initializer's reads; a windowed container needs no exclusion, since no read of it inside the window can move or hand it over.
3. **`getOr` over a default the statement built cannot borrow in a binding.** On a miss the result IS the default, a statement temporary freed at the end of the bind — plan-86 E bound it and read freed memory (`MATCH e` over `getOr(xs, k, mk(k))` printed 0 for 1230). Only an immutable LOCAL default is pinned. The direct form `getOr(xs, k, d).f` is fine: the scalar is loaded before the statement ends.

The **direct form** `get(xs, i).f…` (`scalar_field_of_borrowable_get`) borrows with no analysis at all when the chain ends in a scalar: the load happens immediately. Typing it needs the Map value type too, and `static_type_name` answers only for lists — deliberately; resolve locally (`get_element_type`) rather than widening that table.

The **element-bound update** (`get → WITH → set` on the same pure index, the `WITH` adjacent to the `set`) lowers the `WITH` through the plan-145 field routes with a `Record { local: p }` owner whose slot holds the element's ADDRESS, and the write-back to nothing. Its one hard rule: **nothing may grow the element's block** — it is a span of the list's data region, and a grow reallocs and frees it. Every growing field route funnels through `field_is_last_inlined` (directly or via `field_realloc_admitted`), which answers no while `element_updates.field_owner` names the owner; `inplace_inline_grow` errors if one slips through. An update no route serves lowers as the statement it stands for, `xs = set(xs, i, WITH p { … })`, from a clone of the write-back op (so a global keeps its real type). Adjacency is what makes the early write unobservable; a read of `xs` between the `WITH` and the `set` disqualifies the pair (it must see the old element).

**bug-766 B: a copy that must stay a copy goes in the record-temp scratch, not a fresh block.** `BorrowGets::scratch` names the `get` bindings that are neither borrowed nor element-bound but never escape (every read a field read or the target of a `WITH` that is a `set`/`append` item — `copied_item`); `install_scratch_copies` keeps those of a fixed-size record type (`fixed_record_size`) and gives each a region, and the `set`/`append` arms build a fixed-size `WITH` item in one shared region (`lower_self_update_item` → `lower_with_update_in_record_temp`). Two traps: (1) **never hold an address into the self-update scratch across statements** — `emit_reserve_self_update_scratch` frees and reallocates the block whenever an arm needs more room, and a copying `sort` is an EXPRESSION that can do that inside a binding's live range; the record temps therefore use a second block of the same kind, always asked for the same size, so it never moves. (2) **the region-per-name rule leans on "no shadowing"**: several sibling-scope binds of one name share a region, which is sound only because a local cannot be redeclared in a nested scope (SYMBOL_DUPLICATE_LOCAL), so their lifetimes are disjoint — and only when every bind of the name is a `get`, since the `Bind` arm keys the region by name. A `WITH` item's region is shared by every item because the arm lowers the item last and copies it at once, and the `WITH` writes its region only after all its operands ran. `vector::Float3[…]` does NOT lower register-native (`vector_field_count` matches the bare `Float3`, but the registry type is `vector.Float3` since bug-480 4b), so a literal field value is written lane by lane (`spill_scalar_record_literal`) rather than relying on it.

## Collection-binding validity = THREE orthogonal front-end gates (bug-434)

Whether `MUT xs AS <collection>` (no initializer) compiles is decided by three INDEPENDENT checks, each with its own rule code — do not conflate them, and fixing one does not unlock the others:

1. **Defaultability** (`src/ir/verify/resources/defaultability.rs:is_defaultable`) → `2-203-0060 TYPE_MUT_REQUIRES_DEFAULTABLE_TYPE`. Since bug-434 every `List`/`Set`/`Map` is defaultable **unconditionally** — the default is the empty collection, which materializes no element, so `T`/`K`/`V` defaultability is irrelevant. The three collection arms `return true` ahead of the FUNC/RES/STATE and union/enum arms. Only records recurse (field-by-field, cycle-guarded); a record reachable only through a collection field is defaultable because the collection arm terminates without recursing into the element. Codegen (`lower_default_value` → `lower_empty_collection`) already materialized the empty form this way, so bug-434 was a pure front-end predicate lift.
2. **Resource ownership** → `2-203-0056 TYPE_COLLECTION_OWNERSHIP_VIOLATION`: an *ordinary* collection cannot store resource/thread ownership at all. So `Set OF File` / `List OF File` are rejected here regardless of defaultability — and even `MUT s AS Set OF File = []` fails on this axis, so any claim that "`= []` is already legal" for a resource-element collection is FALSE.
3. **Element comparability** (`src/ir/verify/operands.rs:is_comparable_seen`) → `2-203-0061 TYPE_REQUIRES_COMPARABLE`: a `Set` element and a `Map` KEY must be comparable (a union/FUNC/resource is not); a `Map` VALUE has no such constraint.

Upshot for future work: a plan/bug claiming "collection defaultability now makes `Set OF File` / `List OF RES X` valid" is wrong — those stay rejected on the ownership (and, for Set/key, comparability) axes. When a test asserted the *old* defaultability rejection of such a type, after a defaultability change repoint it to the axis that STILL rejects (ownership), don't assert acceptance. The `RES … STATE <collection>` and `FUNC … return STATE <collection>` checks (`ops.rs`, `calls.rs`) share the same `is_defaultable`, so STATE-of-a-collection fell out as valid for free.


## Layout/model tables are keyed by `ParameterType`, not by a spelling (plan-111-C)

`TypeModel`'s nine tables (`records`, `record_fields`, `union_names`,
`union_variants`, `union_variant_tags`, `enums`, `resource_names`,
`resource_closers`' key, `native_resources`) are keyed by `ParameterType`. So are
`ir::shape`'s `types`/`resource_types` and `ir::verify`'s `TypeEnv`. What this
changes for collection-layout work:

- **Build every key with `ParameterType::declared` (= `parse`), never
  `ParameterType::named`.** A declared type may shadow a builtin spelling
  (`TYPE Integer` compiles). `named` makes the record `Integer` and the scalar
  `Integer` two different keys; the string tables merged them, so `named` is a
  silent behavior change, not a refactor. `union_is_data` and
  `inline_collection_payload_size` in `builder_collection_layout/type_predicates.rs` and `payload_copy.rs` are the
  collection-side sites.
- **The STATE clause is still peeled before a union lookup.** A transferred
  stateful union arrives as `Stateful { base: Stream, state: Cursor }` and the
  union set is keyed on the bare `Stream` (plan-75 gap 3): `without_state()`
  first, then look up.

  **But peel for the RIGHT table, and only that one.** Peeling before a *record*
  lookup is a rule change, not a tidy-up, and plan-111-G6 shipped it as a bug:
  `File STATE Cursor` is absent from the record table, so the member access was
  left unchecked; the bare `File` base IS present — a resource declares inline
  fields — so `.state` got rejected on every stateful resource. When a
  conversion changes a lookup KEY, ask what the OLD key resolved to, not which
  key reads more nicely.
- **Do not re-wrap a type through its own name to "normalize" it.** An
  `other => named(&other.name())` catch-all in a structural match flattens
  `Stateful { base, state }` back into an opaque nominal and destroys the
  structure the arms above it depend on. Both `ir/shape/`'s
  `validate_package_type` (`declarations.rs`) and `is_comparable_seen` (`compat.rs`) had this shape;
  the second one silently reported a stateful RESOURCE as **comparable** (so a
  `Set OF <stateful resource>` would have passed the comparability gate above)
  and no test caught it. Add the explicit variant arm ahead of the catch-all.
- **`refined_list_literal_type` builds `ListOf(Box::new(element))`
  structurally** — it no longer `format!("List OF {element}")`s and the caller
  no longer parses the spelling back.

## `global = <op>(global, f(...))`: operand 0 is snapshotted before a later operand's call can reassign it (bug-496)

```
__CANVAS_GLYPH_PINS = collections::append(__CANVAS_GLYPH_PINS, __canvas_glyphEntry(...))
```

resolves the `append`'s list operand against the global *as it was before the call*, and
`__canvas_glyphEntry` reassigns that global (its eviction pass replaces the list). That is
the **defined** semantics — operand 0 is the pre-call value, so the nested write is lost
and the outer store wins — but until bug-496 the implementation read operand 0 through a
pointer into the global's block, which the nested reassignment's `StoreGlobal` had already
freed: the process **stopped**, with the faulting thread simply gone (on the canvas
graphics thread a hang at 0% CPU with the worker parked in `_pthread_cond_wait`, three
threads in `sample <pid>` where there should be four), or `&` silently dropped operand 0's
bytes (`arena_free` keeps the quick-bin link at offset 0, where `byteLength` lives).

`src/codegen/engine/value/operand_snapshot.rs` closes it at the one seam every operand
goes through, `lower_value`: on entry to a multi-operand node (`Call`, `Binary` incl. the
fused `&` chain, literals, `Constructor`, `WithUpdate`) it records each operand that lowers
to a pointer into storage a callee can reassign — a `Global`, a by-ref or address-taken
local, a resource's STATE, or a member/extract of one — when a LATER operand can free it.
For a global that means a later call can reach a `StoreGlobal` of that global
(`store_reach.rs`, the walk bug-665/666 use); for the other roots, and a global holding a
resource, any call that can run user code (a module function, an indirect FUNC-value call,
or any call handed a FUNC value). **The global case was "any user call" until bug-737, and
that cost `examples/brogue` 98% of its bytes**: `collections::get(pmapLayers,
layerIndex(x, y, l))` copied the 73 KB layer list on every read because `layerIndex` is a
module function — 6.1 GB per `dig`, 2.3 s → 0.2 s once the snapshot asked the right
question. A snapshot is an O(size) copy per evaluation, so a too-broad trigger here is a
silent complexity bug, not a small constant. When that operand is lowered it is `copy_flat_block`ed into a
statement-scope pending temp and the copy is what the op consumes. Matching is by node
address, so a cloned/rewritten operand fails safe to the old behavior, never to a wrong
copy. Two things keep it narrow, and `tests/runtime/rt_operand_snapshot.rs` pins both: a plain
local is unreachable (value semantics), so `x = append(x, f())` / `s & f()` on locals
emit no snapshot and the in-place `x = append(x, <pure>)` fast path never sees a `Call`
node at all; and a global followed only by pure native builtins (`GS & toString(n)`)
emits none either. Count `stackSlots` of type `operand_snapshot` in the `.ncode` to tell
"fired" from "never ran". Fixture: `tests/rt-behavior/collections/bug496_operand_snapshot_rt`.

The binding-first spelling still reads more clearly, and is what the canvas code does:

```
LET entry AS Integer = __canvas_glyphEntry(...)
__CANVAS_GLYPH_PINS = collections::append(__CANVAS_GLYPH_PINS, entry)
```

but it is no longer load-bearing. What remains open is bug-487's other half: the
**in-place** `RES … STATE` arms (`try_inplace_state_*`) capture the STATE pointer before
lowering the operand and never pass through a `Call` node's `lower_value`, so
`f.state.xs = append(f.state.xs, sideEffect(f))` with a STATE-growing `sideEffect` is
untouched by this seam.
