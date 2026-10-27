//! plan-171-C: the bitmask-immediate encoder
//! (`encode::bitmask::encode_logical_immediate`) against the decoder's ARM
//! `DecodeBitMasks` (`decode::integer::bitmask`). A wrong `N:immr:imms` would
//! silently encode a different mask, so both directions are exhaustive: every
//! one of the 8192 `N:immr:imms` patterns the decoder accepts re-encodes to a
//! pattern that decodes to the same value, and every encodable value — built
//! here independently, as a rotated run of ones repeated across the register —
//! encodes. There are exactly 5334 of them.

use super::super::integer::bitmask;
use crate::arch::aarch64::encode::bitmask::encode_logical_immediate;
use std::collections::BTreeSet;

fn decoded(fields: (u32, u32, u32)) -> Option<u64> {
    let (n, immr, imms) = fields;
    bitmask(n, imms, immr, true)
}

#[test]
fn every_decodable_pattern_round_trips_through_the_encoder() {
    let mut values = BTreeSet::new();
    for n in 0..2 {
        for immr in 0..64 {
            for imms in 0..64 {
                let Some(value) = decoded((n, immr, imms)) else {
                    continue;
                };
                let fields = encode_logical_immediate(value)
                    .unwrap_or_else(|| panic!("{value:#x} decodes but does not encode"));
                assert_eq!(decoded(fields), Some(value), "{value:#x} via {fields:?}");
                values.insert(value);
            }
        }
    }
    assert_eq!(values.len(), 5334);
}

#[test]
fn every_rotated_run_encodes_and_nothing_else_does() {
    let mut values = BTreeSet::new();
    for size in [2u32, 4, 8, 16, 32, 64] {
        let mask = if size == 64 {
            u64::MAX
        } else {
            (1u64 << size) - 1
        };
        for ones in 1..size {
            let run = (1u64 << ones) - 1;
            for rotate in 0..size {
                let element = if rotate == 0 {
                    run
                } else {
                    ((run << rotate) | (run >> (size - rotate))) & mask
                };
                let value = (0..64 / size).fold(0u64, |value, at| value | element << (at * size));
                let fields = encode_logical_immediate(value)
                    .unwrap_or_else(|| panic!("{value:#x} is a bitmask but does not encode"));
                assert_eq!(decoded(fields), Some(value), "{value:#x}");
                values.insert(value);
            }
        }
    }
    assert_eq!(values.len(), 5334);
    for value in [
        0,
        u64::MAX,
        0x1234_5678_9abc_def0,
        0x1_2345_6789,
        0x5555_5555_5555_5554,
        0x0000_ffff_0000_fffe,
        0x8000_0000_0000_0001_u64.rotate_left(7) | 0x10,
    ] {
        assert!(!values.contains(&value));
        assert_eq!(encode_logical_immediate(value), None, "{value:#x}");
    }
    // A sweep of values that are not bitmasks: every one is refused.
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    for _ in 0..100_000 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        assert_eq!(
            encode_logical_immediate(state).is_some(),
            values.contains(&state),
            "{state:#x}"
        );
    }
}
