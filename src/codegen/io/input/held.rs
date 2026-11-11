//! Which keys `io::readKey` has reported down (bug-973).
//!
//! The rule: a key Release reaches the program only when the program was given
//! that key's Press. A Press can fail to reach it two ways, on every source: a
//! line read (`io::readLine`, `io::input`) consumed it — on an `--app` window's
//! line editor before it ever became a key event, or as a key event the line
//! reader assembled the line from (a canvas, or any surface after a `readKey`
//! left the input raw) — or it arrived before the program read keys at all.
//! Either way its Release, arriving later, is a release of a key the program
//! never saw go down: Return's, right after a `readLine`.
//!
//! The read engine is the one place that knows which Presses it handed to the
//! program, so the rule lives here, in `readKey`, the only reader that returns
//! key events; no surface has to know. Each thread's input region keeps the
//! [`INPUT_HELD_KEYS`] keys whose Press `readKey` returned and whose Release it
//! has not: a Press adds its key, a Release whose key is there removes it and is
//! returned, and any other Release is consumed and skipped.
//!
//! A key is named by its `KeyName` for a named key, and by its kitty key
//! number for a Unicode key — the unshifted key, which the press and the release
//! agree on whatever happened to Shift in between (the grapheme does not: Shift
//! held at the press and let go before the release gives `A` and then `a`). A
//! Unicode key with no key number (text typed in a form that carries no events)
//! has no release to pair, and is not tracked.

use super::decode::{TOKEN_CODE, TOKEN_EVENT, TOKEN_KEY};
use super::keys::{KeyEvent, KeyName};
use super::{INPUT_HELD_KEYS, INPUT_STATE_HELD_OFFSET, INPUT_STATE_TOKEN_OFFSET};
use crate::codegen::engine::types::CodeInstruction;
use crate::codegen::engine::util::Vregs;
use crate::codegen::error::constants::ARENA_STATE_REGISTER;
use crate::codegen::io::stdin::field_addr;
use crate::target::shared::abi;

/// The tag that keeps a Unicode key's name apart from every `KeyName` ordinal.
pub(crate) const UNICODE_KEY_TAG: u64 = 1 << 32;

/// `readKey`'s filter, on the token the engine just decoded into the region at
/// `state_offset`: fall through to build the key, or branch to `next` (read the
/// next token) for a Release whose Press the program was not given. A Press
/// records its key first.
pub(crate) fn emit_held_key_filter(
    symbol: &str,
    state_offset: usize,
    next: &str,
    instructions: &mut Vec<CodeInstruction>,
    vregs: &mut Vregs,
) {
    let l = |name: &str| format!("{symbol}_held_{name}");
    let (deliver, press, scan, found, held_scan, free_scan, free_found, take_first) = (
        l("deliver"),
        l("press"),
        l("scan"),
        l("found"),
        l("held_scan"),
        l("free_scan"),
        l("free_found"),
        l("take_first"),
    );
    let region = vregs.next();
    let id = vregs.next();
    let t = vregs.next();
    let event = vregs.next();
    let i = vregs.next();
    let slot = vregs.next();
    let entry = vregs.next();
    let token = |offset: usize| INPUT_STATE_TOKEN_OFFSET + offset;
    field_addr(region, ARENA_STATE_REGISTER, state_offset, instructions);
    // id = the key name; an untracked key is delivered as it is.
    let named = l("named");
    instructions.extend([
        abi::load_u64(id, region, token(TOKEN_KEY)),
        abi::compare_immediate(id, &(KeyName::Unicode as u64).to_string()),
        abi::branch_ne(&named),
        abi::load_u64(id, region, token(TOKEN_CODE)),
        abi::compare_immediate(id, "0"),
        abi::branch_eq(&deliver),
        abi::move_immediate(t, "Integer", &UNICODE_KEY_TAG.to_string()),
        abi::or_registers(id, id, t),
        abi::label(&named),
        abi::load_u64(event, region, token(TOKEN_EVENT)),
        abi::compare_immediate(event, &(KeyEvent::Press as u64).to_string()),
        abi::branch_eq(&press),
        abi::compare_immediate(event, &(KeyEvent::Release as u64).to_string()),
        abi::branch_ne(&deliver),
    ]);
    // `slot` = the address of entry `i` of the held set.
    let entry_at = |instructions: &mut Vec<CodeInstruction>| {
        instructions.extend([
            abi::shift_left_immediate(slot, i, 3),
            abi::add_registers(slot, slot, region),
            abi::load_u64(entry, slot, INPUT_STATE_HELD_OFFSET),
        ]);
    };
    // Release: delivered only when its key is held, which it then no longer is.
    instructions.extend([
        abi::move_immediate(i, "Integer", "0"),
        abi::label(&scan),
        abi::compare_immediate(i, &INPUT_HELD_KEYS.to_string()),
        abi::branch_ge(next),
    ]);
    entry_at(instructions);
    instructions.extend([
        abi::compare_registers(entry, id),
        abi::branch_eq(&found),
        abi::add_immediate(i, i, 1),
        abi::branch(&scan),
        abi::label(&found),
        abi::store_u64(abi::ZERO, slot, INPUT_STATE_HELD_OFFSET),
        abi::branch(&deliver),
    ]);
    // Press: record the key once (a key already held stays one entry), in a free
    // entry. With all of them taken (more keys down than any keyboard reports, or
    // Releases a surface never sent), the first entry gives way.
    instructions.extend([
        abi::label(&press),
        abi::move_immediate(i, "Integer", "0"),
        abi::label(&held_scan),
        abi::compare_immediate(i, &INPUT_HELD_KEYS.to_string()),
        abi::branch_ge(&l("not_held")),
    ]);
    entry_at(instructions);
    instructions.extend([
        abi::compare_registers(entry, id),
        abi::branch_eq(&deliver),
        abi::add_immediate(i, i, 1),
        abi::branch(&held_scan),
        abi::label(&l("not_held")),
        abi::move_immediate(i, "Integer", "0"),
        abi::label(&free_scan),
        abi::compare_immediate(i, &INPUT_HELD_KEYS.to_string()),
        abi::branch_ge(&take_first),
    ]);
    entry_at(instructions);
    instructions.extend([
        abi::compare_immediate(entry, "0"),
        abi::branch_eq(&free_found),
        abi::add_immediate(i, i, 1),
        abi::branch(&free_scan),
        abi::label(&take_first),
        abi::move_immediate(i, "Integer", "0"),
    ]);
    entry_at(instructions);
    instructions.extend([
        abi::label(&free_found),
        abi::store_u64(id, slot, INPUT_STATE_HELD_OFFSET),
        abi::label(&deliver),
    ]);
}
