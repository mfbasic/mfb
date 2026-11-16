//! bug-2060: a map `FOR EACH` entry that outlives its iteration is the owner's own copy.
//!
//! A map loop binds its `MapEntry OF K TO V` to the loop's 16-byte per-iteration frame
//! slot. bug-1567 made a closure capture copy it; every other owning store handed the
//! slot's ADDRESS on, so `RETURN e` gave the caller a pointer into the callee's dead
//! frame (SIGSEGV), and a `MUT` assignment or a record field kept the address of a slot
//! the next iteration rewrites. Under bug-1567's rule (`mfb spec memory heap-values`) an
//! owning store of a `MapEntry` copies it — the block, and each word as an owning store
//! of its own type — and its owner drops the copy. Each case runs under `--debug` at
//! `-O0` and `-O2`: exact output, no double free, and (except where noted)
//! `alloc_calls = free_calls`, `live_bytes 0`.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::process::Command;

/// `(name, program, expected stdout, balanced)`.
const CASES: &[(&str, &str, &str, bool)] = &[
    (
        "returned_entry",
        "\
IMPORT io
FUNC first(m AS Map OF String TO Integer) AS MapEntry OF String TO Integer
  FOR EACH e IN m
    RETURN e
  NEXT
  FAIL error(1, \"empty\")
END FUNC
FUNC main AS Integer
  LET m = Map OF String TO Integer { \"x\" := 1, \"y\" := 2 }
  LET f = first(m)
  io::print(f.key & toString(f.value))
  RETURN 0
END FUNC
",
        "x1\n",
        true,
    ),
    (
        "returned_local_copy_integer_key",
        "\
IMPORT io
FUNC first(m AS Map OF Integer TO String) AS MapEntry OF Integer TO String
  FOR EACH e IN m
    LET c = e
    RETURN c
  NEXT
  FAIL error(1, \"empty\")
END FUNC
FUNC main AS Integer
  LET m = Map OF Integer TO String { 5 := \"five\" }
  LET g = first(m)
  io::print(toString(g.key) & g.value)
  RETURN 0
END FUNC
",
        "5five\n",
        true,
    ),
    (
        "returned_record_value",
        "\
IMPORT io
TYPE Pt
  x AS Integer
  label AS String
END TYPE
FUNC first(m AS Map OF String TO Pt) AS MapEntry OF String TO Pt
  FOR EACH e IN m
    RETURN e
  NEXT
  FAIL error(1, \"empty\")
END FUNC
FUNC main AS Integer
  LET m = Map OF String TO Pt { \"p\" := Pt[x := 3, label := \"lab\"] }
  LET p = first(m)
  io::print(p.key & p.value.label & toString(p.value.x))
  RETURN 0
END FUNC
",
        "plab3\n",
        true,
    ),
    (
        "unbound_call_result_in_a_loop",
        "\
IMPORT io
FUNC first(m AS Map OF String TO Integer) AS MapEntry OF String TO Integer
  FOR EACH e IN m
    RETURN e
  NEXT
  FAIL error(1, \"empty\")
END FUNC
FUNC main AS Integer
  LET m = Map OF String TO Integer { \"xy\" := 1 }
  MUT total = 0
  FOR i = 1 TO 1000
    total = total + len(first(m).key)
  NEXT
  io::print(toString(total))
  RETURN 0
END FUNC
",
        "2000\n",
        true,
    ),
    (
        "assigned_past_the_loop",
        "\
IMPORT io
FUNC first(m AS Map OF String TO Integer) AS MapEntry OF String TO Integer
  FOR EACH e IN m
    RETURN e
  NEXT
  FAIL error(1, \"empty\")
END FUNC
FUNC main AS Integer
  LET m = Map OF String TO Integer { \"x\" := 1, \"y\" := 2 }
  MUT keep = first(m)
  FOR EACH e IN m
    keep = e
  NEXT
  io::print(keep.key & toString(keep.value))
  RETURN 0
END FUNC
",
        "y2\n",
        true,
    ),
    // The record holds its own copy of each iteration's entry. The record's drop does not
    // yet free a `MapEntry` field (bug-2200), so this case asserts only the values.
    (
        "record_field",
        "\
IMPORT io
IMPORT collections
TYPE Holder
  ent AS MapEntry OF String TO Integer
  tag AS Integer
END TYPE
FUNC main AS Integer
  LET m = Map OF String TO Integer { \"x\" := 1, \"y\" := 2 }
  MUT hs AS List OF Holder = []
  FOR EACH e IN m
    hs = collections::append(hs, Holder[ent := e, tag := 7])
  NEXT
  FOR EACH h IN hs
    io::print(h.ent.key & toString(h.ent.value))
  NEXT
  RETURN 0
END FUNC
",
        "x1\ny2\n",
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
fn a_map_entry_that_outlives_its_iteration_is_the_owners_copy() {
    let mut failures = Vec::new();
    for level in ["0", "2"] {
        for (case, source, want, balanced) in CASES {
            let name = format!("b2060_{case}_o{level}");
            match run(&name, source, level) {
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
        "bug-2060: a MapEntry that outlives its iteration is the owner's own copy:\n  {}",
        failures.join("\n  ")
    );
}
