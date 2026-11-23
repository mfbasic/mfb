//! Regression test for bug-424: mutating a resource `STATE` field must mutate
//! the existing STATE record in place, not rebuild the whole record.
//!
//! Every `s.state.field = value` desugars to a single-field `WITH` update over
//! `s.state` (`src/ast/stmt.rs`), which lowered to a whole-record rebuild in
//! `NirOp::StateAssign` codegen: it allocated a fresh `Accum` record, re-copied
//! every field — including any *inlined* `List OF Byte` payload — and stored the
//! new pointer into the resource's STATE slot. Accumulating N chunks into a
//! STATE buffer was therefore O(n²), and even a scalar bump on a STATE record
//! that also held a large buffer re-copied that buffer every iteration.
//!
//! The two fix layers each leave a deterministic, host-independent signature in
//! the emitted native-code plan, so these are build-only `--ncode` checks (no
//! execution, no wall-clock timing) cross-built for `linux-x86_64` — the fix is
//! in shared, target-independent codegen:
//!
//! * A whole-record STATE replace allocates a `state_assign_value` stack slot
//!   (the temp holding the freshly built record pointer). An in-place field
//!   mutation allocates none. So `state_assign_value == 0` proves the rebuild is
//!   gone; `== 1` proves it is still taken (the non-goal guards below rely on
//!   this staying `1`).
//! * An in-place list grow emits an `append_inplace_realloc` label
//!   (`lower_list_append_in_place`). Its presence proves the STATE collection
//!   field grew in place with capacity headroom instead of copying the whole
//!   accumulated buffer.
//!
//! Correctness of the aliasing/visibility contract (§15) is guarded separately
//! by the `tests/rt-behavior/resources/bug424-*` runtime fixtures.

#[path = "../common/mod.rs"]
mod common;

use serde_json::Value;

const TARGET: &str = "linux-x86_64";

/// Count `stackSlots` of a given `type` in the named function of an `--ncode`
/// dump.
fn stack_slot_count(plan: &Value, symbol: &str, slot_type: &str) -> usize {
    function(plan, symbol)["stackSlots"]
        .as_array()
        .expect("stackSlots array")
        .iter()
        .filter(|slot| slot["type"].as_str() == Some(slot_type))
        .count()
}

/// Count `label` instructions whose name contains `needle` in the named
/// function.
fn label_count(plan: &Value, symbol: &str, needle: &str) -> usize {
    function(plan, symbol)["instructions"]
        .as_array()
        .expect("instructions array")
        .iter()
        .filter(|instr| {
            instr["op"].as_str() == Some("label")
                && instr["name"]
                    .as_str()
                    .is_some_and(|name| name.contains(needle))
        })
        .count()
}

fn function<'a>(plan: &'a Value, symbol: &str) -> &'a Value {
    plan["functions"]
        .as_array()
        .expect("functions array")
        .iter()
        .find(|f| f["symbol"].as_str() == Some(symbol))
        .unwrap_or_else(|| panic!("code plan has no function '{symbol}'"))
}

fn ncode(name: &str, source: &str) -> Value {
    let project = common::temp_project(name, source);
    let plan = common::build_ncode(&project, TARGET, name);
    let _ = std::fs::remove_dir_all(&project);
    plan
}

/// A scalar STATE field assignment (`f.state.n = f.state.n + 1`) mutates the
/// existing STATE record in place: no whole-record rebuild, hence no
/// `state_assign_value` temp. Before the fix this allocated one (the rebuilt
/// record pointer) and re-copied the inlined `raw` buffer every call.
#[test]
fn scalar_state_field_assign_stores_in_place() {
    let plan = ncode(
        "b424_scalar",
        "IMPORT fs\n\
         TYPE Accum\n\
        \x20 raw AS List OF Byte\n\
        \x20 n   AS Integer\n\
         END TYPE\n\
         FUNC bump(f AS fs::File STATE Accum) AS Nothing\n\
        \x20 f.state.n = f.state.n + 1\n\
         END FUNC\n\
         FUNC main AS Integer\n\
        \x20 RES f AS fs::File STATE Accum = fs::openFile(\"project.json\")\n\
        \x20 bump(f)\n\
        \x20 fs::close(f)\n\
        \x20 RETURN 0\n\
         END FUNC\n",
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_bump", "state_assign_value"),
        0,
        "bug-424: a scalar STATE field assign must store in place, not rebuild \
         the whole STATE record (which re-copies the inlined `raw` buffer). A \
         `state_assign_value` temp means the whole-record replace path was taken."
    );
}

/// A collection STATE field grown via `append` grows the field's buffer in
/// place (amortized O(1)), not by rebuilding the record and re-inlining the
/// whole accumulated buffer. After the fix the append emits an
/// `append_inplace_realloc` label and no `state_assign_value` rebuild.
#[test]
fn collection_state_field_grows_in_place() {
    let plan = ncode(
        "b424_coll",
        "IMPORT fs\n\
         IMPORT collections\n\
         TYPE Accum\n\
        \x20 raw AS List OF Byte\n\
        \x20 n   AS Integer\n\
         END TYPE\n\
         FUNC grow(f AS fs::File STATE Accum, chunk AS List OF Byte) AS Nothing\n\
        \x20 f.state.raw = collections::append(f.state.raw, chunk)\n\
         END FUNC\n\
         FUNC main AS Integer\n\
        \x20 RES f AS fs::File STATE Accum = fs::openFile(\"project.json\")\n\
        \x20 LET keepGrow = grow\n\
        \x20 RETURN 0\n\
         END FUNC\n",
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_grow", "state_assign_value"),
        0,
        "bug-424: a collection STATE field append must grow in place, not \
         rebuild the whole STATE record (`state_assign_value` == whole-record \
         replace)."
    );
    assert!(
        label_count(&plan, "_mfb_fn_grow", "append_inplace_realloc") >= 1,
        "bug-424: a collection STATE field append must take the in-place grow \
         path (`lower_list_append_in_place`, which emits `append_inplace_realloc`), \
         so accumulation is amortized O(1) instead of copying the whole buffer."
    );
}

/// NON-GOAL guard. A whole-state replace (`f.state = <record value>`) is not a
/// single-field mutation of the current state — it installs a different record
/// and MUST keep the whole-record replace path (a `state_assign_value` temp).
/// Too-aggressive an in-place rule would wrongly optimize it.
#[test]
fn whole_state_replace_still_rebuilds() {
    let plan = ncode(
        "b424_whole",
        "IMPORT fs\n\
         TYPE Accum\n\
        \x20 raw AS List OF Byte\n\
        \x20 n   AS Integer\n\
         END TYPE\n\
         FUNC reset(f AS fs::File STATE Accum) AS Nothing\n\
        \x20 f.state = Accum[[], 0]\n\
         END FUNC\n\
         FUNC main AS Integer\n\
        \x20 RES f AS fs::File STATE Accum = fs::openFile(\"project.json\")\n\
        \x20 LET keepReset = reset\n\
        \x20 RETURN 0\n\
         END FUNC\n",
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_reset", "state_assign_value"),
        1,
        "bug-424 non-goal: a whole-state replace installs a distinct record and \
         must keep the whole-record STATE replace path."
    );
}

/// NON-GOAL guard. A `String` STATE field is *inlined* (variable-length, stored
/// as a block-relative offset in the record's trailing data region), so it
/// cannot be stored in place at a fixed slot — assigning it must keep the
/// whole-record rebuild (which re-lays-out the inlined data). Only fixed-width
/// scalar fields get the in-place store.
#[test]
fn string_state_field_still_rebuilds() {
    let plan = ncode(
        "b424_string",
        "IMPORT fs\n\
         TYPE Label\n\
        \x20 name AS String\n\
        \x20 pos  AS Integer\n\
         END TYPE\n\
         FUNC rename(f AS fs::File STATE Label) AS Nothing\n\
        \x20 f.state.name = \"hello\"\n\
         END FUNC\n\
         FUNC main AS Integer\n\
        \x20 RES f AS fs::File STATE Label = fs::openFile(\"project.json\")\n\
        \x20 LET keepRename = rename\n\
        \x20 RETURN 0\n\
         END FUNC\n",
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_rename", "state_assign_value"),
        1,
        "bug-424 non-goal: an inlined `String` STATE field cannot be stored in \
         place at a fixed slot; it must keep the whole-record rebuild."
    );
}

/// bug-1662: `http::pump` accumulates the response with
/// `s.state.raw = collections::append(s.state.raw, r.bytes)`. bug-430's in-place
/// grow only fires for the STATE record's **last inlined field**, and
/// `http::PendingState` declared `method` (an inlined `String`) after `raw`, so
/// every 64 KiB read copied the whole accumulated response (O(n²)). The registry
/// layout must keep `raw` last; `__http_pump`'s append then takes the in-place
/// grow (`append_inplace_realloc`) and never rebuilds the STATE record.
#[test]
fn http_pump_accumulates_raw_in_place() {
    let plan = ncode(
        "b1662_pump",
        "IMPORT http\n\
         IMPORT net\n\
         FUNC main AS Integer\n\
        \x20 RES s AS http::Stream STATE http::PendingState = http::startRead(net::toUrl(\"http://127.0.0.1:1/\"))\n\
        \x20 http::pump(s)\n\
        \x20 RETURN 0\n\
         END FUNC\n",
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_ifn_http_5Fpump", "state_assign_value"),
        0,
        "bug-1662: `__http_pump` must grow `s.state.raw` inside the existing STATE \
         block, not rebuild the whole `PendingState` per read."
    );
    assert!(
        label_count(&plan, "_mfb_ifn_http_5Fpump", "append_inplace_realloc") >= 1,
        "bug-1662: `__http_pump`'s `raw` append must take the in-place grow path; \
         `raw` has to be the LAST inlined field of `http::PendingState` (bug-430)."
    );
}

/// bug-430 case B: the idiomatic MUT-record update
/// `rec = WITH rec { coll := collections::append(rec.coll, x) }`, when `coll` is
/// the last inlined field, grows the field's buffer in place (amortized O(1))
/// instead of rebuilding the whole record every append — the MUT-local analogue
/// of the STATE grow. It emits an `append_inplace_realloc` label. This is a
/// value-preserving `WITH` reassignment of a uniquely-owned mutable binding; the
/// language grows no `a.field = v` statement (records update only via `WITH`).
#[test]
fn record_field_append_grows_in_place() {
    let plan = ncode(
        "b430_recfield",
        "IMPORT collections\n\
         TYPE Doc\n\
        \x20 body AS List OF String\n\
        \x20 n    AS Integer\n\
         END TYPE\n\
         FUNC add(a AS Doc, line AS String) AS Doc\n\
        \x20 MUT b AS Doc = a\n\
        \x20 b = WITH b { body := collections::append(b.body, line) }\n\
        \x20 RETURN b\n\
         END FUNC\n\
         FUNC main AS Integer\n\
        \x20 LET keepAdd = add\n\
        \x20 RETURN 0\n\
         END FUNC\n",
    );
    assert!(
        label_count(&plan, "_mfb_fn_add", "append_inplace_realloc") >= 1,
        "bug-430: a MUT-record `WITH`-append of a last-inlined collection field \
         must grow the field in place (`append_inplace_realloc`), not rebuild the \
         whole record on every append."
    );
}

/// NON-GOAL guard for bug-430 case B. When the appended collection is NOT the
/// last inlined field (an inlined `String` field follows it), growing its
/// sub-block would shift the later sub-blocks, so the update must keep the
/// whole-record rebuild — no in-place grow label.
#[test]
fn record_field_append_not_last_inlined_rebuilds() {
    let plan = ncode(
        "b430_recfield_mid",
        "IMPORT collections\n\
         TYPE Doc\n\
        \x20 body  AS List OF String\n\
        \x20 title AS String\n\
         END TYPE\n\
         FUNC add(a AS Doc, line AS String) AS Doc\n\
        \x20 MUT b AS Doc = a\n\
        \x20 b = WITH b { body := collections::append(b.body, line) }\n\
        \x20 RETURN b\n\
         END FUNC\n\
         FUNC main AS Integer\n\
        \x20 LET keepAdd = add\n\
        \x20 RETURN 0\n\
         END FUNC\n",
    );
    assert_eq!(
        label_count(&plan, "_mfb_fn_add", "append_inplace_realloc"),
        0,
        "bug-430 non-goal: a collection that is not the last inlined field cannot \
         grow in place (a following inlined `String` field would shift); it must \
         keep the whole-record rebuild."
    );
}

// ---------------------------------------------------------------------------
// plan-121-D Phase 2 — `removeKey`, `add` and `set` on a STATE-held collection.
//
// These tests carry more weight than their record-field counterparts, and the
// reason is measured rather than stylistic: Correction D1 established that NO
// `.ncodesum` fixture in the tree contains a STATE collection update, so the
// artifact gate reports 0 diffs whether these arms fire or not. Codegen
// inspection is the only instrument that can see the path being taken at all.
//
// Each arm gets a pair, per the rule that a fast-path test alone is half a test:
//   * a POSITIVE — the arm fires (no `state_assign_value`, i.e. the whole-record
//     rebuild was elided, plus the slot the arm itself allocates); and
//   * a DECLINE — a neighbouring shape that must NOT take it, asserted by the
//     rebuild temp still being there. A missed decline miscompiles; only the
//     negative sees it.
// ---------------------------------------------------------------------------

/// Preamble shared by the STATE Phase 2 sources: a stateful `fs::File` whose
/// STATE holds one collection field and one sibling scalar.
fn state_src(state_ty: &str, field: &str, body: &str) -> String {
    format!(
        "IMPORT fs\n\
         IMPORT collections\n\
         TYPE St\n\
        \x20 {field} AS {state_ty}\n\
        \x20 n AS Integer\n\
         END TYPE\n\
         FUNC mutate(f AS fs::File STATE St, k AS String, v AS Integer) AS Nothing\n\
        \x20 {body}\n\
         END FUNC\n\
         FUNC main AS Integer\n\
        \x20 RES f AS fs::File STATE St = fs::openFile(\"project.json\")\n\
        \x20 LET keepMutate = mutate\n\
        \x20 RETURN 0\n\
         END FUNC\n"
    )
}

#[test]
fn remove_key_on_a_state_field_mutates_in_place() {
    let plan = ncode(
        "p121d_state_removekey",
        &state_src(
            "Map OF String TO Integer",
            "m",
            "f.state.m = collections::removeKey(f.state.m, k)",
        ),
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "state_assign_value"),
        0,
        "plan-121-D: `removeKey` on a STATE-held Map must delete the entry inside \
         the existing STATE block, not rebuild the whole STATE record \
         (`state_assign_value` is the whole-record replace temp)."
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "inplace_state_remove_key"),
        1,
        "plan-121-D: the STATE `removeKey` arm must be the one that fired -- this \
         slot is allocated by no other path, so it distinguishes `removeKey` \
         reaching the STATE container from some neighbouring arm eliding the \
         rebuild for a different reason."
    );
}

#[test]
fn add_on_a_state_field_grows_the_state_block() {
    let plan = ncode(
        "p121d_state_add",
        &state_src(
            "Set OF Integer",
            "s",
            "f.state.s = collections::add(f.state.s, v)",
        ),
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "state_assign_value"),
        0,
        "plan-121-D: `add` on a STATE-held Set must grow the STATE block in place \
         rather than rebuilding the STATE record around a fresh copy of the set. \
         `set (State-Dynamic) add` is the worst element-type overhead row in the \
         suite at 701.6x, and that is exactly these two copies per call."
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "inplace_state_add_item"),
        1,
        "plan-121-D: the STATE `add` arm must be the one that fired."
    );
}

/// The growing arms must take the `InlineGrow` route, NOT the sub-block one.
/// This is the distinction Correction C2 exists for, and getting it wrong is
/// heap corruption rather than a slow path: `lower_map_set_in_place` calls
/// `emit_free_pre_grow_buffer` on the slot it is given, so a sub-block address
/// would `free()` a pointer into the middle of the live STATE block.
#[test]
fn a_growing_state_arm_reads_the_field_offset_before_the_grow() {
    let plan = ncode(
        "p121d_state_add_off",
        &state_src(
            "Set OF Integer",
            "s",
            "f.state.s = collections::add(f.state.s, v)",
        ),
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "inplace_inlined_field_off"),
        1,
        "plan-121-D: a growing STATE arm must hoist the field's block-relative \
         offset BEFORE the grow. The realloc copies the record prefix verbatim so \
         the offset survives it, while the sub-block ADDRESS does not -- reading \
         the address across the grow is the use-after-free this hoist prevents."
    );
}

#[test]
fn map_set_on_a_state_field_grows_the_state_block() {
    let plan = ncode(
        "p121d_state_mapset",
        &state_src(
            "Map OF String TO Integer",
            "m",
            "f.state.m = collections::set(f.state.m, k, v)",
        ),
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "state_assign_value"),
        0,
        "plan-121-D: `set` on a STATE-held Map must assign the key inside the \
         existing STATE block (`map (State-Dynamic) set` is 370.1x)."
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "inplace_state_set_key"),
        1,
        "plan-121-D: the STATE map-`set` arm must be the one that fired."
    );
}

#[test]
fn fixed_width_list_set_on_a_state_field_writes_in_place() {
    let plan = ncode(
        "p121d_state_listset_fixed",
        &state_src(
            "List OF Integer",
            "xs",
            "f.state.xs = collections::set(f.state.xs, v, v)",
        ),
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "state_assign_value"),
        0,
        "plan-121-D: `set` of a FIXED-width element into a STATE-held List needs \
         no grow at all -- the payload is replaced by one of exactly its own size, \
         which makes `lower_list_set_in_place`'s rebuild branch unreachable -- so \
         it takes the cheaper sub-block route. `list (State-Fixed) set` is 284.9x."
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "inplace_state_set_index"),
        1,
        "plan-121-D: the STATE list-`set` arm must be the one that fired."
    );
}

/// A variable-width element can be replaced by a LONGER one, and the repack that
/// then makes room must never hand a fresh block to an inlined sub-block address
/// inside the live STATE block. plan-121-D declined the route for that reason.
/// bug-759 showed the only such path left is the overflow repack (since bug-627 the
/// rebuild branch is reachable only by fixed-width lists), and the field route now
/// passes it `InlineGrow`, which grows the STATE block itself. So the route runs,
/// and must carry the grow machinery: the field offset read before any grow.
/// `rt_inplace_field_varwidth_set` drives the overflow at a STATE site and checks
/// the owner. `list (State-Dynamic) set` was the worst row in the suite at 17742x.
#[test]
fn variable_width_list_set_on_a_state_field_grows_the_state_block() {
    let plan = ncode(
        "p121d_state_listset_var",
        &state_src(
            "List OF String",
            "ss",
            "f.state.ss = collections::set(f.state.ss, v, k)",
        ),
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "state_assign_value"),
        0,
        "bug-759: `set` of a variable-width element into a STATE-held List runs in \
         place, not the copying rebuild."
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "inplace_state_set_index"),
        1,
        "bug-759: the STATE list-`set` arm must be the one that fired."
    );
    assert!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "inplace_inlined_field_off") >= 1,
        "bug-759: and it carries InlineGrow -- its overflow repack grows the STATE \
         block, never a bare sub-block inside it."
    );
}

/// `G14`, as plan-145-C relaxed it -- a `WITH` that updates a SECOND field may
/// elide the record rebuild only if the sibling's new value is still written:
/// the arm returning `true` is what drops the rebuild, and the sibling's value
/// would go with it (a wrong answer, not a slow one). plan-121-D declined every
/// such `WITH`; plan-145-C's mixed `WITH` (`try_inplace_mixed_with`) takes the arm
/// AND stores the scalar sibling, evaluated first (`mixed_with_scalar`), so the
/// shape must now show both. `tests/runtime/rt_inplace_field_mixed.rs` checks the
/// sibling's value lands at run time.
#[test]
fn a_second_updated_state_field_is_stored_beside_the_arm() {
    let plan = ncode(
        "p121d_state_two_fields",
        "IMPORT fs\n\
         IMPORT collections\n\
         TYPE St\n\
        \x20 m AS Map OF String TO Integer\n\
        \x20 n AS Integer\n\
         END TYPE\n\
         FUNC mutate(f AS fs::File STATE St, k AS String, v AS Integer) AS Nothing\n\
        \x20 f.state = WITH f.state { m := collections::removeKey(f.state.m, k), n := v }\n\
         END FUNC\n\
         FUNC main AS Integer\n\
        \x20 RES f AS fs::File STATE St = fs::openFile(\"project.json\")\n\
        \x20 LET keepMutate = mutate\n\
        \x20 RETURN 0\n\
         END FUNC\n",
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "mixed_with_scalar"),
        1,
        "plan-145-C: a two-field `WITH` over `.state` whose second update is a scalar \
         takes the arm only together with the sibling's store; without it the \
         sibling's new value is silently dropped."
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "state_assign_value"),
        0,
        "plan-145-C: the mixed `WITH` is in place, so no whole-payload rebuild."
    );
}

// ---------------------------------------------------------------------------
// plan-121-D Phase 3 — `removeAt`, Set `remove`, `insert` and `prepend`.
//
// Same pairing rule as Phase 2, plus one inheritance worth pinning explicitly:
// `G24`. `removeAt` is the only operation in the family that RELOCATES existing
// payloads, so a recursive element type — whose `get` is not an independent deep
// copy — must decline. That is a property of the element type, not the
// container, which is exactly why the STATE container has to be shown obeying it
// too rather than assumed to.
// ---------------------------------------------------------------------------

#[test]
fn remove_at_on_a_state_field_mutates_in_place() {
    let plan = ncode(
        "p121d_state_removeat",
        &state_src(
            "List OF Integer",
            "xs",
            "f.state.xs = collections::removeAt(f.state.xs, v)",
        ),
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "state_assign_value"),
        0,
        "plan-121-D: `removeAt` on a STATE-held List must shift down inside the \
         existing STATE block, not rebuild the whole STATE record."
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "inplace_state_remove_at_index"),
        1,
        "plan-121-D: the STATE `removeAt` arm must be the one that fired."
    );
}

/// DECLINE — `G24`, inherited from plan-121-B B7 through plan-121-C. A recursive
/// element type is a pointer-linked graph, and `removeAt` compacts the data
/// region underneath it. Getting this wrong is a use-after-free, not a slow path,
/// and no black-box fixture can see the refusal.
#[test]
fn remove_at_on_a_recursive_element_declines_in_the_state_container() {
    let plan = ncode(
        "p121d_state_removeat_rec",
        "IMPORT fs\n\
         IMPORT collections\n\
         TYPE Node\n\
        \x20 kids AS List OF Node\n\
        \x20 tag AS Integer\n\
         END TYPE\n\
         TYPE St\n\
        \x20 xs AS List OF Node\n\
        \x20 n AS Integer\n\
         END TYPE\n\
         FUNC mutate(f AS fs::File STATE St, k AS String, v AS Integer) AS Nothing\n\
        \x20 f.state.xs = collections::removeAt(f.state.xs, v)\n\
         END FUNC\n\
         FUNC main AS Integer\n\
        \x20 RES f AS fs::File STATE St = fs::openFile(\"project.json\")\n\
        \x20 LET keepMutate = mutate\n\
        \x20 RETURN 0\n\
         END FUNC\n",
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "inplace_state_remove_at_index"),
        0,
        "plan-121-D `G24`: `removeAt` of a RECURSIVE element type must decline in \
         the STATE container exactly as it does for a plain local and a record \
         field. The rule is a property of the ELEMENT TYPE -- `get` on a \
         pointer-linked element is not an independent deep copy -- so swapping \
         the container cannot make it safe."
    );
}

#[test]
fn set_remove_on_a_state_field_mutates_in_place() {
    let plan = ncode(
        "p121d_state_setremove",
        &state_src(
            "Set OF Integer",
            "s",
            "f.state.s = collections::remove(f.state.s, v)",
        ),
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "state_assign_value"),
        0,
        "plan-121-D: Set `remove` on a STATE field must delete inside the existing \
         STATE block."
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "inplace_state_set_remove"),
        1,
        "plan-121-D: the STATE Set-`remove` arm must be the one that fired."
    );
}

/// `insert` and `prepend` share ONE arm (a prepend is `SpliceAt::Front`), so they
/// are asserted independently — a regression confined to the `prepend` wrapper
/// would otherwise hide behind `insert`.
#[test]
fn insert_on_a_state_field_grows_the_state_block() {
    let plan = ncode(
        "p121d_state_insert",
        &state_src(
            "List OF Integer",
            "xs",
            "f.state.xs = collections::insert(f.state.xs, v, v)",
        ),
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "state_assign_value"),
        0,
        "plan-121-D: `insert` on a STATE-held List must splice inside the STATE \
         block and grow it via InlineGrow."
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "inplace_state_splice_index"),
        1,
        "plan-121-D: `insert` carries an index, so the splice arm must allocate \
         the index slot -- this is what distinguishes it from `prepend`."
    );
}

#[test]
fn prepend_on_a_state_field_grows_the_state_block() {
    let plan = ncode(
        "p121d_state_prepend",
        &state_src(
            "List OF Integer",
            "xs",
            "f.state.xs = collections::prepend(f.state.xs, v)",
        ),
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "state_assign_value"),
        0,
        "plan-121-D: `prepend` on a STATE-held List must splice at the front \
         inside the STATE block."
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "inplace_state_splice_item"),
        1,
        "plan-121-D: the STATE splice arm must have fired for `prepend` too."
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "inplace_state_splice_index"),
        0,
        "plan-121-D: a `prepend` is `SpliceAt::Front` and carries NO index, so it \
         must not allocate the index slot. Asserting this separates the two \
         spellings that share one arm."
    );
}

/// Paired must-not-change. The splice and grow lowerings are shared with the
/// plain-local and record-field containers, so an `InlineGrow` leaking into the
/// plain-local path would free a record that is not there.
#[test]
fn a_plain_local_splice_does_not_use_the_state_grow() {
    let plan = ncode(
        "p121d_plain_prepend",
        "IMPORT collections\n\
         FUNC mutate(v AS Integer) AS Integer\n\
        \x20 MUT xs AS List OF Integer = []\n\
        \x20 xs = collections::prepend(xs, v)\n\
        \x20 RETURN len(xs)\n\
         END FUNC\n\
         FUNC main AS Integer\n\
        \x20 RETURN mutate(1)\n\
         END FUNC\n",
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "inplace_state_splice_item"),
        0,
        "plan-121-D: a plain-local `prepend` must not take the STATE arm. The \
         splice lowering is shared, so an InlineGrow or a STATE write-back \
         leaking into this path would repoint and free a block that does not \
         exist here."
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "inline_state_ptr"),
        0,
        "plan-121-D: a plain local has no STATE pointer to open."
    );
}

// ---------------------------------------------------------------------------
// bug-487 — `G25`: an operand that can reach a `STATE` assignment.
//
// `mfb spec language resource-management` §15 makes `s.state.field = value`
// shorthand for `s.state = WITH s.state { field := value }`, whose target is a
// READ — and `mfb spec language memory-semantics` §14.6, "Reads produce owned
// values, not aliases into the buffer", makes that read a snapshot. So a `STATE`
// write performed while the operands are evaluated is overwritten by the store.
// An in-place arm mutating the live block instead kept that nested write, and —
// because a *growing* arm snapshots the STATE block pointer before lowering the
// operand — the nested write's realloc FREED the block the arm was holding
// (7-701-0001 / SIGSEGV).
//
// The gate has two halves and both are pinned here: it declines when an operand
// can reach a `STATE` assignment (however deep the call chain), and it does NOT
// decline for an ordinary user call that cannot — which is the 20 000x cliff
// `tests/codegen_inplace_append_call_result.rs` measures.
// ---------------------------------------------------------------------------

/// A stateful `fs::File` with a `List` STATE field, a state-mutating helper
/// `bump`, a state-free helper chain `outer`->`inner`, and a `mutate` body.
fn g25_src(body: &str) -> String {
    format!(
        "IMPORT fs\n\
         IMPORT collections\n\
         TYPE St\n\
        \x20 xs AS List OF Integer\n\
        \x20 n AS Integer\n\
         END TYPE\n\
         FUNC bump(f AS fs::File STATE St) AS Integer\n\
        \x20 f.state.n = f.state.n + 1\n\
        \x20 RETURN 7\n\
         END FUNC\n\
         FUNC relay(f AS fs::File STATE St) AS Integer\n\
        \x20 RETURN bump(f)\n\
         END FUNC\n\
         FUNC inner(v AS Integer) AS Integer\n\
        \x20 RETURN v + 1\n\
         END FUNC\n\
         FUNC outer(v AS Integer) AS Integer\n\
        \x20 RETURN inner(v) * 2\n\
         END FUNC\n\
         FUNC mutate(f AS fs::File STATE St, v AS Integer) AS Nothing\n\
        \x20 {body}\n\
         END FUNC\n\
         FUNC main AS Integer\n\
        \x20 RES f AS fs::File STATE St = fs::openFile(\"project.json\")\n\
        \x20 LET keepMutate = mutate\n\
        \x20 RETURN 0\n\
         END FUNC\n"
    )
}

/// RED for bug-487. The appended operand calls a function that assigns a `STATE`
/// field, so the in-place grow must decline and the whole-record replace must
/// run.
#[test]
fn state_field_append_whose_operand_reaches_a_state_assign_declines() {
    let plan = ncode(
        "bug487_direct",
        &g25_src("f.state.xs = collections::append(f.state.xs, bump(f))"),
    );
    assert_eq!(
        label_count(&plan, "_mfb_fn_mutate", "inline_append_write"),
        0,
        "bug-487 G25: `append(f.state.xs, bump(f))` must NOT grow the STATE block \
         in place. `bump` assigns a STATE field, so it reallocates and frees the \
         very block this arm snapshotted before lowering the operand."
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "state_assign_value"),
        1,
        "bug-487 G25: declining must fall through to the whole-record STATE \
         replace, whose operand snapshot (bug-496) reads `f.state.xs` into an \
         owned value before the operand runs -- §14.6."
    );
}

/// The gate is transitive. `relay` assigns no `STATE` itself; it calls `bump`,
/// which does. A one-level-deep check would admit this and reintroduce the
/// use-after-free.
#[test]
fn state_field_append_whose_operand_reaches_a_state_assign_transitively_declines() {
    let plan = ncode(
        "bug487_transitive",
        &g25_src("f.state.xs = collections::append(f.state.xs, relay(f))"),
    );
    assert_eq!(
        label_count(&plan, "_mfb_fn_mutate", "inline_append_write"),
        0,
        "bug-487 G25: the reachability question must follow the call graph. \
         `relay` assigns no STATE, but it calls `bump`, which does."
    );
}

/// POSITIVE PIN. The gate must not reject a valid program: a user call chain
/// that assigns no `STATE` anywhere still takes the in-place grow. This is the
/// half a guard written as "decline whenever the operand calls user code" would
/// break, re-opening the 20 000x cliff
/// `tests/codegen_inplace_append_call_result.rs::state_field_append_of_a_user_call_result_grows_in_place`
/// closed.
#[test]
fn state_field_append_whose_operand_call_chain_never_assigns_state_grows_in_place() {
    let plan = ncode(
        "bug487_positive",
        &g25_src("f.state.xs = collections::append(f.state.xs, outer(v))"),
    );
    assert!(
        label_count(&plan, "_mfb_fn_mutate", "inline_append_write") >= 1,
        "bug-487 G25 must stay narrow: `outer` calls `inner` and neither assigns \
         a STATE field, so nothing can reallocate the STATE block during the \
         operand and the in-place grow is still correct -- and still required, \
         because the fall-back rebuilds the whole STATE block per element."
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "state_assign_value"),
        0,
        "bug-487 G25 must stay narrow: a state-free user call chain must not be \
         pushed onto the whole-record replace path."
    );
}

/// The scalar STATE arm shares the defect and the gate. It re-loads the STATE
/// pointer after the operands, so it never dangled — but a nested write to a
/// field this statement does not update survived it, while the whole-state
/// `WITH` the statement is shorthand for discards it (§15, §14.6).
#[test]
fn scalar_state_field_whose_operand_reaches_a_state_assign_declines() {
    let plan = ncode("bug487_scalar", &g25_src("f.state.n = f.state.n + bump(f)"));
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "state_assign_value"),
        1,
        "bug-487 G25: a scalar STATE field assign whose operand reaches a STATE \
         assignment must fall through to the whole-record replace, so the record \
         it stores is built from the read taken before the operand ran."
    );
}

/// POSITIVE PIN for the scalar arm: an ordinary state-free call in the operand
/// keeps the in-place store. `scalar_state_field_assign_stores_in_place` above
/// pins the no-call case; this one pins that adding a call does not by itself
/// cost the fast path.
#[test]
fn scalar_state_field_whose_operand_never_assigns_state_stores_in_place() {
    let plan = ncode(
        "bug487_scalar_positive",
        &g25_src("f.state.n = f.state.n + outer(v)"),
    );
    assert_eq!(
        stack_slot_count(&plan, "_mfb_fn_mutate", "state_assign_value"),
        0,
        "bug-487 G25 must stay narrow: `outer`/`inner` assign no STATE, so the \
         scalar in-place store is still correct and must be kept."
    );
}
