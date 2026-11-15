//! bug-760: every optimization level computes the same value for a
//! register-pressure-heavy Float loop.
//!
//! The benchmark's `math simd` row — sixteen Float `collections::sum` terms and
//! three `toFloat(collections::sum(<Integer list>))` terms accumulated in one
//! loop — printed 111035761.957 at -O0/-O1 (and in C and Python) but
//! 109802161.957 at -O2/-O3 after the linear-scan allocator started sharing a
//! register between vregs whose live runs do not overlap: exactly the three
//! Integer-sum terms went missing (1544 + 2568 + 2056 per rep × 200). run.sh's
//! cross-level check caught it; this pins it without the benchmark.
//!
//! The -O0 build is the oracle (no optimizer, no register sharing); the literal
//! is the value C and Python compute for the same loop, so -O0 itself is checked.
//!
//! plan-171-A adds a second program, `tests/rt-behavior/functions/frame-pair-saves`:
//! its frames save seven callee-saved registers and `lr` (the bottom two in one
//! `stp` at every level, the rest singly since bug-1113), and from -O1 the
//! pairing row merges body accesses too, so -O0 (frame pair only) and -O1..-O3
//! (frame and body pairs) must print the same checksums.
//!
//! plan-171-E adds `tests/rt-behavior/control-flow/if-select-shapes`: its `IF`s
//! become selects at -O3 only, and every level prints the same.
//!
//! plan-188-A adds `tests/rt-behavior/arithmetic/integer-div-by-constant`: its
//! literal divisions divide by multiplication from -O1, and every level prints
//! what the hardware division printed.
//!
//! plan-171-H adds `tests/rt-behavior/functions/many-exits` and
//! `tests/rt-error/functions/many-exits-uncaught`: their exits share one tail
//! from -O1, and every level prints the same, each raise naming its own site.
//!
//! plan-171-I adds `tests/rt-behavior/functions/x86-pool-pressure`, the program
//! that leans on every argument-register window of the x86-64 pool.
//!
//! plan-171-J adds `tests/rt-behavior/collections/x86-memory-operand-forms`
//! (indexed accesses at every width, reloads folded into ALU operands) and
//! `tests/rt-behavior/functions/frame-order` (a frame re-laid out by use).
//!
//! plan-188-B adds `tests/rt-behavior/security/allocator-02-size-overflow`,
//! `tests/rt-behavior/strings/checked-size-add-edge`,
//! `tests/rt-behavior/collections/append-growth-levels` and the rt-error twin
//! `tests/rt-error/general/checked-size-add-wrap-rt`: from -O2 their size checks
//! are the add's carry, and every level prints (or raises) the same.
//!
//! plan-188-C adds `tests/rt-behavior/control-flow/control-flow-if` and
//! `tests/rt-behavior/control-flow/optimizer-loop-shapes-rt`: from -O1 their
//! cold exits sit in the function's tail and their branches are inverted.
//!
//! plan-191-A adds `tests/rt-behavior/control-flow/match-sparse-switch`: from
//! -O1 its sparse matches dispatch by a cluster search, at -O0 by the chain.
//!
//! plan-191-B adds `tests/rt-behavior/arithmetic/flag-reuse-levels`: from -O2
//! its zero tests and compares read the flags a checked add/sub or a bitwise
//! op already set.
//!
//! plan-191-F adds `tests/rt-behavior/memory/distant-pairs`: from -O2 on
//! AArch64 its field accesses pair across the instructions between them, and
//! every level prints what Python computes for the same program.
//!
//! plan-191-G adds `tests/rt-behavior/functions/frame-object-merging`: from -O2
//! its frame objects share slots, and every level prints the same.
//!
//! plan-190-B adds `tests/rt-behavior/control-flow/boolean-branch-threading`:
//! from -O1 its Boolean joins branch straight to the test's outcome.
//! plan-190-D adds `tests/rt-behavior/control-flow/select-chains`: from -O2 on
//! AArch64 and x86-64 its 3- and 4-way one-move ladders are compare-and-select
//! chains with no branch.
//! plan-190-A adds `tests/rt-behavior/memory/writeback-addressing`: from -O1 on
//! AArch64 its copy loops' address steps fold into pre/post-index accesses, and
//! every level prints the same.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::path::Path;
use std::process::Command;

const SOURCE: &str = include_str!("regalloc_levels/math_simd_loop.mfb");
const EXPECTED: &str = "111035761.957";

fn run_at(project: &Path, level: &str) -> String {
    let output = Command::new(common::mfb_exe())
        .arg("build")
        .arg("-O")
        .arg(level)
        .arg(project)
        .output()
        .expect("run mfb build");
    assert!(
        output.status.success(),
        "-O{level} build failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("utf8 build output");
    let exe = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Wrote executable to "))
        .expect("build output names the executable");
    let run = Command::new(exe).output().expect("run program");
    assert!(run.status.success(), "-O{level} program failed");
    String::from_utf8(run.stdout)
        .expect("utf8 program output")
        .trim()
        .to_owned()
}

#[test]
fn a_float_loop_under_register_pressure_agrees_at_every_level() {
    let project = common::temp_project("bug760_regalloc_levels", SOURCE);
    let mut results = Vec::new();
    for level in ["0", "1", "2", "3"] {
        results.push((level, run_at(&project, level)));
    }
    let _ = std::fs::remove_dir_all(&project);
    let wrong: Vec<String> = results
        .iter()
        .filter(|(_, got)| got != EXPECTED)
        .map(|(level, got)| format!("-O{level}: {got}"))
        .collect();
    assert!(
        wrong.is_empty(),
        "bug-760: the math-simd loop must print {EXPECTED} at every level (C and Python \
         agree); got:\n  {}",
        wrong.join("\n  ")
    );
}

const FRAME_PAIR_SAVES: &str =
    include_str!("../rt-behavior/functions/frame-pair-saves/src/main.mfb");
/// The program's output, as `golden/build.log` records it (and Python computes).
const FRAME_PAIR_SAVES_OUTPUT: &str = "65\n1714\n288228\n204026";

#[test]
fn frame_and_body_pairs_agree_at_every_level() {
    let project = common::temp_project("frame_pair_saves_levels", FRAME_PAIR_SAVES);
    let mut results = Vec::new();
    for level in ["0", "1", "2", "3"] {
        results.push((level, run_at(&project, level)));
    }
    let _ = std::fs::remove_dir_all(&project);
    let wrong: Vec<String> = results
        .iter()
        .filter(|(_, got)| got != FRAME_PAIR_SAVES_OUTPUT)
        .map(|(level, got)| format!("-O{level}: {got:?}"))
        .collect();
    assert!(
        wrong.is_empty(),
        "plan-171-A: frame-pair-saves must print {FRAME_PAIR_SAVES_OUTPUT:?} at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-171-B: the compare-and-branch fixture — every compare with zero, sign
/// test and single-bit test, plus a bit test whose AArch64 `tbz` must be
/// relaxed past ±32 KiB — runs identically at every level (`-O0` forms
/// nothing, `-O1`+ forms `cbz`/`tbz`).
const BRANCH_TESTS: &str =
    include_str!("../rt-behavior/control-flow/branch-zero-and-bit-tests/src/main.mfb");
/// The program's output, as `golden/build.log` records it (the base compiler's).
const BRANCH_TESTS_OUTPUT: &str = "0 z+nonneg [!11]
1 nz+ne+nonneg [0!11]
-1 nz+ne+neg [01030316263]
1024 nz+ne+nonneg [10!11]
2048 nz+ne+nonneg []
3073 nz+ne+nonneg [010]
1073741824 nz+ne+nonneg [!1130]
2147483648 nz+ne+nonneg [!1131]
4611686018427387904 nz+ne+nonneg [!1162]
-9223372036854775808 nz+ne+neg [!1163]
9223372036854775807 nz+ne+nonneg [010303162]
21320
0";

#[test]
fn compare_and_branch_forms_agree_at_every_level() {
    let project = common::temp_project("branch_zero_and_bit_tests_levels", BRANCH_TESTS);
    let mut results = Vec::new();
    for level in ["0", "1", "2", "3"] {
        results.push((level, run_at(&project, level)));
    }
    let _ = std::fs::remove_dir_all(&project);
    let wrong: Vec<String> = results
        .iter()
        .filter(|(_, got)| got != BRANCH_TESTS_OUTPUT)
        .map(|(level, got)| format!("-O{level}: {got:?}"))
        .collect();
    assert!(
        wrong.is_empty(),
        "plan-171-B: branch-zero-and-bit-tests must print the same at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-171-C: the logical-immediate fixture — `and`/`or`/`xor` with constants
/// on every target's encodability boundary — runs identically at every level
/// (`-O0` combines nothing, `-O1`+ forms `and_imm`/`orr_imm`/`eor_imm`).
const LOGICAL_IMMEDIATES: &str =
    include_str!("../rt-behavior/bits/logical-immediates/src/main.mfb");
/// The program's output: the base compiler's, checked against Python's 64-bit
/// two's-complement `&`/`|`/`^` of the same operands.
const LOGICAL_IMMEDIATES_OUTPUT: &str = "0
  and 0 0 0 0 0 0 0 0 0 0
  or  255 2047 2048 -2048 2147483647 4294967295 6148914691236517205 -1085102592571150096 4886718345
  xor 255 2047 -1 -2048 2147483647 -2147483648 6148914691236517205 4886718345
  var 0 1085102592571150095 1085102592571150095
-1
  and 255 2047 2048 -2048 2147483647 4294967295 6148914691236517205 -1085102592571150096 4886718345 0
  or  -1 -1 -1 -1 -1 -1 -1 -1 -1
  xor -256 -2048 0 2047 -2147483648 2147483647 -6148914691236517206 -4886718346
  var 1085102592571150095 -1 -1085102592571150096
1311768467463790320
  and 240 1776 2048 1311768467463788544 448585456 2596069104 1158643706984944720 1166520747883024624 33834624 0
  or  1311768467463790335 1311768467463790591 1311768467463790320 -272 1311768469162688511 1311768469162688511 6302039451715362805 -939854872990384400 1311768472316674041
  xor 1311768467463790095 1311768467463788815 -1311768467463790321 -1311768467463788816 1311768468714103055 -1311768468714103056 5143395744730418085 1311768472282839417
  var 145247719580765696 2251623340454174719 2106375620873409023
12345
  and 57 57 0 12288 12345 12345 4113 12336 8201 0
  or  12543 14335 14393 -1991 2147483647 4294967295 6148914691236525437 -1085102592571150087 4886722489
  xor 12486 14278 -12346 -14279 2147471302 -2147471303 6148914691236521324 4886714288
  var 9 1085102592571162431 1085102592571162422
-98765
  and 51 1587 2048 -100352 2147384883 4294868531 6148914691236451345 -1085102592571183056 4886652417 0
  or  -98561 -98305 -98765 -461 -1 -1 -32905 -65805 -32837
  xor -98612 -99892 98764 99891 -2147384884 2147384883 -6148914691236484250 -4886685254
  var 1085102592571084291 -32961 -1085102592571117252
9223372036854775807
  and 255 2047 2048 9223372036854773760 2147483647 4294967295 6148914691236517205 8138269444283625712 4886718345 0
  or  9223372036854775807 9223372036854775807 9223372036854775807 -1 9223372036854775807 9223372036854775807 9223372036854775807 -1 9223372036854775807
  xor 9223372036854775552 9223372036854773760 -9223372036854775808 -9223372036854773761 9223372034707292160 -9223372034707292161 3074457345618258602 9223372031968057462
  var 1085102592571150095 9223372036854775807 8138269444283625712";

#[test]
fn logical_immediates_agree_at_every_level() {
    let project = common::temp_project("logical_immediates_levels", LOGICAL_IMMEDIATES);
    let mut results = Vec::new();
    for level in ["0", "1", "2", "3"] {
        results.push((level, run_at(&project, level)));
    }
    let _ = std::fs::remove_dir_all(&project);
    let wrong: Vec<String> = results
        .iter()
        .filter(|(_, got)| got != LOGICAL_IMMEDIATES_OUTPUT)
        .map(|(level, got)| format!("-O{level}: {got:?}"))
        .collect();
    assert!(
        wrong.is_empty(),
        "plan-171-C: logical-immediates must print the same at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-171-D: the conditional set/select fixtures — integer comparison values
/// and Integer/Fixed/Money `min`/`max`/`abs`/`clamp` — run identically at every
/// level. The outputs are the base compiler's (`f5eb4b557`, branch diamonds),
/// each line checked by hand against the operator's definition.
const COMPARE_VALUES: &str =
    include_str!("../rt-behavior/operators/integer-compare-values/src/main.mfb");
const COMPARE_VALUES_OUTPUT: &str = "int 3 3 TFFFTT
int 2 3 FTTFTF
int 3 2 FTFTFT
int -1 1 FTTFTF
int min max FTTFTF
int max min FTFTFT
int min min TFFFTT
int min 0 FTTFTF
byte 7 7 TFFFTT
byte 0 255 FTTFTF
byte 255 0 FTFTFT
byte 128 127 FTFTFT
fixed 1.5 1.5 TFFFTT
fixed -2.25 1.5 FTTFTF
fixed 1.5 -2.25 FTFTFT
money 1.25 1.25 TFFFTT
money -0.01 0.01 FTTFTF
money 9.99 0.01 FTFTFT
bool T T TF
bool T F FT
bool F F TF
bool T lit TFFT
bool F lit FTTF
loops 4100 2100 15";
const MIN_MAX_SELECT: &str =
    include_str!("../rt-behavior/math/min-max-abs-clamp-select/src/main.mfb");
const MIN_MAX_SELECT_OUTPUT: &str = "int 3 -4: -4 3 3
int -4 3: -4 3 4
int 5 5: 5 5 5
int 0 0: 0 0 0
int max min: -9223372036854775808 9223372036854775807 9223372036854775807
int min+1: 9223372036854775807
fixed -2.5 1.25: -2.50 1.25 2.50
fixed 1.25 -2.5: -2.50 1.25 1.25
money -3.10 2.00: -3.10 2.00 3.10
money 2.00 -3.10: -3.10 2.00 2.00
clamp int: 0 10 7 0 10 4
clamp int extremes: -1 1
clamp fixed: 0.25 0.75 0.50
clamp money: 0.00 5.00 2.50
smaller larger: -9 9";

#[test]
fn conditional_set_and_select_agree_at_every_level() {
    for (name, source, expected) in [
        (
            "integer_compare_values_levels",
            COMPARE_VALUES,
            COMPARE_VALUES_OUTPUT,
        ),
        (
            "min_max_abs_clamp_select_levels",
            MIN_MAX_SELECT,
            MIN_MAX_SELECT_OUTPUT,
        ),
    ] {
        let project = common::temp_project(name, source);
        let mut wrong = Vec::new();
        for level in ["0", "1", "2", "3"] {
            let got = run_at(&project, level);
            if got != expected {
                wrong.push(format!("-O{level}: {got:?}"));
            }
        }
        let _ = std::fs::remove_dir_all(&project);
        assert!(
            wrong.is_empty(),
            "plan-171-D: {name} must print the same at every level; got:\n  {}",
            wrong.join("\n  ")
        );
    }
}

/// plan-171-E: the if-conversion fixture prints the same at every level (the
/// row fires at -O3). Each line checked by hand against the program, and equal
/// to the base compiler's (`40420cc96`, which keeps every branch) at -O1.
const IF_SELECT_SHAPES: &str =
    include_str!("../rt-behavior/control-flow/if-select-shapes/src/main.mfb");
const IF_SELECT_SHAPES_OUTPUT: &str = "smaller 3 3 -5
larger 4 4 9223372036854775807
sign -1 1 1
bigFlag 1 0
smallFlag 0 1
equalFlag 1 0
capped 20 5
unlessEqual 100 6
byteMax 200 200
isBelow TF
minimumOf -7 9223372036854775807
grown 0 1000003 100015150
withCall 42 5
withLoad 42 5";

#[test]
fn if_conversion_agrees_at_every_level() {
    let project = common::temp_project("if_select_shapes_levels", IF_SELECT_SHAPES);
    let mut wrong = Vec::new();
    for level in ["0", "1", "2", "3"] {
        let got = run_at(&project, level);
        if got != IF_SELECT_SHAPES_OUTPUT {
            wrong.push(format!("-O{level}: {got:?}"));
        }
    }
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        wrong.is_empty(),
        "plan-171-E: if-select-shapes must print the same at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-171-F: the jump-table fixture — dense matches through `br_table`, a
/// guarded and a sparse one through the chain. The output is the base
/// compiler's (`40420cc96`, compare chains everywhere), each line checked by
/// hand against the arms.
const MATCH_TABLES: &str =
    include_str!("../rt-behavior/control-flow/match-jump-table/src/main.mfb");
const MATCH_TABLES_OUTPUT: &str = "red
orange
yellow
green
blue
indigo
violet
black
-2 else g-else other
-1 else g-else other
0 zero g-else other
1 few g1 first
2 few g2 first
3 few g3 second
4 four g4 four
5 else g-else other
6 six-seven g-else other
7 six-seven g-else other
8 eight g-else other
9 else g-else other
10 else g-else other
11 eleven g-else other
12 twelve-fourteen g-else other
13 else g-else other
14 twelve-fourteen g-else other
15 fifteen g-else other
16 else g-else other
17 else g-else other
18 else g-else other
else else else
-5 none
-4 none
-3 minus-three
-2 minus-two
-1 minus-one
0 none
1 one
2 two
3 none
4 none
999 ?
1000 k
1001 k+1
1002 ?
1003 k+3
1004 k+4
1005 ?
-1000 ?
0 s0
1 s-else
10 s10
499 s-else
500 s500
999 s999
1000 s-else
12
9
20
21
0";

#[test]
fn match_jump_tables_agree_at_every_level() {
    let project = common::temp_project("match_jump_table_levels", MATCH_TABLES);
    let mut wrong = Vec::new();
    for level in ["0", "1", "2", "3"] {
        let got = run_at(&project, level);
        if got != MATCH_TABLES_OUTPUT {
            wrong.push(format!("-O{level}: {got:?}"));
        }
    }
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        wrong.is_empty(),
        "plan-171-F: the match tables must print the same at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-191-A: the sparse-switch fixture — binary searches over single keys,
/// sub-range tables and bit tests from -O1, the compare chain at -O0. Its
/// committed `golden/build.log` run output is the base compiler's
/// (`330d3ed748`, chains everywhere) byte for byte.
const MATCH_SPARSE_SWITCH: &str =
    include_str!("../rt-behavior/control-flow/match-sparse-switch/src/main.mfb");
const MATCH_SPARSE_SWITCH_LOG: &str =
    include_str!("../rt-behavior/control-flow/match-sparse-switch/golden/build.log");

#[test]
fn sparse_switches_agree_at_every_level() {
    // The program's output: the lines after the `$ …/match_sparse_switch.out`
    // command, up to its `[exit 0]`.
    let expected: Vec<&str> = MATCH_SPARSE_SWITCH_LOG
        .lines()
        .skip_while(|line| !line.ends_with("/match_sparse_switch.out") || !line.starts_with("$ "))
        .skip(1)
        .take_while(|line| *line != "[exit 0]")
        .collect();
    assert!(expected.len() > 90, "the golden carries the run output");
    let expected = expected.join("\n");
    let project = common::temp_project("match_sparse_switch_levels", MATCH_SPARSE_SWITCH);
    let mut wrong = Vec::new();
    for level in ["0", "1", "2", "3"] {
        let got = run_at(&project, level);
        if got != expected {
            wrong.push(format!("-O{level}: {got:?}"));
        }
    }
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        wrong.is_empty(),
        "plan-191-A: the sparse switches must print the same at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-171-G: the combine row's fixtures — register-offset and folded-offset
/// accesses, bitfield extracts, `madd`/shifted operands/`csinc`/`csneg`. Each
/// expected output is the base compiler's (`601dec65e`, no combined forms).
const INDEXED_ACCESS: &str =
    include_str!("../rt-behavior/collections/indexed-access-forms/src/main.mfb");
const INDEXED_ACCESS_OUTPUT: &str = "778407
117396
5748.00
22745
32650
15
3
13
253
63260";
const BITFIELD_EXTRACT: &str =
    include_str!("../rt-behavior/bits/bitfield-extract-forms/src/main.mfb");
const BITFIELD_EXTRACT_OUTPUT: &str = "0 0 0 0 0 | 0 0 0 0 0 0
0 0 0 0 0 | 1 1 1 1 256 65536
1 255 2147483647 9223372036854775807 255 | 1 -1 2147483647 -1 72057594037927680 -65536
0 0 0 127 0 | 1 -1 255 255 65280 16711680
1 255 2147483647 9223372036854775680 255 | 0 0 2147483392 -256 72057594037862400 -16777216
0 4 143 617283945061 1 | 1 -53 1912276171 1234567890123 316049379871488 -21394423808
1 8 2147483533 9223371543027614814 255 | 1 -67 188156093 -987654321987 71804754531499264 236369805312
0 255 1073741823 4611686018427387903 255 | 1 -1 2147483647 -1 72057594037927680 -65536
1 0 1073741824 4611686018427387904 0 | 0 0 0 0 0 0
0 85 715827882 3074457345618258602 85 | 1 85 1431655765 -3074457345618258603 24019198012642560 366503854080";
const MULTIPLY_ADD: &str = include_str!("../rt-behavior/math/multiply-add-forms/src/main.mfb");
const MULTIPLY_ADD_OUTPUT: &str = "2127261
0.00 0.00
3.75 -1.25
-10.50 3.50
59.97 -19.99
3703703.67 -1234567.89";

#[test]
fn combined_forms_agree_at_every_level() {
    let mut wrong = Vec::new();
    for (name, source, expected) in [
        (
            "indexed_access_forms_levels",
            INDEXED_ACCESS,
            INDEXED_ACCESS_OUTPUT,
        ),
        (
            "bitfield_extract_forms_levels",
            BITFIELD_EXTRACT,
            BITFIELD_EXTRACT_OUTPUT,
        ),
        (
            "multiply_add_forms_levels",
            MULTIPLY_ADD,
            MULTIPLY_ADD_OUTPUT,
        ),
    ] {
        let project = common::temp_project(name, source);
        for level in ["0", "1", "2", "3"] {
            let got = run_at(&project, level);
            if got != expected {
                wrong.push(format!("{name} -O{level}: {got:?}"));
            }
        }
        let _ = std::fs::remove_dir_all(&project);
    }
    assert!(
        wrong.is_empty(),
        "plan-171-G: the combined forms must print the same at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-188-A: Integer and Byte division and `MOD` by literal divisors (the
/// multiply-high lowering from -O1, the hardware division at -O0). -O0 is the
/// oracle, and it must print what the fixture's golden run printed — produced
/// by the compiler before plan-188-A (`216819661`).
const DIV_BY_CONSTANT: &str =
    include_str!("../rt-behavior/arithmetic/integer-div-by-constant/src/main.mfb");
const DIV_BY_CONSTANT_LOG: &str =
    include_str!("../rt-behavior/arithmetic/integer-div-by-constant/golden/build.log");

/// The program's output in a golden `build.log`: the lines between the `$ …out`
/// command and its `[exit 0]`.
fn golden_run_output(log: &str) -> String {
    let run = log
        .split("\n$ ")
        .find(|section| {
            section
                .lines()
                .next()
                .is_some_and(|line| line.ends_with(".out"))
        })
        .expect("the golden build.log runs the program");
    let body: Vec<&str> = run
        .lines()
        .skip(1)
        .take_while(|line| *line != "[exit 0]")
        .collect();
    body.join("\n").trim().to_owned()
}

#[test]
fn division_by_constant_agrees_at_every_level() {
    let project = common::temp_project("integer_div_by_constant_levels", DIV_BY_CONSTANT);
    let oracle = run_at(&project, "0");
    let mut wrong = Vec::new();
    if oracle != golden_run_output(DIV_BY_CONSTANT_LOG) {
        wrong.push(format!("-O0 differs from the golden: {oracle:?}"));
    }
    for level in ["1", "2", "3"] {
        let got = run_at(&project, level);
        if got != oracle {
            wrong.push(format!("-O{level}: {got:?}"));
        }
    }
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        wrong.is_empty(),
        "plan-188-A: division by a constant must print the same at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-171-H: the shared-exit fixture — eight `RETURN`s in one function and
/// six caught raises whose printed origin names each site — prints the same
/// at every level (`-O0` shares nothing, `-O1`+ shares every repeated tail).
const MANY_EXITS: &str = include_str!("../rt-behavior/functions/many-exits/src/main.mfb");
const MANY_EXITS_LOG: &str = include_str!("../rt-behavior/functions/many-exits/golden/build.log");

#[test]
fn shared_exits_agree_at_every_level() {
    let project = common::temp_project("many_exits_levels", MANY_EXITS);
    let oracle = run_at(&project, "0");
    let mut wrong = Vec::new();
    if oracle != golden_run_output(MANY_EXITS_LOG) {
        wrong.push(format!("-O0 differs from the golden: {oracle:?}"));
    }
    for level in ["1", "2", "3"] {
        let got = run_at(&project, level);
        if got != oracle {
            wrong.push(format!("-O{level}: {got:?}"));
        }
    }
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        wrong.is_empty(),
        "plan-171-H: many-exits must print the same at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-171-H: an uncaught raise from the fourth of six sites that share one
/// exit reports that site's own location at every level.
const MANY_EXITS_UNCAUGHT: &str =
    include_str!("../rt-error/functions/many-exits-uncaught/src/main.mfb");

#[test]
fn an_uncaught_raise_through_a_shared_exit_names_its_own_site_at_every_level() {
    let project = common::temp_project("many_exits_uncaught_levels", MANY_EXITS_UNCAUGHT);
    let mut wrong = Vec::new();
    for level in ["0", "1", "2", "3"] {
        let exe = common::build_project_opt(&project, level);
        let run = Command::new(&exe).output().expect("run program");
        let stderr = String::from_utf8_lossy(&run.stderr);
        if run.status.success() || !stderr.contains("Location: src/main.mfb:19:16") {
            wrong.push(format!("-O{level}: {:?} {stderr}", run.status.code()));
        }
    }
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        wrong.is_empty(),
        "plan-171-H: the raise at line 19 must report it; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-171-I: the x86-64 pool-pressure fixture — an 8-argument call, closures
/// in a loop, a variable shift, a division and a multiply-high among many live
/// locals, and a file write — prints what Python computes at every level.
const X86_POOL_PRESSURE: &str =
    include_str!("../rt-behavior/functions/x86-pool-pressure/src/main.mfb");
const X86_POOL_PRESSURE_OUTPUT: &str = "52081086\n1515 1339";

#[test]
fn pool_pressure_agrees_at_every_level() {
    let project = common::temp_project("x86_pool_pressure_levels", X86_POOL_PRESSURE);
    let mut wrong = Vec::new();
    for level in ["0", "1", "2", "3"] {
        let got = run_at(&project, level);
        if got != X86_POOL_PRESSURE_OUTPUT {
            wrong.push(format!("-O{level}: {got:?}"));
        }
    }
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        wrong.is_empty(),
        "plan-171-I: x86-pool-pressure must print {X86_POOL_PRESSURE_OUTPUT:?} at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-171-H Correction 11: a failed call's propagation is the inverted test
/// (`cbnz x0, shared_exit_N`) at `-O1`+. A raise five frames down returns
/// through five of them to the `TRAP`, which names the raising site; the run
/// that does not fail falls through every test.
const PROPAGATES: &str = "IMPORT io

FUNC down(n AS Integer, d AS Integer) AS Integer
  IF n = 0 THEN RETURN 100 / d
  RETURN down(n - 1, d) + 1
END FUNC

FUNC tryDown(n AS Integer, d AS Integer) AS Nothing
  LET r = down(n, d)
  io::print(\"down \" & toString(n) & \" = \" & toString(r))
  RETURN
  TRAP(e)
    io::print(\"down \" & toString(n) & \" code \" & toString(e.code) & \" at \" & toString(e.source.line) & \":\" & toString(e.source.char))
    RETURN
  END TRAP
END FUNC

FUNC main AS Integer
  tryDown(5, 4)
  tryDown(5, 0)
  tryDown(0, 0)
  RETURN 0
END FUNC
";

#[test]
fn a_failure_propagates_through_inverted_tests_at_every_level() {
    let project = common::temp_project("propagates_levels", PROPAGATES);
    let expected = "down 5 = 30\ndown 5 code 77050002 at 4:28\ndown 0 code 77050002 at 4:28\n";
    let mut wrong = Vec::new();
    for level in ["0", "1", "2", "3"] {
        let exe = common::build_project_opt(&project, level);
        let run = Command::new(&exe).output().expect("run program");
        let stdout = String::from_utf8_lossy(&run.stdout);
        if !run.status.success() || stdout != expected {
            wrong.push(format!("-O{level}: {:?} {stdout:?}", run.status.code()));
        }
    }
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        wrong.is_empty(),
        "plan-171-H: the propagated raise must reach the TRAP; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-171-J: the x86 memory-operand and frame-order fixtures print what
/// Python computes at every level.
const X86_MEMORY_OPERAND_FORMS: &str =
    include_str!("../rt-behavior/collections/x86-memory-operand-forms/src/main.mfb");
const X86_MEMORY_OPERAND_FORMS_OUTPUT: &str = "5642671 -139629 1212 73293458\n\
     456 12797 586031564805 -506890\n\
     -687022 32303174 1553563268 10061830\n\
     1113793.69 610696607 36239800";
const FRAME_ORDER: &str = include_str!("../rt-behavior/functions/frame-order/src/main.mfb");
const FRAME_ORDER_OUTPUT: &str =
    "29254051\n-3982843777\n5246211484\n-1892096569\n-540392173\n-1139866984";

#[test]
fn x86_memory_operands_and_frame_order_agree_at_every_level() {
    for (name, source, expected) in [
        (
            "x86_memory_operand_forms",
            X86_MEMORY_OPERAND_FORMS,
            X86_MEMORY_OPERAND_FORMS_OUTPUT,
        ),
        ("frame_order", FRAME_ORDER, FRAME_ORDER_OUTPUT),
    ] {
        let project = common::temp_project(&format!("{name}_levels"), source);
        let mut wrong = Vec::new();
        for level in ["0", "1", "2", "3"] {
            let got = run_at(&project, level);
            if got != expected {
                wrong.push(format!("-O{level}: {got:?}"));
            }
        }
        let _ = std::fs::remove_dir_all(&project);
        assert!(
            wrong.is_empty(),
            "plan-171-J: {name} must print {expected:?} at every level; got:\n  {}",
            wrong.join("\n  ")
        );
    }
}

/// plan-188-B: from -O2 the unsigned-wrap check of every size addition is the
/// add's own carry on AArch64 and x86-64. The overflow fixture drives that
/// check to its overflow edge and then churns the heap; the edge fixture walks
/// the sum across 2^64 - 1 / 2^64 + 1 for 2-, 3- and 4-byte strings; the growth
/// fixture grows lists, a map and a string through the checks' success edge.
/// Every level prints the same.
const SIZE_OVERFLOW: &str =
    include_str!("../rt-behavior/security/allocator-02-size-overflow/src/main.mfb");
const SIZE_OVERFLOW_OUTPUT: &str = "repeat-huge caught 77010001\nhuge len 0\n\
     repeat-wrap caught 77050002\nwrap len 0\n\
     repeat-negative caught 77050002\nnegative len 0\nchurn total 4626";
const SIZE_ADD_EDGE: &str =
    include_str!("../rt-behavior/strings/checked-size-add-edge/src/main.mfb");
const SIZE_ADD_EDGE_OUTPUT: &str = "ab x 9223372036854775800 -> 77010001\n\
     ab x 9223372036854775801 -> 77010001\n\
     ab x 9223372036854775802 -> 77010001\n\
     ab x 9223372036854775803 -> 77010001\n\
     ab x 9223372036854775804 -> 77050002\n\
     ab x 9223372036854775805 -> 77050002\n\
     ab x 9223372036854775806 -> 77050002\n\
     ab x 9223372036854775807 -> 77050002\n\
     abc x 6148914691236517202 -> 77010001\n\
     abc x 6148914691236517203 -> 77050002\n\
     abcd x 4611686018427387901 -> 77010001\n\
     abcd x 4611686018427387902 -> 77050002\n\
     x x 9223372036854775807 -> 77010001\n\
     ab x -1 -> 77050002\nab x 0 -> len 0\nab x 1 -> len 2\nab x 2 -> len 4\ntotal 20";
const APPEND_GROWTH: &str =
    include_str!("../rt-behavior/collections/append-growth-levels/src/main.mfb");
const APPEND_GROWTH_OUTPUT: &str =
    "ints 100000 sum 50386266\ntexts 10000 chars 48890\nmap 4099\njoined 9000";
const SIZE_ADD_WRAP: &str =
    include_str!("../rt-error/general/checked-size-add-wrap-rt/src/main.mfb");

#[test]
fn checked_size_adds_agree_at_every_level() {
    for (name, source, expected) in [
        ("size_overflow", SIZE_OVERFLOW, SIZE_OVERFLOW_OUTPUT),
        ("size_add_edge", SIZE_ADD_EDGE, SIZE_ADD_EDGE_OUTPUT),
        ("append_growth", APPEND_GROWTH, APPEND_GROWTH_OUTPUT),
    ] {
        let project = common::temp_project(&format!("{name}_levels"), source);
        let mut wrong = Vec::new();
        for level in ["0", "1", "2", "3"] {
            let got = run_at(&project, level);
            if got != expected {
                wrong.push(format!("-O{level}: {got:?}"));
            }
        }
        let _ = std::fs::remove_dir_all(&project);
        assert!(
            wrong.is_empty(),
            "plan-188-B: {name} must print {expected:?} at every level; got:\n  {}",
            wrong.join("\n  ")
        );
    }
    // The untrapped wrap raises the same error at the same Location.
    let project = common::temp_project("size_add_wrap_levels", SIZE_ADD_WRAP);
    let mut wrong = Vec::new();
    for level in ["0", "1", "2", "3"] {
        let exe = common::build_project_opt(&project, level);
        let run = Command::new(&exe).output().expect("run program");
        let stdout = String::from_utf8_lossy(&run.stdout);
        let stderr = String::from_utf8_lossy(&run.stderr);
        let report = format!("{stdout}{stderr}");
        if run.status.code() != Some(255)
            || !stdout.starts_with("below 77010001\nbelow len 0\n")
            || !report.contains("Error:    7-705-0002")
            || !report.contains("Location: src/main.mfb:15:22")
        {
            wrong.push(format!("-O{level}: {:?} {report:?}", run.status.code()));
        }
    }
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        wrong.is_empty(),
        "plan-188-B: the wrap must raise 7-705-0002 at 15:22; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-188-C: block layout fires from -O1 — branches around a lone jump
/// invert and cold exits move to the function's tail. These two programs
/// (an `IF` ladder, and the loop shapes the optimizer rows rewrite) print
/// their committed outputs (each fixture's `golden/build.log`) at every level.
const CONTROL_FLOW_IF_OUTPUT: &str = "28";
const LOOP_SHAPES_OUTPUT: &str = "trap=3
dountil=20
unswitch-true=10
unswitch-false=4
redundant=116
chain=zero!one!two!many!
masked=77";

#[test]
fn block_layout_agrees_at_every_level() {
    let fixtures = [
        (
            "control_flow_if",
            include_str!("../rt-behavior/control-flow/control-flow-if/src/main.mfb"),
            CONTROL_FLOW_IF_OUTPUT,
        ),
        (
            "optimizer_loop_shapes_rt",
            include_str!("../rt-behavior/control-flow/optimizer-loop-shapes-rt/src/main.mfb"),
            LOOP_SHAPES_OUTPUT,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, source, expected) in fixtures {
        let project = common::temp_project(&format!("{name}_layout_levels"), source);
        for level in ["0", "1", "2", "3"] {
            let got = run_at(&project, level);
            if got != expected {
                wrong.push(format!("{name} -O{level}: {got:?}"));
            }
        }
        let _ = std::fs::remove_dir_all(&project);
    }
    assert!(
        wrong.is_empty(),
        "plan-188-C: the layout fixtures must print their goldens at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-191-B: from -O2 on AArch64 and x86-64 a zero test of a checked sum or
/// difference reads the operation's own flags past its overflow branch, a
/// compare of a checked subtraction's operands reads the subtraction's flags,
/// the x86-64 test after a bitwise op reads that op's flags, and a compare
/// nothing reads is gone. The fixture's operands straddle the overflow
/// boundary; -O0 is the oracle and must print what the golden (produced by the
/// compiler before plan-191-B, `330d3ed748`) printed.
const FLAG_REUSE: &str = include_str!("../rt-behavior/arithmetic/flag-reuse-levels/src/main.mfb");
const FLAG_REUSE_LOG: &str =
    include_str!("../rt-behavior/arithmetic/flag-reuse-levels/golden/build.log");

#[test]
fn arithmetic_flag_reuse_agrees_at_every_level() {
    let project = common::temp_project("flag_reuse_levels", FLAG_REUSE);
    let oracle = run_at(&project, "0");
    let mut wrong = Vec::new();
    if oracle != golden_run_output(FLAG_REUSE_LOG) {
        wrong.push(format!("-O0 differs from the golden: {oracle:?}"));
    }
    for level in ["1", "2", "3"] {
        let got = run_at(&project, level);
        if got != oracle {
            wrong.push(format!("-O{level}: {got:?}"));
        }
    }
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        wrong.is_empty(),
        "plan-191-B: flag reuse must print the same at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-190-C: from -O1 on AArch64 and x86-64 the steps of a multi-word
/// addition pass their carry through the carry flag (`math::rand`'s state
/// step, the large-argument trig reduction, `big::Int` multiplication). A
/// wrong link changes a draw, an angle's digits or a digit of a product.
const CARRY_CHAINS: &str =
    include_str!("../rt-behavior/arithmetic/carry-chain-levels/src/main.mfb");
const CARRY_CHAINS_LOG: &str =
    include_str!("../rt-behavior/arithmetic/carry-chain-levels/golden/build.log");

#[test]
fn carry_chains_agree_at_every_level() {
    let project = common::temp_project("carry_chain_levels", CARRY_CHAINS);
    let oracle = run_at(&project, "0");
    let mut wrong = Vec::new();
    if oracle != golden_run_output(CARRY_CHAINS_LOG) {
        wrong.push(format!("-O0 differs from the golden: {oracle:?}"));
    }
    for level in ["1", "2", "3"] {
        let got = run_at(&project, level);
        if got != oracle {
            wrong.push(format!("-O{level}: {got:?}"));
        }
    }
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        wrong.is_empty(),
        "plan-190-C: carry chains must print the same at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-191-F: records built from values computed between their field stores
/// and rewritten from their own fields — from -O2 the AArch64 non-adjacent
/// pairing row moves those accesses — print the same at every level.
const DISTANT_PAIRS: &str = include_str!("../rt-behavior/memory/distant-pairs/src/main.mfb");
/// The program's output: Python's, for the same arithmetic (truncating `MOD`).
const DISTANT_PAIRS_OUTPUT: &str = "421703\n-903784\n3368";

#[test]
fn distant_pairs_agree_at_every_level() {
    let project = common::temp_project("distant_pairs_levels", DISTANT_PAIRS);
    let mut results = Vec::new();
    for level in ["0", "1", "2", "3"] {
        results.push((level, run_at(&project, level)));
    }
    let _ = std::fs::remove_dir_all(&project);
    let wrong: Vec<String> = results
        .iter()
        .filter(|(_, got)| got != DISTANT_PAIRS_OUTPUT)
        .map(|(level, got)| format!("-O{level}: {got:?}"))
        .collect();
    assert!(
        wrong.is_empty(),
        "plan-191-F: distant-pairs must print {DISTANT_PAIRS_OUTPUT:?} at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-190-A: strings, list inserts and record copies whose copy loops —
/// from -O1 on AArch64 — fold their address steps into pre/post-index
/// accesses print the same at every level.
const WRITEBACK_ADDRESSING: &str =
    include_str!("../rt-behavior/memory/writeback-addressing/src/main.mfb");
/// The program's output: the base compiler's and a Python transcription's.
const WRITEBACK_ADDRESSING_OUTPUT: &str = "78227\n938701\n765253";

#[test]
fn writeback_addressing_agrees_at_every_level() {
    let project = common::temp_project("writeback_addressing_levels", WRITEBACK_ADDRESSING);
    let mut results = Vec::new();
    for level in ["0", "1", "2", "3"] {
        results.push((level, run_at(&project, level)));
    }
    let _ = std::fs::remove_dir_all(&project);
    let wrong: Vec<String> = results
        .iter()
        .filter(|(_, got)| got != WRITEBACK_ADDRESSING_OUTPUT)
        .map(|(level, got)| format!("-O{level}: {got:?}"))
        .collect();
    assert!(
        wrong.is_empty(),
        "plan-190-A: writeback-addressing must print {WRITEBACK_ADDRESSING_OUTPUT:?} at every \
         level; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-191-C: `tests/rt-behavior/functions/raise-stubs-shared` raises the
/// same two errors from two source files; through the shared trap stubs each
/// must still report its own file, line and column, at every level.
const RAISE_STUBS_OUTPUT: &str = "divA code 77050002 at src/a.mfb:8:12
addA code 77050010 at src/a.mfb:13:14
divA2 code 77050002 at src/a.mfb:18:16
divB code 77050002 at src/b.mfb:5:12
addB code 77050010 at src/b.mfb:11:14
4 3";

#[test]
fn raise_stubs_agree_at_every_level() {
    let project = common::temp_project(
        "raise_stubs_shared_levels",
        include_str!("../rt-behavior/functions/raise-stubs-shared/src/main.mfb"),
    );
    std::fs::write(
        project.join("src/a.mfb"),
        include_str!("../rt-behavior/functions/raise-stubs-shared/src/a.mfb"),
    )
    .expect("write a.mfb");
    std::fs::write(
        project.join("src/b.mfb"),
        include_str!("../rt-behavior/functions/raise-stubs-shared/src/b.mfb"),
    )
    .expect("write b.mfb");
    let wrong: Vec<String> = ["0", "1", "2", "3"]
        .into_iter()
        .map(|level| (level, run_at(&project, level)))
        .filter(|(_, got)| got != RAISE_STUBS_OUTPUT)
        .map(|(level, got)| format!("-O{level}: {got:?}"))
        .collect();
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        wrong.is_empty(),
        "plan-191-C: every raise must keep its own location at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

const FRAME_MERGING_OUTPUT: &str = "1: 2359 793663 3
risky 2 raised 77050002
2: 4817 140490 -1
3: 7265 647621 32
4: 9715 429188 25
2035177";

/// plan-191-G: from -O2 frame objects with disjoint live ranges share slots (the
/// fixture's frames shrink 3–5×); a loop-carried value, the owned values an
/// error exit's cleanup reads, and records must keep their bytes while live, so
/// every level prints the same.
#[test]
fn frame_object_merging_agrees_at_every_level() {
    let project = common::temp_project(
        "frame_object_merging_levels",
        include_str!("../rt-behavior/functions/frame-object-merging/src/main.mfb"),
    );
    let mut wrong = Vec::new();
    for level in ["0", "1", "2", "3"] {
        let got = run_at(&project, level);
        if got != FRAME_MERGING_OUTPUT {
            wrong.push(format!("-O{level}: {got:?}"));
        }
    }
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        wrong.is_empty(),
        "plan-191-G: frame-object-merging must print its output at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

const BOOLEAN_BRANCHES_LOG: &str =
    include_str!("../rt-behavior/control-flow/boolean-branch-threading/golden/build.log");

/// plan-190-B: from -O1 a Boolean that meets its test through a join (the
/// short-circuit `AND`/`OR` value, a builtin's yes/no result, a Float
/// comparison) is never materialized on a path that knows it; the right
/// operands that print show the evaluation order is unchanged, and every level
/// prints what the base compiler's golden printed.
#[test]
fn boolean_branch_threading_agrees_at_every_level() {
    let project = common::temp_project(
        "boolean_branch_threading_levels",
        include_str!("../rt-behavior/control-flow/boolean-branch-threading/src/main.mfb"),
    );
    let oracle = run_at(&project, "0");
    let mut wrong = Vec::new();
    if oracle != golden_run_output(BOOLEAN_BRANCHES_LOG) {
        wrong.push(format!("-O0 differs from the golden: {oracle:?}"));
    }
    for level in ["1", "2", "3"] {
        let got = run_at(&project, level);
        if got != oracle {
            wrong.push(format!("-O{level}: {got:?}"));
        }
    }
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        wrong.is_empty(),
        "plan-190-B: boolean-branch-threading must print the same at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

/// plan-190-D: `IF`/`ELSEIF` ladders and small `MATCH`es whose ways each assign
/// one integer value are, from -O2 on AArch64 and x86-64, compares and a chain
/// of selects; every level prints the golden's output (checked by hand against
/// the program when the fixture was written).
const SELECT_CHAINS: &str = include_str!("../rt-behavior/control-flow/select-chains/src/main.mfb");
const SELECT_CHAINS_LOG: &str =
    include_str!("../rt-behavior/control-flow/select-chains/golden/build.log");

#[test]
fn select_chains_agree_at_every_level() {
    let project = common::temp_project("select_chains_levels", SELECT_CHAINS);
    let oracle = run_at(&project, "0");
    let mut wrong = Vec::new();
    if oracle != golden_run_output(SELECT_CHAINS_LOG) {
        wrong.push(format!("-O0 differs from the golden: {oracle:?}"));
    }
    for level in ["1", "2", "3"] {
        let got = run_at(&project, level);
        if got != oracle {
            wrong.push(format!("-O{level}: {got:?}"));
        }
    }
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        wrong.is_empty(),
        "plan-190-D: select chains must print the same at every level; got:
  {}",
        wrong.join(
            "
  "
        )
    );
}
