//! plan-156-A Phase 1: a thread control block's block arena.
//!
//! Every value that crosses between a parent and its worker is deep-copied into the
//! control block's own arena: the seed at `thread::start`, each message at the enqueue,
//! the worker's result at its exit. The copy runs with the pinned arena register
//! pointed at the block arena for its length and restored afterwards; the block arena
//! is destroyed — every chunk it mapped returned to the OS — when the block is freed.
//!
//! These run under `--debug`, whose report registers every block arena as a
//! `thread_block` arena and counts its maps and unmaps, and prints the thread table.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use common::debug_report::{arena_lines, build_debug, counter, run_ok};

/// The `thread.` lines of the (last) report block on `stderr`, as `(key, value)`.
fn thread_lines(case: &str, stderr: &str) -> Vec<(String, u64)> {
    let at = stderr
        .rfind("mfb.debug.begin ")
        .unwrap_or_else(|| panic!("{case}: no report block on stderr:\n{stderr}"));
    stderr[at..]
        .lines()
        .take_while(|line| *line != "mfb.debug.end 1")
        .filter(|line| line.starts_with("thread."))
        .map(|line| {
            let (key, value) = line.split_once(' ').expect("key value");
            (key.to_string(), value.parse().expect("u64 value"))
        })
        .collect()
}

fn thread_value(case: &str, lines: &[(String, u64)], key: &str) -> u64 {
    lines
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| *v)
        .unwrap_or_else(|| panic!("{case}: no `{key}` line in {lines:?}"))
}

/// Indices of the registered `thread_block` arenas.
fn block_arenas(lines: &[String]) -> Vec<usize> {
    lines
        .iter()
        .filter_map(|line| {
            let rest = line.strip_prefix("arena.")?;
            let (index, kind) = rest.split_once(".kind ")?;
            (kind == "thread_block").then(|| index.parse().ok())?
        })
        .collect()
}

/// Every registered block arena gave everything it committed back to the OS
/// (plan-183-C: an arena takes memory by committing its slice, and its destruction
/// decommits it).
fn assert_block_arenas_unmapped(case: &str, lines: &[String], stderr: &str) -> usize {
    let blocks = block_arenas(lines);
    assert!(
        !blocks.is_empty(),
        "{case}: no thread_block arena registered:\n{stderr}"
    );
    for index in &blocks {
        let commits = counter(case, lines, *index, "commits");
        let peak = counter(case, lines, *index, "committed_peak_bytes");
        assert!(
            commits >= 1,
            "{case}: block arena {index} never committed memory"
        );
        assert_eq!(
            counter(case, lines, *index, "committed_bytes"),
            0,
            "{case}: block arena {index} kept memory committed"
        );
        assert!(
            counter(case, lines, *index, "decommitted_bytes") >= peak,
            "{case}: block arena {index} kept bytes committed"
        );
    }
    blocks.len()
}

/// 10,000 threads, one after another, whose seeds and results are the three block
/// shapes — a `String`, a record holding a list, and a union — each checked by value
/// on the parent side.
const SHAPES: &str = r#"IMPORT collections
IMPORT io
IMPORT thread

TYPE Bag
  label AS String
  items AS List OF String
END TYPE

TYPE Hit
  text AS String
END TYPE

TYPE Miss
  code AS Integer
END TYPE

UNION Outcome
  Hit
  Miss
END UNION

ISOLATED FUNC echo(w AS ThreadWorker OF String TO String, seed AS String) AS String
  RETURN seed & "!"
END FUNC

ISOLATED FUNC grow(w AS ThreadWorker OF String TO Bag, seed AS Bag) AS Bag
  MUT items AS List OF String = seed.items
  items = collections::append(items, seed.label)
  RETURN Bag[seed.label & "+", items]
END FUNC

ISOLATED FUNC pick(w AS ThreadWorker OF String TO Outcome, seed AS Outcome) AS Outcome
  MATCH seed
    CASE Hit(h)
      RETURN Miss[len(h.text)]
    CASE Miss(m)
      RETURN Hit["code" & toString(m.code)]
  END MATCH
END FUNC

FUNC main AS Integer
  MUT total AS Integer = 0
  MUT i AS Integer = 0
  WHILE i < 10000
    RES a AS Thread OF String TO String = thread::start(echo, "n" & toString(i))
    LET s AS String = thread::waitFor(a)
    total = total + len(s)
    RES b AS Thread OF String TO Bag = thread::start(grow, Bag["x", ["p", "q"]])
    LET bag AS Bag = thread::waitFor(b)
    total = total + len(bag.items) + len(bag.label)
    LET seedHit AS Outcome = Hit["abc"]
    RES c AS Thread OF String TO Outcome = thread::start(pick, seedHit)
    LET o AS Outcome = thread::waitFor(c)
    MATCH o
      CASE Miss(m)
        total = total + m.code
      CASE Hit(h)
        total = total + 1000000
    END MATCH
    i = i + 1
  END WHILE
  io::print(toString(total))
  RETURN 0
END FUNC
"#;

#[test]
fn seeds_and_results_round_trip_through_the_block_arena() {
    let exe = build_debug("thread_block_arena_shapes", SHAPES);
    let (stdout, stderr) = run_ok("shapes", &exe);
    // Per iteration: len("n<i>!") + (3 items + len("x+")=2) + len("abc")=3.
    let expected: u64 = (0..10_000u64)
        .map(|i| (i.to_string().len() as u64 + 2) + 5 + 3)
        .sum();
    assert_eq!(stdout, format!("{expected}\n"), "the values crossed intact");
    let lines = arena_lines("shapes", &stderr);
    let blocks = assert_block_arenas_unmapped("shapes", &lines, &stderr);
    assert!(
        blocks >= 100,
        "only {blocks} block arenas were registered:\n{stderr}"
    );
    let table = thread_lines("shapes", &stderr);
    assert_eq!(
        thread_value("shapes", &table, "thread.table_live"),
        0,
        "every control block was freed:\n{stderr}"
    );
    // Each iteration's three handles live until its scope ends, so three blocks are
    // alive at once and the freed slots are reused by the next iteration.
    assert_eq!(
        thread_value("shapes", &table, "thread.table_high"),
        3,
        "the freed slots were reused:\n{stderr}"
    );
}

/// One worker exchanging 20,000 messages each way: the block arena holds each message
/// only until the reader's next read drops it, so its peak stays a handful of messages
/// no matter how many cross.
const MESSAGES: &str = r#"IMPORT io
IMPORT thread

ISOLATED FUNC relay(w AS ThreadWorker OF String TO Integer, seed AS String) AS Integer
  MUT n AS Integer = 0
  MUT i AS Integer = 0
  WHILE i < 20000
    LET m AS String = thread::receive(w)
    n = n + len(m)
    thread::send(w, m & seed)
    i = i + 1
  END WHILE
  RETURN n
END FUNC

FUNC main AS Integer
  RES t AS Thread OF String TO Integer = thread::start(relay, "?", 4, 4)
  MUT back AS Integer = 0
  MUT i AS Integer = 0
  WHILE i < 20000
    thread::send(t, "message-" & toString(i MOD 10))
    LET r AS String = thread::receive(t)
    back = back + len(r)
    i = i + 1
  END WHILE
  io::print(toString(thread::waitFor(t)) & " " & toString(back))
  RETURN 0
END FUNC
"#;

#[test]
fn a_long_message_exchange_keeps_the_block_arena_small() {
    let exe = build_debug("thread_block_arena_messages", MESSAGES);
    let (stdout, stderr) = run_ok("messages", &exe);
    assert_eq!(stdout, "180000 200000\n", "every message crossed intact");
    let lines = arena_lines("messages", &stderr);
    let blocks = block_arenas(&lines);
    assert_eq!(blocks.len(), 1, "one thread, one block arena:\n{stderr}");
    assert_block_arenas_unmapped("messages", &lines, &stderr);
    // 40,000 messages of 18-19 bytes crossed; unreclaimed they would be ~1 MB. Two
    // 4-slot queues plus the seed, the result and one retired message per queue is a
    // few hundred bytes.
    let peak = counter("messages", &lines, blocks[0], "peak_live_bytes");
    assert!(
        peak < 4096,
        "the block arena's peak was {peak} bytes: messages are not dropped:\n{stderr}"
    );
}

/// A resource transferred to a worker that never accepts it is still closed: the
/// block's final release drops every message its queues still own, and a resource's
/// drop closes a handle that is still open. 200 such transfers under a 64-descriptor
/// limit fail to open their file once the handles leak.
const UNACCEPTED: &str = r#"IMPORT io
IMPORT os
IMPORT thread
IMPORT fs

ISOLATED FUNC ignore(w AS ThreadWorker OF RES fs::File TO Integer, seed AS String) AS Integer
  os::sleep(20)
  RETURN len(seed)
END FUNC

FUNC main AS Integer
  MUT i AS Integer = 0
  MUT n AS Integer = 0
  WHILE i < 200
    RES t AS Thread OF RES fs::File TO Integer = thread::start(ignore, "seed")
    RES f AS fs::File = fs::openFile("{PATH}")
    thread::transfer(t, f)
    n = n + thread::waitFor(t)
    i = i + 1
  END WHILE
  io::print(toString(n))
  RETURN 0
END FUNC
"#;

#[test]
fn an_unaccepted_transfer_is_closed_when_the_thread_is_freed() {
    let project = common::temp_project("thread_block_arena_unaccepted", "");
    let path = project.join("project.json");
    let source = UNACCEPTED.replace("{PATH}", &path.to_string_lossy());
    std::fs::write(project.join("src").join("main.mfb"), source).expect("write source");
    let exe = common::build_project(&project);
    let output = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("ulimit -n 64 && exec '{}'", exe.display()))
        .output()
        .expect("run under a descriptor limit");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout == "800\n",
        "unaccepted transfers leaked their handles: {}\n{stdout}{}",
        common::exit_description(&output.status),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The sender's record of a transferred resource is freed at its binding's scope exit
/// even when the binding came from an inline `TRAP` — which binds the name as an alias
/// of the desugar's owning temporary, so the transfer must retire the OWNER's cleanup.
const TRAPPED_TRANSFER: &str = r#"IMPORT io
IMPORT thread
IMPORT fs

ISOLATED FUNC sink(w AS ThreadWorker OF RES fs::File TO Integer, seed AS String) AS Integer
  MUT n AS Integer = 0
  DO
    RES f AS fs::File = thread::accept(w) TRAP(e)
      EXIT DO
    END TRAP
    n = n + 1
    fs::close(f)
  LOOP UNTIL n = {N}
  RETURN n
END FUNC

FUNC main AS Integer
  RES t AS Thread OF RES fs::File TO Integer = thread::start(sink, "s")
  MUT i AS Integer = 0
  WHILE i < {N}
    RES f AS fs::File = fs::openFile("{PATH}") TRAP(e)
      CONTINUE WHILE
    END TRAP
    thread::transfer(t, f) TRAP(e)
      RECOVER
    END TRAP
    i = i + 1
  END WHILE
  io::print(toString(thread::waitFor(t)))
  RETURN 0
END FUNC
"#;

fn trapped_transfer_live_bytes(count: u64) -> u64 {
    let name = format!("thread_block_arena_trapped_transfer_{count}");
    let project = common::temp_project(&name, "");
    let path = project.join("project.json");
    let source = TRAPPED_TRANSFER
        .replace("{N}", &count.to_string())
        .replace("{PATH}", &path.to_string_lossy());
    std::fs::write(project.join("src").join("main.mfb"), source).expect("write source");
    let exe = common::debug_report::build_debug_project(&name, &project);
    let (stdout, stderr) = run_ok(&name, &exe);
    assert_eq!(
        stdout,
        format!("{count}\n"),
        "{name}: every transfer arrived"
    );
    counter(&name, &arena_lines(&name, &stderr), 0, "live_bytes")
}

#[test]
fn a_trapped_bind_transfer_frees_the_senders_record() {
    let small = trapped_transfer_live_bytes(100);
    let large = trapped_transfer_live_bytes(1000);
    assert_eq!(
        small, large,
        "the sender's arena grew with the number of transfers ({small} -> {large})"
    );
}

/// An inline `TRAP` on `thread::waitFor` of a worker that FAILS reaches its handler.
///
/// The worker's error arrives with the worker's own tag — `3` when it parked an
/// `Error` block, which lives in the worker's arena, not in this thread's
/// current-error slot. The inline-`TRAP` assembly adopted that empty slot, built
/// its `Result` around a null `Error`, and the program died on SIGSEGV whether the
/// handler read `e`, ignored it, or returned. A function-level `TRAP` (whose
/// `emit_finalize_worker_error_source` makes the error loose) was unaffected — it
/// is the oracle here.
#[test]
fn an_inline_trapped_wait_for_of_a_failing_worker_reaches_its_handler() {
    let source = r#"IMPORT io
IMPORT thread

ISOLATED FUNC worker(w AS ThreadWorker OF Integer TO Integer, seed AS Integer) AS Integer
  IF seed < 0 THEN
    FAIL error(77050002, "worker failed")
  END IF
  RETURN seed + 1
END FUNC

FUNC readsError(x AS Integer) AS String
  RES t AS Thread OF Integer TO Integer = thread::start(worker, x)
  LET r AS Integer = thread::waitFor(t) TRAP(e)
    RETURN "inline " & toString(e.code) & " " & e.message
  END TRAP
  RETURN "ok " & toString(r)
END FUNC

FUNC ignoresError(x AS Integer) AS String
  RES t AS Thread OF Integer TO Integer = thread::start(worker, x)
  LET r AS Integer = thread::waitFor(t) TRAP(e)
    RECOVER -1
  END TRAP
  RETURN "recovered " & toString(r)
END FUNC

FUNC functionLevel(x AS Integer) AS String
  RES t AS Thread OF Integer TO Integer = thread::start(worker, x)
  LET r AS Integer = thread::waitFor(t)
  RETURN "ok " & toString(r)
TRAP(e)
  RETURN "inline " & toString(e.code) & " " & e.message
END TRAP
END FUNC

FUNC main AS Integer
  FOR i = 1 TO 20
    MUT seed AS Integer = i
    IF i MOD 2 = 1 THEN
      seed = 0 - i
    END IF
    LET a AS String = readsError(seed)
    LET b AS String = functionLevel(seed)
    IF a <> b THEN
      io::print("MISMATCH " & a & " / " & b)
    END IF
    io::print(a & " | " & ignoresError(seed))
  NEXT
  RETURN 0
END FUNC
"#;
    let exe = build_debug("thread_inline_trap_failing_worker", source);
    let (stdout, stderr) = run_ok("inline-trapped waitFor", &exe);
    assert!(!stdout.contains("MISMATCH"), "{stdout}");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 20, "{stdout}");
    assert_eq!(lines[0], "inline 77050002 worker failed | recovered -1");
    assert_eq!(lines[1], "ok 3 | recovered 3");
    let arena = arena_lines("inline-trapped waitFor", &stderr);
    assert_eq!(
        counter("inline-trapped waitFor", &arena, 0, "live_bytes"),
        0,
        "the trapped worker errors are freed:\n{stderr}"
    );
}

/// bug-2101: a resource UNION transferred to a worker leaves nothing in the block
/// arena once it is accepted. The queue holds a copy of the union's 16-byte box and of
/// its variant's record; the read helper drops the previous message on the next
/// read, by the message type's drop function, as it drops a bare resource's record.
const UNION_TRANSFERS: &str = r#"IMPORT io
IMPORT thread
IMPORT fs
IMPORT tcp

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

FUNC main() AS Integer
  RES t = thread::start(work, {N})
  FOR i = 1 TO {N}
    RES s AS Stream = fs::open("{PATH}", "read")
    thread::transfer(t, s, 5000)
  NEXT
  io::print(toString(thread::waitFor(t)))
  RETURN 0
END FUNC
"#;

fn union_transfer_block_live_bytes(count: u64) -> u64 {
    let name = format!("thread_block_arena_union_transfer_{count}");
    let project = common::temp_project(&name, "");
    let path = project.join("data.txt");
    std::fs::write(&path, "hello").expect("write data");
    let source = UNION_TRANSFERS
        .replace("{N}", &count.to_string())
        .replace("{PATH}", &path.to_string_lossy());
    std::fs::write(project.join("src").join("main.mfb"), source).expect("write source");
    let exe = common::debug_report::build_debug_project(&name, &project);
    let (stdout, stderr) = run_ok(&name, &exe);
    assert_eq!(
        stdout,
        format!("{}\n", 5 * count),
        "{name}: every transfer arrived"
    );
    let lines = arena_lines(&name, &stderr);
    let blocks = block_arenas(&lines);
    assert_eq!(
        blocks.len(),
        1,
        "{name}: one thread, one block arena:\n{stderr}"
    );
    for index in 0.. {
        let key = format!("arena.{index}.kind ");
        let Some(kind) = lines.iter().find_map(|line| line.strip_prefix(&key)) else {
            break;
        };
        assert_eq!(
            counter(&name, &lines, index, "double_free_skips"),
            0,
            "{name}: arena {index} ({kind}) double free"
        );
    }
    let _ = std::fs::remove_dir_all(&project);
    counter(&name, &lines, blocks[0], "live_bytes")
}

#[test]
fn accepted_union_transfers_leave_nothing_in_the_block_arena() {
    let small = union_transfer_block_live_bytes(20);
    let large = union_transfer_block_live_bytes(200);
    assert_eq!(
        small, large,
        "the block arena grew with the number of union transfers ({small} -> {large})"
    );
}

/// bug-2101: the same drop closes a union transfer nobody accepted, as it closes a
/// bare resource's (`an_unaccepted_transfer_is_closed_when_the_thread_is_freed`).
const UNACCEPTED_UNION: &str = r#"IMPORT io
IMPORT os
IMPORT thread
IMPORT fs
IMPORT tcp

UNION Stream
  fs::File
  tcp::Listener
END UNION

ISOLATED FUNC ignore(w AS ThreadWorker OF RES Stream TO Integer, seed AS String) AS Integer
  os::sleep(20)
  RETURN len(seed)
END FUNC

FUNC main AS Integer
  MUT i AS Integer = 0
  MUT n AS Integer = 0
  WHILE i < 200
    RES t AS Thread OF RES Stream TO Integer = thread::start(ignore, "seed")
    RES s AS Stream = fs::openFile("{PATH}")
    thread::transfer(t, s)
    n = n + thread::waitFor(t)
    i = i + 1
  END WHILE
  io::print(toString(n))
  RETURN 0
END FUNC
"#;

#[test]
fn an_unaccepted_union_transfer_is_closed_when_the_thread_is_freed() {
    let project = common::temp_project("thread_block_arena_unaccepted_union", "");
    let path = project.join("project.json");
    let source = UNACCEPTED_UNION.replace("{PATH}", &path.to_string_lossy());
    std::fs::write(project.join("src").join("main.mfb"), source).expect("write source");
    let exe = common::build_project(&project);
    let output = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("ulimit -n 64 && exec '{}'", exe.display()))
        .output()
        .expect("run under a descriptor limit");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout == "800\n",
        "unaccepted union transfers leaked their handles: {}\n{stdout}{}",
        common::exit_description(&output.status),
        String::from_utf8_lossy(&output.stderr)
    );
}
