//! bug-747: no `-O` level may fold a module binding's initializer into a read
//! that can run before that binding is initialized.
//!
//! Top-level bindings initialize one at a time, in declaration order. The
//! Level-2 constification row (`optimizer::opt1::globals`) once replaced every
//! read of a never-written private global with its literal, including a read
//! from an earlier initializer, so `-O2` printed `10 / 6` where `-O0` and `-O1`
//! printed `0 / 1` (the zeroed slot): the dial changed a result, which its
//! contract forbids. The fix keeps every read in a function the global
//! initializer can reach (and in the initializer itself);
//! `optimizer::opt1::globals::tests::reads_that_can_run_during_initialization_are_kept`
//! pins it inside the optimizer.
//!
//! Since bug-1560 such a program does not build: a top-level initializer that
//! reads a later binding, directly or through a function it runs, is
//! `SYMBOL_TOP_LEVEL_FORWARD_REFERENCE` (`mfb spec language bindings-and-scope`).
//! So the dial contract is pinned in its two remaining shapes, for each binding
//! kind the folding rows treat differently:
//!
//! * the forward-reading program is rejected at every level, with the same
//!   diagnostics: no level turns it into a program that runs;
//! * the same program with `B` declared first builds at every level and prints
//!   `-O0`'s answer, so a fold of a read that runs after `B` is initialized
//!   (here every read) still sees the initializer's value.

#[path = "../common/mod.rs"]
mod common;
use common::{mfb_exe, temp_project};
use std::process::{Command, Output};

/// `A` and `C` read `B`: `A` through a call, `C` directly. With
/// `b_first == false` both initialize before `B` (a forward reference).
fn program(binding: &str, b_first: bool) -> String {
    let b = format!("{binding} B AS Integer = 5\n");
    let (before, after) = if b_first {
        (b.as_str(), "")
    } else {
        ("", b.as_str())
    };
    format!(
        "\
IMPORT io\n\
{before}\
LET A AS Integer = f()\n\
LET C AS Integer = B + 1\n\
{after}\
\n\
FUNC f() AS Integer\n\
  RETURN B * 2\n\
END FUNC\n\
\n\
FUNC main() AS Nothing\n\
  io::print(toString(A))\n\
  io::print(toString(C))\n\
  io::print(toString(B))\n\
END FUNC\n"
    )
}

fn build_at(name: &str, source: &str, level: u8) -> Output {
    let project = temp_project(name, source);
    Command::new(mfb_exe())
        .arg("build")
        .arg(format!("-O{level}"))
        .arg(&project)
        .output()
        .expect("run mfb build")
}

/// Build `source` at `-O<level>` and return what the program prints.
fn run_at(name: &str, source: &str, level: u8) -> String {
    let output = build_at(name, source, level);
    assert!(
        output.status.success(),
        "-O{level} build failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("utf8 build output");
    let executable = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Wrote executable to "))
        .expect("build output names the executable");
    let run = Command::new(executable).output().expect("run program");
    assert!(run.status.success(), "-O{level} program failed");
    String::from_utf8(run.stdout).expect("utf8 program output")
}

/// The error lines of a failed build (`<path>/src/main.mfb:<line> error[…]`),
/// with the per-run temp path cut off so two builds of the same source
/// compare equal.
fn diagnostics(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .filter(|line| line.contains(" error["))
        .filter_map(|line| {
            line.split_once("src/main.mfb:")
                .map(|(_, rest)| rest.to_string())
        })
        .collect()
}

fn same_answer_at_every_level(name: &str, binding: &str) {
    let forward = program(binding, false);
    let rejected = build_at(name, &forward, 0);
    assert!(
        !rejected.status.success(),
        "-O0 built a forward-reading initializer"
    );
    let reference = diagnostics(&rejected);
    assert_eq!(
        reference.len(),
        2,
        "one forward reference each for `A` (through `f`) and `C`: {reference:?}"
    );
    assert!(
        reference
            .iter()
            .all(|line| line.contains("SYMBOL_TOP_LEVEL_FORWARD_REFERENCE")),
        "{reference:?}"
    );

    let ordered = program(binding, true);
    let unoptimized = run_at(name, &ordered, 0);
    assert_eq!(
        unoptimized, "10\n6\n5\n",
        "every read runs after `B` is initialized"
    );

    for level in 1..=3 {
        let output = build_at(name, &forward, level);
        assert!(
            !output.status.success(),
            "-O{level} built the forward-reading `{binding} B` program"
        );
        assert_eq!(
            diagnostics(&output),
            reference,
            "-O{level} changed the diagnostics for `{binding} B`"
        );
        assert_eq!(
            run_at(name, &ordered, level),
            unoptimized,
            "-O{level} changed what `{binding} B` reads after initialization"
        );
    }
}

/// The Level-2 constification row's own target: a private, never-written
/// `LET`.
#[test]
fn private_let_read_during_initialization() {
    same_answer_at_every_level("init_order_private_let", "PRIVATE LET");
}

/// A private `MUT` nothing writes is constified the same way.
#[test]
fn private_mut_read_during_initialization() {
    same_answer_at_every_level("init_order_private_mut", "PRIVATE MUT");
}

/// A public `LET`: out of the Level-2 row's reach (not private), pinned here so
/// any row that folds `LET`s regardless of visibility (plan-161-A's literal
/// `LET` folding) inherits the same rule.
#[test]
fn public_let_read_during_initialization() {
    same_answer_at_every_level("init_order_public_let", "LET");
}
