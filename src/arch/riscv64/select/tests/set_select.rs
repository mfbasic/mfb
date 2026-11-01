//! plan-171-D: the riscv64 compare-and-set (`slt`/`sltu` family) and the
//! branch-free mask select, proved by executing the selected stream on a small
//! register machine for every condition over edge values — register and
//! immediate right-hand sides, both operands one register, every select
//! aliasing, and the unfused (post-allocation) path through the snapshot.

use super::*;
use crate::arch::ops::CondCode;
use std::collections::HashMap;

/// Execute the integer ops these expansions emit. `zero` reads 0.
fn run(out: &[CodeInstruction], registers: &mut HashMap<String, u64>) {
    let mut memory: HashMap<u64, u64> = HashMap::new();
    for instruction in out {
        let read = |registers: &HashMap<String, u64>, field: &str| -> u64 {
            let name = instruction.get(field).expect("operand");
            if name == "zero" {
                return 0;
            }
            *registers
                .get(&name)
                .unwrap_or_else(|| panic!("read of unset {name} in {}", instruction.op.mnemonic()))
        };
        let value = match instruction.op.mnemonic() {
            "mov_imm" => instruction.get("value").unwrap().parse::<i64>().unwrap() as u64,
            "mov" => read(registers, "src"),
            "rv.slt" => {
                u64::from((read(registers, "lhs") as i64) < (read(registers, "rhs") as i64))
            }
            "rv.sltu" => u64::from(read(registers, "lhs") < read(registers, "rhs")),
            "eor" => read(registers, "lhs") ^ read(registers, "rhs"),
            "eor_imm" => {
                read(registers, "src") ^ instruction.get("imm").unwrap().parse::<u64>().unwrap()
            }
            "sub" => read(registers, "lhs").wrapping_sub(read(registers, "rhs")),
            "add" => read(registers, "lhs").wrapping_add(read(registers, "rhs")),
            "and" => read(registers, "lhs") & read(registers, "rhs"),
            "str_u64" => {
                let address = read(registers, "base");
                memory.insert(address, read(registers, "src"));
                continue;
            }
            "ldr_u64" => memory[&read(registers, "base")],
            other => panic!("unexpected op {other}"),
        };
        registers.insert(instruction.get("dst").unwrap(), value);
    }
}

const VALUES: [i64; 9] = [0, 1, -1, 2, 7, -7, i64::MIN, i64::MAX, i64::MIN + 1];

fn cset(dst: &str, cc: CondCode) -> CodeInstruction {
    CodeInstruction::new("cset")
        .physical_field("dst", dst)
        .field("cc", cc.name())
}

fn csel(dst: &str, if_true: &str, if_false: &str, cc: CondCode) -> CodeInstruction {
    CodeInstruction::new("csel")
        .physical_field("dst", dst)
        .physical_field("lhs", if_true)
        .physical_field("rhs", if_false)
        .field("cc", cc.name())
}

fn cmp(lhs: &str, rhs: &str) -> CodeInstruction {
    build("cmp", &[("lhs", lhs), ("rhs", rhs)])
}

fn machine(pairs: &[(&str, u64)]) -> HashMap<String, u64> {
    let mut registers: HashMap<String, u64> = pairs
        .iter()
        .map(|(name, value)| (name.to_string(), *value))
        .collect();
    registers.insert("s11".to_string(), 0x1000); // the arena base
    registers
}

/// x9 → t3, x10 → t4, x11 → t5, x12 → t6, x13 → s0 (`map_scratch_register`).
#[test]
fn compare_and_set_matches_every_condition_with_a_register_rhs() {
    for cc in CondCode::ALL {
        let out = sel(&[cmp("x9", "x10"), cset("x11", cc)]);
        assert!(
            !values(&out)
                .iter()
                .any(|value| value == "t0" || value == "gp"),
            "{cc:?}: the fused set uses no t0 (bug-749) and no snapshot: {:?}",
            values(&out)
        );
        for a in VALUES {
            for b in VALUES {
                let mut registers = machine(&[("t3", a as u64), ("t4", b as u64)]);
                run(&out, &mut registers);
                assert_eq!(
                    registers["t5"],
                    u64::from(cc.holds(a as u64, b as u64)),
                    "{cc:?} {a} {b}"
                );
            }
        }
    }
}

#[test]
fn compare_and_set_with_one_register_on_both_sides() {
    for cc in CondCode::ALL {
        let out = sel(&[cmp("x9", "x9"), cset("x11", cc)]);
        for a in VALUES {
            let mut registers = machine(&[("t3", a as u64)]);
            run(&out, &mut registers);
            assert_eq!(registers["t5"], u64::from(cc.holds(a as u64, a as u64)));
        }
        // ... and into one of its own operands.
        let out = sel(&[cmp("x9", "x10"), cset("x9", cc)]);
        for a in VALUES {
            for b in VALUES {
                let mut registers = machine(&[("t3", a as u64), ("t4", b as u64)]);
                run(&out, &mut registers);
                assert_eq!(registers["t3"], u64::from(cc.holds(a as u64, b as u64)));
            }
        }
    }
}

#[test]
fn compare_immediate_and_set_uses_zero_or_t1_for_the_immediate() {
    for cc in CondCode::ALL {
        for imm in [0_i64, 5, -3] {
            let out = sel(&[
                build("cmp_imm", &[("lhs", "x9"), ("rhs", &imm.to_string())]),
                cset("x11", cc),
            ]);
            assert!(!values(&out).iter().any(|value| value == "t0"));
            if imm == 0 {
                assert!(!values(&out).iter().any(|value| value == "t1"));
            }
            for a in VALUES {
                let mut registers = machine(&[("t3", a as u64)]);
                run(&out, &mut registers);
                assert_eq!(
                    registers["t5"],
                    u64::from(cc.holds(a as u64, imm as u64)),
                    "{cc:?} {a} vs #{imm}"
                );
            }
        }
    }
}

#[test]
fn compare_and_select_picks_the_right_value_under_every_aliasing() {
    // (dst, if_true, if_false): a third register, dst == true, dst == false,
    // dst == a compare operand, and both values one register.
    let shapes = [
        ("x11", "x12", "x13"),
        ("x12", "x12", "x13"),
        ("x13", "x12", "x13"),
        ("x9", "x12", "x13"),
        ("x11", "x12", "x12"),
    ];
    let home = |name: &str| remap_register(name).unwrap();
    for cc in CondCode::ALL {
        for (dst, if_true, if_false) in shapes {
            for immediate in [false, true] {
                let compare = if immediate {
                    build("cmp_imm", &[("lhs", "x9"), ("rhs", "2")])
                } else {
                    cmp("x9", "x10")
                };
                let out = sel(&[compare, csel(dst, if_true, if_false, cc)]);
                assert!(!values(&out)
                    .iter()
                    .any(|value| value == "t0" || value == "gp"));
                for a in VALUES {
                    for b in [-1_i64, 2, i64::MAX] {
                        let (t, f) = (0x1111_u64, 0x2222_u64);
                        let mut registers = machine(&[("t3", a as u64), ("t4", b as u64)]);
                        registers.insert(home(if_true), t);
                        registers.insert(home(if_false), f);
                        let rhs = if immediate { 2 } else { b as u64 };
                        let expect = if cc.holds(a as u64, rhs) {
                            registers[&home(if_true)]
                        } else {
                            registers[&home(if_false)]
                        };
                        run(&out, &mut registers);
                        assert_eq!(registers[&home(dst)], expect, "{cc:?} {dst} {a} {b}");
                    }
                }
            }
        }
    }
}

#[test]
fn an_unfused_reader_after_allocation_reads_the_compare_snapshot() {
    // Spill code between the pair (here a reload-like `mov`) defeats fusion;
    // the bare compare snapshots its operands and the reader re-derives the
    // condition from them, even after the original lhs register is rewritten.
    for cc in CondCode::ALL {
        for select in [false, true] {
            let reader = if select {
                csel("x11", "x12", "x13", cc)
            } else {
                cset("x11", cc)
            };
            let out = sel(&[
                cmp("x9", "x10"),
                build("mov", &[("dst", "x9"), ("src", "x14")]),
                reader,
            ]);
            for a in VALUES {
                for b in [-1_i64, 0, 7] {
                    let mut registers = machine(&[
                        ("t3", a as u64),
                        ("t4", b as u64),
                        ("t6", 0x1111),
                        ("s0", 0x2222),
                        ("s3", 99),
                    ]);
                    run(&out, &mut registers);
                    let holds = cc.holds(a as u64, b as u64);
                    let expect = match (select, holds) {
                        (false, holds) => u64::from(holds),
                        (true, true) => 0x1111,
                        (true, false) => 0x2222,
                    };
                    assert_eq!(registers["t5"], expect, "{cc:?} select={select} {a} {b}");
                }
            }
        }
    }
}

#[test]
fn a_reader_with_no_compare_at_all_is_refused() {
    let result = std::panic::catch_unwind(|| sel(&[cset("x11", CondCode::Eq)]));
    assert!(result.is_err());
}
