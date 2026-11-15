//! bug-1529: after a successful `thread::transfer`, the sender's `moved|closed`
//! tombstone record is freed exactly once by the sender's cleanup, whatever holds
//! it: a resource-union binding, a `List OF RES` element passed to the transfer
//! directly or through an alias, a union list element, a union transferred under
//! an inline `TRAP`, and a worker sending to its parent.
//!
//! A `RES` binding of a concrete resource already retired a moved record at drop
//! (bug-854's `moved|closed` check, `emit_moved_record_retire`). The union drop's
//! record free skipped a moved record, and an owned-list drain reclaimed a node's
//! record through `emit_resource_block_reclaim`, which skips a moved one — so each
//! of those shapes left one 112-byte tombstone per transfer in the sender's arena.
//!
//! Every program runs under `--debug` at `-O0`..`-O3` and must print its total, end
//! with `live_bytes 0` in the `main` and `worker` arenas, and report no double free
//! in any arena. (The `thread_block` arena is not asserted: a union transfer leaves
//! 128 B per transfer there, bug-2101, a different site.)

#[path = "../common/mod.rs"]
mod common;

use common::debug_report::{arena_lines, build_debug_project_with, counter, run_ok};

const STREAM: &str = r#"IMPORT io
IMPORT thread
IMPORT fs
IMPORT tcp
IMPORT collections

UNION Stream
  fs::File
  tcp::Listener
END UNION

ISOLATED FUNC work(worker AS ThreadWorker OF String RES Stream TO Integer, n AS Integer) AS Integer
  MUT total = 0
  FOR i = 1 TO n
    RES s AS Stream = thread::accept(worker, 5000)
    MATCH s
      CASE fs::File(f)
        total = total + len(fs::readAll(f))
      CASE tcp::Listener(l)
        total = total + 1000
    END MATCH
  NEXT
  RETURN total
END FUNC
"#;

const FILE: &str = r#"IMPORT io
IMPORT thread
IMPORT fs
IMPORT collections

ISOLATED FUNC work(worker AS ThreadWorker OF String RES fs::File TO Integer, n AS Integer) AS Integer
  MUT total = 0
  FOR i = 1 TO n
    RES f AS fs::File = thread::accept(worker, 5000)
    total = total + len(fs::readAll(f))
  NEXT
  RETURN total
END FUNC
"#;

/// Build `prelude` + `main` at every level and assert the output and the arenas.
fn assert_tombstones_freed(name: &str, prelude: &str, main: &str, expected: &str) {
    let source = format!("{prelude}\n{main}");
    let project = common::temp_project(name, &source);
    for level in ["0", "1", "2", "3"] {
        let case = format!("{name} -O{level}");
        let exe = build_debug_project_with(&case, &project, &["-O", level]);
        let (stdout, stderr) = run_ok(&case, &exe);
        assert_eq!(stdout.trim_end(), expected, "{case}: output");
        let lines = arena_lines(&case, &stderr);
        for index in 0.. {
            let kind_key = format!("arena.{index}.kind ");
            let Some(kind) = lines.iter().find_map(|line| line.strip_prefix(&kind_key)) else {
                break;
            };
            assert_eq!(
                counter(&case, &lines, index, "double_free_skips"),
                0,
                "{case}: arena {index} ({kind}) double free"
            );
            if kind == "main" || kind == "worker" {
                assert_eq!(
                    counter(&case, &lines, index, "live_bytes"),
                    0,
                    "{case}: arena {index} ({kind}) keeps a tombstone: {lines:?}"
                );
            }
        }
    }
    let _ = std::fs::remove_dir_all(&project);
}

#[test]
fn a_transferred_union_binding_frees_its_tombstone() {
    assert_tombstones_freed(
        "b1529_union",
        STREAM,
        r#"FUNC main() AS Integer
  LET p = fs::tempDirectory() & "/b1529_union.txt"
  fs::writeText(p, "hello")
  RES t = thread::start(work, 20)
  FOR i = 1 TO 20
    RES s AS Stream = fs::open(p, "read")
    thread::transfer(t, s, 5000)
  NEXT
  io::print(toString(thread::waitFor(t)))
  RETURN 0
END FUNC
"#,
        "100",
    );
}

/// An inline-`TRAP` transfer is never retired statically (bug-899): only the
/// drop's run-time `moved|closed` check can see it succeeded.
#[test]
fn a_union_transferred_under_an_inline_trap_frees_its_tombstone() {
    assert_tombstones_freed(
        "b1529_trap",
        STREAM,
        r#"FUNC main() AS Integer
  LET p = fs::tempDirectory() & "/b1529_trap.txt"
  fs::writeText(p, "hello")
  RES t = thread::start(work, 20)
  MUT sent = 0
  FOR i = 1 TO 20
    RES s AS Stream = fs::open(p, "read")
    thread::transfer(t, s, 5000) TRAP(e)
      io::print("failed")
      RECOVER
    END TRAP
    sent = sent + 1
  NEXT
  io::print(toString(thread::waitFor(t)) & " " & toString(sent))
  RETURN 0
END FUNC
"#,
        "100 20",
    );
}

/// bug-650: the sender's STATE block goes with the tombstone.
#[test]
fn a_transferred_stateful_union_frees_its_tombstone_and_state() {
    assert_tombstones_freed(
        "b1529_state",
        r#"IMPORT io
IMPORT thread
IMPORT fs
IMPORT tcp

TYPE Cursor
  pos AS Integer
END TYPE

UNION Stream
  fs::File
  tcp::Listener
END UNION

ISOLATED FUNC work(worker AS ThreadWorker OF String RES Stream STATE Cursor TO Integer, n AS Integer) AS Integer
  MUT total = 0
  FOR i = 1 TO n
    RES s AS Stream STATE Cursor = thread::accept(worker, 5000)
    total = total + s.state.pos
  NEXT
  RETURN total
END FUNC
"#,
        r#"FUNC main() AS Integer
  LET p = fs::tempDirectory() & "/b1529_state.txt"
  fs::writeText(p, "hello")
  RES t = thread::start(work, 20)
  FOR i = 1 TO 20
    RES s AS Stream STATE Cursor = fs::open(p, "read")
    s.state.pos = i
    thread::transfer(t, s, 5000)
  NEXT
  io::print(toString(thread::waitFor(t)))
  RETURN 0
END FUNC
"#,
        "210",
    );
}

#[test]
fn a_transferred_list_element_frees_its_tombstone() {
    assert_tombstones_freed(
        "b1529_element",
        FILE,
        r#"FUNC main() AS Integer
  LET p = fs::tempDirectory() & "/b1529_element.txt"
  fs::writeText(p, "hello")
  RES t = thread::start(work, 20)
  FOR round = 1 TO 10
    MUT pool AS List OF RES fs::File = []
    FOR k = 1 TO 3
      RES f = fs::open(p, "read")
      pool = collections::append(pool, f)
    NEXT
    thread::transfer(t, collections::get(pool, 0), 5000)
    RES second = collections::get(pool, 1)
    thread::transfer(t, second, 5000)
  NEXT
  io::print(toString(thread::waitFor(t)))
  RETURN 0
END FUNC
"#,
        "100",
    );
}

#[test]
fn a_transferred_union_list_element_frees_its_tombstone() {
    assert_tombstones_freed(
        "b1529_union_element",
        STREAM,
        r#"FUNC main() AS Integer
  LET p = fs::tempDirectory() & "/b1529_union_element.txt"
  fs::writeText(p, "hello")
  RES t = thread::start(work, 20)
  FOR round = 1 TO 10
    MUT pool AS List OF RES Stream = []
    FOR k = 1 TO 2
      RES s AS Stream = fs::open(p, "read")
      pool = collections::append(pool, s)
    NEXT
    FOR EACH s IN pool
      thread::transfer(t, s, 5000)
    NEXT
  NEXT
  io::print(toString(thread::waitFor(t)))
  RETURN 0
END FUNC
"#,
        "100",
    );
}

/// The leak follows the sender: here the worker's arena held the tombstones.
#[test]
fn a_worker_sending_unions_to_its_parent_frees_its_tombstones() {
    assert_tombstones_freed(
        "b1529_worker",
        r#"IMPORT io
IMPORT thread
IMPORT fs
IMPORT tcp

UNION Stream
  fs::File
  tcp::Listener
END UNION

ISOLATED FUNC work(worker AS ThreadWorker OF String RES Stream TO Integer, p AS String) AS Integer
  FOR i = 1 TO 20
    RES s AS Stream = fs::open(p, "read")
    thread::transfer(worker, s, 5000)
  NEXT
  RETURN 0
END FUNC
"#,
        r#"FUNC main() AS Integer
  LET p = fs::tempDirectory() & "/b1529_worker.txt"
  fs::writeText(p, "hello")
  RES t = thread::start(work, p)
  MUT total = 0
  FOR i = 1 TO 20
    RES s AS Stream = thread::accept(t, 5000)
    MATCH s
      CASE fs::File(f)
        total = total + len(fs::readAll(f))
      CASE tcp::Listener(l)
        total = total + 1000
    END MATCH
  NEXT
  LET r = thread::waitFor(t)
  io::print(toString(total))
  RETURN 0
END FUNC
"#,
        "100",
    );
}
