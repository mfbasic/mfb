//! bug-1068, bug-1107: a module-level binding holds its value until the instance tears
//! down, and the teardown then frees it (owner rulings 2026-10-11, `mfb spec language
//! memory-semantics`; `mfb spec memory heap-values`). The teardown runs before the
//! `--debug` report is written, so a program whose only heap values are module-level
//! bindings ends with `live_bytes 0` and as many frees as allocations, with no
//! skipped (double) free. A built-in package's own module-level tables count: any
//! `crypto` use used to end with its 13 tables (4,592 bytes) live.
//!
//! The teardown frees ONLY what the module scope owns: the negative control runs a
//! function that leaks blocks (bug-1134's inline `TRAP` over a recursive record) with
//! and without a module-level binding, and both must end with the same bytes live.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use common::debug_report::{arena_lines, build_debug, counter, run_ok};

/// `(stdout, [alloc_calls, free_calls, live_bytes, double_free_skips])` of arena `index`.
fn run(name: &str, source: &str, index: usize) -> (String, [u64; 4]) {
    let exe = build_debug(name, source);
    let (stdout, stderr) = run_ok(name, &exe);
    let lines = arena_lines(name, &stderr);
    let read = |key: &str| counter(name, &lines, index, key);
    (
        stdout.trim().to_string(),
        [
            read("alloc_calls"),
            read("free_calls"),
            read("live_bytes"),
            read("double_free_skips"),
        ],
    )
}

fn assert_all_freed(name: &str, source: &str, index: usize, expected: &str) {
    let (stdout, [alloc, free, live, skips]) = run(name, source, index);
    assert_eq!(stdout, expected, "{name}: wrong output");
    assert!(alloc > 0, "{name}: arena {index} allocated nothing");
    assert_eq!(
        (alloc, live, skips),
        (free, 0, 0),
        "{name}: arena {index} ends with {alloc} allocations, {free} frees, {live} bytes live \
         and {skips} skipped frees; the teardown must free every module-level value once"
    );
}

/// bug-1068's six programs (`bugs/completed/bug-1068-*.md`), one per kind of
/// module-level binding.
const BUG_1068: &[(&str, &str, &str)] = &[
    (
        "g1_empty_list_of_res",
        "IMPORT io\nIMPORT fs\nIMPORT collections\n\
         MUT gKeep AS List OF RES fs::File = []\n\
         FUNC main AS Integer\n  io::print(toString(len(gKeep)))\n  RETURN 0\nEND FUNC\n",
        "0",
    ),
    (
        "g2_list_of_integer",
        "IMPORT io\nIMPORT collections\n\
         MUT gInts AS List OF Integer = []\n\
         FUNC main AS Integer\n  gInts = collections::append(gInts, 5)\n  \
         io::print(toString(len(gInts)))\n  RETURN 0\nEND FUNC\n",
        "1",
    ),
    (
        "g3_string",
        "IMPORT io\n\
         MUT gS AS String = \"a\"\n\
         FUNC main AS Integer\n  gS = gS & toString(len(gS))\n  io::print(gS)\n  RETURN 0\nEND FUNC\n",
        "a1",
    ),
    (
        "g4_list_holding_a_file",
        "IMPORT io\nIMPORT fs\nIMPORT collections\n\
         MUT gKeep AS List OF RES fs::File = []\n\
         FUNC main AS Integer\n  RES f AS fs::File = fs::createTempFile()\n  \
         gKeep = collections::append(gKeep, f)\n  io::print(toString(len(gKeep)))\n  RETURN 0\nEND FUNC\n",
        "1",
    ),
    (
        "g5_stateful_file",
        "IMPORT io\nIMPORT fs\n\
         TYPE Cur\n  n AS Integer\nEND TYPE\n\
         RES g AS fs::File STATE Cur = fs::createTempFile()\n\
         FUNC main AS Integer\n  io::print(toString(g.state.n))\n  RETURN 0\nEND FUNC\n",
        "0",
    ),
    (
        "g6_file",
        "IMPORT io\nIMPORT fs\n\
         RES g AS fs::File = fs::createTempFile()\n\
         FUNC main AS Integer\n  io::print(\"y\")\n  RETURN 0\nEND FUNC\n",
        "y",
    ),
];

#[test]
fn every_kind_of_module_level_binding_is_freed_at_exit() {
    for (name, source, expected) in BUG_1068 {
        assert_all_freed(&format!("teardown_{name}"), source, 0, expected);
    }
}

#[test]
fn a_user_global_list_literal_is_freed_at_exit() {
    assert_all_freed(
        "teardown_global_literal",
        "IMPORT io\n\
         LET table AS List OF Integer = [1, 2, 3, 4]\n\
         FUNC main() AS Integer\n  io::print(toString(len(table)))\n  RETURN 0\nEND FUNC\n",
        0,
        "4",
    );
}

/// bug-1107: the `crypto` package's module-level tables.
#[test]
fn the_crypto_packages_tables_are_freed_at_exit() {
    assert_all_freed(
        "teardown_crypto_random",
        "IMPORT crypto\nIMPORT io\n\
         FUNC main() AS Integer\n  io::print(toString(crypto::randomInt(1, 6) > 0))\n  \
         RETURN 0\nEND FUNC\n",
        0,
        "TRUE",
    );
    assert_all_freed(
        "teardown_crypto_seal",
        "IMPORT crypto\nIMPORT io\n\
         FUNC main() AS Nothing\n  \
         LET key AS List OF Byte = crypto::randomBytes(32)\n  \
         LET nonce AS List OF Byte = crypto::randomBytes(12)\n  \
         LET box AS crypto::Sealed = crypto::seal(crypto::SymmetricCipher.AES256GCM, key, nonce, \"hello\")\n  \
         LET back AS List OF Byte = crypto::open(crypto::SymmetricCipher.AES256GCM, key, nonce, box.ciphertext, box.tag)\n  \
         io::print(toString(len(back)))\nEND FUNC\n",
        0,
        "5",
    );
}

/// A string, a record, a map and a closure global, each replaced once.
#[test]
fn replaced_record_map_and_closure_globals_are_freed_at_exit() {
    assert_all_freed(
        "teardown_mixed_globals",
        "IMPORT io\n\
         TYPE R\n  name AS String\n  n AS Integer\nEND TYPE\n\
         MUT gF AS FUNC(Integer) AS Integer = LAMBDA(x AS Integer) -> x\n\
         MUT gR AS R = R[name := \"hello\", n := 1]\n\
         MUT gM AS Map OF String TO Integer = Map OF String TO Integer { \"a\" := 1 }\n\
         FUNC main AS Integer\n  LET k AS Integer = 5\n  \
         gF = LAMBDA(x AS Integer) -> x + k\n  gR = WITH gR { name := \"world!\" }\n  \
         io::print(toString(gF(1)) & gR.name & toString(len(gM)))\n  RETURN 0\nEND FUNC\n",
        0,
        "6world!1",
    );
}

/// A worker runs its own instance of the project (§13): its copies of the globals,
/// and a file it stores into one, are freed in the worker's arena when its entry
/// function returns.
#[test]
fn a_workers_own_globals_are_freed_when_it_returns() {
    let source = "IMPORT io\nIMPORT thread\nIMPORT fs\nIMPORT collections\n\
         LET table AS List OF Integer = [1, 2, 3, 4]\n\
         MUT gS AS String = \"x\"\n\
         MUT gFiles AS List OF RES fs::File = []\n\
         ISOLATED FUNC work(w AS ThreadWorker OF String TO Integer, seed AS String) AS Integer\n  \
         gS = gS & seed\n  RES f AS fs::File = fs::createTempFile()\n  \
         gFiles = collections::append(gFiles, f)\n  RETURN len(table) + len(gS)\nEND FUNC\n\
         FUNC main AS Integer\n  \
         RES a AS Thread OF String TO Integer = thread::start(work, \"a\")\n  \
         io::print(toString(thread::waitFor(a)))\n  RETURN 0\nEND FUNC\n";
    let exe = build_debug("teardown_worker", source);
    let (stdout, stderr) = run_ok("teardown_worker", &exe);
    assert_eq!(stdout.trim(), "6");
    let lines = arena_lines("teardown_worker", &stderr);
    let worker = (0..)
        .find(|index| {
            lines
                .iter()
                .any(|line| *line == format!("arena.{index}.kind worker"))
        })
        .expect("a worker arena");
    for index in [0, worker] {
        let read = |key: &str| counter("teardown_worker", &lines, index, key);
        assert_eq!(
            (
                read("alloc_calls"),
                read("live_bytes"),
                read("double_free_skips")
            ),
            (read("free_calls"), 0, 0),
            "arena {index} keeps module-level values live:\n{lines:#?}"
        );
    }
}

/// The negative control: a block a function leaks is still live at exit. The same
/// leaking program with a module-level binding added ends with exactly the bytes the
/// program without one does — the teardown frees the binding's value and nothing
/// else.
#[test]
fn a_block_a_function_leaks_is_still_live_at_exit() {
    let program = |global: &str| {
        format!(
            "IMPORT io\n\
             TYPE Node\n  v AS Integer\n  kids AS List OF Node\nEND TYPE\n\
             {global}\n\
             FUNC main() AS Integer\n  MUT n AS Integer = 0\n  \
             FOR i = 0 TO 9\n    LET t = Node[v := i, kids := []]\n    \
             LET xs = [t] TRAP(e)\n      RECOVER []\n    END TRAP\n    \
             n = n + len(xs)\n  NEXT\n  io::print(toString(n))\n  RETURN 0\nEND FUNC\n"
        )
    };
    let (out_bare, [_, _, live_bare, _]) = run("teardown_control_bare", &program(""), 0);
    let (out_global, [_, _, live_global, skips]) = run(
        "teardown_control_global",
        &program("LET table AS List OF Integer = [1, 2, 3, 4]"),
        0,
    );
    assert_eq!((out_bare.as_str(), out_global.as_str()), ("10", "10"));
    assert_eq!(skips, 0, "the teardown skipped a free");
    assert_eq!(
        live_global, live_bare,
        "with a module-level binding {live_global} bytes are live at exit, without one \
         {live_bare}: the teardown must free the binding's value and nothing a function leaked"
    );
}
