//! Reserve then shrink (bug-1009, bug-1010, bug-1011): a builder whose input only
//! BOUNDS its result reserves once at that bound and, before it returns, shrinks the
//! result to exactly what it holds (`mfb spec memory collections`, *Capacity Headroom
//! and Growth*). Nothing input-sized outlives the call.
//!
//! Each case builds its input in a helper, `fill`, and stores the builder's result in
//! a module-level `MUT`; when `fill` returns only the result is live. `main` then
//! allocates one `PROBE`-byte string, larger than anything a builder call holds at its
//! peak, so the run's `arena.0.peak_live_bytes` is the probe plus exactly the bytes the
//! result retains (and the same few bytes in every program). The result cannot be read
//! from the exit's `live_bytes`: the instance teardown frees a module-level binding's
//! value before the report is written (bug-1068).
//! Every case is paired with a control: the same builder over an input whose bound is
//! already exact (an input with no duplicates to collapse, no overlap, nothing to
//! reject, payloads no longer than the results), which gives a result holding the same
//! elements in an exactly full block. The two must retain the same bytes. Before the
//! fix a duplicate-heavy `toSet` retained its 100,000-slot reservation (about 7.2 MB
//! for one element), a fully overlapping `merge` a second copy of the entry table, an
//! all-rejecting `filter` 50,000 entries and their payload bytes, and a
//! payload-shrinking `transform` the source's 4 MB of payload.
//!
//! A second test per builder runs an input whose bound IS the result (all distinct,
//! disjoint, all kept, same-size payloads) and checks contents and order: the shrink
//! step must leave such a result, and every other one, element for element unchanged.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

/// `(stdout, peak live bytes)` of one `--debug` run.
fn run(name: &str, source: &str) -> (String, u64) {
    let exe = common::debug_report::build_debug(name, source);
    let (stdout, stderr) = common::debug_report::run_ok(name, &exe);
    let lines = common::debug_report::arena_lines(name, &stderr);
    let peak = common::debug_report::counter(name, &lines, 0, "peak_live_bytes");
    (stdout.trim().to_string(), peak)
}

/// The probe `main` allocates once the result is all that is live: 64 MiB, several
/// times the most any case holds while it builds (the duplicate-heavy `toSet` holds
/// its 100,000-element input and its reservation, about 9 MB).
const PROBE: u64 = 64 << 20;

/// One program: `decl` is the module-level result, `body` builds the input and
/// assigns the result inside `fill`; `main` calls `fill`, then allocates the probe.
/// The probe's length is tested so the string is built, and prints nothing.
fn program(imports: &str, decl: &str, helpers: &str, body: &str) -> String {
    format!(
        "{imports}\n{decl}\n{helpers}\nFUNC fill() AS Nothing\n{body}\nEND FUNC\n\n\
         FUNC main() AS Integer\n  fill()\n  \
         LET probe AS String = strings::repeat(\"p\", {PROBE})\n  \
         IF len(probe) <> {PROBE} THEN\n    io::print(\"probe\")\n  END IF\n  RETURN 0\nEND FUNC\n"
    )
}

/// The case and its control retain the same bytes and print the same thing.
fn assert_same_retained(name: &str, case: (String, u64), control: (String, u64)) {
    assert_eq!(
        case.0, control.0,
        "{name}: the case and its control print different results"
    );
    assert_eq!(
        case.1, control.1,
        "{name}: with the probe live the peak is {} bytes, but with the same elements in \
         an exactly full block it is {} — the input-sized reservation outlived the call",
        case.1, control.1
    );
}

const COLLECTIONS: &str = "IMPORT collections\nIMPORT io\nIMPORT strings";

// ---- bug-1009: toSet --------------------------------------------------------------

#[test]
fn a_duplicate_heavy_to_set_retains_only_its_distinct_elements() {
    let decl = "MUT keep AS Set OF Integer = Set OF Integer { }";
    let case = program(
        COLLECTIONS,
        decl,
        "",
        "  MUT xs AS List OF Integer = []\n  \
         FOR i = 0 TO 99999\n    xs = collections::append(xs, 7)\n  NEXT\n  \
         keep = collections::toSet(xs)\n  io::print(toString(len(keep)))",
    );
    let control = program(
        COLLECTIONS,
        decl,
        "",
        "  MUT xs AS List OF Integer = [7]\n  \
         keep = collections::toSet(xs)\n  io::print(toString(len(keep)))",
    );
    assert_same_retained(
        "toSet duplicates",
        run("shrink_toset_dup", &case),
        run("shrink_toset_dup_control", &control),
    );
}

#[test]
fn an_all_distinct_to_set_keeps_its_elements_in_first_occurrence_order() {
    let source = program(
        COLLECTIONS,
        "MUT keep AS Set OF Integer = Set OF Integer { }",
        "",
        "  MUT xs AS List OF Integer = []\n  \
         FOR i = 0 TO 999\n    xs = collections::append(xs, (i * 7919) MOD 1000)\n  NEXT\n  \
         xs = collections::append(xs, 0)\n  \
         keep = collections::toSet(xs)\n  \
         MUT out AS String = toString(len(keep))\n  MUT n AS Integer = 0\n  \
         FOR EACH x IN keep\n    IF n < 5 THEN\n      out = out & \" \" & toString(x)\n    END IF\n    \
         n = n + 1\n  NEXT\n  \
         io::print(out & \" \" & toString(collections::contains(keep, 999)))",
    );
    let (stdout, _) = run("shrink_toset_unique", &source);
    assert_eq!(stdout, "1000 0 919 838 757 676 TRUE");
}

// ---- bug-1010: merge --------------------------------------------------------------

const MERGE_DECL: &str = "MUT keep AS Map OF String TO Integer = Map OF String TO Integer { }";

#[test]
fn a_fully_overlapping_merge_retains_only_the_union() {
    let case = program(
        COLLECTIONS,
        MERGE_DECL,
        "",
        "  MUT a AS Map OF String TO Integer = Map OF String TO Integer { }\n  \
         MUT b AS Map OF String TO Integer = Map OF String TO Integer { }\n  \
         FOR i = 0 TO 9999\n    LET k AS String = toString(i)\n    \
         a = collections::set(a, k, i)\n    b = collections::set(b, k, i + 1)\n  NEXT\n  \
         keep = collections::merge(a, b, TRUE)\n  \
         io::print(toString(len(keep)) & \" \" & toString(collections::get(keep, \"9999\")))",
    );
    let control = program(
        COLLECTIONS,
        MERGE_DECL,
        "",
        "  MUT a AS Map OF String TO Integer = Map OF String TO Integer { }\n  \
         MUT b AS Map OF String TO Integer = Map OF String TO Integer { }\n  \
         FOR i = 0 TO 9999\n    LET k AS String = toString(i)\n    \
         a = collections::set(a, k, i + 1)\n  NEXT\n  \
         keep = collections::merge(a, b, TRUE)\n  \
         io::print(toString(len(keep)) & \" \" & toString(collections::get(keep, \"9999\")))",
    );
    assert_same_retained(
        "merge overlap",
        run("shrink_merge_overlap", &case),
        run("shrink_merge_overlap_control", &control),
    );
}

#[test]
fn a_disjoint_merge_keeps_every_entry_in_order() {
    let source = program(
        COLLECTIONS,
        MERGE_DECL,
        "",
        "  MUT a AS Map OF String TO Integer = Map OF String TO Integer { \"x\" := 1, \"y\" := 2 }\n  \
         MUT b AS Map OF String TO Integer = Map OF String TO Integer { \"y\" := 20, \"w\" := 4, \"z\" := 5 }\n  \
         keep = collections::merge(a, b, TRUE)\n  \
         MUT out AS String = toString(len(keep))\n  \
         FOR EACH e IN keep\n    out = out & \" \" & e.key & \"=\" & toString(e.value)\n  NEXT\n  \
         io::print(out & \" \" & toString(collections::get(keep, \"z\")))",
    );
    let (stdout, _) = run("shrink_merge_disjoint", &source);
    assert_eq!(stdout, "4 x=1 y=20 w=4 z=5 5");
}

// ---- bug-1011: filter / transform -------------------------------------------------

const LIST_DECL: &str = "MUT keep AS List OF String = []";
const STRING_HELPERS: &str = "FUNC reject(value AS String) AS Boolean\n  RETURN FALSE\nEND FUNC\n\
FUNC blank(value AS String) AS String\n  RETURN \"\"\nEND FUNC\n";

#[test]
fn an_all_rejecting_filter_retains_no_reservation() {
    let case = program(
        COLLECTIONS,
        LIST_DECL,
        STRING_HELPERS,
        "  MUT xs AS List OF String = []\n  \
         FOR i = 0 TO 49999\n    xs = collections::append(xs, \"x\")\n  NEXT\n  \
         keep = collections::filter(xs, reject)\n  io::print(toString(len(keep)))",
    );
    let control = program(
        COLLECTIONS,
        LIST_DECL,
        STRING_HELPERS,
        "  MUT xs AS List OF String = []\n  \
         keep = collections::filter(xs, reject)\n  io::print(toString(len(keep)))",
    );
    assert_same_retained(
        "filter rejects all",
        run("shrink_filter_reject", &case),
        run("shrink_filter_reject_control", &control),
    );
}

#[test]
fn a_payload_shrinking_transform_retains_no_source_sized_data() {
    let case = program(
        COLLECTIONS,
        LIST_DECL,
        STRING_HELPERS,
        "  LET long AS String = strings::repeat(\"x\", 4096)\n  \
         LET xs AS List OF String = collections::repeat([], long, 1000)\n  \
         keep = collections::transform(xs, blank)\n  io::print(toString(len(keep)))",
    );
    let control = program(
        COLLECTIONS,
        LIST_DECL,
        STRING_HELPERS,
        "  LET xs AS List OF String = collections::repeat([], \"\", 1000)\n  \
         keep = collections::transform(xs, blank)\n  io::print(toString(len(keep)))",
    );
    assert_same_retained(
        "transform shrinks payloads",
        run("shrink_transform_payload", &case),
        run("shrink_transform_payload_control", &control),
    );
}

#[test]
fn an_all_kept_filter_and_a_same_size_transform_keep_their_elements_in_order() {
    let source = program(
        COLLECTIONS,
        LIST_DECL,
        "FUNC keepAll(value AS String) AS Boolean\n  RETURN TRUE\nEND FUNC\n\
         FUNC shout(value AS String) AS String\n  RETURN strings::upper(value)\nEND FUNC\n\
         FUNC longer(value AS String) AS String\n  RETURN value & value\nEND FUNC\n\
         FUNC short(value AS String) AS Boolean\n  RETURN len(value) < 3\nEND FUNC\n",
        "  LET xs AS List OF String = [\"ab\", \"cde\", \"f\", \"ghij\"]\n  \
         keep = collections::filter(xs, keepAll)\n  \
         LET up AS List OF String = collections::transform(keep, shout)\n  \
         LET twice AS List OF String = collections::transform(xs, longer)\n  \
         LET some AS List OF String = collections::filter(xs, short)\n  \
         io::print(strings::join(keep, \",\") & \" \" & strings::join(up, \",\") & \" \" & \
         strings::join(twice, \",\") & \" \" & strings::join(some, \",\"))",
    );
    let (stdout, _) = run("shrink_list_kept", &source);
    assert_eq!(
        stdout,
        "ab,cde,f,ghij AB,CDE,F,GHIJ abab,cdecde,ff,ghijghij ab,f"
    );
}
