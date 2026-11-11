//! The decoder against the encoder: every form `encode::emitter` writes is
//! encoded here and decoded back to its expected text. The texts follow the
//! LLVM disassembler lldb uses (checked against `otool -tV` over the example
//! programs), and the guard at the end fails when the encoder gains a form
//! this table does not cover. Beyond the encoder's forms, `lldb_words.txt`
//! holds the decoder to lldb's text for the code of dyld and the system
//! libraries, and an ignored test compares a whole corpus against lldb.

use super::{decode, Flow};
use crate::arch::aarch64::encode::encode_instruction;
use crate::codegen::engine::types::CodeInstruction;

mod bitmask;
mod refused;
mod spellings;
mod swept;
mod table;

use table::table;

const PC: u64 = 0x1_0000_1000;

/// Encode `instruction` and decode each word it produced, at `PC` onwards.
fn round_trip(instruction: &CodeInstruction) -> Vec<String> {
    let bytes = encode_instruction(instruction).expect("the encoder accepts it");
    bytes
        .chunks_exact(4)
        .enumerate()
        .map(|(index, word)| {
            let word = u32::from_le_bytes(word.try_into().unwrap());
            decode(word, PC + index as u64 * 4)
                .unwrap_or_else(|| panic!("{word:#010x} does not decode"))
                .text
        })
        .collect()
}

fn op(mnemonic: &str, fields: &[(&'static str, &str)]) -> CodeInstruction {
    fields.iter().fold(
        CodeInstruction::new(mnemonic),
        |instruction, (name, value)| instruction.physical_field(name, *value),
    )
}

#[test]
fn every_encoded_form_decodes_to_its_text() {
    for (mnemonic, fields, expected) in table() {
        assert_eq!(
            round_trip(&op(mnemonic, &fields)),
            expected,
            "{mnemonic} {fields:?}"
        );
    }
}

/// Branches and calls are patched by the encoder's label pass or the linker,
/// so they are decoded from their final words.
#[test]
fn branches_decode_their_targets() {
    let decoded = |word: u32| decode(word, PC).unwrap();
    let b = decoded(0x1400_0002);
    assert_eq!(
        (b.text.as_str(), b.flow, b.target),
        ("b      0x100001008", Flow::Branch, Some(PC + 8))
    );
    let back = decoded(0x17ff_fffe);
    assert_eq!(back.target, Some(PC - 8));
    let bl = decoded(0x9400_0010);
    assert_eq!(
        (bl.text.as_str(), bl.flow),
        ("bl     0x100001040", Flow::Call)
    );
    for (code, name) in [
        (0x0, "eq"),
        (0x1, "ne"),
        (0xa, "ge"),
        (0xb, "lt"),
        (0xc, "gt"),
        (0xd, "le"),
        (0x7, "vc"),
        (0x6, "vs"),
        (0x8, "hi"),
        (0x3, "lo"),
        (0x2, "hs"),
        (0x4, "mi"),
        (0x5, "pl"),
        (0x9, "ls"),
    ] {
        let branch = decoded(0x5400_0040 | code);
        assert_eq!(branch.text, format!("b.{name:<4} 0x100001008"), "{code:#x}");
        assert_eq!((branch.flow, branch.target), (Flow::Branch, Some(PC + 8)));
    }
    assert_eq!(decoded(0x54ff_ffeb).target, Some(PC - 4));
    let ret = decoded(0xd65f_03c0);
    assert_eq!(ret.flow, Flow::Return);
}

/// plan-171-B: the words the encoder emits for `cbz`/`cbnz`/`tbz`/`tbnz`
/// (`encode::tests::zero_bit_branches`, the same clang words) decode to the
/// operands they were built from — the round trip the table cannot hold for a
/// label branch.
#[test]
fn zero_and_bit_branches_decode_to_their_operands() {
    for (word, text, target) in [
        (0xb400_0160, "cbz    x0, 0x10000102c", PC + 0x2c),
        (0xb500_0149, "cbnz   x9, 0x100001028", PC + 0x28),
        (0x3600_0100, "tbz    w0, #0x0, 0x100001020", PC + 0x20),
        (0x3750_00ef, "tbnz   w15, #0xa, 0x10000101c", PC + 0x1c),
        (0x36f8_0083, "tbz    w3, #0x1f, 0x100001010", PC + 0x10),
        (0xb700_007b, "tbnz   x27, #0x20, 0x10000100c", PC + 0xc),
        (0xb7ff_fec1, "tbnz   x1, #0x3f, 0x100000fd8", PC - 0x28),
    ] {
        let decoded = decode(word, PC).unwrap();
        assert_eq!(
            (decoded.text.as_str(), decoded.flow, decoded.target),
            (text, Flow::Branch, Some(target)),
            "{word:#010x}"
        );
    }
}

#[test]
fn an_adrp_and_its_add_carry_the_address_they_form() {
    // adrp x3, 2 (pages); add x3, x3, #0x440.
    let adrp = decode(0x9000_0003 | (2 << 29), PC + 0x10).unwrap();
    assert_eq!(adrp.text, "adrp   x3, 2");
    assert_eq!(adrp.page, Some((3, 0x1_0000_3000)));
    let add = decode(0x9100_0000 | (0x440 << 10) | (3 << 5) | 3, PC + 0x14).unwrap();
    assert_eq!(add.page_offset, Some((3, 0x440)));
    let negative = decode(0x9000_0003 | (0x7ffff << 5) | (3 << 29), PC).unwrap();
    assert_eq!(negative.text, "adrp   x3, -1");
    assert_eq!(negative.page, Some((3, PC - 0x1000)));
    let wide = decode(0xd280_0000 | (0xde83 << 5) | 8, PC).unwrap();
    assert_eq!(wide.value, Some(0xde83));
}

/// `pc`, word and text of each row of an lldb listing in the
/// `<pc>\t<word>\t<text>` form `tools/oracles/aarch64-decode` writes.
fn lldb_rows(listing: &str) -> impl Iterator<Item = (u64, u32, &str)> {
    listing
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .map(|line| {
            let mut fields = line.splitn(3, '\t');
            let mut next = || fields.next().expect("three tab-separated fields");
            let pc = u64::from_str_radix(next().trim_start_matches("0x"), 16).unwrap();
            let word = u32::from_str_radix(next(), 16).unwrap();
            (pc, word, next())
        })
}

#[test]
fn decodes_words_as_lldb_does() {
    let mut wrong = Vec::new();
    for (pc, word, text) in lldb_rows(include_str!("lldb_words.txt")) {
        let decoded = decode(word, pc).map(|instruction| instruction.text);
        if decoded.as_deref() != Some(text) {
            wrong.push(format!("{word:#010x}: lldb `{text}`, decoded {decoded:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The words `mfb dbg` first met undecoded, at program entry (dyld's start and
/// `mach_init`) and in a frame record's store.
#[test]
fn dyld_entry_code_decodes() {
    for (word, text) in [
        (0x927c_ec1f, "and    sp, x0, #0xfffffffffffffff0"),
        (0xd61f_0060, "br     x3"),
        (0xd503_237f, "pacibsp"),
        (0xa9be_4ff4, "stp    x20, x19, [sp, #-0x20]!"),
        (0xa901_7bfd, "stp    x29, x30, [sp, #0x10]"),
    ] {
        assert_eq!(
            decode(word, PC)
                .map(|instruction| instruction.text)
                .as_deref(),
            Some(text),
            "{word:#010x}"
        );
    }
}

#[test]
fn every_way_out_of_a_function_has_its_flow() {
    let decoded = |word: u32| decode(word, PC).unwrap();
    for word in [0xd65f_03c0, 0xd65f_0020, 0xd65f_0bff, 0xd65f_0fff] {
        assert_eq!(decoded(word).flow, Flow::Return, "{word:#010x}");
    }
    // `br x16`, `braaz x1`, `braa x4, x3`: jumps to a register.
    for word in [0xd61f_0200, 0xd61f_083f, 0xd71f_0883] {
        let jump = decoded(word);
        assert_eq!(
            (jump.flow, jump.target),
            (Flow::Branch, None),
            "{word:#010x}"
        );
    }
    // `blraaz x2`, `blraa x9, x17`.
    for word in [0xd63f_085f, 0xd73f_0931] {
        assert_eq!(decoded(word).flow, Flow::Call, "{word:#010x}");
    }
    // `cbz w3, +0x24`, `tbnz x5, #33, -4`, `bc.ne +8`.
    let cbz = decoded(0x3400_0123);
    assert_eq!((cbz.flow, cbz.target), (Flow::Branch, Some(PC + 0x24)));
    let tbnz = decoded(0xb70f_ffe5);
    assert_eq!(
        (tbnz.text.as_str(), tbnz.flow, tbnz.target),
        ("tbnz   x5, #0x21, 0x100000ffc", Flow::Branch, Some(PC - 4))
    );
    let bc = decoded(0x5400_0051);
    assert_eq!(
        (bc.text.as_str(), bc.flow, bc.target),
        ("bc.ne  0x100001008", Flow::Branch, Some(PC + 8))
    );
}

#[test]
fn an_adr_and_a_literal_load_carry_the_address_they_name() {
    // `adr x0, +0x20`; `ldr x0, +0x10`.
    let adr = decode(0x1000_0100, PC).unwrap();
    assert_eq!(
        (adr.text.as_str(), adr.flow, adr.target),
        ("adr    x0, 0x100001020", Flow::Next, Some(PC + 0x20))
    );
    let literal = decode(0x5800_0080, PC).unwrap();
    assert_eq!(
        (literal.text.as_str(), literal.flow, literal.target),
        ("ldr    x0, 0x100001010", Flow::Next, Some(PC + 0x10))
    );
}

#[test]
fn a_mov_of_an_immediate_carries_its_signed_value() {
    // `movn w0, #1` (`mov w0, #-0x2`), `movz w9, #0x8000, lsl #16`,
    // `orr x9, xzr, #0xcccccccccccccccc`.
    for (word, text, value) in [
        (0x1280_0020, "mov    w0, #-0x2", -2),
        (0x52b0_0009, "mov    w9, #-0x80000000", -0x8000_0000),
        (
            0xb202_e7e9,
            "mov    x9, #-0x3333333333333334",
            -0x3333_3333_3333_3334,
        ),
    ] {
        let mov = decode(word, PC).unwrap();
        assert_eq!(
            (mov.text.as_str(), mov.value),
            (text, Some(value)),
            "{word:#010x}"
        );
    }
}

#[test]
fn a_word_outside_the_decoded_extensions_does_not_decode() {
    // SVE `addvl x8, x8, #1`, SME `fmopa`, MTE `stg`, MOPS `setm`, and a
    // nonzero word in the `udf` space.
    for word in [
        0x0428_5028,
        0x819e_0908,
        0xd927_95e2,
        0x19c8_44f5,
        0x0001_0000,
    ] {
        assert_eq!(decode(word, PC), None, "{word:#010x}");
    }
}

/// Compares the decoder with lldb over a corpus written by
/// `tools/oracles/aarch64-decode` (`DECODE_CORPUS=<file>`): every word must
/// decode to lldb's text or not decode at all; the words left undecoded are
/// tallied by mnemonic.
#[test]
#[ignore = "needs a corpus from tools/oracles/aarch64-decode"]
fn decodes_a_corpus_as_lldb_does() {
    let path = std::env::var("DECODE_CORPUS").expect("DECODE_CORPUS names a corpus file");
    let corpus = std::fs::read_to_string(path).expect("the corpus reads");
    let (mut total, mut wrong) = (0usize, Vec::new());
    let mut undecoded = std::collections::BTreeMap::<&str, usize>::new();
    for (pc, word, text) in lldb_rows(&corpus) {
        // lldb shows data in the text section as `.long`.
        if text.starts_with(".long") {
            continue;
        }
        total += 1;
        match decode(word, pc) {
            None => {
                *undecoded
                    .entry(text.split(' ').next().unwrap())
                    .or_default() += 1
            }
            Some(instruction) if instruction.text != text => wrong.push(format!(
                "{word:#010x}: lldb `{text}`, decoded `{}`",
                instruction.text
            )),
            Some(_) => {}
        }
    }
    let mut tally = undecoded.into_iter().collect::<Vec<_>>();
    tally.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let left = tally.iter().map(|(_, count)| count).sum::<usize>();
    println!(
        "{total} words, {left} undecoded, {} decoded differently",
        wrong.len()
    );
    for (mnemonic, count) in tally {
        println!("undecoded {count:8} {mnemonic}");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Every mnemonic `emit_instruction` dispatches on appears in the table (or,
/// for the label branches and `bl`, in `branches_decode_their_targets` and
/// `zero_and_bit_branches_decode_to_their_operands`).
#[test]
fn the_table_covers_every_form_the_encoder_emits() {
    let source = include_str!("../encode/emitter/mod.rs");
    let body = &source[source.find("match instruction.op.mnemonic()").unwrap()..];
    let body = &body[..body.find("other => Err(").unwrap()];
    let mut emitted = Vec::new();
    for line in body.lines() {
        let line = line.trim_start().trim_start_matches('|').trim_start();
        let mut rest = line;
        while let Some(start) = rest.strip_prefix('"') {
            let Some(end) = start.find('"') else { break };
            emitted.push(start[..end].to_string());
            rest = start[end + 1..]
                .trim_start()
                .trim_start_matches('|')
                .trim_start();
        }
    }
    let tested = table()
        .into_iter()
        .map(|(mnemonic, _, _)| mnemonic.to_string())
        .collect::<Vec<_>>();
    let by_word = [
        "label", "b.eq", "b.ne", "b.ge", "b.lt", "b.gt", "b.le", "b.vc", "b.vs", "b.hi", "b.lo",
        "b.hs", "b.mi", "b.pl", "b.ls", "b", "bl", "cbz", "cbnz", "tbz", "tbnz",
    ];
    let missing = emitted
        .iter()
        .filter(|mnemonic| !tested.contains(mnemonic) && !by_word.contains(&mnemonic.as_str()))
        .collect::<Vec<_>>();
    assert!(
        emitted.len() > 100,
        "the scan found only {} mnemonics",
        emitted.len()
    );
    assert!(missing.is_empty(), "not decoded by any test: {missing:?}");
}
