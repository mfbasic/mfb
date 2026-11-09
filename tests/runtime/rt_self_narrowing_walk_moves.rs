//! bug-855: walking a recursive union with `cur = c.rest`, where `c` is the `MATCH`
//! binding of `cur`, moves the tail out of the value the assignment drops instead of
//! deep-copying it, so the walk is linear (spec §14.1 with §14.2).
//!
//! The shape is the one plan-134-C's analysis calls a BORROWED view: `cur` is still
//! live after the scrutinee bind (the `Nil` arm loops back and reads it). Before the
//! fix every step copied the whole remaining tail and then dropped the old `cur`:
//! n = 2000 made 2 011 026 allocations, n = 4000 about four times that.
//!
//! The control is value semantics: a `LET` copy of the list taken before the walk keeps
//! every node, so its sum after the walk is unchanged.
//!
//! `arena.0.alloc_calls` from a `--debug` build is exact and the same on every host
//! (`.ai/testing-gates.md`, "Pin an allocation formula with `--debug` `alloc_bytes`").

#[path = "../common/mod.rs"]
mod common;

use std::path::PathBuf;
use std::process::Command;

fn program(n: u64) -> String {
    format!(
        r#"IMPORT io

TYPE Cons
  v AS Integer
  rest AS Lst
END TYPE

TYPE Nil
  z AS Integer
END TYPE

UNION Lst
  Cons
  Nil
END UNION

FUNC build(n AS Integer) AS Lst
  MUT l AS Lst = Nil[0]
  FOR i = 1 TO n
    l = Cons[i, l]
  NEXT
  RETURN l
END FUNC

FUNC rtotal(l AS Lst) AS Integer
  MATCH l
    CASE Cons(c)
      RETURN c.v + rtotal(c.rest)
    CASE Nil(z)
      RETURN 0
  END MATCH
  RETURN 0
END FUNC

FUNC total(l AS Lst) AS Integer
  MUT cur AS Lst = l
  MUT t AS Integer = 0
  MUT going AS Boolean = TRUE
  WHILE going
    MATCH cur
      CASE Cons(c)
        t = t + c.v
        cur = c.rest
      CASE Nil(z)
        going = FALSE
    END MATCH
  END WHILE
  RETURN t
END FUNC

FUNC main AS Integer
  LET l AS Lst = build({n})
  LET keep AS Lst = l
  io::print(toString(total(l)) & " " & toString(rtotal(keep)))
  RETURN 0
END FUNC
"#
    )
}

fn build_debug(name: &str, source: &str) -> PathBuf {
    let project = common::temp_project(name, source);
    let output = Command::new(common::mfb_exe())
        .arg("build")
        .arg("--debug")
        .arg(&project)
        .output()
        .expect("run mfb build --debug");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{name} failed to build:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let written: Vec<&str> = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("Wrote executable to "))
        .collect();
    let chosen = written
        .iter()
        .find(|path| path.ends_with(common::host_executable_suffix()))
        .or_else(|| written.first())
        .unwrap_or_else(|| panic!("{name}: no executable in build output:\n{stdout}"));
    PathBuf::from(chosen)
}

/// Run the walk over `n` nodes, check both sums, and return `arena.0.alloc_calls`.
fn alloc_calls(n: u64) -> u64 {
    let name = format!("bug855_walk_{n}");
    let exe = build_debug(&name, &program(n));
    let output = Command::new(&exe).output().expect("run the walk");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "{name} failed:\n{stdout}\n{stderr}"
    );
    let sum = n * (n + 1) / 2;
    assert_eq!(
        stdout.lines().next(),
        Some(format!("{sum} {sum}").as_str()),
        "{name}: the walk's sum, then the sum of a LET copy taken before it"
    );
    stderr
        .lines()
        .find_map(|line| line.strip_prefix("arena.0.alloc_calls "))
        .and_then(|count| count.parse().ok())
        .unwrap_or_else(|| panic!("{name}: no arena.0.alloc_calls in:\n{stderr}"))
}

#[test]
fn a_self_narrowing_walk_allocates_linearly() {
    let at_1000 = alloc_calls(1000);
    let at_2000 = alloc_calls(2000);
    let at_3000 = alloc_calls(3000);
    // Linear: each further thousand nodes costs the same. A walk that copies the
    // remaining tail at every step costs more for each thousand than the one before
    // (measured before the fix: 505 508 allocations at 1000 nodes, 2 011 008 at 2000).
    assert_eq!(
        at_3000 - at_2000,
        at_2000 - at_1000,
        "allocations must grow linearly with the list (1000: {at_1000}, 2000: {at_2000}, \
         3000: {at_3000})"
    );
}
