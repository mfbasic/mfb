//! bug-2201: an inline `TRAP` on a call returning `MapEntry OF K TO V` builds and runs.
//!
//! The inline-`TRAP` desugar binds the call's value in a `$trap_valN` slot whose
//! error-path value is the type's default (`lower_default_value`), which had no arm
//! for a `MapEntry`, so the build died unlocated ("cannot materialize default value
//! for type 'MapEntry OF …'"). Its default is the null word: the `RECOVER` value or
//! the handler's divergence supersedes it, and the entry's owner drop skips a null
//! slot (`emit_map_entry_drop`). Each case runs under `--debug` at `-O0` and `-O2`:
//! exact output, no double free, and (where marked) `alloc_calls = free_calls`,
//! `live_bytes 0`. A SUCCESSFUL trapped call still leaks the returned entry (its
//! `Result` wrapper is freed as a flat block: bug-2251), so those cases are not
//! marked balanced yet.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::process::Command;

const FIRST: &str = "\
IMPORT io
FUNC first(m AS Map OF String TO Integer) AS MapEntry OF String TO Integer
  FOR EACH e IN m
    RETURN e
  NEXT
  FAIL error(1, \"empty\")
END FUNC
";

/// `(name, main, expected stdout, balanced)`, each appended to [`FIRST`].
const CASES: &[(&str, &str, &str, bool)] = &[
    (
        "trapped",
        "\
FUNC main AS Integer
  LET empty = Map OF String TO Integer {}
  LET r = first(empty) TRAP
    io::print(\"H trapped\")
    RETURN 0
  END TRAP
  io::print(\"H \" & r.key)
  RETURN 0
END FUNC
",
        "H trapped\n",
        true,
    ),
    (
        "succeeded",
        "\
FUNC main AS Integer
  LET m = Map OF String TO Integer { \"k\" := 7 }
  LET r = first(m) TRAP
    io::print(\"H trapped\")
    RETURN 0
  END TRAP
  io::print(\"H \" & r.key & toString(r.value))
  RETURN 0
END FUNC
",
        "H k7\n",
        false,
    ),
    (
        "alternating",
        "\
FUNC one(m AS Map OF String TO Integer) AS String
  LET r = first(m) TRAP(e)
    RETURN \"E\" & toString(e.code)
  END TRAP
  RETURN r.key
END FUNC
FUNC main AS Integer
  LET full = Map OF String TO Integer { \"a\" := 1 }
  LET empty = Map OF String TO Integer {}
  MUT out AS String = \"\"
  FOR i = 1 TO 4
    out = out & one(full) & one(empty)
  NEXT
  io::print(out)
  RETURN 0
END FUNC
",
        "aE1aE1aE1aE1\n",
        false,
    ),
];

/// Build `source` with `--debug` at `level`, run it, and return its stdout and the
/// summed arena counters `(alloc_calls, free_calls, live_bytes, double_free_skips)`.
fn run(name: &str, source: &str, level: &str) -> Result<(String, [u64; 4]), String> {
    let project = common::temp_project(name, source);
    let output = Command::new(common::mfb_exe())
        .arg("build")
        .arg("--debug")
        .arg("-O")
        .arg(level)
        .arg(&project)
        .output()
        .expect("run mfb build");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.status.success() {
        return Err(format!(
            "build failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let exe = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Wrote executable to "))
        .expect("an executable")
        .to_string();
    let out = Command::new(&exe).output().expect("run the program");
    let _ = std::fs::remove_dir_all(&project);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        return Err(format!(
            "program failed ({}):\n{text}",
            common::exit_description(&out.status)
        ));
    }
    let report = String::from_utf8_lossy(&out.stderr).into_owned();
    let sum = |key: &str| -> u64 {
        report
            .lines()
            .filter_map(|line| line.strip_prefix("arena."))
            .filter_map(|rest| rest.split_once(key))
            .filter(|(arena, _)| !arena.contains('.'))
            .map(|(_, n)| n.trim().parse::<u64>().expect("a count"))
            .sum()
    };
    Ok((
        text,
        [
            sum(".alloc_calls "),
            sum(".free_calls "),
            sum(".live_bytes "),
            sum(".double_free_skips "),
        ],
    ))
}

#[test]
fn an_inline_trap_on_a_call_returning_a_map_entry_builds_and_balances() {
    let mut failures = Vec::new();
    for level in ["0", "2"] {
        for (case, main, want, balanced) in CASES {
            let name = format!("b2201_{case}_o{level}");
            let source = format!("{FIRST}{main}");
            match run(&name, &source, level) {
                Err(why) => failures.push(format!("{case} -O{level}: {why}")),
                Ok((text, _)) if text != *want => {
                    failures.push(format!("{case} -O{level}: printed {text:?}, want {want:?}"))
                }
                Ok((_, [_, _, _, double_frees])) if double_frees != 0 => {
                    failures.push(format!("{case} -O{level}: {double_frees} double free(s)"))
                }
                Ok((_, [alloc, free, live, _])) if *balanced && (alloc != free || live != 0) => {
                    failures.push(format!(
                        "{case} -O{level}: leaked {} block(s), {live} B live",
                        alloc as i64 - free as i64
                    ))
                }
                Ok(_) => {}
            }
        }
    }
    assert!(
        failures.is_empty(),
        "bug-2201: an inline TRAP on a MapEntry-returning call:\n  {}",
        failures.join("\n  ")
    );
}
