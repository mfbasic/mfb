//! bug-1925: three workers reaching one breakpoint at about the same time. Every
//! arrival is a reported stop of a named thread, and the program is never killed
//! by a SIGTRAP from a `brk` the debugger wrote. macOS: a `task_suspend` returns
//! while a thread can still be delivering its breakpoint exception, and a message
//! that died with the exception port made the kernel deliver SIGTRAP; a thread
//! suspended just before its `brk` was stepped over as if it had stopped there.

use super::*;

/// A `--debug -O0` build of three workers that each call `step1` `calls` times.
fn three_workers(calls: u32) -> PathBuf {
    let project = std::env::temp_dir().join(format!("mfb_dbg_three_{}", unique_nonce()));
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(
        project.join("project.json"),
        r#"{
  "name": "three",
  "version": "0.1.0",
  "mfb": "1.0",
  "kind": "executable",
  "sources": [{ "root": "src", "role": "main", "include": ["**/*.mfb"] }],
  "entry": "main",
  "targets": ["native"]
}
"#,
    )
    .unwrap();
    std::fs::write(
        project.join("src").join("main.mfb"),
        format!(
            "IMPORT io\nIMPORT thread\n\n\
             FUNC step1(acc AS Integer, i AS Integer) AS Integer\n  \
             RETURN (acc + i * 7) MOD 1000003\nEND FUNC\n\n\
             FUNC spin(n AS Integer) AS Integer\n  MUT acc AS Integer = 0\n  \
             FOR i = 1 TO n\n    acc = step1(acc, i)\n  NEXT\n  RETURN acc\nEND FUNC\n\n\
             ISOLATED FUNC worker(w AS ThreadWorker OF Nothing TO Integer, n AS Integer) AS Integer\n  \
             RETURN spin(n)\nEND FUNC\n\n\
             FUNC main() AS Integer\n  \
             RES a AS Thread OF Nothing TO Integer = thread::start(worker, {calls})\n  \
             RES b AS Thread OF Nothing TO Integer = thread::start(worker, {calls})\n  \
             RES c AS Thread OF Nothing TO Integer = thread::start(worker, {calls})\n  \
             io::print(\"a=\" & toString(thread::waitFor(a)))\n  \
             io::print(\"b=\" & toString(thread::waitFor(b)))\n  \
             io::print(\"c=\" & toString(thread::waitFor(c)))\n  \
             RETURN 0\nEND FUNC\n"
        ),
    )
    .unwrap();
    build_debug(&project, "three")
}

#[test]
fn concurrent_breakpoint_hits_are_all_stops_and_never_kill_the_program() {
    let mfb = signed_mfb();
    let binary = three_workers(1000);
    let mut session = Session::start(&mfb, &[binary.to_str().unwrap()]);
    session.until_prompt();
    session.send("bp step1 run\n");
    session.until_prompt();
    session.send("run\n");
    let run = session.until_prompt();
    assert!(!run.contains("T: -"), "a stop named no thread:\n{run}");
    assert!(
        run.contains(EXITED),
        "the program must run to its end, never be killed by a breakpoint's SIGTRAP:\n{}",
        run.lines().rev().take(20).collect::<Vec<_>>().join("\n")
    );
    assert_eq!(run.matches("--[BP] T: ").count(), 3000, "one stop per call");
    session.send("list breakpoint\n");
    let listing = body(&session.until_prompt());
    assert!(
        listing
            .iter()
            .any(|row| row.contains("| 3000 ") && row.contains("step1")),
        "{listing:?}"
    );
    session.send("q\n");
    let (code, _) = session.finish();
    assert_eq!(code, Some(0));
}
