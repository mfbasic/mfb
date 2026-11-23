//! bug-1907: a failing call frees every temporary its statement has made, whichever
//! of them it frees itself and whichever it leaves to the shared drop sequence.
//!
//! `boom(f(i), f(i + 1), f(i + 2))` holds three record temporaries when `boom` fails;
//! the exit frees the newest itself and branches into the chain that frees the other
//! two and leaves. Each case fails `REPS` times through one of the exit's three ways
//! out (a bare return, a return through an owned local's cleanup, the function's own
//! `TRAP`), and a `--debug` run must end with `alloc_calls = free_calls` and
//! `live_bytes 0`.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::process::Command;

const REPS: u32 = 50;

const HELPERS: &str = "\
IMPORT io

TYPE P
  a AS Integer
  s AS String
END TYPE

FUNC f(x AS Integer) AS P
  RETURN P[a := x, s := toString(x)]
END FUNC

FUNC boom(a AS P, b AS P, c AS P) AS Integer
  IF a.a >= 0 THEN
    FAIL error(77190701, \"boom\")
  END IF
  RETURN b.a + c.a
END FUNC

FUNC failing(x AS Integer) AS Integer
  IF x >= 0 THEN
    FAIL error(77190702, \"failing\")
  END IF
  RETURN x
END FUNC
";

/// `(name, check body, caller)`. `caller` is `outer` (the error returns to `tryOnce`'s
/// `TRAP`) or `own` (`check` has its own `TRAP`, which returns -1).
const CASES: &[(&str, &str, &str)] = &[
    (
        "bare_return",
        "  RETURN boom(f(i), f(i + 1), f(i + 2))",
        "outer",
    ),
    (
        "through_a_local_cleanup",
        "  LET extra AS List OF String = [toString(i), \"x\"]\n  RETURN boom(f(i), f(i + 1), f(i + 2)) + len(extra)",
        "outer",
    ),
    (
        "own_trap",
        "  RETURN boom(f(i), f(i + 1), f(i + 2))\n  TRAP(e)\n    RETURN -1\n  END TRAP",
        "own",
    ),
    (
        "own_trap_with_local",
        "  LET extra AS List OF String = [toString(i), \"x\"]\n  RETURN boom(f(i), f(i + 1), f(i + 2)) + len(extra)\n  TRAP(e)\n    RETURN -1\n  END TRAP",
        "own",
    ),
    (
        "list_literal_last_element_fails",
        "  RETURN len([f(i), f(i + 1), f(i + 2), f(failing(i))])",
        "outer",
    ),
    (
        "sum_last_term_fails",
        "  RETURN boom(f(1), f(2), f(3)) + failing(i)",
        "outer",
    ),
];

fn program(body: &str, caller: &str) -> String {
    let call = if caller == "own" {
        "  RETURN check(i)"
    } else {
        "  RETURN check(i)\n  TRAP(err)\n    RETURN -1\n  END TRAP"
    };
    format!(
        "{HELPERS}
FUNC check(i AS Integer) AS Integer
{body}
END FUNC

FUNC tryOnce(i AS Integer) AS Integer
{call}
END FUNC

FUNC main() AS Integer
  MUT acc AS Integer = 0
  FOR i = 1 TO {REPS}
    acc = acc + tryOnce(i)
  NEXT
  io::print(toString(acc))
  RETURN 0
END FUNC
"
    )
}

/// Build with `--debug`, run, and return `(stdout, alloc_calls, free_calls, live_bytes)`
/// summed over the arenas.
fn run(name: &str, source: &str) -> (String, u64, u64, u64) {
    let project = common::temp_project(name, source);
    let output = Command::new(common::mfb_exe())
        .arg("build")
        .arg("--debug")
        .arg(&project)
        .output()
        .expect("run mfb build");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{name}: build failed:\n{stdout}\n{}\n--- source ---\n{source}",
        String::from_utf8_lossy(&output.stderr)
    );
    let exe = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("Wrote executable to "))
        .find(|p| p.ends_with(common::host_executable_suffix()))
        .or_else(|| {
            stdout
                .lines()
                .find_map(|line| line.strip_prefix("Wrote executable to "))
        })
        .expect("an executable")
        .to_string();
    let out = Command::new(&exe).output().expect("run the program");
    let _ = std::fs::remove_dir_all(&project);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let report = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.success(),
        "{name}: program failed:\n{text}\n{report}"
    );
    let sum = |key: &str| -> u64 {
        report
            .lines()
            .filter_map(|line| line.strip_prefix("arena."))
            .filter_map(|rest| rest.split_once(key))
            .filter(|(arena, _)| !arena.contains('.'))
            .map(|(_, n)| n.trim().parse::<u64>().expect("a count"))
            .sum()
    };
    (
        text,
        sum(".alloc_calls "),
        sum(".free_calls "),
        sum(".live_bytes "),
    )
}

#[test]
fn a_failing_call_frees_every_temporary_of_its_statement() {
    let mut failures = Vec::new();
    for (name, body, caller) in CASES {
        let (text, alloc, free, live) = run(&format!("b1907_{name}"), &program(body, caller));
        let want = format!("-{REPS}\n");
        if text != want {
            failures.push(format!(
                "{name}: the error was not caught every time: printed {text:?}, want {want:?}"
            ));
        } else if alloc != free || live != 0 {
            failures.push(format!(
                "{name}: leaked {} block(s), {live} B live over {REPS} failures",
                alloc as i64 - free as i64
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "bug-1907: every temporary must be freed on every error path:\n  {}",
        failures.join("\n  ")
    );
}
