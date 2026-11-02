//! plan-171-J §4.4: on a two-address target (x86-64) the `dst` of an
//! `add`/`sub`/`and`/`orr`/`eor`/`mul` whose `lhs` dies there prefers `lhs`'s
//! register, so the encoder needs no `mov dst, lhs`. A preference only: every
//! interference check still applies.

use super::*;
use crate::arch::x86_64::regmodel::X86_64RegisterModel;

fn set(dst: &str, value: &str) -> CodeInstruction {
    CodeInstruction::new("mov_imm")
        .physical_field("dst", dst)
        .field("type", "Integer")
        .field("value", value)
}

fn keep(src: &str, offset: &str) -> CodeInstruction {
    CodeInstruction::new("str_u64")
        .physical_field("src", src)
        .physical_field("base", "rsp")
        .field("offset", offset)
}

fn op(name: &str, dst: &str, lhs: &str, rhs: &str) -> CodeInstruction {
    CodeInstruction::new(name)
        .physical_field("dst", dst)
        .physical_field("lhs", lhs)
        .physical_field("rhs", rhs)
}

/// Allocate `body` for x86-64 at `level`; the `(dst, lhs)` registers of the
/// first instruction named `name`.
fn colored(body: Vec<CodeInstruction>, level: u8, name: &str) -> (String, String) {
    let mut instructions = vec![CodeInstruction::new("label").field("name", "entry")];
    instructions.extend(body);
    instructions.push(CodeInstruction::new("ret"));
    crate::optimizer::with_opt_level(crate::optimizer::OptLevel(level), || {
        allocate(&mut instructions, &X86_64RegisterModel, 64, &[], None)
    });
    let at = instructions
        .iter()
        .find(|instruction| instruction.op.mnemonic() == name)
        .expect("the op survives allocation");
    (at.get("dst").unwrap(), at.get("lhs").unwrap())
}

#[test]
fn a_dying_lhs_gives_dst_its_register() {
    let (v0, v1, v2) = (vreg_name(0), vreg_name(1), vreg_name(2));
    for name in ["add", "sub", "and", "orr", "eor", "mul"] {
        let body = || {
            vec![
                set(&v0, "5"),
                set(&v1, "7"),
                op(name, &v2, &v0, &v1),
                keep(&v2, "0"),
                keep(&v1, "8"),
            ]
        };
        let (dst, lhs) = colored(body(), 1, name);
        assert_eq!(dst, lhs, "{name}: -O1 takes the preference");
        let (dst, lhs) = colored(body(), 0, name);
        assert_ne!(dst, lhs, "{name}: -O0 colors as before");
    }
}

#[test]
fn a_live_lhs_keeps_its_register() {
    let (v0, v1, v2) = (vreg_name(0), vreg_name(1), vreg_name(2));
    let (dst, lhs) = colored(
        vec![
            set(&v0, "5"),
            set(&v1, "7"),
            op("add", &v2, &v0, &v1),
            keep(&v2, "0"),
            keep(&v0, "8"),
        ],
        1,
        "add",
    );
    assert_ne!(dst, lhs, "lhs is read after the add");
}

#[test]
fn a_busy_register_refuses_the_preference() {
    let (v0, v1, v2) = (vreg_name(0), vreg_name(1), vreg_name(2));
    let body = |fixed: &str| {
        vec![
            set(&v0, "5"),
            set(&v1, "7"),
            op("add", &v2, &v0, &v1),
            set(fixed, "9"),
            keep(fixed, "16"),
            keep(&v2, "0"),
        ]
    };
    // Which register `lhs` gets with a harmless fixed write elsewhere.
    let (_, lhs) = colored(body("rax"), 1, "add");
    // That register written by name while `dst` is still live: `dst` must
    // take another one.
    let (dst, busy_lhs) = colored(body(&lhs), 1, "add");
    assert_eq!(busy_lhs, lhs);
    assert_ne!(dst, lhs, "{lhs} is busy over dst's life");
}
