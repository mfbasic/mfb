//! plan-171-C §4.3: AArch64 `mov_imm` as the shortest of a `movz` chain, a
//! `movn` chain and one `orr xd, xzr, #bitmask` (ties to `movz`, then `movn`).
//! Oracle words: `clang -c -target arm64-apple-macos` of the spelled
//! instructions, read back with `otool -tv`. The sweep re-derives every
//! encoding's value through the decoder (`decode::decode`, checked against
//! lldb) plus the `movk` halfword it patches.

use super::*;
use crate::arch::aarch64::decode::decode;

fn mov_imm_words(dst: &str, value: u64) -> Vec<u32> {
    emit_words("mov_imm", &[("dst", dst), ("value", &value.to_string())])
}

#[test]
fn mov_imm_picks_the_shortest_form_as_clang_spells_it() {
    for (dst, value, words) in [
        // 0: movz x13, #0
        ("x13", 0, vec![0xd280_000d]),
        // -1: movn x1, #0 — one word (four before)
        ("x1", u64::MAX, vec![0x9280_0001]),
        // movn x3, #0xffff, lsl #16 (also a bitmask: the tie goes to movn)
        ("x3", 0xffff_ffff_0000_ffff, vec![0x92bf_ffe3]),
        // movn x14, #0xfffe
        ("x14", 0xffff_ffff_ffff_0001, vec![0x929f_ffce]),
        // movn x10, #0xedcb, lsl #16
        ("x10", 0xffff_ffff_1234_ffff, vec![0x92bd_b96a]),
        // orr x2, xzr, #0xffff00000000ffff (movz and movn would take two)
        ("x2", 0xffff_0000_0000_ffff, vec![0xb250_7fe2]),
        // orr x4, xzr, #0x5555555555555555
        ("x4", 0x5555_5555_5555_5555, vec![0xb200_f3e4]),
        // orr x5, xzr, #0x00ff00ff00ff00ff
        ("x5", 0x00ff_00ff_00ff_00ff, vec![0xb200_9fe5]),
        // movz x6, #0x8000, lsl #48 (i64::MIN; also a bitmask — the tie goes to movz)
        ("x6", 1 << 63, vec![0xd2f0_0006]),
        // movz x7, #0x1, lsl #16 — the movz starts at the first non-zero halfword
        ("x7", 0x1_0000, vec![0xd2a0_0027]),
        // movz x15, #0x2345; movk x15, #0x1, lsl #16
        ("x15", 0x1_2345, vec![0xd284_68af, 0xf2a0_002f]),
        // movz x8, #0x1234; movk x8, #0x5678, lsl #32
        ("x8", 0x0000_5678_0000_1234, vec![0xd282_4688, 0xf2ca_cf08]),
        // movn x9, #0x1234; movk x9, #0x5678, lsl #32
        ("x9", 0xffff_5678_ffff_edcb, vec![0x9282_4689, 0xf2ca_cf09]),
        // movz and movn both take three words: movz x12, #0x1234;
        // movk x12, #0xffff, lsl #16; movk x12, #0x5678, lsl #48
        (
            "x12",
            0x5678_0000_ffff_1234,
            vec![0xd282_468c, 0xf2bf_ffec, 0xf2ea_cf0c],
        ),
    ] {
        assert_eq!(mov_imm_words(dst, value), words, "{dst} = {value:#x}");
    }
}

#[test]
fn mov_imm_into_the_zero_register_never_writes_sp() {
    // `orr` with Rd 31 writes sp, so a bitmask value takes a move-wide chain.
    for word in mov_imm_words("xzr", 0x5555_5555_5555_5555) {
        assert_ne!(word & 0xff80_0000, 0xb200_0000, "{word:#010x} is an orr");
    }
}

/// The value a `mov_imm` encoding leaves in its register, read back word by
/// word: the decoder's value of the leading `mov` alias, then each `movk`.
fn value_set_by(words: &[u32]) -> u64 {
    let lead = decode(words[0], 0).expect("decodes");
    let mut value = lead.value.expect("a mov alias carries its value") as u64;
    for &word in &words[1..] {
        assert_eq!(word & 0xff80_0000, 0xf280_0000, "{word:#010x} is a movk");
        let hw = (word >> 21) & 3;
        let imm16 = u64::from((word >> 5) & 0xffff);
        value = (value & !(0xffff << (hw * 16))) | (imm16 << (hw * 16));
    }
    value
}

#[test]
fn mov_imm_sets_every_value_in_no_more_words_than_the_movz_chain() {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..20_000 {
        let random = next();
        // Halfwords drawn from 0, 0xffff and random, so every chain shape and
        // tie occurs, plus the raw value.
        let shaped = (0..4).fold(0u64, |value, hw| {
            let half = match (random >> (hw * 2)) & 3 {
                0 => 0,
                1 => 0xffff,
                _ => (random >> (16 + hw * 8)) & 0xffff,
            };
            value | (half << (hw * 16))
        });
        for value in [random, shaped, !shaped, shaped.rotate_left(7)] {
            let words = mov_imm_words("x9", value);
            assert_eq!(value_set_by(&words), value, "{value:#x}: {words:x?}");
            let movz_chain = 1
                + (1..4)
                    .filter(|hw| (value >> (hw * 16)) & 0xffff != 0)
                    .count();
            assert!(words.len() <= movz_chain, "{value:#x}: {words:x?}");
        }
    }
}
