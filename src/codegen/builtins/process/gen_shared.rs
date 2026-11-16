//! Native code generation for the built-in `process` package (plan-90).
//!
//! A `Process` is a native resource (tag 10) sharing the canonical plan-80
//! resource record header — tag@0, handle (the child pid)@8, closed@16, generic
//! STATE@24, owner@32 — followed by a process-specific tail:
//!
//! ```text
//!   40  stdin-write fd   (parent's write end of the child's stdin; -1 once close'd)
//!   48  stdout-read fd   (parent's read end of the child's stdout)
//!   56  stderr-read fd   (parent's read end of the child's stderr)
//!   64  reaped flag      (0 = child not yet reaped; 1 = reaped, status cached)
//!   72  raw waitpid status (valid when reaped; C's `didSignal` reads WTERMSIG)
//!   80  cached exit code (valid when reaped; waitFor returns it, -1 on signal)
//!   88  stdout spill-buffer ptr (bug-475; 0 until `waitFor` has to drain)
//!   96  stderr spill-buffer ptr (bug-475; 0 until `waitFor` has to drain)
//! ```
//!
//! The two spill buffers are what keeps `waitFor` from deadlocking against a
//! child that outruns the pipe (bug-475). While it waits, `waitFor` moves
//! whatever the child has written out of the kernel pipe and into an arena block
//! hanging off `PROC_STDOUT_BUF`/`PROC_STDERR_BUF`; `receive`/`receiveBytes`/`poll` serve from that block
//! first and only then fall through to the fd, so the output is delivered in
//! order and nothing is discarded. Each block is:
//!
//! ```text
//!    0  capacity (bytes of the data region)
//!    8  length   (bytes written by the drain)
//!   16  offset   (bytes already handed back to a reader)
//!   24  data ...
//! ```
//!
//! Every helper receives the `Process` record pointer in `x0` (the first MFB
//! argument register) and returns the standard `(tag, value)` result in
//! `RESULT_TAG_REGISTER`/`RESULT_VALUE_REGISTER`.
//!
//! Each member now owns its own per-platform emission in its `func_*.rs`
//! (`Implementation::Os`); this module keeps only what is genuinely *shared*
//! across members: the record-tail offset constants below, the reusable `emit_*`
//! builders (`unix`/`windows` submodules), the one `lower_process_send_helper`
//! emitter shared by `send`/`sendBytes`, and the `process.__drop` helper (not a
//! descriptor member, so it is still reached by name).

// --- codegen tier imports (migration) ---
use super::*;
use crate::codegen::engine::builder::*;
use crate::codegen::engine::operand::*;
use crate::codegen::engine::types::*;
use crate::codegen::error::constants::*;
use crate::target::shared::abi;
use crate::target::shared::abi::Reg;
use crate::types::ParameterType;
use std::collections::HashMap;

/// The `(instructions, relocations, stack_size)` a `process` OS-seam body emits
/// before the `abi_function` wrapper finalizes it — the successor to the finalized
/// `HelperResult` tuple (see `net`'s `NetBodyParts`). `stack_size` is the sp-relative
/// locals region the body reserves.
pub(crate) type ProcBodyParts = (Vec<CodeInstruction>, Vec<CodeRelocation>, usize);

/// The `void` result every native `process.*` member returns from its per-member
/// `abi_function` body: every process body emits its own fallible ABI, so the wrapper
/// appends no epilogue. `type_` is `Nothing`; `text` carries the runtime-call name.
pub(crate) fn void_result(call: &str) -> ValueResult {
    ValueResult {
        origin: None,
        type_: ParameterType::Nothing,
        location: Operand::from("void"),
        text: call.to_string(),
    }
}

/// Route `process.__drop` to the Windows (`CreateProcess`) or Unix (fork/exec)
/// backend by `platform.family()`. `__drop` is the lone non-member helper still
/// reached by name (the scope-drop op, synthesized during IR lowering, not a
/// descriptor member with a `Body`), so it keeps this self-finalizing shim and its
/// own dispatch arm rather than routing through the `abi_function` path.
pub(crate) fn lower_process_drop_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> HelperResult {
    if platform.family() == PlatformFamily::Windows {
        gen_windows::lower_process_drop_helper(symbol, platform_imports, platform)
    } else {
        gen_unix::lower_process_drop_helper(symbol, platform_imports, platform)
    }
}

/// The pthread start routine `process::detach` hands each detached child to
/// (`gen_unix::lower_process_reaper_helper`, bug-474). Not a descriptor member and
/// not a runtime call — `func_detach.rs` takes its address and `builder/module_helpers.rs` (`lower_core_runtime_helpers`)
/// emits it whenever `process.detach` is present, so the two sites share the name
/// from here.
pub(crate) const PROCESS_REAPER_SYMBOL: &str = "_mfb_rt_process_reaper";

// --- Process record tail (offsets from the record base) ----------------------
pub(crate) const PROC_STDIN_W: usize = RESOURCE_TAIL_START;
pub(crate) const PROC_STDOUT_R: usize = RESOURCE_TAIL_START + 8;
pub(crate) const PROC_STDERR_R: usize = RESOURCE_TAIL_START + 16;
pub(crate) const PROC_REAPED: usize = RESOURCE_TAIL_START + 24;
pub(crate) const PROC_STATUS: usize = RESOURCE_TAIL_START + 32;
pub(crate) const PROC_EXITCODE: usize = RESOURCE_TAIL_START + 40;
pub(crate) const PROC_STDOUT_BUF: usize = RESOURCE_TAIL_START + 48;
pub(crate) const PROC_STDERR_BUF: usize = RESOURCE_TAIL_START + 56;

/// Branch to `target` when the child of the `Process` record in `file` has been
/// reaped (`PROC_REAPED`, set by `waitFor`/`isRunning`). A reaped child's pid is
/// no longer the handle's — the kernel may hand it to an unrelated process — so
/// nothing may `kill` it: the scope drop and `process::signal` (bug-1620) both
/// skip their `kill` through this one test. `scratch` is clobbered.
pub(crate) fn branch_if_reaped(
    scratch: impl Into<Reg>,
    file: impl Into<Reg>,
    target: &str,
) -> [CodeInstruction; 3] {
    let scratch: Reg = scratch.into();
    [
        abi::load_u64(scratch, file, PROC_REAPED),
        abi::compare_immediate(scratch, "0"),
        abi::branch_ne(target),
    ]
}

// --- The parent-side pre-scan: Strings the host cannot represent -------------
//
// Everything `process::spawn`/`shell` hands a child crosses as a C string (an argv
// entry, the `sh -c` / `cmd /C` command, the working directory, each environment
// `name=value`), and a C string ends at its first NUL. A String holding one would
// reach the child shortened, so the spawn refuses it with `ErrInvalidArgument`
// before anything is built or forked (bug-1622). The walks below make no call and
// take their scratch as plain registers, so the Windows arms, which run with no
// vregs, hand them fixed ones; every spawn body runs the ones its inputs need
// first thing.

/// Branch to `invalid` when a byte in `[p, end)` is NUL; fall through otherwise.
/// `p` and `byte` are clobbered.
fn emit_branch_on_nul_byte(
    p: Reg,
    end: Reg,
    byte: Reg,
    invalid: &str,
    scan: &str,
    done: &str,
    instructions: &mut Vec<CodeInstruction>,
) {
    instructions.extend([
        abi::label(scan),
        abi::compare_registers(p, end),
        abi::branch_eq(done),
        abi::load_u8(byte, p, 0),
        abi::compare_immediate(byte, "0"),
        abi::branch_eq(invalid),
        abi::add_immediate(p, p, 1),
        abi::branch(scan),
        abi::label(done),
    ]);
}

/// bug-1622: branch to `invalid` when the MFB `String` at `string` (length@0,
/// bytes@8) holds a NUL. `string` is preserved; the three `scratch` registers are
/// clobbered. `tag` disambiguates the labels.
pub(crate) fn emit_reject_nul_in_string(
    symbol: &str,
    tag: &str,
    string: impl Into<Reg>,
    scratch: [Reg; 3],
    invalid: &str,
    instructions: &mut Vec<CodeInstruction>,
) {
    let string: Reg = string.into();
    let [p, end, byte] = scratch;
    instructions.extend([
        abi::load_u64(end, string, 0),
        abi::add_immediate(p, string, 8),
        abi::add_registers(end, p, end),
    ]);
    emit_branch_on_nul_byte(
        p,
        end,
        byte,
        invalid,
        &format!("{symbol}_{tag}_nul_scan"),
        &format!("{symbol}_{tag}_nul_done"),
        instructions,
    );
}

/// bug-1622: branch to `invalid` when any element of the `List OF String` at
/// `list` holds a NUL (the argv list: the program name and every argument). The
/// list's entries `[0, count)` are walked last to first; each element's bytes live
/// at `data base + its value offset`, the data region starting after the
/// capacity-sized entry array. `list` is preserved; the four `scratch` registers
/// are clobbered.
pub(crate) fn emit_reject_nul_in_list(
    symbol: &str,
    list: impl Into<Reg>,
    scratch: [Reg; 4],
    invalid: &str,
    instructions: &mut Vec<CodeInstruction>,
) {
    let list: Reg = list.into();
    let [entry, p, end, byte] = scratch;
    let entry_loop = format!("{symbol}_argv_nul_entry");
    let entries_done = format!("{symbol}_argv_nul_done");
    let entry_size = COLLECTION_ENTRY_SIZE.to_string();
    instructions.extend([
        // entry = list + HEADER + count * ENTRY (one past the last element)
        abi::load_u64(p, list, COLLECTION_OFFSET_COUNT),
        abi::move_immediate(byte, "Integer", &entry_size),
        abi::multiply_registers(p, p, byte),
        abi::add_registers(entry, list, p),
        abi::add_immediate(entry, entry, COLLECTION_HEADER_SIZE),
        abi::label(&entry_loop),
        abi::subtract_registers(p, entry, list),
        abi::compare_immediate(p, &COLLECTION_HEADER_SIZE.to_string()),
        abi::branch_eq(&entries_done),
        abi::subtract_immediate(entry, entry, COLLECTION_ENTRY_SIZE),
        // p = data base = list + HEADER + capacity * ENTRY
        abi::load_u64(p, list, COLLECTION_OFFSET_CAPACITY),
        abi::move_immediate(byte, "Integer", &entry_size),
        abi::multiply_registers(p, p, byte),
        abi::add_registers(p, list, p),
        abi::add_immediate(p, p, COLLECTION_HEADER_SIZE),
        abi::load_u64(end, entry, COLLECTION_ENTRY_OFFSET_VALUE_OFFSET),
        abi::add_registers(p, p, end),
        abi::load_u64(end, entry, COLLECTION_ENTRY_OFFSET_VALUE_LENGTH),
        abi::add_registers(end, p, end),
    ]);
    emit_branch_on_nul_byte(
        p,
        end,
        byte,
        invalid,
        &format!("{symbol}_argv_nul_scan"),
        &format!("{symbol}_argv_nul_scanned"),
        instructions,
    );
    instructions.extend([abi::branch(&entry_loop), abi::label(&entries_done)]);
}

/// bug-1621 / bug-1622: refuse an environment map the host cannot represent,
/// before any child exists. A name that is empty or contains `=` has no
/// `name=value` form (the host splits an entry at its first `=`), and a name or
/// value holding a NUL would reach the child cut short, so `process::spawn`
/// raises `ErrInvalidArgument` for either — the name rule is the one `os::setEnv`
/// applies — instead of passing something else. One walk for Unix and Windows: it
/// reads only the `Map OF String TO String` layout and makes no call, so the
/// Windows arm can hand it fixed registers. Branches to `invalid` on the first bad
/// entry. `map` holds the map pointer on entry and is clobbered (it becomes the
/// walk's end-of-entries / data base), as are the four `scratch` registers.
pub(crate) fn emit_validate_env_map(
    symbol: &str,
    map: impl Into<Reg>,
    scratch: [Reg; 4],
    invalid: &str,
    instructions: &mut Vec<CodeInstruction>,
) {
    const EQUALS: &str = "61";
    let end: Reg = map.into();
    let [entry, p, len, byte] = scratch;
    let entry_loop = format!("{symbol}_envname_entry");
    let entry_next = format!("{symbol}_envname_next");
    let byte_loop = format!("{symbol}_envname_byte");
    let done = format!("{symbol}_envname_done");
    instructions.extend([
        // The entry array is capacity-sized and sparse; the key bytes live in the
        // data region right after it, which is where `end` lands.
        abi::add_immediate(entry, end, COLLECTION_HEADER_SIZE),
        abi::load_u64(len, end, COLLECTION_OFFSET_CAPACITY),
        abi::move_immediate(byte, "Integer", &COLLECTION_ENTRY_SIZE.to_string()),
        abi::multiply_registers(len, len, byte),
        abi::add_registers(end, entry, len),
        abi::label(&entry_loop),
        abi::compare_registers(entry, end),
        abi::branch_eq(&done),
        abi::load_u8(byte, entry, COLLECTION_ENTRY_OFFSET_FLAGS),
        abi::move_immediate(p, "Integer", &COLLECTION_ENTRY_FLAG_USED.to_string()),
        abi::and_registers(byte, byte, p),
        abi::compare_immediate(byte, "0"),
        abi::branch_eq(&entry_next),
        abi::load_u64(len, entry, COLLECTION_ENTRY_OFFSET_KEY_LENGTH),
        abi::compare_immediate(len, "0"),
        abi::branch_eq(invalid),
        abi::load_u64(p, entry, COLLECTION_ENTRY_OFFSET_KEY_OFFSET),
        abi::add_registers(p, end, p),
        abi::label(&byte_loop),
        abi::load_u8(byte, p, 0),
        abi::compare_immediate(byte, EQUALS),
        abi::branch_eq(invalid),
        abi::compare_immediate(byte, "0"),
        abi::branch_eq(invalid),
        abi::add_immediate(p, p, 1),
        abi::subtract_immediate(len, len, 1),
        abi::compare_immediate(len, "0"),
        abi::branch_ne(&byte_loop),
        // The value: any byte, but no NUL.
        abi::load_u64(p, entry, COLLECTION_ENTRY_OFFSET_VALUE_OFFSET),
        abi::add_registers(p, end, p),
        abi::load_u64(len, entry, COLLECTION_ENTRY_OFFSET_VALUE_LENGTH),
        abi::add_registers(len, p, len),
    ]);
    emit_branch_on_nul_byte(
        p,
        len,
        byte,
        invalid,
        &format!("{symbol}_envvalue_nul_scan"),
        &format!("{symbol}_envvalue_nul_done"),
        instructions,
    );
    instructions.extend([
        abi::label(&entry_next),
        abi::add_immediate(entry, entry, COLLECTION_ENTRY_SIZE),
        abi::branch(&entry_loop),
        abi::label(&done),
    ]);
}

// The whole tail must fit inside the shared record envelope (plan-80, bug-755).
const _: () = assert!(PROC_STDIN_W == RESOURCE_TAIL_START);
const _: () = assert!(PROC_STDERR_BUF + 8 <= RESOURCE_RECORD_SIZE_BYTES);

// --- Spill-buffer block (bug-475) --------------------------------------------
/// Bytes of the data region this block can hold.
pub(crate) const SPILL_CAPACITY: usize = 0;
/// Bytes the drain has written into the data region.
pub(crate) const SPILL_LENGTH: usize = 8;
/// Bytes of the data region a reader has already consumed.
pub(crate) const SPILL_OFFSET: usize = 16;
/// Start of the data region.
pub(crate) const SPILL_DATA: usize = 24;
/// The first block's data capacity. Doubles from here as the drain fills it.
pub(crate) const SPILL_INITIAL_CAPACITY: usize = 65536;
/// The most one drain `read` moves out of the pipe in a single pass.
pub(crate) const SPILL_CHUNK: usize = 65536;
/// The stated cap on how much `waitFor` will buffer for one stream. A child that
/// writes more than this before exiting cannot be waited for silently: `waitFor`
/// raises `ErrResourceBusy` rather than growing without bound (or, worse,
/// deadlocking again). Everything drained so far stays readable.
pub(crate) const SPILL_MAX_CAPACITY: usize = 16 * 1024 * 1024;

// The doubling growth walks powers of two from the initial capacity, so the cap
// must sit on that ladder for `newcap` to land on it exactly.
const _: () = assert!(SPILL_INITIAL_CAPACITY.is_power_of_two());
const _: () = assert!(SPILL_MAX_CAPACITY.is_power_of_two());
const _: () = assert!(SPILL_CHUNK <= SPILL_INITIAL_CAPACITY);

/// Branch to `ready` when `buf` (a spill block pointer, possibly null) still
/// holds bytes no reader has taken; otherwise fall through. `t0`/`t1` are
/// scratch. Used by `poll`, which must report a stream readable while the drained
/// bytes are in hand even though the fd itself may already be at EOF.
pub(crate) fn emit_spill_pending(
    symbol: &str,
    tag: &str,
    buf: impl Into<Reg>,
    t0: impl Into<Reg>,
    t1: impl Into<Reg>,
    ready: &str,
    instructions: &mut Vec<CodeInstruction>,
) {
    let (buf, t0, t1): (Reg, Reg, Reg) = (buf.into(), t0.into(), t1.into());
    let empty = format!("{symbol}_{tag}_spill_empty");
    instructions.extend([
        abi::compare_immediate(buf, "0"),
        abi::branch_eq(&empty),
        abi::load_u64(t0, buf, SPILL_OFFSET),
        abi::load_u64(t1, buf, SPILL_LENGTH),
        abi::compare_registers(t0, t1),
        abi::branch_lt(ready),
        abi::label(&empty),
    ]);
}

/// bug-1629: the bytes at the end of a capped `process::receive` chunk that open a
/// scalar the cap cut off. `end` holds one past the chunk's last byte (it is
/// clobbered); on exit `k` holds the length of the trailing INCOMPLETE UTF-8
/// sequence — `1..=3` when the last lead byte announces more bytes than follow it —
/// or `0` when the chunk ends on a scalar boundary or its tail is not a valid
/// sequence prefix at all (ill-formed bytes stay in the chunk, and validation
/// raises `ErrEncoding` for them as before). The chunk must hold at least four
/// bytes. `byte` and `t` are scratch. Makes no call, so the Windows arm hands it
/// fixed registers.
pub(crate) fn emit_utf8_incomplete_tail(
    symbol: &str,
    end: Reg,
    byte: Reg,
    t: Reg,
    k: Reg,
    instructions: &mut Vec<CodeInstruction>,
) {
    let lead = format!("{symbol}_cut_lead");
    let two = format!("{symbol}_cut_not2");
    let three = format!("{symbol}_cut_not3");
    let have = format!("{symbol}_cut_have_len");
    let whole = format!("{symbol}_cut_whole");
    let done = format!("{symbol}_cut_done");
    // Walk back over at most three continuation bytes (10xxxxxx) to the byte that
    // starts the last sequence; `k` counts the bytes from it to the end.
    for step in 1..=4 {
        instructions.extend([
            abi::subtract_immediate(end, end, 1),
            abi::load_u8(byte, end, 0),
            abi::move_immediate(k, "Integer", &step.to_string()),
            abi::move_immediate(t, "Integer", "192"), // 0xC0
            abi::and_registers(t, byte, t),
            abi::compare_immediate(t, "128"), // 0x80: a continuation byte
            abi::branch_ne(&lead),
        ]);
    }
    instructions.extend([
        // Four continuation bytes in a row: no sequence to complete.
        abi::branch(&whole),
        abi::label(&lead),
        // The sequence length the lead byte announces, into `t`.
        abi::compare_immediate(byte, "128"),
        abi::branch_lo(&whole),                   // ASCII: complete by itself
        abi::move_immediate(t, "Integer", "224"), // 0xE0
        abi::and_registers(t, byte, t),
        abi::compare_immediate(t, "192"), // 110xxxxx
        abi::branch_ne(&two),
        abi::move_immediate(t, "Integer", "2"),
        abi::branch(&have),
        abi::label(&two),
        abi::move_immediate(t, "Integer", "240"), // 0xF0
        abi::and_registers(t, byte, t),
        abi::compare_immediate(t, "224"), // 1110xxxx
        abi::branch_ne(&three),
        abi::move_immediate(t, "Integer", "3"),
        abi::branch(&have),
        abi::label(&three),
        abi::move_immediate(t, "Integer", "248"), // 0xF8
        abi::and_registers(t, byte, t),
        abi::compare_immediate(t, "240"), // 11110xxx
        abi::branch_ne(&whole),           // not a lead byte: leave it to validation
        abi::move_immediate(t, "Integer", "4"),
        abi::label(&have),
        // Announced length > bytes present: the sequence is incomplete; keep `k`.
        abi::compare_registers(t, k),
        abi::branch_gt(&done),
        abi::label(&whole),
        abi::move_immediate(k, "Integer", "0"),
        abi::label(&done),
    ]);
}

/// bug-1629: give the `k` bytes at `src` back to the stream's spill block `buf`
/// (non-null) so the next `receive`/`receiveBytes`/`poll` serves them first. The
/// bytes are the last `k` a `receive` took, and a `receive` reads the fd only once
/// the block is exhausted, so either all `k` came from the block — it still holds
/// unread bytes after them, and stepping its read offset back `k` returns them — or
/// the block was exhausted, and the `k` bytes are written to the start of its data
/// region as its whole content. `src` and `k` are clobbered, as are `t0`/`t1`.
pub(crate) fn emit_spill_unread(
    symbol: &str,
    buf: Reg,
    src: Reg,
    k: Reg,
    t0: Reg,
    t1: Reg,
    instructions: &mut Vec<CodeInstruction>,
) {
    let rewrite = format!("{symbol}_unread_rewrite");
    let copy = format!("{symbol}_unread_copy");
    let done = format!("{symbol}_unread_done");
    instructions.extend([
        abi::load_u64(t0, buf, SPILL_OFFSET),
        abi::load_u64(t1, buf, SPILL_LENGTH),
        abi::compare_registers(t0, t1),
        abi::branch_ge(&rewrite),
        abi::subtract_registers(t0, t0, k),
        abi::store_u64(t0, buf, SPILL_OFFSET),
        abi::branch(&done),
        abi::label(&rewrite),
        abi::store_u64(k, buf, SPILL_LENGTH),
        abi::store_u64(abi::ZERO, buf, SPILL_OFFSET),
        abi::add_immediate(t0, buf, SPILL_DATA),
        abi::label(&copy),
        abi::compare_immediate(k, "0"),
        abi::branch_eq(&done),
        abi::load_u8(t1, src, 0),
        abi::store_u8(t1, t0, 0),
        abi::add_immediate(src, src, 1),
        abi::add_immediate(t0, t0, 1),
        abi::subtract_immediate(k, k, 1),
        abi::branch(&copy),
        abi::label(&done),
    ]);
}

/// Take one byte out of `buf` into `dst` and advance the block's read offset, or
/// branch to `miss` when the block is absent or exhausted (the caller then reads
/// the fd). `t0`/`t1` are scratch.
pub(crate) fn emit_spill_take_byte(
    buf: impl Into<Reg>,
    dst: impl Into<Reg>,
    t0: impl Into<Reg>,
    t1: impl Into<Reg>,
    miss: &str,
    instructions: &mut Vec<CodeInstruction>,
) {
    let (buf, dst, t0, t1): (Reg, Reg, Reg, Reg) = (buf.into(), dst.into(), t0.into(), t1.into());
    instructions.extend([
        abi::compare_immediate(buf, "0"),
        abi::branch_eq(miss),
        abi::load_u64(t0, buf, SPILL_OFFSET),
        abi::load_u64(t1, buf, SPILL_LENGTH),
        abi::compare_registers(t0, t1),
        abi::branch_ge(miss),
        abi::add_immediate(t1, buf, SPILL_DATA),
        abi::add_registers(t1, t1, t0),
        abi::load_u8(dst, t1, 0),
        abi::add_immediate(t0, t0, 1),
        abi::store_u64(t0, buf, SPILL_OFFSET),
    ]);
}

/// Copy up to `max` buffered bytes out of `buf` into the memory at `dst`,
/// leaving the number copied in `count` and advancing the block's read offset.
/// Branches to `miss` when the block is absent or exhausted. `dst` is not
/// modified; `t0`..`t3` are scratch.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_spill_take_chunk(
    symbol: &str,
    tag: &str,
    buf: impl Into<Reg>,
    dst: impl Into<Reg>,
    max: usize,
    count: impl Into<Reg>,
    t0: impl Into<Reg>,
    t1: impl Into<Reg>,
    t2: impl Into<Reg>,
    t3: impl Into<Reg>,
    miss: &str,
    instructions: &mut Vec<CodeInstruction>,
) {
    let (buf, dst, count, t0, t1, t2, t3): (Reg, Reg, Reg, Reg, Reg, Reg, Reg) = (
        buf.into(),
        dst.into(),
        count.into(),
        t0.into(),
        t1.into(),
        t2.into(),
        t3.into(),
    );
    let clamped = format!("{symbol}_{tag}_spill_clamped");
    let copy_loop = format!("{symbol}_{tag}_spill_copy");
    let copy_done = format!("{symbol}_{tag}_spill_copied");
    instructions.extend([
        abi::compare_immediate(buf, "0"),
        abi::branch_eq(miss),
        abi::load_u64(t0, buf, SPILL_OFFSET),
        abi::load_u64(t1, buf, SPILL_LENGTH),
        abi::compare_registers(t0, t1),
        abi::branch_ge(miss),
        // count = min(length - offset, max)
        abi::subtract_registers(count, t1, t0),
        abi::move_immediate(t1, "Integer", &max.to_string()),
        abi::compare_registers(count, t1),
        abi::branch_le(&clamped),
        abi::move_register(count, t1),
        abi::label(&clamped),
        // src = data + offset; consume the run up front.
        abi::add_immediate(t1, buf, SPILL_DATA),
        abi::add_registers(t1, t1, t0),
        abi::add_registers(t0, t0, count),
        abi::store_u64(t0, buf, SPILL_OFFSET),
        abi::move_register(t2, dst),
        abi::move_immediate(t0, "Integer", "0"),
        abi::label(&copy_loop),
        abi::compare_registers(t0, count),
        abi::branch_ge(&copy_done),
        abi::load_u8(t3, t1, 0),
        abi::store_u8(t3, t2, 0),
        abi::add_immediate(t1, t1, 1),
        abi::add_immediate(t2, t2, 1),
        abi::add_immediate(t0, t0, 1),
        abi::branch(&copy_loop),
        abi::label(&copy_done),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::engine::tests::test_support::TestPlatform;

    #[test]
    fn void_result_preserves_the_runtime_call_identity() {
        let result = void_result("process.closeInput");
        assert!(result.origin.is_none());
        assert_eq!(result.type_, ParameterType::Nothing);
        assert_eq!(result.location, Operand::from("void"));
        assert_eq!(result.text, "process.closeInput");
    }

    #[test]
    fn process_drop_dispatches_to_unix_and_windows_emitters() {
        let mut imports = HashMap::new();
        imports.insert("TerminateProcess".to_string(), "kernel32".to_string());
        imports.insert("CloseHandle".to_string(), "kernel32".to_string());
        crate::codegen::engine::mir::set_backend(TestPlatform.backend());
        let (_, unix, _, _) = lower_process_drop_helper("#process_drop", &imports, &TestPlatform)
            .expect("unix process drop lowers");
        let windows_platform = crate::target::win_x86_64::code::Platform;
        crate::codegen::engine::mir::set_backend(windows_platform.backend());
        let (_, windows, _, _) =
            lower_process_drop_helper("#process_drop", &imports, &windows_platform)
                .expect("windows process drop lowers");

        assert!(unix
            .iter()
            .any(|instruction| instruction.op == crate::arch::ops::CodeOp::BranchLink));
        assert!(windows
            .iter()
            .any(|instruction| instruction.op == crate::arch::ops::CodeOp::BranchLink));
        assert_ne!(unix.len(), windows.len());
    }
}
