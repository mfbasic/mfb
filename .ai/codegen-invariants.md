# Codegen & IR invariants

Load-bearing facts about the MFB compiler's native code generation and IR lowering (aarch64 / riscv64 / x86-64 / macOS / Windows). Each section captures one invariant: the mechanism, the failure it causes, and the fix.

## Types below the AST are `ParameterType`, with a nominal-name string boundary (plan-104)

Every type-spelling STORE below the front end is `crate::types::ParameterType`, not `String`: the IR fields (incl. `IrOp::{Bind,For,ForEach}.type_`), every NIR field (`src/target/shared/nir/mod.rs` — the `.nir` JSON dump renders `name()` at the emit point only), and codegen's own stores — `ValueResult.type_`, `LocalValue.type_`, `GlobalValue.type_`, `FieldTypes`, `TypeModel.record_fields`/`union_variant_fields` values, `package_return_types`, ALL FOUR NIR type oracles (`static_nir_value_type`, `static_type_name`, `static_type_name_with_types`, and the two `_for_fold` twins — every one `Option<ParameterType>` since plan-106-E; promotion goes through `type_utils::promoted_binary_type`, a one-line delegation to the single algebra in `src/numeric.rs`). Structural questions (element/key/value/return types, is-collection, is-FUNC) are variant matches / the `typed_*` twins in `engine/types/type_utils.rs` — never `strip_prefix("List OF ")` on a rendered name. The registry resolves typed calls via `resolve_call_typed` / `resolve_call_return_type_typed` (no render/parse for generic members).

The deliberate STRING boundaries that remain — render `name()` at these sinks, and do not "fix" them by parsing back:
- The **nominal-name domain**: `TypeModel` maps are keyed by type NAMES, the layout/value-semantics classification web (`type_is_flat`, `record_field_is_inlined/pointer`, `CollectionTypeLayout::from_type`, the payload emitters) recurses over nominal names and `X STATE Y` composites — its `&str` params are name-domain sinks like symbol tables.
- Mangled `$`-suffix fragments (`#collections_chunks$T`), symbol names, error/diagnostic text, `ValueResult.text`.
- Wire strings: `.mfp` binary encode/decode (decode parses once), `IrLinkFunction` LINK types, the registry's string wrappers for the still-string front/middle end, and the bespoke `general`/`vector`/`strings` resolvers.

`parse ∘ name = id` is load-bearing across every one of these seams; a construction like `ParameterType::parse(&format!("List OF {element}"))` is behavior-safe but directionally wrong when a typed head exists — prefer `ParameterType::list_of(element.clone())`.

The one deliberate exception to that identity: `parse` peels a whole-name group, so `parse("(Integer)").name()` is `"Integer"`. Every consumer already calls `strip_type_group` at its own position.

## `ParameterType::parse` is the ONLY type-grammar implementation (plan-105-B)

`src/types.rs` owns the type grammar. The only other legitimate parser is the **source-language** one in `src/ast/` (tokenizer-side, produces the AST). Everything else — resolver, monomorph, the shape pass, IR lowering, `ir::verify`, codegen — MATCHES on `ParameterType` variants; it does not re-implement the grammar. The private `strip_prefix("List OF ")`-style cascades that used to live in `monomorph::helpers` (`user_template_parts`, `func_type_parts`, `split_top_level_to`, `split_top_level_commas`), `resolver::resolution` and the former source checker are deleted (the checker itself went with plan-107-D).

Two traps this cost real time to learn:

- **The canonical parser was not automatically the correct one.** Before plan-105-B, `parse`'s `Map OF` / `MapEntry OF` arms split on a leftmost `rest.split_once(" TO ")`, while the three private copies each carried a **depth-aware** scan — the bug-108.2 / bug-41 fix for a key that itself carries a top-level ` TO ` (`Map OF Map OF String TO Integer TO Boolean`). Consolidating onto `parse` would have silently regressed both bugs. The depth-aware scan is now `crate::types::split_top_level_to` and `parse` uses it. **Before routing callers onto a "canonical" helper, diff it against the copies you are deleting** — the duplicate may be the one carrying the bug fix.
- **A user generic is `ParameterType::UserOf(Symbol, Vec<ParameterType>)`, not a `Named` blob.** `Pair OF (Integer, String)` decomposes structurally, so `unify`/`substitute`/`contains_var`/`substitute_type_params` recurse into the arguments like any container. `parse`'s `UserOf` arm is ordered AFTER every built-in ` OF ` constructor, and `split_user_generic` additionally rejects built-in heads by name, so a malformed `Map OF K` (no ` TO `) is never re-read as a user template named `Map`. `Thread`/`ThreadWorker` keep their own `ThreadHandle` variant — they carry the RES/STATE planes.

Adding a variant means wiring, in lockstep: `parse` arm, `name()` arm, `with_vars`, registry `unify` (`unify_at`, which template binding shares since bug-1022) + container fail-set + `substitute` + `contains_var` + `refines`/`contains_unknown`, and monomorph's `substitute_type_params`. Nothing errors if you miss one — every consumer has a `_` catch-all, so an unwired variant silently falls into wildcard behavior. Grep an existing variant (`MapEntryOf`) to enumerate the sites.

**Measured (plan-111-A Phase 3, adding `Stateful`): the tree has 81 `match`es on a `ParameterType` with a top-level `_` arm, and adding a variant compiles CLEAN — zero exhaustiveness errors.** So the compiler tells you nothing; the audit is yours. What makes it tractable is asking the right question: a new variant only changes behavior where the value **used to take a different arm**. `File STATE Cursor` reached all 81 as `Named(...)`, so only the sites with their own `Named(..)` arm can move — **7 of 81**. (Script: walk each `match` block by brace depth, keep the ones whose top-level arm *patterns* name `ParameterType::`, then split on whether any pattern names the variant the value used to be.) Do not forget the non-`match` forms — `if let`, `matches!`, `while let` — which a `match`-block scan misses entirely; there were 5, found with `rg 'if let (Some\()?(ParameterType|Self)::Named|matches!\([^,]*, *(ParameterType|Self)::Named'`.

**That census still missed the two sites that actually broke (plan-111-G6).**
Both were `Named(_)` guards meaning "is this a nominal?", and both silently
changed answer when `File STATE Cursor` stopped being a `Named`:

* `let ParameterType::Named(_) = matched_type else { return false };` — a
  **`let`-else**, which is neither a `match` block nor any of the three
  non-`match` forms the `rg` above looks for. Add `let ... else` to the sweep.
  This one stopped `ir::shape` binding `CASE Variant(v)` over a stateful union,
  so `v.state` typed `Unknown` and the error surfaced two layers away as
  `toString(Unknown)`.
* A sibling defect that no variant sweep can find: a conversion that changes a
  table **KEY** from the full type to `resource_base_type(...)`. `File STATE
  Cursor` is absent from the record table (so the access stayed unchecked); the
  bare `File` base is present, because a resource declares inline fields — so
  `.state` was rejected on every stateful resource. Retyping a lookup, always
  ask what the OLD key was, not what the new one reads more nicely as.

Neither failed to compile and neither reddened a unit test. The signal was one
acceptance fixture that stopped building, found only by the full cross-target
gate. **Budget an `artifact-gate all` run for any variant addition.**

## `tests/guards/no_type_strings.rs` is a hard floor with two named remainders (plan-111)

It scans `src/` (minus `src/ast`, `src/lexer/`, `src/docs` — the string domain) for **eight** ways a type SPELLING reaches a decision: `ParameterType::parse` outside the boundary files, `ParameterType::declared` (class 1b — where a declared NAME crosses into the type domain), a type-named `&str` parameter, a `match` arm or `==` on a spelling, a hand-rolled grammar op, a `format!`-built spelling, and a `String`-keyed type map.

Since plan-111-G it is a **floor, not a ratchet**: six of the eight classes are 0 tree-wide, and `BUDGETS` is down to two classes whose remainder is enumerated site-by-site in the table's own comment. Two exemptions carry the rest, each pinned by its own test:

- `is_grammar_file` — `src/types.rs` DEFINES `parse`/`name`, so it is totally exempt. Exactly one file (`the_grammar_file_is_exactly_one`).
- `is_boundary_file` — the six boundaries (in five groups: the parser, the AST→HIR seam, the `.mfp` codec both directions, the IR binary codec, the manifest) are exempt from the four NAME-HANDLING classes and from **none** of the three DECISION classes. A boundary may parse a spelling and may render one; it may not decide anything by comparing one. The exact membership is asserted (`boundary_list_is_closed`), so a seventh entry is a deliberate edit, not a quiet one.

Two things to know before you touch it:

- **The table is asserted tight in BOTH directions.** A count above its budget fails with every offending `file:line`; a budget *above* the live count also fails with "lower this budget to N". So clearing sites without lowering the row is a red test, and so is lowering a row too far. Lower it **in the same commit as the work**, and take the number from the failure message — it prints the whole live table paste-ready.
- **It does not use `architecture_guards.rs`'s `code_above_tests`.** That helper truncates a file at its first `#[cfg(test)]`, which is safe for `src/codegen` + `src/target` but wrong across `src/`, where `#[cfg(test)]` also sits on mid-file items (`ir/shape/mod.rs`'s `bound_types`, `resolver/mod.rs`'s `resolve_hir_project`) — it scanned 4202-line `shape.rs` down to 158 lines. `test_free_lines` strips each `#[cfg(test)]` item by brace depth instead. `architecture_guards.rs` still carries the naive version; harmless only because of its narrower roots.

The `string_keyed_type_maps` class is a **curated** `(file, identifier)` list, not a regex: the broad needle matches 1209 lines in `src/`, nearly all keyed by a symbol (function name, binding name, package alias), which is legitimately a string. Its doc comment names the four nearest non-type-keyed lookalikes so they do not get "fixed".

Two more traps:

- **It scans all of `src/` below the AST, including `src/cli/`.** A doc-renderer helper taking `type_name: &str` trips `str_type_params`. The guard is its own test binary, so `cargo test --bin mfb <filter>` stays green while it fails; `scripts/test-fast.sh` runs it. Pass the registry descriptor instead of raising a budget.
- **`TYPE_KEYED_TABLES`'s failure text is half wrong.** Deleting a map from that list fails `curated_type_keyed_tables_all_exist` with "lower the `string_keyed_type_maps` budget", but a map that was already type-keyed has no budget row to lower. Check for the row first; if there is none, just delete the entry.

### User-generic argument lists (bug-833)

A template with more than one type argument is written with a parenthesized list everywhere: `TYPE Pair OF (A, B)`, `FUNC f OF (A, B)(…)`, `Pair OF (Integer, String)`; `ParameterType::name` renders a multi-argument `UserOf` the same way. A bare `Name OF T` has exactly ONE argument and never reads past a comma, so `FUNC f OF T(b AS Box OF T, v AS T)` and `Holder OF Pairing OF (Integer, String)` parse. Outside every comma-separated list (`Parser::type_list_depth == 0`) a comma after a bare template is the retired spelling and is reported naming the parenthesized form. `parse` still splits a bare top-level-comma list, which only a pre-bug-833 string can carry.

Three levels of user generic (`Holder OF Holder OF Holder OF String`) also still fails (`SYMBOL_UNKNOWN_TYPE: Type 'Holder'`): a doubly-nested constructor's expected type is the enclosing template's already-mangled field type, which no longer names a template. Two levels work. Coverage for all of this lives in `tests/rt-behavior/generics/` — which did not exist before plan-105-B; the corpus had **zero** `TYPE X OF T` fixtures, so this grammar was entirely ungoldened.

## Operators are a closed enum with exactly two mint sites (plan-112)

`BinaryOp` (17 variants) and `UnaryOp` (3) in **`src/operators.rs`** are the compiler's only operator representation from the token the parser consumes to the byte codegen emits. Unlike `ParameterType` the vocabulary is **closed** — no operator overloading, no user-declared operator, no path from an identifier to one — so there is no interner, no `Symbol`, and no `UserOf` escape hatch: a `u8`-sized `Copy` enum is the whole representation.

**Two enums, not one, because arity is real.** A single `Operator` would re-admit `Binary { op: Not }`. `UnaryOp` has deliberately **no `Plus`**: no parser path mints a unary `+`, and two stages carried dead arms handling one until the missing variant deleted them.

**The mint sites are `BinaryOp::from_token` (via `src/ast/expr/mod.rs`'s precedence ladder) and the two direct constructions in `src/ast/link_items.rs`** (`ERROR_ON`'s De Morgan `NOT`, and the `SIZEOF` const pin). Nothing else constructs one from text except `parse` at the decode boundary.

- **`name()` is a wire format, not a display.** It is rendered verbatim into three committed sinks — `.ast` JSON (`ast/serialize/`), `.ir` JSON (`ir/json.rs`), and the length-prefixed operator string in the `.mfp` binary (`ir/binary/`) — and pinned by 1586 goldens. Changing a returned string is a format break. There is deliberately **no `Display` impl**: every render goes through `name()` so the sinks are greppable.
- **`parse()` is for decode boundaries only.** `ir/binary/` rejects an out-of-vocabulary operator at decode rather than mis-lowering it (bug-403's guarantee, extended from `IrLinkExpr` to `IrValue`); `ir/link.rs`'s `link_compare_op_valid` is the same check for the LINK wire. No compiler stage reaches for `parse` to make a decision.
- **`IrLinkExpr::Compare { op: String }` is a fourth carrier that stays a `String` on purpose** — bug-403's regression test constructs a garbage one and must keep compiling. Its two decision sites route through `BinaryOp::parse`/`is_comparison`, so the file decides nothing by spelling.
- **Arity conflation is the trap this exposed.** Several predicates consulted **one** `&str` list in which `"-"` meant subtraction *and* negation at once, and which one a lookup meant depended on the caller (`fallible::operator_can_raise`, `shape::note_short_circuited_operator`). If you add a shared operator predicate, split it by arity.
- **`src/optimizer/opt2/**` and `src/arch/**` are a DIFFERENT vocabulary.** Their `op` is a `CodeOp` machine mnemonic (`"adrp"`, `"fadd_d"`), already an enum, and out of scope. Only `src/optimizer/opt1/**` operates on language operators.
- **`SIZEOF` had zero golden coverage** until `tests/byte-identity/link-const-pins` gained a `CONST nbyte = SIZEOF CPinnedInfo` pin. It is LINK-only and folds to its integer during LINK lowering, so it reaches the `.ast` dump and nothing after it — the `.ir` never sees it.

`tests/guards/no_operator_strings.rs` holds this as a **hard zero with no budget table** (the vocabulary is closed, so there is no legitimate remainder): no spelling in a `match` arm or `==`, no `Binary`/`Unary`/`Compare` node carrying a `String` operator, no fn taking an operator as `&str`. Two allowances, each pinned by its own test: `src/operators.rs` (defines `name`/`parse`, total exemption, exactly one file) and a closed nine-entry list for the classes-3-and-4 lookalikes — the `ir/link.rs` wire boundary plus the eight files where an identifier called `op` is a mnemonic or a member name. Spelling *decisions* are exempt nowhere, including in those nine. The list is asserted tight in both directions: an entry that no longer has a site fails as stale.

## Owned-value drops must free-and-null the cleanup slot (loop double-free)

`emit_owned_value_drop` (`src/codegen/cleanup/owned/builder_owned_cleanup/drain.rs`) null-guards the cleanup slot — `if slot != 0 { arena_free(slot) }` — and the guard is sound ONLY if the slot reads 0 on every path that reaches the drop without a store. The slot is zero-initialized once at the prologue (`function_lowering/mod.rs`, the `owned_value_slots` splice). That one-time init is NOT enough across a loop back-edge: a loop-scoped owned temp whose initializer is short-circuit-evaluated (e.g. a **record-returning call in a `WHILE` condition** that the last iteration skips) leaves the slot holding the *previous* iteration's already-freed pointer, so the drop frees it AGAIN. A non-immediate double-free (other allocs intervened, so `lower_arena_free`'s immediate-double-free idempotency guard misses it) corrupts the free-list and any live block that reused the freed one. Fix: zero the slot right after `arena_free` (free-and-null), so a re-reached drop reads 0 and skips (bug-440).

The runtime symptom is nondeterministic — `arena_free` zero-fills the freed block (past its 16-byte free-list node), so a use-after-free of a corrupted sibling reads zeros or a node's pointer and size, which can look VALID rather than random; the corruption also depends on whether the double-freed block was reused live (allocation-order/tty-dependent). So a black-box rt test is UNSOUND here (0/20 under a pipe even unfixed) — assert the fix in the `.ncode` instead (`tests/codegen_owned_drop_free_and_null.rs`: every `owned_value_free_skip*` cleanup ends with a `str xzr` to its slot, not a bare `bl _mfb_arena_free`). The free-and-null store uses only `abi::ZERO`/`stack_pointer` (no vreg alloc), so its `.ncode` delta is purely additive zero-stores — it does NOT shift vreg numbering, and it is byte-neutral for fixtures whose owned drops are never re-reached only in that the store is still emitted (present, not eliminated).

## `_mfb_*` runtime-helper calls clobber all caller-saved integer registers

`_mfb_arena_alloc` (`lower_arena_alloc` in `src/target/shared/code/entry_and_arena.rs`) is a vreg-allocated, PCS-framed helper: all caller-saved integer registers (x0–x17) are clobbered; callee-saved (x19–x28) are preserved by its frame. The historical survivor set (x8/x11/x12/x13/x17) was byte-identical-migration scaffolding and was deleted after a tree-wide audit proved no caller depended on it — do NOT rely on any register surviving the call.

Canonical bug shape: the MUT-append-grow segfault (`tests/regression-mut-append-grow-rt`). `lower_list_insert_collection` computed the new list's data length in x15 before the alloc, then read x15 after it — but the grow path had clobbered x15 with a pointer. That poisoned DATA_LENGTH; the next append read the pointer as a huge size → runaway grow → mmap ENOMEM → SIGSEGV at element 17. Fix: spill to a stack slot before the `bl`, reload after. Same pattern fixed in `lower_list_remove_at` (x15), `lower_map_concat` (x14), `lower_map_remove_key` (x14/x15).

Rule of thumb: anything needed AFTER a `bl _mfb_*` runtime-helper call must live in a stack slot (or a vreg — the regalloc clobber model treats `_mfb_*` calls as destroying ALL integer registers, so vregs spill automatically).

**Exception (bug-774): `PCS_CLEAN_RUNTIME_HELPERS`** (`regalloc/analysis.rs`) — `_mfb_arena_alloc`, `_mfb_arena_free`, `_mfb_rt_drop_owned_collection` clobber only the caller-saved set, so a vreg live across them may sit in a callee-saved register. That is what keeps a loop's state in registers across an in-place `append`'s rejoining grow path; with `ALL_PHYS` every such loop ran out of memory slots (`compress::inflate` 3× slower). The trust rests on an audit, not on the helpers being "ours": each is vreg-allocated with a PCS frame and names no callee-saved register by hand except the read-only globals base (`x19`/`r15`/`s11`), and so is everything it calls. `tests/runtime/rt_runtime_helper_callee_saved.rs` re-derives that from every target's `-ncode`. Adding a helper to the list needs the same audit; a hand-written helper that writes `x21` without saving it would corrupt callers silently, past whatever threshold first takes its path. Side effect worth knowing: helper frames shrink (no more spills across the arena calls), so a helper's own scratch buffer can land in the frame's last bytes — the frame-access guard (`assert_stack_accesses_fit_frame`) used to count every `sp` access as 8 bytes and rejected a byte read there; accesses now count their own width.

## On x86, stack objects are renumbered at `finalize_frame` (plan-171-J)

At `-O1` on x86-64, `finalize_frame` (`vreg_frame/frame_order.rs:order_by_use`) re-lays a function's frame out by use density before the uniform shift, so the hot allocator spill slots sit nearest `rsp`. The objects are each **spill slot** and each **run of consecutive builder objects** (`allocate_stack_object`), which moves as one rigid block: a builder may treat several consecutive objects as one through a pointer (an address-of, then `[t, #k]` past the first, or a callee writing through it), and splitting them broke `memory/closure-capture-resource-append-rt` (plan-171-J Correction 6). Every `rsp` access and `add_imm t, rsp, k` into an object is rewritten with it. The pass **opts the whole function out** when `rsp` appears in any other operand (`mov t, rsp`, `add t, rsp, r`, a store of `rsp`), when an address-of lands inside a spill slot, or when an access spans two objects. So: never take a pointer into the allocator's spill area, never reach from builder objects into it, and a builder object run's internal layout is preserved — keep a multi-word block in consecutive `allocate_stack_object`s (or one). `stats::FRAMES_ORDERED` counts the functions it moved.

## At `-O2`, frame objects are merged and their offsets rewritten before selection (plan-191-G)

`optimizer::opt2::framemerge::merge` runs in `run_register_allocation` right after stack slot promotion: objects with disjoint live ranges (per 8-byte word over `build_cfg`) share a slot and the locals are laid out from 0 again. It trusts exactly four ways of naming `sp` — a load/store of known width inside one object, a one-word object's address consumed by a `SINGLE_SLOT_HELPERS` drop call alone, the address of an **identity object** (`scope_token_slot`, never accessed through), and bug-789's stack check — and leaves the whole function alone on anything else, because an escaped frame pointer's reach is unknown (plan-171-J Correction 6). Consequences: (1) a new builder that hands a frame address to a helper silently turns merging off for its functions — if the address has a provable extent, add its shape to `framemerge` (and `promote`) rather than accepting it loosely; (2) a new address-as-value slot like the scope token must be passed in `FrameFacts::identity_objects`, or it refuses the function; (3) **any builder frame offset read after `run_register_allocation`** (today `owned_value_slots`, `string_capacity_slots`, `stack_slots`) must be relocated with `Compaction::relocate` there — an offset kept elsewhere and used after allocation would name another object's bytes at `-O2`, a silent wrong value; (4) a slot written outside the stream (like the prologue zeroing inserted after allocation) must be listed in `zeroed_after_allocation`, or its range starts too late and a neighbour shares its bytes at the entry.

## After an `adds`, the carry branch is per-backend: ask `Backend::carry_set_branch` (plan-188-B)

The `b.<cond>` names describe a **compare**. After a compare AArch64 C = 1 means *no* borrow, so "unsigned lower" is `b.lo` (C = 0); after an `adds` C = 1 means *carried*, so the carry branch is `b.hs`. On x86-64 CF = 1 is both "borrowed" (after `cmp`) and "carried" (after `add`), so the carry branch after an `add` is `b.lo` (`jb`), and `b.hs` encodes as `jae` (CF = 0). A flag-model consumer that reads `b.lo` as "lhs < rhs of the last compare" is wrong after an `adds`; one that reads `b.hs` as "carry" is wrong on x86. Never pick the condition by name — `Backend::carry_set_branch()` returns the right one (`None` on riscv64, which has no flags). The checked-operation fusion row (`opt2::checkfuse`, Level 2) is the only producer of `adds_imm`/`b.hs`; it requires the flags dead after the branch, and the compared addend must not be the sum's register (`cmp d, d` never branches; a carry can). x86 `add r/m64, imm32` sign-extends, so `adds_imm` carries the unsigned carry only for `0..=i32::MAX` (`Backend::adds_imm_encodable`). `CondCode::branch_mnemonic(Hs)` stays `None` so the loop lowering keeps its `-O1` code.

**From `-O2` a flag reader need not follow a compare (plan-191-B).** `opt2::flags` deletes a compare whose answer the flags already hold — a prior compare, an `adds`/`subs` of the same SSA values (`subs d,a,b` → `cmp a,b`, any condition), or `cmp d, #0` after an `adds`/`subs` of `d` (only `eq ne mi pl`, plus the signed conditions and `vs`/`vc` past the op's own `b.vs`; never unsigned — the compare's C/CF is not the op's carry) — and the final-stream hook drops x86-64 `test d,d` after an `and`/`orr`/`eor` of `d` and any compare whose flags are dead. So a `b.cc`/`cset`/`csel` can read flags set several instructions, or blocks, earlier. Consequences: (1) anything inserted between a setter and its reader after the MIR seam must be flag-free on x86-64 (allocator spills/reloads/`mov_imm`, never `xor`; a new insertion that writes EFLAGS silently changes a branch); (2) a row that inserts at a block's top must check `flagslive::live_before` first (sinking does); (3) every x86 encoding of `adds`/`subs`/`and`/`orr`/`eor` must leave exactly the flags its AArch64 meaning names — `alu3` `subs d, a, d` is `xchg; sub; lea` for that reason, and a zero-register `orr`/`eor` (a bare `mov`) is excluded by name; (4) the x86 logical-flag reuse must stay post-MIR — at the MIR seam DCE would delete the `and` whose only reader was the deleted compare.

## From `-O1` an `add_carry`/`sub_borrow` may read or leave its carry in the flags (plan-190-C)

MIR stays flagless: a carry is a 0/1 register value between steps. On the final stream only, the carry-chain row (`opt2::carrychain::form`) marks a step `carry_flag` = `in` (its carry-in is the hardware carry the previous step left; `carry_in`/`borrow_in` is `xzr`), `out` (its carry-out stays in the flag, not materialized; `carry_out`/`borrow_out` is `xzr`) or `through` (both), so AArch64 drops `cmp ci, #1`/`subs xzr, xzr, bi` and `cset`, x86-64 drops `bt` and `setc`+`movzx`; an `add d, x, c` of a dead carry becomes `add_carry d, xzr, x, xzr, xzr` `in`/`through`. The row runs in `machine::finish_selected` after `flags::drop_dead_compares` (only plan-190-A's addressing row may follow it, and it inserts nothing and reads no flag liveness): **a row added after it that inserts instructions, or reads `flagslive`, must treat a `carry_flag` `in`/`through` op as a flag reader and an `out`/`through` op as a flag writer — `flagslive` today sees both as transparent.** Anything that lands between two linked steps must be flag-free on both ISAs (`mark::flag_preserving`). `CarryFlag::of` refuses a marker whose marked side names a register, so an encoder never guesses. The x86-64 encoder's zero-`rhs`, no-carry-in form emits `add d, 0` (`sub d, 0`) when the carry is wanted: a bare `mov` leaves the previous instruction's CF for `setc` (fixed in plan-190-C Phase 1).

## Records inline their String fields (offset, not pointer)

A record's `String` field is not a pointer. The word at `8*i` is the offset, relative to the record's own block, of an inlined `{len, bytes, NUL}` sub-block in a trailing data region. Blocks sit contiguously, each 8-aligned, each `len + 9` bytes. Block size = `8*n + Σ align8(len+9)`.

Every record inlines — there is no pointer-string exception any more. plan-132 moved the last three (`net::Address`, `udp::Datagram`, `audio::AudioDevice`), whose runtime helpers had written absolute pointers. The layout rule is `record_field_is_inlined` in `src/codegen/collection/layout/builder_collection_layout/type_predicates.rs`; the authoritative call-site construction is `emit_build_inlined_record` in `src/codegen/collection/layout/builder_collection_layout/records.rs`. A runtime helper below the `CodeBuilder` builds the identical image through `memory::marshal::record::emit_build_inlined_record_sized` (a nested inlined record takes the size its own build left) and a list of such records through `memory::marshal::record_list::emit_build_record_list`. Mirror them; never hand-roll a record from a mental model.

A **native reader** of a record argument must rebase: a `String` or flat-composite field is `base + [base + 8*i]`, never `[base + 8*i]`. A helper that classifies a builtin record must use `TypeModel::builtin_records()` — a program that never imports the declaring package still holds its values (`tcp::localAddress` in a `tcp`-only file), and a nominal the model does not know is classified as a plain 8-byte scalar (plan-132 C3).

A value that is not `type_is_memcpy_copyable` gets **no owning copy at a bind and no drop anywhere**. The pointer-string records were that class until plan-132 — every such value leaked (bug-599), and a `MUT` copy of a list shared its source so an in-place arm emptied or freed it (bug-601). Recursive types were in it until plan-134 (bug-536 shape C): they now get an independent graph at every store (plan-134-D/E, `needs_graph_copy`) and a graph drop at every owner's end (plan-134-G, `owns_graph`). The elements a collection discards in place (`set`, `removeAt`, `removeKey`) have their graphs freed since plan-134-H. A grown-over buffer or a builtin's intermediate block is freed shallowly: it only ever shares its elements' children. Do not add a drop for such a class on its own: it double-frees the shared block — plan-134-G's own first cut freed a caller's tree through a borrowed `MATCH` view.

## A recursive value's deep copy must never recurse on the native stack

The depth of a recursive value is data, not type: a user tree, a `json::parse` result, or a program's own linked list (a million links in `tools/recursive-value-bench`'s `deep_chain`). The per-type copy functions (`thread_copy_symbol`) used to call each other once per edge, and a chain about 60 000 deep overflowed the 8 MiB stack (plan-134-A §2.1). Since plan-134-B each per-type symbol is a shim into ONE module-level walker, `_mfb_rt_graph_copy` (`src/codegen/memory/arena/graph_copy.rs`), which copies one block at a time and keeps pending edges on an arena work stack.

How to apply: when emitting code that deep-copies a pointer edge, route it through the edge-site check (`graph_copy_edge_kind` → `emit_graph_copy_push`), as `copy_record_fields_into_existing`, `copy_union_fields_into_existing` and `fix_collection_transfer_payload` do. A new edge site that calls `copy_value_to_current_arena` directly for a cycle type reintroduces one native frame per level of the data — `graph_copy_edges_match_the_copy_calls` fails for it, and `tests/runtime/rt_recursive_value_copy_depth.rs` crashes. The drop walker (plan-134-F) has the same constraint.

## The MATCH scrutinee temporary is a view, and the move analysis depends on its shape

The `MATCH` desugar binds the scrutinee to a temporary (`Bind $matchN = Local(x)` or `= x.f`) and each case aliases it (`Bind c = UnionExtract(Local $matchN)`). Since plan-134-D an owning store of a recursive value deep-copies unless plan-134-C's analysis (`src/codegen/engine/analysis/last_use.rs`) says otherwise, and that bind IS an owning store. The analysis recognises the shape structurally — a local bound once from `x`/`x.f`, never assigned, read only as a `MATCH` scrutinee or inside `UnionExtract` — as a *view*: it borrows (no copy, `MoveSites::is_borrow`) when its source stays live, or owns the value (a move) when it does not, in which case `c.nxt` through the alias can move too. Without that, every `MATCH` on a recursive parameter copied the whole scrutinee: `regex_repeat` went from 0.27 s to 1.80 s (plan-134-D Corrections).

How to apply: a change to the `MATCH` desugar (another read of `$matchN`, an assignment to it, a non-`UnionExtract` case bind) silently turns the view back into a copying store — re-run `collect_last_use_moves_views_of_a_match_scrutinee` and the regex benchmark. And a borrowed view owns nothing: plan-134-G must not register a drop for it (its source's owner frees the graph).

Why it bites: the caller sizes/copies a record by walking the data region contiguously (`emit_record_block_size_to_slot` ignores the stored offsets when sizing), so hand-built code that stores a pointer and omits the region makes the caller read garbage as a length and add 9 → `ldr x11,[x10]; add x11,x11,#9`. Huge garbage → "Allocation failed" (7-701-0001); small-but-wrong → SIGSEGV at a different address every run. A scalar-only record hides this completely — `8*n` is then exactly right, so scalar tests passing proves nothing about the String path.

Note `8*i` means records can never be C structs — `SF_INFO.channels` lands at 12 in C, 16 in a record.

## A sparse-switch cluster may assume only what the search and earlier clusters ruled out (plan-191-A)

A key-literal `MATCH` the jump table does not take dispatches over ascending, disjoint clusters (`optimizer::switch_lowering::plan_clusters`, emitted by `builder_control/match_switch.rs`). Two shortcuts there are correct only because of that ordering: a bit-test cluster whose keys all lie in `0..=63` uses base 0, so its window starts *below* its smallest key, and after its mask tests it branches straight to the default. A value in that gap belongs to no other cluster only because every lower cluster was either tested earlier in the same leaf or excluded by the search's `key >= pivot` split (pivots are cluster lower bounds). Reordering a leaf, splitting at anything but a cluster's lower bound, or letting clusters overlap breaks it silently — the planner tests (`switch_lowering_tests.rs`) evaluate every plan against the key map, and `tests/rt-behavior/control-flow/match-sparse-switch` runs the windows' gaps. Keys go through a register outside `0..=2047` (riscv64's 12-bit immediates; `mov_imm` takes the `u64` bits).

## Registers are typed values, never text (bug-721)

A register operand is an `abi::Reg`. It has a private representation and **no
conversion from `&str`/`String`**, and every register-valued `abi::` constructor
parameter is `impl Into<Reg>`. The only sources:

* a **minted** virtual register — `Vregs::next()` / `CodeBuilder::allocate_register()`
  (and `temporary_vreg`, `allocate_fp_register`, `temporary_fp_vreg`) return a `Copy`
  `VirtualRegister`. Every minter draws from ONE per-compilation id source
  (`regalloc::mint_vreg`, reset per module in `lower_module_for_platform`), so two
  minters — however nested — never hand out the same name;
* an **ABI role** — `abi::{mfb_arg, mfb_return, c_arg, c_return, sys_arg}(n)` and the
  `RESULT_*_REGISTER` / `ARENA_STATE_REGISTER` consts;
* a **role token** `abi.rs` defines — `ZERO`, `LR`, `ARENA`, `CURRENT_THREAD`,
  `CLOSURE_ENV`, `SYSNR`, `SCRATCH[i]`, `FP_SCRATCH[i]`, `VEC_SCRATCH[i]`, `LOCAL[i]`, …;
  their text survives only as `*_SPELLING(S)` for string comparisons;
* a lowered value's location — `Reg::from(&value.location)`;
* `Reg::physical(name)` — a register the allocator or a backend chose. Allowed only in
  `src/arch/`, `src/codegen/engine/regalloc/` and the frame finalizer.

Why: a register used to be text, and text cannot tell a hand-picked name from a minted
one. `marshal::emit_free_buffer_guarded`'s literal `"%v9"` was Schannel `tls::connect`'s
tenth minted vreg, and every Windows TLS connect double-freed a 64 KiB block (bug-721 /
bug-564); Linux OpenSSL connect's set-nonblocking hook did the same with its SNI scratch.

Enforcement: rustc for the typed surface; `CodeInstruction::field` panics on text in a
register-role field (`physical_field` is the backends' post-allocation entry); the guards
`no_hand_picked_vreg`, `no_constructed_vreg_name` and
`physical_registers_stay_in_the_backends` (`tests/guards/architecture_guards.rs`) cover
literals, `format!`-built names and the physical door.

Consequences for edits: vreg numbering is per-compilation, so adding or removing a
`temporary_vreg()` can renumber later functions' vregs and move `.ncodesum` goldens
through allocation tie-breaks. That is expected churn — regenerate the goldens after
proving the instruction stream is otherwise unchanged; never keep a dead allocation to
preserve numbering.

## Param-passthrough return borrow (elide the deep-copy)

A function whose EVERY value-return is a bare parameter (`FUNC copyStrs(xs) RETURN xs`, the identity/passthrough shape) does not need to deep-copy on return. The copy can be MOVED to the caller's ownership boundary with byte-identical value semantics:

- Callee (`lower_returned_value`): skip the `copy_flat_block` and return the parameter pointer directly — a BORROW of the caller's argument block.
- Caller (`value_needs_owning_copy`): classify the call result as an aliasing source. Then the EXISTING discipline does the rest for free — `register_pending_temp` already early-returns on `value_needs_owning_copy` (so a borrowed result is never freed as a temp), and `lower_value_owned` already deep-copies an aliasing source at any owning store (LET/assign/return/global). So a read-only-and-discarded result (`len(copyStrs(base))`) pays NO copy; a result stored into an owned binding is copied exactly once at the store.

Both sides MUST key off the SAME predicate (`function_returns_param_borrow`, computed from the `functions` map available in the builder) or they desync: callee-skips-but-caller-frees = double-free; callee-copies-but-caller-treats-as-borrow = leak.

Load-bearing gotchas:
- A parameter carries NO `OwnedValue` cleanup — that absence is what marks it a borrow of the caller's block, NOT the `by_ref` flag (params are inserted with `by_ref: false` in `lower_function`). Gate the callee skip on "the returned local owns no `OwnedValue` cleanup at its stack slot": it is both the exact soundness condition AND fail-safe (a false-positive falls through to a copy — at worst a missed elision, never a use-after-free). This is the same ownership test `plan_returned_move` (the owned-LOCAL move-elision) uses.
- Conservative predicate: require >=1 value-return, EVERY return a bare param `Local`, and NO returned param reassigned (`collect_reassigned_locals`) or address-taken (`collect_address_taken_locals`) — a mutated/aliased param is no longer the caller's untouched arg. Use the exhaustive `NirVisitor` seam so a new return/mutation route can't slip the gate.
- The elision is INVISIBLE to `.ir`/`.ast` (a codegen-only decision) but churns `.ncode` for every fixture containing a passthrough function; a fresh-returning function (`RETURN append(xs,…)`, a `Call` not a bare param) is correctly NOT marked.
- Measured: the benchmark `list (Dynamic) copy` pattern (`len(copyStrs(base))` over a 1000-element String list) went from a full-list deep-copy per call to a pointer return — a ~2900x drop on the isolated micro-bench. Related: collection memory management and the read-only element-borrow twin (get-borrow pending-temp + MATCH-desugar).

## Bare `String` temps: fail-closed freshness provenance, not a call-target allowlist

plan-25's `register_pending_temp` exempted **every** `String` result from the
statement-scope free, because a String produced by a call may be a shared rodata
constant, an alias of an argument, or a view into a container. So an *unbound*
String — `acc = acc + len(toString(i))`, `out & fromCodepoint(cp)`, a comparison
operand, a `MATCH` scrutinee — had no owner at all and leaked for the life of the
process (bug-536 shape B, 64 B per evaluation).

The fix is a **freshness mark on the builder**, not a flag on `ValueResult` and
not a list of blessed call targets:

- A producer that has just `_mfb_arena_alloc`ed the block it is about to return
  calls `mark_fresh_string(<that operand>)`.
- `lower_value` clears the mark before lowering a node and `take()`s it after, and
  honours it only when it names **that node's own result operand**. An operand's
  own `lower_value` frame already consumed its mark, so what survives was set by
  this node's emitter, and the identity test rejects an *interior* block the
  lowering allocated but did not return.
- `register_pending_temp` frees a bare `String` only with that mark.

Why the builder and not `ValueResult`: the producers return a bare
`VirtualRegister`, and there are 333 `ValueResult` literals in the tree
(`rg -c 'ValueResult\s*\{'`). A struct field would be dropped by almost every
intermediate rebuild between the emitter and `lower_value`, so it would be
fail-closed **and inert**. The mark survives those rebuilds because it never
travels in the value.

The asymmetry is the entire safety argument, so keep it: **an unmarked producer
keeps leaking; nothing unmarked can ever be freed.** Freeing a rodata String is
SIGBUS (the free list is written into read-only memory) and freeing a view into
an argument or a container corrupts the free list, surfacing much later as
"Allocation failed". Traps found while opting producers in:

- `toString(String)` is the IDENTITY arm: it hands its argument through only when
  that argument is the statement's own pending temporary, and copies (marked fresh)
  otherwise. An owning store does not copy a call's result, so the old
  unconditional identity made `s = toString(s)` free the block it stored (bug-667).
- `typeName`, every constant fold, and `strings::upper/lower/caseFold/normalizeNfc`'s
  constant-fold early return load a rodata pointer. Not fresh — sound only because
  `static_string_value` recognizes each, so `value_needs_owning_copy` copies it at
  an owning store. A new rodata producer that predicate cannot see must copy
  instead: `toString(Boolean)` and `fs::pathDirName`'s `.`/`/` did not, and a
  binding freed rodata (SIGBUS, bug-667). Both now return a fresh marked block, as
  does the default empty `String` of a module-level `MUT` with no initializer.
- `strings::padLeft/padRight` with the default padChar allocate an INTERIOR
  one-byte pad String that is copied into the result and never returned. No
  result-shaped rule can reach it — that one is handed to the statement free
  explicitly with `register_fresh_string_temp`. The in-place arm (plan-146-D)
  builds the same `[len][bytes][NUL]` shape in a FRAME object instead: an arm may
  not allocate per statement, and every reader of a `String` only wants that shape
  at the pointer.
- plan-146: a `String` self-update (`s = f(s, …)`) writes into `s`'s OWN block, so
  it is sound only because a `MUT` binding never holds a block it does not own —
  the rule the two traps above exist to keep. It also means a bound block may be
  LARGER than `byteLength + 9`: the spare bytes are tracked beside the binding
  (`string_capacity_slots`, `$strcap$<global>`, or the owner's slot shared through
  the closure environment) and `emit_owned_value_drop` frees by
  `len + 9 + shadow`. A new producer or a new store path for a `String` must keep
  that pair in step — `mfb spec memory collections`, *Self-updates*.
- A **user/`.mfb`-bodied** function returning `String` needs the callee-side
  contract below — the mark is set by a producer's own lowering and cannot travel
  out of a callee.
- A **native runtime helper** (`os::hostName`, `fs::readText`, `io::readLine`, …)
  allocates its result with `_mfb_arena_alloc` and hands back the only pointer, but
  `emit_runtime_helper_call` set no mark, so only the `Bind` spelling owned it:
  `LET s AS String = os::arch()` was flat while `len(os::arch())` leaked 64 B per
  call, `os::hostName()` 129 B, `fs::tempDirectory()` 260 B (bug-576). It now marks
  its own result when `runtime_result_is_caller_owned` holds — the SAME gate the
  `Bind` path and bug-566's inline-`TRAP` path already ask, so the licence is not a
  new one. The exclusion it turns on is the RAW `thread.*` block: `x19` is per-thread,
  the pointer `thread::waitFor`'s helper hands back is the WORKER's block, and freeing
  it from this thread writes this thread's free list into another thread's heap. The
  five reads `emit_runtime_helper_call` copies at the call site (`waitFor`, `read`,
  `receive`, `acceptResource`, `readResource` —
  `runtime_call_result_is_copied_at_call_site`) are the exception: the value they
  yield is that copy, fresh in THIS arena, so it is marked and owned like any other
  fresh result — treating the copy as runtime-managed left it with no owner at all
  (bug-622). The catalog-wide audit
  is `every_block_returning_runtime_helper_is_classified` /
  `every_string_returning_runtime_helper_is_marked_fresh` in `codegen::registry`.
- **A producer that JOINS two allocating paths must mark at the join.**
  `collections::getOr` on a `String` element materializes the found element
  (marked) and, on the miss path, copies the caller's default with
  `emit_copy_owned_string` — whose own materializer overwrote the mark with the
  COPY's register, not the joined `result`. The identity test rejected it and every
  unbound `getOr` leaked 64 B per call (bug-592); `get` was flat only because its
  miss path raises. `mark_fresh_element_result` now marks `result` after the join
  label in `lower_list_get_common`, `lower_map_get` and `lower_map_get_or` (both
  the hash and the scan arm each). This realizes §14.6's "Reads produce owned
  values, not aliases into the buffer" for an unbound read, and it only ADDS a free.
  The alias side stays closed: the plan-86 E `borrow_get_result` alias is only
  taken for a non-`String` element, and `register_pending_temp` early-returns while
  that flag is set. The member census is
  `every_collections_member_returning_an_element_has_an_ownership_verdict`.

## A `.mfb` callee's `String`: assume-guarantee, not a per-site classification

bug-536 shape B-2. `function_returns_fresh_string(f)` is the callee half of the
same contract `function_returns_param_borrow` states for the opposite answer, and
the two are disjoint by construction (the fresh predicate checks the borrow one
first and loses). It admits a function whose declared return is a bare `String`,
that has at least one value return, and that is not a param-borrow function.

**A callback-referenced function is NOT excluded, and must not be** (bug-562,
`1bba27392`). It was, when B-2 landed, purely to keep callback lowering
byte-identical for one change — and that exclusion was the live half of a SIGSEGV:
`collections::transform(xs, identish)` with `FUNC identish(s AS String) AS String
/ RETURN toString(s)` was `[exit 139]`, because `toString`'s `String` arm is the
identity and handed the HOF back the very block `free_collection_loop_item` was
about to free. K1 excludes callbacks to FORCE a copy; excluding them *here*
removed the copy obligation instead. Admitting the set makes the callee satisfy
the `FunctionRef` ABI's ownership of the return value rather than weakening it.
Do not re-add the arm — `tests/rt-behavior/collections/callback-string-return-identity-rt`
and `tests/codegen/codegen_string_return_freshness.rs::being_used_as_a_callback_never_removes_the_return_copy`
are the guards.

**The guarantee is delivered, not observed.** `lower_returned_value` already
makes three of the four return shapes fresh — a move-elided owned local moves its
block, an aliasing source or static string is `copy_flat_block`ed, a claimed
pending temp is a marked-fresh producer's own allocation. Only the fourth
(fall-through, nothing claimed) is unprovable, and there the callee inserts one
`copy_flat_block`. So the caller needs no per-return-site analysis and no seed set
of "fresh" native targets — the audited call-target allowlist bug-536 rejected as
design 2. It also needs no fixpoint: `RETURN <call to another such function>` is
fresh *by this same guarantee*, and mutual recursion bottoms out at a return that
is provably fresh or copied. Measured on the whole builtin corpus: the copy fires
**zero** times (`artifact-gate all` adds no `_mfb_arena_alloc` anywhere), because
every shipped `.mfb` body already returns one of the three provable shapes.

Both sides key off the one predicate, exactly as plan-86 K1 requires — a
disagreement is a leak one way and a double free of the caller's live `String`
the other. The contract being realized is `mfb spec language
memory-semantics` §14.3.1: *"copies are independent, returns never point into a
shorter-lived frame or arena"*.

Three traps this uncovered, each a pre-existing defect that only stops being
invisible once a caller is licensed to free:

- **An identity lowering breaks the pending-temp chain.** `toString`'s `String`
  arm returns its own argument's block, but spills and reloads it, so the block
  leaves under a NEW operand — and the operand *is* the `PendingTemp` identity
  token `claim_pending_temp` matches. The owning binding's claim missed, the
  statement-scope free ran anyway, and the binding was left holding freed memory:
  `LET a AS String = toString("x" & toString(i))` printed the wrong text and then
  SIGSEGVed. `retarget_pending_temp` moves the token forward and emits nothing —
  the free still reads the same slot. **Any lowering that returns its argument's
  block under a different operand owes the same call.**
- **A constant-folded `String` local has no block to move.** `MUT out AS String =
  "abc" … RETURN out` copies the literal into the arena at the bind, but every
  *read* of `out` constant-folds back to `adrp _mfb_str_N`, so `plan_returned_move`
  handed the caller a READ-ONLY pointer and orphaned the arena copy. Leak before;
  immediate SIGBUS the moment the caller frees it. `plan_returned_move` now
  declines on `static_string_value(value).is_some()`, which routes the return
  through the existing `copy_flat_block`.
- **`RETURN "literal"` was never the rodata hazard the bug report assumed.**
  `static_string_value` classifies it as needing an owning copy, so the callee has
  always returned a fresh block — proven by the fact that it *leaked* 64 B per call
  (25 MB at 400k, 50 MB at 800k), which a rodata pointer cannot do.

Still leaking after B-2, and unchanged by it — measure before attributing:
`s = s & ch` on a `MUT String` (~190 B per iteration, the in-place self-append
path; the assignment does NOT free the old block, unlike `s = <call>`). **That
one is now fixed (bug-560).**

**The `TRAP` row here was wrong twice and is now closed; do not re-derive it.**
It read "a `Result OF T` bound through `TRAP` (128 B per call for `Integer`,
type-independent — the `$trap_resN` binding gets no scope-drop free)". For a
FLAT `T` the `$trap_resN` binding always DID get a scope-drop free (`Result OF T`
is then a freeable flat value). **For a non-flat `T` it did not** — a resource
(`RES f = fs::open(..) TRAP`, `tcp::connect`, `tls::connect`) or a collection of a
recursive type (and, until plan-132 flattened it, `List OF net::Address`) fails `type_is_memcpy_copyable`,
so `is_freeable_flat_value` registered nothing and every failing iteration
orphaned the wrapper with the trapped `Error` inlined in it: ~1 KB per call, flat
in the argument, sized by the error message (bug-593, fixed by a wrapper-only
drop, `ResultWrapperDrop`). What leaked for a flat `T` was, in order:

* the block the PRODUCER returned, which `emit_build_result_inline` copies into
  the `Result` and nothing then owned — bug-561, fixed;
* the trapped `Error` block(s) on the error branch, including the one the raiser
  had PARKED for the catcher to adopt — bug-565, fixed;
* the `Result` WRAPPER itself, deep-copied and abandoned whenever the callee's
  body was `RETURN <parameter>`, because `lower_value_owned` asked
  `call_returns_param_borrow` — a question about the callee's success value —
  about a wrapper this frame had just allocated. That is the "128 B per call for
  `Integer`" row, and it is **not** type-independent: the discriminator is the
  callee's `RETURN` shape, not the payload type. bug-568, fixed.

Also do not re-attribute `csv::parse`'s "residual 112 MB per repeat call" to any
of these: re-measured over 1.26 MB of empty fields at 1/2/4/16 calls it is a flat
382.8 MB peak both before and after, so that number needs its own input recorded
before anyone tracks it again.

Still open on this path: an error raised by an inline builtin's own domain check
orphans the `ErrorLoc` `_mfb_make_error_result` built, on the RAISE side
(bug-573).

## Producer-side `Operand::imm` is an allocation trap

Replacing `.field("imm"/"offset", &n.to_string())` (builds `Operand::Raw`) with a typed `Operand::imm(n)` at the PRODUCER is not automatically an allocation win, and is often a net LOSS. The trap: `Operand::rendered()` (operand.rs) returns `Cow::Borrowed` for `Raw`/`Phys` (0 alloc) but `Cow::Owned(render())` for `Imm`/`VReg` — so `Imm::rendered()` allocates a fresh `String` every call.

`Raw` costs 2 allocs at construction (`to_string()` + the `Box<str>`) then renders for free; `Imm` costs 0 at construction then 1 alloc per `.rendered()`. So `Imm` only wins when the field is rendered ≤1 time downstream.

The `imm`/`offset` fields of spill/reload and stack-access instructions are the worst case: `finalize_frame` (codegen_utils.rs) `rendered()`s them multiple times (offset resolution passes) and then overwrites the field with `Operand::imm(resolved_offset)` anyway — so the producer's value only ever serves transient reads. Making it `Imm` there just turns cheap borrows into repeated allocations.

Measured: converting all ~20 producer sites in `abi.rs` + x86/riscv `regmodel` raised `total_allocs` on `mfb test tests/acceptance` by +7.5M (328.5M → 335.9M), deterministic. Reverting restored 328.5M.

A genuine win requires the READ side to consume the typed `Imm` directly (match `Operand::Imm(n)` via `operand()`) instead of `rendered().parse::<usize>()` — a read-side change, not a producer swap. See the note on CodeInstruction operand typing / regalloc perf (allocation-bound acceptance compile).

## CodeInstruction operand typing & regalloc perf (registers store as Raw)

`CodeInstruction.fields` is `Vec<(&'static str, Operand)>` (`Operand` = `VReg{class,id}` | `Imm(i64)` | `Raw(Box<str>)`, `src/target/shared/code/operand.rs`). `MirInstruction.fields` stays `String`-valued — the `select`/`lower_to_mir` boundary converts via `mir_fields_from_code` / `code_fields_from_mir`. `get()` renders (`Option<String>`); `operand()` returns `&Operand`; `field()` takes `impl Into<Operand>` (`&str`/`&String`/`String`/`&&str` → `Raw`). `Operand: Display + PartialEq<str>` so string-shaped readers keep working; hot reads use `rendered()` (Cow, borrows a `Raw`).

Minted registers are stored typed (`VReg{class,id}`, from `VirtualRegister`), ABI roles as `Abi{…}`, and role tokens / physical names as `Raw` of their static spelling — but only ever produced from an `abi::Reg` (bug-721, see "Registers are typed values, never text"). A register-role field never receives arbitrary text: `CodeInstruction::field` panics on it. Immediates ARE typed `Imm` at the `finalize_frame` offset rewrite.

The compile is ALLOCATION-BOUND — measured on the real workload (`mfb test tests/acceptance`, 4071 lines, macOS aarch64). Release acceptance 58s, debug 284s, of which codegen+link is 97–99% (front-end ~2s, runtime ~1s — both noise). A counting `GlobalAlloc` shows 808,808,429 heap allocations / 37 GiB churn for that one compile; `sample` puts 74% of release self-time in malloc/free/memmove. It splits by substage (env-gated timers in `macos_aarch64/mod.rs` write_executable): code_emit `code::lower_module` 67% / 566M allocs, encode 23% / 215M allocs, everything else <3%. The `plan+regalloc` LABEL is only 58ms — misleading: `regalloc::allocate` actually runs INSIDE code_emit (called from `builder_registers.rs` + `codegen_utils.rs`), and its hot subtree is `linear_scan::run`→`Vec::clone`→`Box<str>::clone`→malloc. Root cause = the per-operand `Box<str>` (registers stored as `Raw`): production (`allocate_*`/`temporary_vreg`→String, 1825 sites), regalloc cloning it per instruction, and encode's `REG_ARRAY.position` string scans.

In DEBUG the allocator is only 19% (81% is mfb's own unoptimized code) but the top self-costs are the SAME string work — `eq`, `position`, render — so the fix (type registers as inline `{class,u32}`, not `Box<str>`) helps both. An earlier "distributed cost / micro-opts suffice" reading came from profiling ONE 860k-instr regex fn (unrepresentative: acceptance is 841 fns, one 4.99M-instr fn = 51% of 9.79M total instrs); its `%`-fast-reject + `U32Hasher` + sweep were real and byte-identical but netted ~4% because they shave the 26% compute, never the 74% allocation. Type the registers — do NOT re-try analysis micro-opts. The `U32Hasher` swap is byte-identical only because every order-dependent iteration is sorted first.

## A String register spelling erases typed ABI tokens

A convention ABI token (`Operand::Abi`, e.g. `%argMFB0`) is realized directly by each backend's typed `Operand::Abi` handler (`realize_abi_positional` on AArch64/RISC-V, `realize_abi_operand` on x86). But ANY codegen path that stores or renders a register operand as a `String` silently downgrades it to `Operand::Raw`, and a Raw convention token needs a string realizer to become a physical register.

The three erasure sites (all fixed so the string realizers `realize_convention_token`/`map_convention_token` could be deleted):
1. `ValueResult`/`CodeParam`/`PendingTemp.location` were `String` — a parameter's location (`argument_register(i)` = `%argMFB0`) emitted via `move_register(dst, &loc)` as a Raw token. Typed to `Operand`.
2. riscv64 `expand_fused` (fused compare/overflow) read setter operands via `.render()`. Preserve the `Operand`.
3. riscv64 `addr_of` (auipc/addi) rendered its `dst`. Preserve the `Operand` (AArch64's addr_of already used `&dst` typed — that's why the leak was riscv-only).
4. riscv64 BARE compare (flag emulation: `cmp`/`cmp_imm` whose branch is not adjacent → `mov gp, lhs` + the rhs spill) read its operands with `field_value` (`.render()`), found only when a hand-written helper left `cmp_imm %retMFB0, 0` for a later branch (`emit_stdin_next_byte`, in the mouse pump) — every `linux-riscv64` build of a mouse+stdin program failed (bug-738). Fixed with `field_operand`. Any selector arm that re-emits a register it read is a candidate; `field_value`/`f()` are for immediates, labels and conditions only.

A cheap sweep for this class on riscv64: the `-ncode --target linux-riscv64` plan is post-selection, so a leaked token shows there as a literal `%…` operand (a realized one reads `aN`). `grep -oE '"(src|dst|lhs|rhs|base)": "%[A-Za-z]+[0-9]*"'` over a corpus of rv64 `.ncode` dumps found bug-738's single site across 877 fixture/example projects.

Why it's dangerous: the leak is INVISIBLE to the `.ncode` golden — a `Raw` `%argMFB0` and a typed `Operand::Abi{...}` render to the identical string, so the neutral dump is byte-identical either way. It only surfaces at the machine-code encoder (`unknown register '%argMFB0'`) or as a `.ncodesum` (machine-byte) diff. So after any ABI-token/codegen change: run the FULL artifact-gate (it caught the riscv64 addr_of leak as a `.ncodesum` diff that the `.ncode` check missed), not just cargo test — and remember cargo test's `cli::build` only exercises the HOST arch, so a riscv-only leak passes cargo test.

## FOR-loop desugar creates synthetic locals

The IR lowers a source `FOR i = 0 TO <bound> [BY <step>]` into synthetic locals, NOT into a loop that names `i`/`bound`/`step` directly. Confirmed by `-nir`:

```
{ "op": "bind", "name": "$for_end1",  "value": <bound expr, e.g. n - 2> }
{ "op": "bind", "name": "$for_step2", "value": <step expr, e.g. const 1> }
{ "op": "for", "name": "$for_iter0",
  "start": const 0,
  "end":   { "kind": "local", "name": "$for_end1" },
  "step":  { "kind": "local", "name": "$for_step2" },
  "body":  [ { "op": "bind", "name": "i", "value": { "kind": "local", "name": "$for_iter0" } },  // <-- the user var is an ALIAS
             ... uses `i` ... ] }
```

So `lower_numeric_for` receives `name = $for_iter0` (not `i`), and `end`/`step` as `Local($for_endN)`/`Local($for_stepN)` (not the `n-k`/`1` exprs). The user's `i` is a separate `LET i = $for_iter0` alias, and the body indexes with `i`.

Consequences for any FOR-loop dataflow pass (a bounds-check elision hit all three):
1. Resolve the bound/step through the synthetic binds (track `$for_end*`/`$for_step*` bind values) before pattern-matching `end == len(L) - k` / `step == 1`.
2. The induction var is `$for_iterN`, not the source name. A fact recorded on `$for_iter0` will NOT match the body's `get(L, i)` — the body uses the alias `i`.
3. Propagate the fact through the `LET i = $for_iterN` alias (in the Bind handler, when `Bind{i, Local(src)}` and `src` carries the fact, copy it to `i`). Clear it on any rebind/assign of `i` so a later reuse of the name can't inherit a stale fact.
4. **A fact established OUTSIDE a loop is re-used on every back edge of that loop (bug-495).** Lowering is one linear pass, so "clear the fact when `L` is reassigned" runs only when the reassignment is *lowered* — which, for `FOR r … / FOR i = 0 TO n-1 … NEXT / xs = [99] / NEXT`, is AFTER the inner `FOR` has already been emitted unchecked. At run time the outer back edge re-enters the inner loop with `n` stale and `xs` shorter: a heap OOB read from a 15-line program. The body-only no-reassign proof cannot see this; `lower_loop_body` pushes every loop body's `collect_reassigned_locals` set on `enclosing_loop_reassigned`, and a `LET n = len(L)` fact carries the stack depth it was recorded at, so the recognizer declines whenever a loop entered *after* the fact reassigns `L`/`n` anywhere in its body. A loop that *contains* the `LET` re-runs it each iteration and is exempt (index `< depth`), so the plan-86-G `listchurn` shape and a nested loop that leaves `L`/`n` alone still elide. Only the direct `FOR i = 0 TO len(L)-k` bound is depth-free (re-evaluated at every entry). Negative fixture: `tests/rt-error/collections/bounds_elim_backedge_rt`; controls: `tests/rt_bounds_elim_backedge.rs`.

Register/label churn note when adding such a pass: allocating a `temporary_vreg` renumbers `next_vreg` and churns EVERY golden (see the vreg-alloc-order note); adding a `self.label()` only renames labels and does NOT churn `.ncode` bytes (labels resolve to offsets) — so reuse existing free scratch registers, but new labels are fine. Keeping a register allocated-but-unused (e.g. `count` when the bounds check is elided) preserves the numbering, so the diff is only the removed compare/branch instructions.

## Monomorph fan-out: DFS front-loads depth

Monomorphization bounded instantiation DEPTH (`MAX_TEMPLATE_INSTANTIATION_DEPTH=256`) but not BREADTH. A generic recursing through ≥2 type-widening self-calls (`recurse<T>` → `recurse<List OF T>` + `recurse<Set OF T>`) fans into an exponential tree of distinct `name<args>` keys the depth cap never collapses; the per-leaf cap returned `None` without halting enumeration → never terminates.

Non-obvious mechanics:

- DFS front-loads depth. Lowering is depth-first, so the first path descends straight to depth 256 (≈256 instantiations) and trips `TYPE_INSTANTIATION_TOO_DEEP` before a several-thousand total budget is ever reached. So for any self-recursive fan-out the DEPTH cap fires first; a pure total budget alone would still emit a handful of depth diagnostics per sibling leaf. The real fix was halt-on-first-limit: latch `instantiation_limit_reached` the moment either limit trips so the rest of the (exponential) tree is pruned → single diagnostic, prompt exit.
- The total budget (`MAX_TOTAL_INSTANTIATIONS=4096`) only fires for bounded-depth WIDE programs (a finite fan-out chain `f1→…→fN` deep <256 but wide), never for the classic deep self-recursion.
- Two widenings must be non-collapsing to fan out. `List` + `List OF List` COLLAPSE (paths converge on nesting depth → memoized to ~hundreds). `List` + `Set`, or two distinct user wrappers `L`/`R`, do NOT commute → true 2^k tree.
- Reaching a several-thousand budget is inherently ~seconds (each deepening instantiation does O(type-size) string work), so a budget-tripping end-to-end fixture is too slow for CI — test the counter with a white-box unit test (`charge_instantiation` in a loop) instead; keep the committed fixture on the fast depth-halt path.

Rule: `2-203-0135 TYPE_INSTANTIATION_BUDGET_EXCEEDED`. Threat model is DoS on an untrusted `.mfb`/build file the victim compiles.

## A rename fix can leak a mangled name into a diagnostic

Sweeping a previously-skipped reference through the file-PRIVATE `rename` map (`src/ast/scope_privates.rs`) is only half the fix when a downstream diagnostic interpolates that name. Before the fix, `g.state = v` on a PRIVATE `g` left `StateAssign.resource` bare, so the resolver reported a bogus `SYMBOL_UNKNOWN_IDENTIFIER` on `g`. After sweeping `resource`, the name reaches the checker mangled (`#<hash>$g`), and the checker's `TYPE_UNKNOWN_VALUE` arm (today `ir::shape`'s `check_initializer_known`) interpolated it raw — so the "fix" would have leaked the untypeable internal spelling into the user-facing message (arguably worse than the original wrong diagnostic).

Why: `mangle_private` produces `#<hash>$name`; user-facing diagnostics must never show the sigil form. `crate::internal_name::display_name(name)` demangles `#<hash>$name` → `name` (and `#pkg_helper` → `__pkg_helper`) and is a no-op on non-internal names.

How to apply: when a diagnostic names a symbol that could be a mangled PRIVATE/internal name, wrap it in `internal_name::display_name(...)`. At the time of the fix, `display_name` was only used in `monomorph/lower.rs` (now `monomorph/lower/`) — most checker/resolver messages interpolate names raw and are latent leaks the moment a mangled name can reach them. Verify with a full-pipeline `tests/syntax/*` fixture (golden `build.log`), not `check_src`, since the checker-only testutil does NOT run `scope_privates`.

## Recursion over a LOCAL union lowers; over an IMPORTED union it does not

The "walk trees with an explicit work-stack, never a recursive function over the union" rule is NARROWER than it sounds: it applies to a package that imports a union and recurses over it. A recursive `FUNC` over a union defined in the same package lowers to native and runs correctly.

Verified (macos-aarch64, target/release/mfb): a package `rec` defining `UNION Tree { Leaf, Branch }` with `EXPORT FUNC sumTree(t AS Tree) AS Integer` that recurses (`FOR EACH k IN b.kids: total = total + sumTree(k)`) builds as a package, and an app importing `rec` and calling `rec::sumTree` builds AND runs (prints the correct sum). The recursion is internal to `rec`; the consumer never recurses.

Consequence for the browser example: a DOM-transform pass (e.g. style resolution filling `ElementNode.style`) that lives inside `dom` may recurse over `Node` directly — no manual stack needed. Only `display`/`fetch`/`app` (which import `dom::Node`) must stay iterative.

## The inline-TRAP region is built in `ir::lower`, NOT in codegen

An inline `TRAP` has no backend op: `ir::lower::lower_inline_trap` desugars it into
`Bind $trap_resN` / `If ResultIsOk` checks. Anything that must be *covered* by the
handler therefore has to be lifted there — codegen has no notion of "the ops of this
trap region". Two kinds of node are lifted, and they use different wrappers:

* a fallible **call** becomes `IrValue::CallResult` (bug-457);
* a raising **operator** becomes `IrValue::Checked { type_, value }` (bug-471) —
  "evaluate `value` with its domain-error exits captured, yielding `Result OF type_`".

`Checked` works because `emit_error_register_return` already consults
`raw_result_capture` (the per-value redirect `lower_inline_conversion_raw` /
`lower_inline_builtin_raw` set around ONE builtin); `lower_checked_value` just sets it
around an arbitrary value instead. Three traps around it:

* **A `Checked` operand must be call-free.** A callee's error return does not pass
  through `emit_error_register_return` in *this* frame, so it would auto-propagate
  straight past the capture. The desugar lifts every call out first, and
  `ir::verify::check_checked_has_no_call` rejects the shape on the decoded-package path.
* **`Checked` is the observation boundary for a `Float`.** plan-17 moved `+`/`-`/`*`/`/`'s
  finiteness check from the operator to wherever the value is first consumed. Once
  lifted, the operator feeds a `ResultValue` — not an arithmetic node — so nothing
  downstream observes it: `lower_checked_value` must call `observe_float` INSIDE the
  capture or an overflow to infinity is delivered as a finite-looking `Ok`.
* **A negative literal is `Unary(-, Const)`, not a computed negation.** It is by far the
  commonest operator inside a trapped expression (`f(-1) TRAP`), and lifting it costs a
  whole `Result` materialization to check a negation that provably succeeds — it was the
  ONLY thing that showed up in all 8 `.ir` golden diffs when bug-471 first landed without
  the carve-out. `fallible::is_total_literal_negation` exempts it, excluding `Byte`
  (whose negation raises `ErrUnderflow` for any non-zero operand). The i64::MIN spelling
  is safe because lowering folds `-9223372036854775808` to a single `Const`.

**The desugar's delivery bypasses the ordinary value coercions.** `lower_inline_trap`
stages the trapped expression in a `$trap_valN` temp typed with the **producer's** type,
then hands it to the target as a bare `IrValue::Local(slot)` — while every other
bind/assign path runs its value through `wrap_union_value` first. So a union-typed target
initialized from a variant-typed fallible producer got no `UnionWrap` and held an untagged
variant: `MATCH` on it read a tag that was never written and fell through EVERY case, with
no diagnostic and a clean exit — the block silently skipped; in assignment position the
same bind clobbered a previously-valid union value. Data unions and resource unions alike.
Anything added to that delivery has to apply the coercions the ordinary path does
(`wrap_trap_slot_value` is where they go). A `StateAssign` target can never need one: a
STATE type must be copyable and defaultable (`TYPE_STATE_INVALID` 2-203-0085), which
rejects a union outright.

The scan and the rewrite (`scan_trap_call` / `rewrite_trap_call`) must agree, node for
node, on which nodes are indexed — a position means `fallible[position]` to one and
"lift or leave" to the other. Both ask the single `trap_hoist_kind` predicate; a
`debug_assert_eq!` pins the agreement, so CI (which runs DEBUG) is where a desync
surfaces.

**A `$trap_resN` temp is usually not a heap `Result` (bug-778).** When its every use
is `ResultIsOk`/`ResultValue`/`ResultError` of the local, with the two value readers
at most once each and as the whole value of a `Bind`/`Assign`
(`function_lowering/trap_analysis.rs:unboxed_trap_result_candidates`, checked on the final NIR),
codegen keeps it in frame slots (`error/result/unboxed_trap.rs`): the producer fills
them instead of calling `emit_build_result_inline`, and the readers MOVE a block out
(null the slot) rather than copy. Three things follow. A desugar change that adds a
read in any other position silently falls back to the heap form — a cost, not a
miscompile — so re-measure `rt_inline_trap_success_alloc` after touching
`lower_inline_trap`. A new `CallResult`/`Checked` producer must end in
`finish_unboxed_trap_result` when `unboxed_trap_active` is set, or the bind fails the
build with an internal error. And the delivery slots `$trap_valN`/`$trap_errN` get no
default block and their one read moves (`trap_delivery_moves`): both rest on §8 rule
12 (every handler path `RECOVER`s or diverges), so a desugar that could read a slot
before assigning it must drop the `is_inline_trap_delivery_slot` elision.

## TRAP inside a MATCH CASE mis-types its temp as Unknown

A trap-bound producer written directly inside a `MATCH CASE` body — `MUT x AS T = <call> TRAP(e) … RECOVER … END TRAP` inside `CASE Variant(v)` — passes `-ast -ir` but fails native codegen with:

    error: native plan has no storage class for type 'Unknown'

The `TRAP` desugars to a temp local (`bind x = local $trap_valN`); inside a MATCH-CASE scope that temp's type isn't registered, so the code layer reads it as `Unknown`. The SAME `<call> TRAP … RECOVER []` works fine at a function's top level (e.g. `net`/`tls` exchange loops use it).

Workaround: factor the trap-bound read out of the MATCH into a top-level helper (one per variant) that the CASE only calls — no `TRAP` directly in the CASE. This is cleaner anyway and sidesteps the bug. The underlying codegen bug (register the MATCH-CASE-scoped trap temp's type) is unfixed; repro = the pattern above.

## Regex parser depth cap must be lower than the matcher's

The mfbasic regex/json engines have independent stack-overflow guards, and they need DIFFERENT limits — do not reuse one for the other.

- The regex matcher no longer has one (bug-510): `__regex_run` is an explicit-stack backtracker, so a group repetition costs heap, not native frames. Its bounds are the step budgets and `__REGEX_PENDING_LIMIT`. Since plan-134-I everything it holds is an integer: `__regex_flatten` turns the parse tree into op tables once per compile, a continuation is an index into a table of five-integer frames (append-only while one start position runs; bug-773 resets it, and the other tables, per start instead of rebuilding them), and a choice point is eight integers plus a capture snapshot in tables that a pop shrinks by lowering a counter. The bug-510 version held pattern subtrees and continuation chains by value; once plan-134 made recursive values really copied and freed, `rt_regex_bounds`' findAll program went from 1.08 s to 30.57 s. (bug-510's first version kept choice points in a growable `List OF` with side tables of recursive records and died of bug-538; tables of integers cannot alias an element.) Before bug-510 it was CPS recursion guarded by `__REGEX_DEPTH_LIMIT = 600` (~10 frames of ~300 stack slots per group repetition), which made `^(ab)*$` fail on a 200-character input; a "charge by input position" accounting would have been unsound because a frame is a frame whether or not it consumed a character.
- The parser (`__regex_parseAlt → parseConcat → parseParen → parseAlt`) recurses 3 native frames per group-nesting level. Measured on the produced executable (macOS-aarch64): `(`×N compiles cleanly for N≤300 but SIGSEGVs (exit 139) for N≥400 — the crash threshold is ~350 nesting levels ≈ ~1050 frames.

So a depth-600 check in the parser would NEVER fire before the ~350-level crash. Reusing the matcher's then-`__REGEX_DEPTH_LIMIT` was wrong. The fix added a parser-specific `__REGEX_PARSE_DEPTH_LIMIT = 200` (same ~600-frame budget ÷ 3 frames/level). Verified at the boundary: N=200 balanced groups compile, N=201 fails cleanly, N=800/2000 fail cleanly — no crash at any depth.

General rule: when capping recursion depth to prevent an uncatchable native SIGSEGV, calibrate the limit to native FRAMES consumed, not to the logical construct — count how many native frames one unit of the recursion cycle actually costs, and set the limit against the measured crash threshold of the produced binary.

Regeneration note: a change to a builtin `*_package.mfb` also shifts `tests/byte-identity/<pkg>`'s per-target `.ncodesum` (sha256 of the `.ncode` dump). Those are regenerated ONLY by the artifact-gate path — `mfb build -ncode -target <t>` then `shasum -a 256 | cut -d' ' -f1` into the golden, once per target (macos-aarch64 host needs no `-target`). `scripts/test-accept.sh`/`sync-goldens.sh` NEVER touch `.ncodesum` (it is not in `ARTIFACT_NATIVE_KINDS`); `artifact-gate.sh` only DIFFs, it has no accept mode. Verify the `.ir` delta by normalizing BOTH `"line": N` and the `ErrorLoc` embedded source-line integer constants before diffing — a 13-line insertion otherwise looks like ~18k changed lines (every embedded source line renumbers).

## Arena free-list goes quadratic on mixed-size transient churn

The runtime arena's free list degrades quadratically under mixed-size transient churn, and the degradation is process-global and cumulative — a fresh loop starts fast, each subsequent repeat/call gets dramatically slower until it hangs.

Triggers (short-lived temporaries of several distinct sizes, alloc+free each iteration):
- `strings::graphemes` / `graphemesCount` / `graphemeAt` / `toBytes` / `normalizeNfc` in one loop. (graphemesCount/graphemeAt are also inherently ~230µs/call.)
- `collections::sort` and `collections::window` over String lists (many String copies). `chunks`/`distinct`/`zip`/`take`/`drop`/`mid` over String lists stay fine at the same counts.

Not triggered by: uniform single-size allocation loops. `graphemes` alone = 23ms/20000, `toBytes` alone = 11ms/20000, `normalizeNfc` alone = 147ms/20000 — all linear. A 1M-append Integer/String list churn does NOT degrade a later grapheme loop. It's the mix of sizes freed repeatedly that fragments the free list.

Measured blow-ups: benchmark `liststr reshape` at base=1000/k=50 = 458 s; `string unicode` at 20000 iters = ~19 min (98% CPU, real compute). Same loop at base=40/k=3 or unicode inner=10 is flat (2ms) across 10 runs.

Repro shape: `FOR r ... FOR i=0..N { g=graphemes(u); ...=toBytes(u); ...=normalizeNfc(u) }` — times per run climb 21→146→409→833→…→16818ms as cumulative allocations grow.

Likely a residual path not covered by the earlier mixed-churn fix (arena-allocator-quadratic-mixed-churn) / large-block bins. The benchmark works around it by keeping those two rows at coverage-only counts. A real fix belongs in the arena allocator (src/), not the benchmark.

Re-measured for bug-690 (2026-09-25, macos-aarch64, release): that repro shape at 8 × 20,000 iterations (`graphemes` + `toBytes` + `normalizeNfc` of one 52-byte string) ran flat at ~76 ms per repeat both before and after the large-bin change, and the benchmark `arena` group (`transient`/`mixed`/`growshrink`) was unchanged. The large-bin rework did not make this entry worse; whether it still reproduces at the sizes above was not re-measured.

## The region allocator's invariants (plan-183)

Each arena owns one slice of the startup reservation and three regions in it (`./mfb spec memory arenas`). What has to keep holding:

- **No allocator metadata in free memory.** Small-page bitmaps live in side descriptors, medium/huge runs in the node pool and the tag array. Every free zeroes the whole chunk; committed-but-unused memory is the OS's zero pages. The `MFB_ARENA_CHECK_ZERO` `--debug` switch checks every chunk handed out — run `tests/runtime/rt_arena_regions.rs`' stress with it after touching the allocator.
- **Tags are exact only because every medium/huge chunk and run exceeds 2 KiB.** A tag record covers one 2 KiB block, so at most one thing starts and one free run ends in a block. A split remainder below `MEDIUM_MIN_RUN` (2064) / one huge page stays in the chunk, and the chunk's true size is in its start tag, not in the size `arena_free` is passed. Introduce a smaller medium run and merges silently pick the wrong neighbour.
- **Merges never cross a region's bounds** (huge `[spanBase, hugeFront)` growing up, medium `[mediumFront, sliceTop)` growing down — plan-183-D flipped them so the newest huge chunk can grow in place at its frontier); the gap between the frontiers has no tags.
- **The scalar block is past rv64's 12-bit immediate.** Every helper computes `state + ARENA_ALLOC_SCALARS_OFFSET` into a vreg once (`layout::emit_scalars`) and addresses the words off it.
- **Commits are granule-aligned and never overlap.** Each committed range is tracked by a frontier word rounded to its step (data 4 MiB, side structures 64 KiB); `emit_ensure_up`/`_down` cap at the other region's committed edge and skip a zero-length commit, because the cap counts every commit.
- **Never unmap inside the reservation** — a hole lets an unrelated `mmap` land there and the next commit `mprotect`s someone else's memory. `arena_destroy` decommits the whole slice instead.
- **`live_bytes` counts the normalized request on both sides.** The huge path rounds to 16 KiB for the helper only; counting the rounded size on alloc and the request on free drifted `live_bytes` (caught by the stress test's `live_bytes 0`).

**Timing a microbenchmark row across an allocator change is layout-sensitive.** In bug-690 `list (Fixed) mid` measured +20% while `take` — the same 4,048-byte alloc/free pair, the same path counters — was unchanged; an 8-byte padding of the arena state moved it by 4%. Compare whole-run totals and path counters (`--debug` `hit_*`, `grows`, `commits`) before attributing a single row's shift to the allocator.


## A type argument is a `ParameterType`, and the ratchet gate has known edges

Since plan-111 an emitter takes `&ParameterType`, never a rendered spelling, and
`tests/guards/no_type_strings.rs` enforces it with per-`(class, directory)` budgets that
only ever shrink. Two things about that gate are worth knowing before trusting a
zero:

**1. It had three blind spots, fixed in plan-111-D; assume there are more.**
The scanners are text heuristics, and each miss hid live sites for three whole
letters:

* `spelling_match_arms` required the arm to *begin* with a quoted spelling, so a
  **tuple arm** — `("sin", "Float") => FloatKernel::Sin` — was invisible. It now
  scans the whole arm pattern, stopping at ` if ` (a guard decides by
  *comparing*, which is class 4's needle, not class 3's).
* `spelling_compares` matched `== "Integer"` but not the **wrapped** form
  `== Some("Integer")`.
* `TYPE_PARAM_NAMES` was hand-seeded and missed ten `*type*: &str` parameter
  names (`record_type`, `result_type`, `stride_type`, `block_type`, …).

Those three fixes surfaced **59 sites** and a new `optimizer` bucket. If you add
a needle class or a spelling, re-run the census rather than assuming the budget
table is the population.

**Measure with the gate, not with `rg`:**

```
cargo test --test no_type_strings census_by_file -- --ignored --nocapture
MFB_CENSUS_DETAIL=<path-substring>   # adds every offending line
```

`rg` counts inline `#[cfg(test)]` modules and over-reports (one plan's census
read 84 where the production population was 21). The gate's `test_free_lines`
stripper does not.

**2. Convert a producer and its consumers together.** A type that is *written*
as a spelling and *read* as one is a single site, however far apart the two ends
are. `target/shared/abi.rs`'s `move_immediate(type_: &str)` writes the NIR
`mov_imm` operand-class attribute; `optimizer/opt2/checks.rs` reads it back
with `instruction.get("type") == Some("Integer")`. Converting
either end alone leaves the other matching a spelling that is no longer written
the same way. (The constant lattices — `constant_folding`, `branches`, `sccp`,
`lvn`, `gvn`, `plans::{bits,ranges}`, `divconst`, `logimm`, `cbranch` — do NOT
read it: an immediate enters them by its bit pattern through the one decoder
`arch::encode_operand::immediate_bits`, whatever its class, because every
`mov_imm` writes a general-purpose register (bug-1301). A new row that reads an
immediate's value uses that decoder, never its own parse or a class gate.)
A fold row that runs where no DCE follows (Level 1: `constant_folding`, `branches`) hands what it
folded to `opt2::stranded::remove`, which deletes the compare and feeders the fold made dead
(bug-2011); a new Level-1 fold row does the same, or the fold can make the code larger.

**3. At a boundary with a not-yet-converted cluster, render ONCE and say so.**
The codegen `&str`-type plane is one connected graph, and plan-111's letters cut
across it. When a converted function calls a still-untyped helper
(`list_entry_stride`, `emit_inlined_block_size_from_ptr_slot`,
`inline_collection_payload_size` — all keyed by a spelling), put a single
`type_.name()` at that call and name the letter that deletes it. What this rule
forbids is the opposite move: typing a signature and pushing the render *out* to
its callers, which multiplies renders while the gate count goes down.

## A `Body::abi_function` call SITE is `NirValue::RuntimeCall`

To hook anything at the **call site** of a `Body::abi_function` builtin — a cleanup
deactivation, an analysis, a rewrite — the arm to touch is
**`NirValue::RuntimeCall { helper, target, args, .. }`** in
`src/codegen/engine/value/builder_values/lower_inner.rs`.

Three plausible places are all wrong, and each looks right until it is traced
(measured, plan-116-J, hooking `canvas::setGroup`):

* `lower_value`'s **`NirValue::Call`** arm — a trace printed every target it saw and
  never the builtin's;
* its **`CallResult`** arm — even though that member IS fallible (a non-empty `errors`
  list); and
* **`emit_call`** in `builder_emit_helpers.rs`, the apparent chokepoint — **798 lowered
  calls** in a program that calls the member, not one of them named it.

`mfb build --nir` settles it in one command: the dump shows
`{"kind": "runtimeCall", "helper": "canvas", "target": "canvas.setGroup"}`. The same
dump also carries **`resourceOwners` per function**, which answers "is this binding
`ResOwner::Local` or `Float`" without reading `ir::resource_escape` at all.

**Why the wrong guesses are expensive:** a hook on the wrong arm compiles, runs, and
does nothing. No error, no warning — the feature silently never fires. Trace the target
names before assuming an arm is on the path.

## Writing MFBASIC into a package, and emitting it

Injected package source (`RegistryHelper`, `Body::Mfb`) is compiled by the same
front-end as user code, but a few of its rules are not guessable and each costs a build:

* **There is no `%` operator.** `i % 100` is `1-101-0001 MFB_LEX_UNEXPECTED_CHARACTER`,
  *"Unexpected character `%`"*. Write `i - 100 * (i / 100)`.
* **`WHILE` ends with `END WHILE`**, not `WEND`.
* **A loop variable reassigned in the body needs `MUT`**, not `LET` —
  `2-203-0048 TYPE_ASSIGN_REQUIRES_MUT`.
* **A union variant in a `CASE` is unqualified inside the package's own source**
  (`CASE Picture(p)`) and **qualified from a user program** (`CASE canvas::Picture(p)`;
  unqualified there is `2-201-0015 SYMBOL_UNKNOWN_TYPE`). This bites when a probe
  written as a user program is transplanted into a helper, or the reverse.
* **A `RES` read straight out of a record field may be passed to a consuming
  (non-`RES`) parameter**: `canvas::destroyImage(p.image)` compiles, no intermediate
  binding needed.

And one on the emitter side:

* **`abi::move_immediate` rejects a negative immediate.** `-1` fails the *build* with
  `error: invalid immediate '-1'`, not the Rust compile. Build it as
  `move_immediate(r, "Integer", "0")` then `subtract_immediate(r, r, 1)`.

## Two flatness predicates, not one (plan-114-B)

`type_is_flat` is gone. It answered two questions with one predicate:

- `type_is_memcpy_copyable` — "does a `memcpy` of this block COPY it correctly,
  within one thread?" Consumers: `is_pointer_collection_payload_type`,
  `list_element_padding_alignment`, `record_field_is_inlined`,
  `is_freeable_flat_value`, and `copy_value_to_current_arena` (which copies into
  the CURRENT arena — see below).
- `type_is_arena_transferable` — "may this block be RELOCATED into another
  thread's arena?" Strictly stronger: a resource handle anywhere inside would
  arrive pointing into the *sender's* arena. Consumers:
  `collection_payload_needs_transfer_fix` and the thread-send `size_computable`.

Both are one shared `flatness_walk` with a `mode`, so the structural arms exist
once and cannot drift. They differ in exactly one leaf: `ParameterType::Res(_)`
is memcpy-copyable and not arena-transferable.

**The trap:** classifying a site by "it has 'arena' in the name" is wrong.
`copy_value_to_current_arena` takes the *memcpy* predicate — most of its callers
are in-arena (the `Result` wrap is reached by any `TRAP`), and asking the arena
question there changed codegen for a fixture containing no threads at all.

## `TypeModel` derives tables from tables; a hand-edited model must `reindex()` (bug-1724, bug-1727)

Two `TypeModel` fields are not declared facts but functions of others, built once by `TypeModel::finish`
(`reindex`): `union_variant_order` (each union's variants, tag then rendered name; what
`variants_for_union` reads) and `type_cycles` (which type-graph nodes lie on, or reach, a cycle; what
`type_participates_in_cycle` / `type_reaches_cycle` read, and what lets `flatness_walk` skip its path
set for a type that reaches no cycle). A model from `from_module` has both. A test that builds one with
`TypeModel::empty()` and edits `record_fields`, `union_names`, `union_variant_unions`,
`union_variant_fields` or the tags MUST call `model.reindex()` before asking a predicate: a stale cycle
index says "no cycle" for a recursive record, and the unguarded flatness walk then recurses until the
stack overflows (the test aborts; it does not return a wrong answer). Production never edits the tables
after `finish`.

A type predicate that is asked at every level of a nested type (`List OF List OF ... T`) must not clone,
render or hash the whole subtree per level: a collection or `Result` is a shape, never a nominal, so
answer the nominal-only questions (`is_resource_nominal`, `registered_closer`, a union lookup) with
`is_structural_type` first, and walk structural types by reference (`type_component_refs`).

## A nested scope layers over its parent; it never copies the locals map (bug-1789)

The resolver, `ir::lower::expression_type`, the shape walker and the monomorphizer each carry "the
locals visible here". A scope that adds names (a lambda's parameters) must not clone the enclosing map to
do it: a function holding N lambdas then costs O(N * locals) in every walker (4,000 lambdas: 51 s against
2 s for 4,000 plain locals). The expression-level walkers read their scope through `crate::scope::Scope`
(`&dyn Scope<V>`; a `HashMap` is one) and a lambda binds its parameters in a `ScopeLayer` over it; the
monomorphizer's statement-level context inserts the parameters and removes them again, and its type query
pushes them on `FunctionContext::lambda_params`, which `FunctionContext::local_type` reads before `locals`
(read a local's type through that method inside `expression_type`, never `context.locals.get`: a lambda
parameter lives only in the overlay, and missing one turns an error into a silently different diagnostic).
Statement-level block scopes (`IF`/`FOR`/`CASE` bodies, inline `TRAP` handlers) layer the same way
(bug-2461): a walker that also DECLARES names takes `&mut dyn crate::scope::ScopeMut<V>` (the function's
top-level `HashMap` is one, a block's `ScopeLayer` is one) and a nested block is `ScopeLayer::over(&*locals)`,
so a `LET` in a block vanishes with its layer and nothing of the enclosing scope is copied. Done in the
resolver (`resolve_block`), the shape walker (`walk_block_flow`/`walk_statements_flow`), IR lowering
(`lower_statement`/`lower_statement_block`, `lower_inline_trap`'s handler, `resource_hoist::hoist_block`),
the verifier (`check_ops` for `locals` AND `muts`, the resource-move walk, `block_always_returns`, the
`trap_init` census) and the monomorphizer. The monomorphizer's context is a struct, not a map, so it
journals instead: `FunctionContext::declare_local`/`declare_bound` inside an open block
(`enter_block`/`leave_block`) record what to take back, and `lower_block` brackets every nested body. A
new walker over nested blocks must do one of the two; `Scope::to_map` is for a once-per-function use only.
Still copying per block (separate bugs): `codegen::memory::data::data_objects::string_values`
(`collect_string_values_from_function`) and `target::shared::validate::body::validate_ops`.

## A walk down a nested type must not copy, hash or render the rest of it at each level (bug-2460)

`ParameterType` is a by-value tree: `wrap(wrap(...))` D deep instantiates types `List OF ... Integer`
nested 1..D collections deep, so a clone, a `HashMap` lookup or a `name()` of one costs O(its depth).
A recursion down such a type that does any of those at every level is O(depth^2) per type, and one such
walk per instantiation was D^3 in `verify rules`, `lower to IR`, `shape` and `merge packages` (D = 200:
2.3 s of user CPU, 0.64 s after). Ask the borrowed forms inside a per-level walk: `ParameterType::base_ref`
(`without_state` without the clone; `ir::verify::resource_base` is it with the `RES` marker stripped,
`ir::lower::construct::bare_variant_ref` the lowering's), and answer the "is it a record / union / resource /
variant" questions with `ParameterType::is_structural` first: a collection or `Result` is none of those, the
tables are keyed on declared types, so there is nothing to hash. `without_state`, `resource_base_type` and
`bare_variant` stay for callers that need an owned value. The measure is
`tests/codegen/codegen_nested_generic_depth_linear.rs` (five spans, D 100 -> 200); the types themselves are
O(D) each, so x4 per doubling is the floor for any pass that touches every instantiation.

## A classifier's fall-through default is a decision nobody made (bug-546, bug-479)

`ParameterType` has 24 variants. A classifier written as an `if`/`else if` chain
ending in a default answers for all 24 whether or not its author thought about
them — and in `codegen::collection::layout` that default was **"flat"**, i.e.
"this value is a copyable block that may be relocated into another thread's
arena". Four live instances, plus two the tree already recorded:

| Type | Default it inherited | Cost |
| --- | --- | --- |
| `Stateful` | `Named(_)` guards changed answer | "cost a real bug" (`src/types.rs`) |
| `C(CAbiType)` | same | audited in plan-113 §Corrections |
| user `RESOURCE Db` | memcpy-copyable AND arena-transferable | bug-546 |
| `ThreadHandle` | same | bug-479 |
| user resource as a collection payload | not a pointer payload | build error, fixed with bug-479's sweep |
| `MapEntryOf` | flat | **still inherited — nobody has decided it** |
| `http::route`'s retained `FUNC` handler | invoke-only callback, freeable after the call (`SYNCHRONOUS_CALLBACK_PARAMETERS` vs `RETAINED_CALLBACK_PARAMETERS`) | use-after-free; RSS goes *down*, so a leak test can't see it |

**So the variant dispatch in these classifiers is a `match` with no `_` arm.**
`cargo build` is the enforcement, not review: adding a 25th variant fails to
compile until someone decides what it is. Measured — a probe variant breaks
**four** sites now (`flatness_walk`, `default_payload_alignment`,
`record_field_is_pointer`, and `types.rs`'s renderer); before the change it broke
only the renderer.

Three things to know before extending this:

* **A guarded arm does not count toward exhaustiveness.** Rust cannot prove
  `other if self.is_pointer_collection_payload_type(other) => …` ever fires, so it
  still demands a pattern for every variant. On a guard-heavy dispatch, delegate
  the final `other =>` to a small helper whose own match is unguarded and
  wildcard-free — that is what `default_payload_alignment` does, and why several
  of its arms are unreachable in practice yet still listed.
* **Exhaustiveness cannot reach the bug-546 class.** `Db` is a `Named(Symbol)` —
  an open namespace — so the variant arm exists and is correct while the answer
  still comes from a `TypeModel` lookup. Those lookups are quarantined in
  `flatness_of_model_type` so the residual default has one home with a name.
  Making it total needs a closed `TypeModel::classify` enum; not done.
* **Fail-closed changes the severity, not the presence, of the bug.** The packed
  payload dispatch has the same builtin-only blind spot as the flatness walk, but
  its last arm returns an `Err` — so it produced a build error
  (`native collection packed payload does not support type 'Db'`) instead of a
  mis-strided collection. Same missing information, two very different outcomes.

**Two ways to convert, and they are not equally safe.** `flatness_walk` and
`collection_payload_alignment` delegate their whole tail to a helper verbatim, so
they are behavior-identical *by construction* and the gate merely confirms it.
`record_field_is_pointer` instead asserts answers in its structural arms
(`Res(_)`/`ThreadHandle` are plain 8-byte slots; scalars occupy their slot by
value; collections and `ResultOf` are pointers). Those are claims, so the gate is
doing real work there — it came back 1918 golden(s) / 0 diff(s), which is what
makes them safe to keep. Prefer the delegate form unless the structural answer is
worth stating; if you assert, gate it.

`#[deny(clippy::wildcard_enum_match_arm)]` is on each converted classifier as a
secondary guard against a `_` coming back. **Note it is local-only: clippy is not
run in CI** (`.github/workflows/` has `coverage.yml` and nothing else), which is
also true of the existing `[lints.clippy] items_after_test_module = "deny"`. The
exhaustive `match` is the mechanism that actually holds the line.

## Codegen that iterates a `HashMap` to decide emission order is nondeterministic

Function order is visible in `.ncode`, and the whole byte-identity gate assumes `mfb build` is deterministic. A `HashMap`/`HashSet` iteration deciding what to emit, or in what order, gave three different hashes for three builds of one fixture. It looks like a flaky golden, and regenerating hides it. Sort before the emitting loop (return a `Vec` from census functions). Before regenerating an unexplained diff set, build one fixture three times and compare `shasum -a 256` of its `-ncode` dump. `tests/cli/cli_build_determinism.rs` pins this.

## No function may fall into the next; function order is not lowering order at `-O2` (plan-191-E)

At `-O2`/`-O3` outside `--debug`, `optimizer::order` permutes the program's functions after ICF (the static call-graph C3 row "Code layout / block placement"), and the image lays its text out in plan order. That is only correct because every function ends in an unconditional terminator (`ret`, `b`, `br_table`, `branch_self`) — 0 of 16,345 corpus functions fail that (`/tmp/p189e/probe.py`, plan-191-E §2) — and because nothing names another function except through a symbol (an instruction field + relocation). So: a hand-written emitter must never end a function by falling through into the one lowered after it, never reach a neighbour by a function-local label or a computed offset, and never assume `_main` or any helper is at the start of `__text` (the writers find the entry by symbol; Win64 `.pdata` sorts by address). A test that reads `plan.functions` by index, or an `-ncode` reader that expects lowering order, must build at `-O1` or with `--debug`. A new cold label stem should be added to the row's cold test (`order::cold_blocks`: `cold_exit_`, `error_return_pad`, the error constructors), or its callees are ordered as hot (correct, just slower).

## An elision analysis keyed on a desugar's exact shape miscompiles when the shape changes

`trap_discard_error_results` decides an inline conversion's `Error` is never observed by matching only `NirValue::Bind { value: ResultError(local) }`. A lowering that emits `Assign { value: ResultError(local) }` instead is invisible to it, the error is discarded, and the process dies on a signal with no output. A missed match is a miscompile, not a lost optimization. Before changing a lowering that emits `ResultError`, `CallResult` or another value an analysis keys on, grep codegen for matches on that variant and update them together. Only `tests/acceptance` exercises this; a signal death prints nothing, so the last line the harness printed locates the group.

## A pass belongs on the `-O` dial only if it can't change a value or a trap

The dial's contract is that levels change emitted code, never results — at `-O0` too. Before gating a pass on `level_enabled`, ask whether it can change a float result or whether something traps. FP contraction can, which is why `fuse_scalar_fma` is mandatory lowering (`src/codegen/compiler/opt/fma_fusion.rs`) rather than a dial row.

## A guard written for `a.b` does not cover `pkg::Name`

`::` is its own token (`DoubleColon`), so `pkg::Name` and a dotted `a.b` reach different parser and resolver arms. A fix that made statement-position `a.b = c` an assignment left `pkg::Name = value` parsing as a discarded comparison. Any rule about qualified names needs both token forms and a fixture for each. If a fix makes an internal error disappear, check what that error was surfacing.

## A type-spelling parser and its prefix measurer are two lists that drift

`ParameterType::parse` decomposes a spelling; `type_prefix_len` (`src/types.rs`) measures how many bytes one type occupies. A constructor missing from the measurer doesn't fail locally: the enclosing type fails to split and the whole spelling falls through to one opaque `Named`, with nothing downstream reporting it. It hides because a trailing position is never measured, and a `parse`↔`name` round trip echoes the junk back. Compare the two lists arm by arm, and assert `type_prefix_len(s) == Some(s.len())` for complete types. A report naming one missing arm is a lower bound.

## Overload resolution has to stay in monomorph

Monomorph picks an overload from argument types computed during the walk (`lower_expression` in `src/monomorph/lower/body.rs`); inside `foo OF T` those are the concrete substituted types, so the choice varies per instantiation. Before monomorph the leaves are still `Var`, so resolving earlier silently changes overloaded calls in generic code.

## An `Unknown` template binding is provisional, not dropped

Generic binding (`bind_arguments` in `src/codegen/registry/unify.rs`, shared by builtin and template calls since bug-1022) binds arguments carrying `Unknown` — usually `[]`, which types as `List OF Unknown` — LAST, so they fix nothing when another argument supplies `T`. When none does, the param binds to `Unknown`; dropping that breaks width-agnostic natives such as `collections::flatten` instantiating `flatten$Unknown`. Agreement is structural (`refines`): a binding of `List OF Integer` must accept a later `List OF Unknown`, or `pick([], rows)` is rejected; a `List OF Unknown` binding takes a later `List OF Integer`.

## A shared raise helper doesn't set every result register

`raise_error_into` sets the value, tag and message registers, not `RESULT_ERROR_SOURCE_REGISTER`. An op that returns an error origin (e.g. `thread::waitFor`) sets that register on every error path, so a new raise path that only calls the helper leaves garbage there, and the `TRAP` handler SIGSEGVs reading it — in the handler, far from the raise. Before adding an exit to an existing op, match every register and slot its existing exits write.

## After the machine hook a function may have fewer `ret`s than exits (plan-171-H)

At `-O1`+ on AArch64 and x86-64, `opt2::shared_exit` (last in `machine::finish`) keeps one copy of every repeated exit tail — epilogue, the raise's `bl _mfb_make_error_result; bl _mfb_rt_park_error`, the cleanup-pad moves before `b error_return_pad_N` — and turns the others into `b shared_exit_<n>`, or inverts the test that skips one (`cbz x0, ok; <exit>; ok:` → `cbnz x0, shared_exit_<n>`). Only a run that holds or directly follows a call, or that a test skips, is rewritten (`shared_exit::exit_shape`): a success exit keeps its epilogue, because a `b` there is a taken branch on every call (fib +21 %, plan-171-H Correction 11) — never widen the rule to plain epilogues without a hot/cold signal. Code that counts `ret`s, patches epilogues, or finds a raise by looking for `bl _mfb_make_error_result` right after a site's code load must look through `shared_exit_` labels; read such a stream at `-O0` when it needs one exit per `RETURN`. The row compares instruction text only, so a new instruction whose meaning depends on its address (anything not resolved by a label or symbol name) must stop a tail in `shared_exit::in_tail`. A raise with a constant code loads line, column, code, message, file in that order there (`emit_error_code_return`) so sites share everything after the location; keep that order when adding arguments. Among tails of equal share depth a raise's run (behind a call to an error helper or a stub, `shared_exit::follows_error_call`) never keeps the copy when another tail can — never prefer "a tail that stays" instead: a success exit right after a call also leaves, and that put a `b` on a hot return — and "directly follows a call" looks through `shared_exit_` labels, so a raise's kept epilogue still leaves for a success exit's copy (plan-191-C); `thread_shared_labels` then retargets branches to a `shared_exit_` label that only labels a `b`.

## A raise may call `_mfb_rt_raise_<n>` instead of `_mfb_make_error_result` (plan-191-C)

At `-O1`+ without `--debug`, on every backend, `emit_error_return` calls a module-level stub (`optimizer::raise_stubs`) after loading only the site's line and column (and a computed code into C argument 3 first); the stub loads the code, message and file, calls `_mfb_make_error_result` and, if the key parks, `_mfb_rt_park_error`. Anything that recognises a raise by its call target must accept `raise_stubs::is_stub` too: `opt2::layout::is_cold` (error constructors), `plans::reglive` (a stub call reads every register outside the pool, as a compiled function does), `opt2::checks::dead_edge_raises` (the code is the stub's, `raise_stubs::raised_code`). The stubs are synthesized in `module_finish::lower_relocation_gated_helpers` ahead of the park's gate; `raise_stubs::finish_module` closes the registry, so a builder-built helper lowered after that point raises inline. Never inline a stub's body back into a caller after allocation: on Win64 the message register `rdi` is callee-saved, and the stub saves it in its own frame where the caller no longer does.

## Out-of-lining an inline lowering: replay the existing emitter

Build the helper with `CodeBuilder::for_synthetic_function` and call the same emitter the call site used, then allocate and finalize, so the out-of-line code can't drift from the inline code. Demand-gate it by scanning lowered functions' relocations for its symbol (as `runtime.mapProbe` is gated), not through the `RuntimeHelper` family. Two traps: a synthetic function has no source file, so its allocation-failure `ErrorLoc` references `_mfb_str_empty`, which must be force-emitted; and "helper returns an error, call site raises one fixed code" is only correct for an emitter with a single error — `test-accept.sh` sees a wrong error code, the artifact gate does not.

## A registered scope cleanup needs a runtime null guard

`active_cleanups` is a compile-time stack: a binding is registered when its `bind` is lowered, whatever happens at run time, and the function's `TRAP` handler runs every registered cleanup. So a new `ActiveCleanup` kind needs (1) the slot zeroed before the fallible initializer and pushed for prologue zero-init, and (2) a compare-and-branch past the drop when the slot is 0. Without (1) the slot holds stack garbage the guard can't recognise, and the program SIGSEGVs after the user's handler has already returned.

## "Left unchecked" in a type check means `Unknown`, and a comparison accepts `Unknown`

The member-access check (`src/ir/verify/members.rs`) skipped unions as "unchecked", which made the field type `Unknown`. As a call argument `Unknown` is rejected, so the case looked covered; in a comparison (`s.label <> "hi"`) nothing rejects it and codegen reads a field that doesn't exist. When auditing a skip list, test the skipped case in a comparison and an assignment, not only as an argument.

## `toFloat(String)` is correctly rounded

It is an Eisel-Lemire parser with an exact big-integer fallback (`src/codegen/string/format/float_parse.rs`), fuzzed against Rust's `str::parse::<f64>` through `float_parse_ref.rs`. Don't add tolerance or `+ 0.5` workarounds for an assumed rounding error; they introduce one. Hand-written NIR of that size gets the same treatment: write the algorithm in Rust under `cfg(test)`, pin it against a real oracle, then transliterate.

## Inside the compiler a BARE type spelling is always a USER type

Since bug-480 Phase 4b a built-in VALUE type's declared identity is package-qualified — `net.Url`, `vector.Float2`, `color.Color`. A consumer writing the bare leaf gets `SYMBOL_UNKNOWN_TYPE`, and a package's injected companions are qualified by the parser (`qualify_own_builtin_type`, `src/ast/expr/type_names.rs`). So any bare spelling that reaches a registry or codegen lookup can only name a USER type, and a registry table keyed on the bare leaf is a latent hijack of the user type that happens to share the name: `registry::general_override_target` (`src/codegen/registry/lookup.rs`) matched a user `TYPE Color` against the `color` package's `toString` override row, type-checked the call, then failed the build with `NIR call target '#color_toString' does not resolve` (bug-668). Key such tables by the package-qualified identity, never by the leaf.

## Register pressure: choose WHAT spills, and schedule the reload scratch (bug-760)

`linear_scan::run` must not spill the newcomer by default at `-O1`+. A first-come scan let long-lived values (promoted slots, values allowed into caller-saved registers by `vreg_live_across_clobber`) fill the file, so every short loop temporary spilled and its every use found no free scratch — the "commandeer one" eviction arm then saved/restored a live register around nearly every instruction (`ldr R,[o]; str R,[o]` 103 → 86 138 across the benchmark, `nbody` 7.5×). The fix has two halves and both are load-bearing: (1) spill by `SpillCosts` priority (weighted accesses / interval length), taking a colored value's register when it is cheaper; (2) queue each access of a spilled value as a one-instruction interval that must get a register at scan time, spilling a value live across (and not named by) that instruction if none is free. (1) alone still evicts, because the spilled value's reloads have no guaranteed scratch. Soundness rests on one fact: a value spilled at scan point `p` held its register alone over `[start, p)`, so its earlier accesses reload into that freed register. The one gap is a coalesced victim's first instruction (its copy source still holds the register there) — the eviction arm covers it. The rewrite's scratch picker reads `colored_mask_at`, which must mask a split value's head and tail ranges separately (it once masked the head over the whole interval and never the tail).

A cost-based spill choice needs **lifetime holes**, or it misweighs reused vregs. The inline collection lowerings reuse one vreg (loop counter, address pair, copy temporary) across several separate loops, so its first-to-last hull spans everything between them. First-come happened to color such a value (it starts early); a cost model sees a long cold value and spills it in *every* loop — inline `prepend`/`insert`'s shift loop went 20 → 52 instructions, 0 → 24 stack accesses, ~4× slower. The fix is register sharing, not the weights: `Liveness::vreg_ranges` keeps each vreg's busy runs, a register is shared by values whose runs never meet (sound: a value live out of an instruction is live into it or defined by it, so it is busy there), and `colored_mask_at` masks runs — the scratch picker and the scan must agree on what is occupied, or scheduled scratch turns back into evictions. Three measured traps: (1) keep the priority on the HULL — dividing by live length kept read-mostly loop values in registers and put reloads on `nbody`'s hot path (-O2 8.6 → 9.4 ms); (2) Level-2 live-range splitting is POSITIONAL — the rewrite inserts the head→tail copy before stream index `m + 1` and every later instruction reads the tail — so it is only sound when that copy runs on every path to the tail: `run` splits only a value whose whole interval is straight-line (`flow_breaks`: no label after its start, no terminator before its end). Before that guard the head register's first clobber was usually an error-builder call on a raise path, so the copy ran only when raising and the normal path read a stale tail register: `math simd` dropped three terms at -O2/-O3 (`tests/runtime/rt_regalloc_levels_agree.rs`), and the rejected head-borrows-a-hole variant changed `nbody`'s checksum — the same bug, gone once the guard is in. Lifetime-hole sharing only made more splits fire; it did not cause it. (3) the Level-1 store-to-load peephole only rewrites a reload into a DIFFERENT register, so a spilled def followed at once by a use must reuse the storing scratch and skip the reload in `run` itself (`evalNode`, `dispatch union` 9%).

## Out-of-line raise blocks: only for builders that flush them (bug-774)

`CodeBuilder::emit_cold_block` emits a check's raise code in place (so it sees the live builder state — location, cleanups, TRAP routing) and then MOVES the range into `cold_instructions`, which `run_register_allocation` appends after the body and before the error-return pads. Three rules make that exact: (1) only a builder whose stream ends in `run_register_allocation` may move code (`cold_blocks_enabled`, set only in `lower_function`); a helper builder finalized by `finalize_vreg_body*` would silently DROP the cold code. (2) Only a block that leaves by `ret` or by a branch to an error-return pad moves — a branch to a `TRAP` handler or a raw-capture label would become a backward branch out of line, which the live-range analyses read as a loop. (3) Anything else falls back to the old inline shape behind a jump. A test harness that reads `builder.instructions` straight after a lowering sees no cold code — use a helper builder there, as the declared-errors sweep does.

The general mover is the Level-1 MIR row "Hot/cold splitting" (`opt2::layout::place_cold_exits`, plan-188-C): after selection it moves every label-free run between a conditional branch and its target label that ends in `ret` or a branch at or after the first `error_return_pad_*`, contains no branch to anything before that point, and is cold — calls `_mfb_make_error_result`/`_mfb_rt_park_error`/`_mfb_build_error_loc`, ends at a pad, or skips to a label whose stem is in `layout::COLD_CONTINUATIONS` — to the tail ahead of the pads, inverting the branch (`CodeOp::inverse_branch`; `rv.br` flips `cond`). The coldness test is structural, by label stem: **a new fallible-call success-continuation label stem must be added to `COLD_CONTINUATIONS`, or its error exits stay inline** (correct, just slower). A new conditional branch op needs its complement in `CodeOp::inverse_branch` (or it is never inverted), and `CodeOp::inverse_branch` must stay exact for every flag state — an inexact pair silently inverts a check. `emit_cold_block` stays: it moves blocks that carry labels inside, which the MIR row declines.

## The compare-and-branch fusion is keyed on the comparison emitter's exact tail

`emit_branch_unless` (IF/WHILE conditions) fuses `cmp; b.cc cmp_true_N; mov_imm R,false; b cmp_done_M; cmp_true_N: mov_imm R,true; cmp_done_M:` into `cmp; b.!cc target` when `R` is the condition register. It accepts only `cmp`/`cmp_imm` and the six signed conditions, whose inverses are exact; a float compare (`fcmp`, NaN) or an unsigned branch never fuses. Changing the emitted shape of `lower_comparison_binary` / `lower_numeric_comparison_binary` (label prefixes, an extra instruction) silently turns the fusion off — the code stays correct, the hot loops lose ~5 instructions per condition.

## Function-level dataflow must be sparse in BOTH blocks and values (bug-860)

A function's instruction count used to be quadratic in its source: every error exit repeated the cleanup of every owned local live at it, so `n` fallible statements that each bind an owned value emitted about `66 n² + 718 n` instructions (100 inline-`TRAP` binds of a `String`: 731,845 instructions in one `main`; 458: 14.2 million). Since bug-1035 every error exit that returns branches to the shared error-return pad of its cleanup stack (`emit_error_return_through_pad`; 646 instructions per bind), but anything keyed per prefix, per exit or per (variable, join) can still go quadratic: the pads' own keys held whole prefixes (906 MB at 600 binds), the exit's walk down the chain cloned the stack and hashed every prefix's key (bug-2131: quadratic time; `active_cleanups` is a `CleanupStack` that keeps the pad label of each prefix it has resolved, every mutator forgets the labels from the entry it touched, so an exit resolves only what was pushed since the last one, and a new way to edit the stack must go through a method of it; bug-1907: the same holds one level down, for the temporaries one statement has pending. A call's error exit used to inline a drop of each, `m` record temporaries emitting `m^2/2` drops (a 32-item `List OF canvas::DrawItem` literal: 646k instructions), so an exit now branches into a chain of pads keyed by the temporary's slot, `control/builder_exit_temp_pads.rs`; the pads are labelled `error_return_pad` so the layout rows and the owner-count helpers treat them as landing pads, and an exit's chain memo is validated by slot, never by cloning the temporaries), and the full SSA overlay gives every variable live across the function a phi at nearly every join (bug-1280: build `ssa::build_tracking` over the variables a row asks about; bug-2130: and place that overlay's phis pruned, only at joins the variable is live into, because a mask defined before an inlined `len` loop and read in it otherwise gets a phi at every join of the shared error-return pad chain after it, `n` masks x `n` pads, and a pruned overlay therefore holds no copy-forwarding facts: a row that reads `forwarded_source` must use `ssa::build`). Blocks and promotable frame slots both follow the instruction count. A dataflow that keeps a `blocks × values` bit matrix is therefore fourth-power in `n`: `promote::read_before_written` took 4 GB at n=100 and 18 GB at n=150 that way, with no heavy statement in sight. Solve per value over the blocks it is live into (stamp arrays, a worklist), or keep sparse sets per block as `regalloc/analysis.rs:analyze` does — and expand them to per-value runs (`note_run` at a value's use/definition/block edge), never by noting every live value at every instruction (bug-2470: a literal of N elements, all live at once, was N x N map operations in `coloring`). Measure with `mfb build -vv` ("largest lower_function" is the instruction count) and `/usr/bin/time -l`; compiler peak RSS varies about 5% run to run, so a change smaller than that is not a result.

## AArch64 pairs are formed after `finalize_frame`, on final offsets, and never across a label or into a base (plan-171-A)

`stp`/`ldp` appear only after register allocation: `finalize_frame` writes the save area's two bottom slots as one pair (Level 0; every other save stays a single `str`/`ldr` — bug-1113, on Apple M2 a save/restore round trip through a pair access loses store-to-load forwarding and cost `dispatch/union` 26 %, so `machine::finish` passes the save-area slots to the pairing row, which never merges them) and its last step, `optimizer::opt2::machine::finish`, runs the Level-1 pairing row on the finished stream — both exits, frameless leaves included. Anything earlier (`forward_stores_to_loads`, the allocator, promotion) sees single accesses only, and offsets are not final there, so pairing earlier is wrong, not just unhelpful. The row merges only two *adjacent* same-base 8-byte accesses (a label is an instruction, so a branch target always splits them), never a load whose first destination is the base or two loads into one register. At `-O2` the non-adjacent row (`pairing::distant`, plan-191-F) then moves one access across up to eight instructions to its partner; its alias rule is local and closed — `distant::classify` lists every op it lets a run hold (register-only ops, plain `[base, #offset]` accesses), so a new `CodeOp` is a barrier until you add it there, and you may only add one whose memory effect is exactly its `base`/`offset`/width and whose every register is in a DEF/USE field. It never moves an access whose data or base register is `x15`–`x18`: the encoder writes `x15`–`x17` as implicit scratch inside instructions whose fields don't say so. It never moves an `sp` access and declines a pair with a straight-line round trip through its 16 bytes (`distant::round_trip`): bug-1113's forwarding loss on M2 applies to a body pair too — the first build, without these two rules, slowed `set isDisjoint` 14–21 % and `list (State-Fixed) sum` 85 % on loop-carried stack-slot round trips. A post-frame pass of your own goes in `machine::finish`, ahead of pairing if it wants single accesses. A test that counts `str_u64`/`ldr_u64` in AArch64 output must count words (two per pair), and an `-ncode` reader must read `src2`/`dst2` and the `pre`/`post` `sp` moves (`tests/common/ncode_emu.rs`, `rt_foreign_entry_callee_saved.rs` do). Hand-written bodies that skip `finalize_frame` (`_mfb_macapp_*`, `_main`, the thread trampoline) are not paired.

## Rows that rewrite terminators run on the final stream, after `route_function_through_mir` (plan-171-B)

`finalize_frame` is not the end of a function's codegen: `lower_module` routes every function through `mir::route_function_through_mir` (lower to MIR, select again), and a hand-written helper is only *selected* there — at `finalize_frame` its x86-64/riscv64 stream still carries neutral `cmp`/`b.cc` and AArch64 scratch spellings (`x9`–`x30`) that `select_x86`/`select_riscv64` later move onto other registers. A liveness proof over those names can treat two spellings of one register as two. So the compare-and-branch row (`opt2/cbranch.rs`) runs in `machine::finish_selected`, after that last select, and the allocator asserts it never sees `cbz`/`cbnz`/`tbz`/`tbnz`. A post-allocation register liveness must also model what the allocator never needs to: what a call and a `ret` *read* (`opt2/plans/reglive.rs`): a call to a hand-written `_mfb_*` helper, a C function, `blr` or `svc` reads every register; a `bl _mfb_fn_*` reads everything outside the allocatable pool; a compiled function's `ret` reads everything but the allocatable caller-saved registers, a hand-written one's `ret` everything. Get any of these wrong in the optimistic direction and a deleted `mov`/`and` silently changes a callee's argument or a helper's result. Flags: only a definite setter (`cmp`, `cmp_imm`, `adds`, `subs`, `fcmp_d`, `fcmp_zero_d`) kills; everything else, x86 ALU ops included, is transparent (`plans/flagslive.rs`).


## A logical immediate exists only where the backend said it can encode it (plan-171-C)

`and_imm`/`orr_imm`/`eor_imm` carry their constant in the instruction, and each ISA's immediate is narrow in its own way: AArch64 a *bitmask* (a rotated run of ones repeated across the register — `0xff`, `0x5555…`, `0xffffffff00000000`, but never 0, never all ones, never `0x123456789`), x86-64 a sign-extended imm32 (`0x7fffffff` yes, `0xffffffff` no), riscv64 a 12-bit signed value. Ask `Backend::logical_immediate_encodable(value)` before producing one; a non-encodable immediate reaching an encoder is a producer bug and the encoder refuses it — none materializes the constant, because x86-64 has no free scratch and riscv64's `t0` is overwritten by spill code (bug-749). The AArch64 form has its own register-31 trap: `Rd` = 31 is `sp`, `Rn` = 31 is `xzr`, so an `xzr` destination would write the stack pointer. The row that forms them (`opt2::logimm`) runs on the vreg streams — `optimize_mir` for builder functions, `finalize_vreg_body_with_locals` for vreg helpers — and on the final stream for the hand-written physical bodies; a new pre-allocation row that rebuilds an `and` must keep the immediate forms in its tables (`removable_op`, `plans::bits`, `plans::ranges` — the `[0, mask]` range feeds check elision).

## `cset`/`csel` exist only fused with their compare; nothing may land between the two (plan-171-D)

A `cset`/`csel` reads the flags of the `cmp`/`cmp_imm` directly before it. The builders emit the pair through one constructor (`abi::compare_and_set`/`compare_and_select` + `CodeBuilder::emit_pair`) and `lower_to_mir` fuses it into the flagless `set_cc`/`sel_cc` — riscv64 has no flags and selects that into an `slt` sequence (plus a mask select), so a pre-allocation stream with an unfused reader panics (`mir::assert_flag_readers_fused`). They are the first flag readers that are not terminators, so the old guarantee "a reader pins its compare at the end of the block" no longer holds for them. What keeps them correct: (1) they are **not** in `removable_op` — that whitelist also licenses moving (sinking, LICM) and numbering (LVN/GVN/PRE), and a reader is not a function of its fields; only DCE's marking may delete a dead one (its `cmp` stays); (2) the insertion-point walks in `sink`/`licm`/`pre` step back over flag *setters* only, so a `cset` stops them and nothing lands between it and its `cmp` (walking back over the `cset` too would put a hoisted instruction before the `cset` whose `dst` it may read); (3) after allocation a reload, a rematerialized `mov_imm` or an eviction restore *can* sit between `cmp` and `csel` (a `csel` names registers) — all flag-free on AArch64 and x86-64 (`ldr`/`str`/`mov`, `mov r, imm64`), so a new allocator insertion must stay flag-free; and a hand-written helper, allocated before it is selected, can reach riscv64 with the pair split, which `select_riscv64` serves from the bare-compare snapshot. A pass that moves a `cmp` must check for a non-terminator reader after it; x86-64 `csel` cannot take the zero token (no zero register, and zeroing writes the flags). From `-O2`, `opt2::selchain` (plan-190-D) emits several `csel`/`cset` reading ONE compare (a flag-reused ladder rung shares its predecessor's compare), and a chain's `mov_imm` constants sit between one group's selects and the next group's compare — so a pass that moves a `cmp` must check for every reader after it up to the next flag setter, not only the next instruction.

## A branch op's successors come from `branch_targets`; a `br_table` repeats its `case` field (plan-171-F)

`br_table` is the one terminator with more than two successors and no single `target`: it jumps to the `src`-th of its `case` fields and never falls through. Every pass that reads a branch destination goes through `regalloc::analysis::branch_targets` (or `is_branch_target_field` for an in-place rewrite) — `build_cfg`, threading, simplifycfg's label aliasing, the liveness "leaves the function" tests, riscv64 relaxation (one jump per entry) — so a new branch op is added there and to `is_block_terminator`, and every reader follows. A pass that reads only `target` silently drops case edges: a value live into case 3 then looks dead and its register is reused. Because `case` repeats, `CodeInstruction::get(name)`/`operand(name)` return the FIRST entry: iterate `fields` instead (the merge/uce label census called `get(name)` once per field and deleted every case label but the first). The allocator places nothing after a `br_table` (a dead scratch is never stored; an eviction is restored on one edge block per distinct case), the x86-64 expansion is all `lea` so the op is flag-free on every target, and the expansions read `src` before writing a scratch, so either scratch may alias it but the two must differ.

## A combine rule may drop only a register `integer_live_out`-style liveness proves dead; shifted-register operands never name `sp` (plan-171-G)

The AArch64 combine row (`opt2/combine.rs`, first in `machine::finish`, ahead of pairing) rewrites adjacent pairs into `ldr_*_idx`/`str_*_idx`, folded `[b, #o+k]` offsets, `add_shift`/`sub_shift`, `madd`/`msub`, `ubfx`/`sbfx`/`ubfiz`/`sbfiz` and `csinc`/`csneg`. Its one license is that the intermediate register is dead after the last instruction it fed — by `plans::reglive` on the post-frame stream, which knows what a call and a `ret` read (`finalize_frame_of`'s `compiled` flag: a compiled MFBASIC function's `ret` reads no allocatable caller-saved register; every other `ret`/call reads everything) — or is overwritten by it. The combined instruction reads the first instruction's sources at the second's position, so the second's *other* operand may not be the temporary (`add d, t, t`, a store of `t`, an add's base that is the shifted index), and a non-adjacent rewrite (R6d's `csel` over an earlier `x+1`) must also prove `x` unwritten and `p` unread between. Register 31 is XZR in every shifted-register, multiply, bitfield and conditional-select field, and in a register-offset index (`Rm`); it is SP only as a load/store base (`Rn`) — an `add t, xzr, i; ldr [t]` must never become `[xzr, i]`, which would encode `[sp, i]`. A new rule adds its op to `COMBINED_OPS` in `tests/runtime/rt_codegen_forms.rs` and to `tests/common/ncode_emu.rs`.

## `bfi`/`bfxil` read their `dst`; a non-adjacent rewrite must prove its sources reach the join (plan-191-D)

The AArch64 bit-field insert row (`opt2/bitinsert.rs`, in `machine::finish_selected` after `logimm::combine_final`) turns `and_imm h, D, #~F` + a shifted/masked value + the `orr`/`add`/`eor` joining them into `bfi`/`bfxil`. Two traps. (1) BFM keeps every `dst` bit outside the field, so `dst` is a **read**: `regalloc::analysis::reads_destination` lists `Bfi`/`Bfxil`, which is what makes `analysis::effect` (and so `plans::reglive`) see it. Any code that reads `dst` as a pure definition — the combine row's `gone_after`, a hand check of `fields["dst"]` — is wrong for these ops; today nothing runs after the row, so a new row placed later must use `effect`. (2) The cluster is not adjacent: `D` is read at the hole and `V` at the shift, but the insert reads both at the join. So no surviving instruction may write either register in between, no *dropped* instruction may have written it before its read (dropping it would change the value read), and every dropped instruction's own result must be untouched by survivors up to the join and dead after it (or be the join's result). At Level 1 the materialized shift amount (`mov_imm x8, 12`, dead) usually sits inside the cluster and overwrites `D`'s or `V`'s register; the row drops such a dead `mov_imm` with the cluster — a mask-less match on the shape alone would read a clobbered register. Register 31 is XZR in every BFM field.

## A constant divisor's checks are decided at the operator, its quotient at MIR (plan-188-A)

Division by a constant has two producers sharing `opt2::divconst::expand`. The MIR row (`divconst::lower`, in `optimize_mir` and `finalize_vreg_body_with_locals`) rewrites an `sdiv`/`udiv` whose divisor vreg has one definition, a `mov_imm` (through ≤ 8 single-def `mov`s), into `smulh`/`umulh` + shifts — but it cannot delete the user operator's zero and `MIN / -1` checks: they compare the *dividend*, and the block-local folder only removes the zero check's branch. Only the operator lowering (`emit_integer_binary_checked`, fed `constant_divisor` from the NIR literal in `lower_arithmetic_binary`) knows the right operand is the literal and omits both. `0`, signed `-1` and `i64::MIN`, and unsigned `≥ 2^63`, stay `sdiv`/`udiv` everywhere: x86-64 `idiv` raises `#DE` on `MIN / -1` and on a zero divisor, so those divisions must stay behind the MFB checks that turn them into `ErrOverflow`/`ErrInvalidArgument`. The encoders read a `mov_imm` value as an UNSIGNED decimal (`encode_operand::immediate`): a negative magic number must be emitted as its `u64` bits, or the build fails with `invalid immediate '-…'`.

## A Boolean join is threaded before selection; the row keys on the test block's exact shape (plan-190-B)

`opt2::boolbranch::thread` (Level 1, in `run_register_allocation` after frame merging, before `lower_to_mir`) rewrites a predecessor of a *test* — `cmp_imm t, #0` then `b.eq|b.ne`, at the end of a fall-through run of blocks holding only labels and `mov` copies into `t` — to jump where the test would send it, repeating until nothing changes. It fires only when `t` and every copy's source are `%v` registers each read by one instruction in the whole function, and the predecessor's last write of the entry register is a `mov_imm 0|1|false|true` or a `cset` right after its `cmp` (through single-reader `mov` copies), followed only by those copies and the predecessor's exit. A lowering that puts any non-copy instruction between the join and the test, anything between the `cset` and the copies, or reads the Boolean a second time turns the row off silently — correct, slower — exactly like the emit-time compare-and-branch fusion above. An entry that keeps an un-threaded predecessor is threaded only if that predecessor writes the entry's register itself: otherwise it could read the value a threaded arm no longer writes. The census metric `bool_join` (`tools/ncode-census`) counts what is left on the final stream.

## AArch64 writeback loads exist only after `finish_selected`, and their base is written (plan-190-A)

`ldr_*_wb` (and a `pre`/`post` `ldp` through a base other than `sp`) are formed by `opt2::writeback::fold`, the **last** statement of `machine::finish_selected`, from a load and an in-place `add_imm`/`sub_imm` of its base on one straight line within 8 instructions. The load writes its base: `regalloc::analysis::effect` lists the base as a def for `CodeOp::is_single_writeback` ops as for a non-`offset` pair, but no other row ever sees one, because nothing after the hook re-selects, re-allocates or reasons about registers — so a row you add to `finish_selected` goes *before* this call, never after, or it will read a base that moves. Anything that reads an AArch64 `-ncode`/`-mir` dump must treat every `ldr_*_wb` and every `pre`/`post` pair, whatever its base, as moving the base (`tests/common/ncode_emu.rs` executes them, `tests/common/mod.rs:split_pairs` writes them back as load + step); a test that counts `add_imm` steps or `[b, #0]` loads in an AArch64 copy loop now sees them folded. The base is never `sp`, `x15`–`x17` (the encoder's implicit scratch, which an instruction can write without naming), `x18`, `x29` or `x30`; no destination is the base or `x29`/`x30` (keeps `mfb dbg`'s frame walk exact). A new op that writes a register its fields do not name breaks the row's "nothing between names the base" scan — keep such registers in the excluded set. **Never fold a store's step**: on Apple M2 a short loop of post-indexed stores (`str xzr, [x8], #8` in `_mfb_arena_fill_zero`, a few-byte string copy) ran behind `str` + `add`, and with stores folded the benchmark's `list filter` rows lost 23 % at every code placement tried, while folding loads alone cost nothing; bisect such a regression by op kind before blaming placement.

## Code DCE prunes must have every by-symbol use declared, canvas included (bug-1729)

Call-graph DCE keeps a function only when something names it, so anything emitted native code names by symbol must be declared by whoever emits the reference: a builtin MFBASIC helper with `RegistryHelper::natively_called_by` (the members whose emission brings the branch: `crypto` lowerings, the graphics trampoline of `canvas.startGraphics`), a runtime helper the app toolkit code calls with `runtime::canvas::APP_TOOLKIT_CALLS`, and a resource close that only a drop reaches with `plan::produced_resource_closes` (record fields of globals and bindings: a `canvas::DrawItem` names the image and font closes). A data object, import or error string gate keyed on a list of the members "that draw" is only ever exercised with a whole package present; once DCE prunes it, a program calling one other member fails to link (`internal relocation target … is not defined`, `data relocation target … is not a data object`, `native code string literal '…' has no data object`). Key such a gate on `module_uses_canvas` or on the relocation, and prove it with narrow programs on every app target (`tests/codegen/codegen_canvas_by_symbol_roots.rs`).

## A builtin body raises with no place; the program's first call gives it one (bug-1980)

An error that originates in a builtin package's injected source takes the location of the program's call (`mfb man errors`). The rule lives in three places that must stay together: `CodeBuilder::error_position` (line and column `0` in a `builtin_body`), the `error(...)` `ErrorLoc` constructor there (`unplaced_error_loc`), and `emit_locate_call_error`, which emits nothing inside such a body so the first call in program code fills the location (`_mfb_rt_locate_error`, which restamps a missing OR line-`0` origin). So a new raise path must take its position through `error_position`, never `current_loc` directly, and an optimizer row that moves a builtin's code into a program function must give it the call's location (the leaf inliner does). `builtin_body` comes from the source file's `internal` flag at IR lowering, never from a path: a project's own file can be spelled `builtins/json.mfb`. A decoded package has only files and names, so there it is the injected label in a unit that declares a builtin-internal (sigil) name in it (`ir::package::home_declarations`).
