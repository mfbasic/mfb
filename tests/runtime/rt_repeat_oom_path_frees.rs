//! bug-1543: a `collections::repeat` that fails with `ErrOutOfMemory` frees what it built.
//!
//! The copying form takes a tight copy of the list and runs the shared in-place core on
//! it; the core's size check and its failed allocation both raise `ErrOutOfMemory`, and
//! the private copy — owned by nobody else — was never dropped. A loop that keeps hitting
//! the error leaked one list-sized block per call. Every row below traps an oversized
//! `repeat` (or a validation failure, the control) in a loop and the program must end with
//! `arena.0.live_bytes 0`.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::process::Command;

fn live_bytes(name: &str, preamble: &str, body: &str) -> u64 {
    let source = format!(
        "IMPORT io\nIMPORT collections\n\n{preamble}\n\
         FUNC main() AS Nothing\n  \
         LET mx = 9223372036854775807\n{body}\nEND FUNC\n"
    );
    let project = common::temp_project(name, &source);
    let output = Command::new(common::mfb_exe())
        .arg("build")
        .arg("--debug")
        .arg(&project)
        .output()
        .expect("run mfb build --debug");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{name}: build failed:\n{stdout}");
    let exe = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("Wrote executable to "))
        .find(|path| path.ends_with(common::host_executable_suffix()))
        .or_else(|| {
            stdout
                .lines()
                .find_map(|line| line.strip_prefix("Wrote executable to "))
        })
        .expect("an executable");
    let run = Command::new(exe).output().expect("run the program");
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{name}: program failed:\n{err}");
    err.lines()
        .find_map(|l| l.strip_prefix("arena.0.live_bytes "))
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or_else(|| panic!("{name}: no arena.0.live_bytes:\n{err}"))
}

#[test]
fn a_repeat_that_fails_leaves_no_block_live() {
    let rows: [(&str, &str, &str); 12] = [
        (
            "repeat_oom_overflow",
            "",
            "  LET xs = [1, 2, 3, 4, 5]\n  FOR i = 1 TO 100\n    LET b = collections::repeat(xs, 0, mx) TRAP(e)\n      RECOVER []\n    END TRAP\n  NEXT",
        ),
        (
            "repeat_oom_overflow_start",
            "",
            "  LET xs = [1, 2, 3, 4, 5]\n  FOR i = 1 TO 100\n    LET b = collections::repeat(xs, 0, mx - 2, 3) TRAP(e)\n      RECOVER []\n    END TRAP\n  NEXT",
        ),
        (
            "repeat_oom_alloc_fails",
            "",
            "  LET xs = [1, 2, 3, 4, 5]\n  FOR i = 1 TO 100\n    LET b = collections::repeat(xs, 0, 1000000000000) TRAP(e)\n      RECOVER []\n    END TRAP\n  NEXT",
        ),
        (
            "repeat_oom_strings",
            "",
            "  LET ss = [\"a\", \"b\"]\n  FOR i = 1 TO 100\n    LET b = collections::repeat(ss, \"q\", mx) TRAP(e)\n      RECOVER []\n    END TRAP\n  NEXT",
        ),
        (
            "repeat_oom_self_update",
            "",
            "  MUT xs = [1, 2, 3, 4, 5]\n  FOR i = 1 TO 50\n    xs = collections::repeat(xs, 7, mx - 2, 3) TRAP(e)\n      RECOVER xs\n    END TRAP\n  NEXT",
        ),
        (
            "repeat_oom_self_update_literal",
            "",
            "  MUT xs = [1, 2, 3, 4, 5]\n  FOR i = 1 TO 50\n    xs = collections::repeat(xs, 7, mx - 2, 3) TRAP(e)\n      RECOVER [1, 2, 3, 4, 5]\n    END TRAP\n  NEXT",
        ),
        (
            "repeat_oom_self_update_strings",
            "",
            "  MUT ss = [\"a\", \"b\"]\n  FOR i = 1 TO 50\n    ss = collections::repeat(ss, \"q\", mx) TRAP(e)\n      RECOVER ss\n    END TRAP\n  NEXT",
        ),
        (
            "repeat_invalid_count",
            "",
            "  LET xs = [1, 2, 3, 4, 5]\n  FOR i = 1 TO 100\n    LET b = collections::repeat(xs, 0, -1) TRAP(e)\n      RECOVER []\n    END TRAP\n  NEXT",
        ),
        (
            "repeat_invalid_start",
            "",
            "  LET xs = [1, 2, 3, 4, 5]\n  FOR i = 1 TO 100\n    LET b = collections::repeat(xs, 0, 1, 99) TRAP(e)\n      RECOVER []\n    END TRAP\n  NEXT",
        ),
        (
            "repeat_oom_in_place_arm",
            "FUNC fillInts(n AS Integer) AS Integer\n  MUT xs = [1, 2, 3, 4, 5]\n  xs = collections::repeat(xs, 7, n, 3)\n  RETURN len(xs)\nEND FUNC\n",
            "  FOR i = 1 TO 50\n    LET r = fillInts(mx - 2) TRAP(e)\n      RECOVER 0\n    END TRAP\n  NEXT",
        ),
        (
            "repeat_oom_in_place_arm_strings",
            "FUNC fillWords(n AS Integer) AS Integer\n  MUT ss = [\"a\", \"b\"]\n  ss = collections::repeat(ss, \"q\", n)\n  RETURN len(ss)\nEND FUNC\n",
            "  FOR i = 1 TO 50\n    LET r = fillWords(mx) TRAP(e)\n      RECOVER 0\n    END TRAP\n  NEXT",
        ),
        (
            "repeat_oom_in_place_arm_recursive",
            "TYPE ElementNode\n  tag AS String\n  children AS List OF Node\nEND TYPE\n\nTYPE TextNode\n  text AS String\nEND TYPE\n\nUNION Node\n  ElementNode\n  TextNode\nEND UNION\n\nFUNC fillNodes(n AS Integer) AS Integer\n  MUT nodes AS List OF Node = []\n  LET nd AS Node = TextNode[\"t\"]\n  nodes = collections::append(nodes, nd)\n  nodes = collections::repeat(nodes, nd, n, 1)\n  RETURN len(nodes)\nEND FUNC\n",
            "  FOR i = 1 TO 50\n    LET r = fillNodes(mx - 2) TRAP(e)\n      RECOVER 0\n    END TRAP\n  NEXT",
        ),
    ];
    let failures: Vec<String> = rows
        .iter()
        .filter_map(|(name, preamble, body)| {
            let live = live_bytes(name, preamble, body);
            (live != 0).then(|| format!("{name}: {live} bytes live at exit"))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
