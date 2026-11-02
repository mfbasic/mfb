//! `state_at` through exits shared by plan-171-H's row
//! (`optimizer::opt2::shared_exit`): a site's `b shared_exit_N` is a branch
//! inside the function, not a leave, and the site runs no epilogue
//! instruction before it, so the linear scan's state at every pc is the one
//! the unmerged function has at the matching pc. Encodings are the
//! assembler's (`clang -c -target arm64-apple-macos`, then `objdump -d`).

use super::*;

const PROLOGUE: [u32; 2] = [
    0xa9bd_7bf5, // stp x21, x30, [sp, #-0x30]!
    0xa901_53f3, // stp x19, x20, [sp, #0x10]
];
const BL: u32 = 0x97ff_fff9; // bl (a call: no frame effect)
const LDP_X19: u32 = 0xa941_53f3; // ldp x19, x20, [sp, #0x10]
const LDP_LR_POST: u32 = 0xa8c3_7bf5; // ldp x21, x30, [sp], #0x30
const RET: u32 = 0xd65f_03c0;

/// The shared layout: two sites branch to the one copy of `bl; epilogue`.
///
/// ```text
/// 0x1000 stp; 0x1004 stp; 0x1008 cbz x0, 0x1014; 0x100c mov x0, #1
/// 0x1010 b 0x101c                       ; site 1
/// 0x1014 cbz x1, 0x102c; 0x1018 mov x0, #2
/// 0x101c bl; 0x1020 ldp x19; 0x1024 ldp lr post; 0x1028 ret   ; shared
/// 0x102c mov x0, #3; 0x1030 b 0x101c    ; site 3
/// ```
const SHARED: [u32; 13] = [
    PROLOGUE[0],
    PROLOGUE[1],
    0xb400_0060, // cbz x0, +0xc
    0xd280_0020, // mov x0, #1
    0x1400_0003, // b +0xc (shared_exit_0)
    0xb400_00c1, // cbz x1, +0x18
    0xd280_0040, // mov x0, #2
    BL,
    LDP_X19,
    LDP_LR_POST,
    RET,
    0xd280_0060, // mov x0, #3
    0x17ff_fffb, // b -0x14 (shared_exit_0)
];

/// The same function before the row: every site has its own copy.
const UNSHARED: [u32; 20] = [
    PROLOGUE[0],
    PROLOGUE[1],
    0xb400_00c0, // cbz x0, +0x18
    0xd280_0020, // mov x0, #1
    BL,
    LDP_X19,
    LDP_LR_POST,
    RET,
    0xb400_00c1, // cbz x1, +0x18
    0xd280_0040, // mov x0, #2
    BL,
    LDP_X19,
    LDP_LR_POST,
    RET,
    0xd280_0060, // mov x0, #3
    BL,
    LDP_X19,
    LDP_LR_POST,
    RET,
    RET,
];

/// The state at the pc of `words[index]`: the scan runs from the function's
/// start up to (not including) that instruction.
fn state(words: &[u32], index: usize) -> FrameState {
    let code = words[..index]
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect::<Vec<_>>();
    let start = 0x1000;
    let end = start + 4 * words.len() as u64;
    state_at(&AARCH64, &code, start, start, Some(end))
}

/// The body's state: `sp` 0x30 below the CFA, `lr` saved at CFA − 0x28.
const BODY: FrameState = FrameState {
    sp: Some(-0x30),
    lr: Some(-0x28),
    fp_saved: None,
    fp: None,
};

#[test]
fn a_pc_after_a_shared_exit_branch_is_in_the_body() {
    // (a) The second site's `cbz`, after the first site's `b shared_exit_0`.
    assert_eq!(state(&SHARED, 5), BODY);
    assert_eq!(state(&SHARED, 5), state(&UNSHARED, 8));
    // The third site, after the shared copy's `ret`.
    assert_eq!(state(&SHARED, 11), BODY);
    assert_eq!(state(&SHARED, 11), state(&UNSHARED, 14));
}

#[test]
fn a_pc_at_the_shared_call_is_in_the_body() {
    // (c) The shared `bl`.
    assert_eq!(state(&SHARED, 7), BODY);
    assert_eq!(state(&SHARED, 7), state(&UNSHARED, 10));
}

#[test]
fn a_pc_inside_the_shared_epilogue_matches_the_unshared_one() {
    // (b) Between the two restores: `x19`/`x20` are back, `lr` is still saved.
    assert_eq!(state(&SHARED, 9), BODY);
    assert_eq!(state(&SHARED, 9), state(&UNSHARED, 12));
    // At the `ret`: the frame is gone and `lr` holds the return address.
    assert_eq!(state(&SHARED, 10), FrameState::ENTRY);
    assert_eq!(state(&SHARED, 10), state(&UNSHARED, 13));
}
