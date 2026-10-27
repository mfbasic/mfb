//! The AArch64 logical-immediate ("bitmask immediate") encoder (plan-171-C §4.1).
//!
//! `AND`/`ORR`/`EOR` (immediate) and the `mov` (bitmask) alias carry their
//! constant as `N:immr:imms`, which the architecture's `DecodeBitMasks` expands
//! to a 64-bit value: an *element* of `e` bits (`e` ∈ {2, 4, 8, 16, 32, 64})
//! holding a run of `imms<low> + 1` ones rotated right by `immr`, repeated to
//! fill the register. So a value is encodable exactly when it is such a
//! repetition — never 0 and never all ones (a run fills at most `e − 1` bits of
//! its element). There are 5334 encodable 64-bit values.
//!
//! [`encode_logical_immediate`] inverts that: the smallest element size whose
//! repetition yields the value, then the run length and the rotation that
//! places it (the LLVM `processLogicalImmediate` algorithm). A wrong
//! `N:immr:imms` would silently encode a *different* mask, so the decoder's
//! `DecodeBitMasks` (`decode::integer::bitmask`) is the oracle the tests run
//! every encodable value and every `N:immr:imms` through.

/// The `(N, immr, imms)` fields that encode `value` as a 64-bit logical
/// immediate, or `None` when no bitmask immediate is `value`.
pub(crate) fn encode_logical_immediate(value: u64) -> Option<(u32, u32, u32)> {
    if value == 0 || value == u64::MAX {
        return None;
    }
    // The smallest element size whose repetition is the value.
    let mut size = 64u32;
    while size > 2 {
        let half = size / 2;
        let mask = (1u64 << half) - 1;
        if value & mask != (value >> half) & mask {
            break;
        }
        size = half;
    }
    let mask = if size == 64 {
        u64::MAX
    } else {
        (1u64 << size) - 1
    };
    let element = value & mask;
    let ones = element.count_ones();
    let run = (1u64 << ones) - 1;
    // The rotation that brings the run down to bit 0; none means the element's
    // ones are not one contiguous (cyclic) run.
    let rotate_right = |bits: u64, by: u32| -> u64 {
        if by == 0 {
            bits
        } else {
            ((bits >> by) | (bits << (size - by))) & mask
        }
    };
    let down = (0..size).find(|&by| rotate_right(element, by) == run)?;
    // `DecodeBitMasks` rotates the run *right* by `immr` to form the element.
    let immr = (size - down) % size;
    // `imms` spells the element size in its high bits (`0`, `10`, `110`, …,
    // `11110` for e = 32 … 2; `N` = 1 for e = 64) and the run length − 1 below.
    let imms = (!(size * 2 - 1) & 0x3f) | (ones - 1);
    let n = u32::from(size == 64);
    Some((n, immr, imms))
}
