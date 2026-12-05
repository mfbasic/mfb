//! The internal `*Base` helpers of the host-directory family (plan-157-B §4.4): the
//! same base `gen_host_paths.rs` resolves, written into a caller's buffer for the
//! in-place `s = os::appDataPath(s)` arm, which allocates nothing and raises on the
//! helper's behalf.

use super::gen_host_paths::{emit_root_elided_len, emit_validate_base};
use super::gen_shared::{emit_copy_counted, emit_store_byte_advance};
use crate::codegen::engine::types::*;
use crate::codegen::engine::util::*;
use crate::codegen::error::constants::*;
use crate::codegen::registry::AbiCtx;
use crate::target::shared::abi;
use crate::target::shared::abi::Reg;

/// The `*Base` helper's failure results, both negative so no length can be one.
/// The helper raises nothing; the in-place arm raises under the public member's
/// name. The host could not answer: `ErrUnsupported`.
const BASE_UNAVAILABLE: i64 = -1;
/// The host's directory is not valid UTF-8: `ErrEncoding` (bug-2250).
pub(crate) const BASE_ILL_FORMED: i64 = -2;

/// The `*Base` helper's result (plan-157-B §4.4): `base ++ suffix` written to
/// `dst` when it fits `cap`, and its length returned either way — the arm reserves
/// that much scratch and asks again. A base that is not valid UTF-8 branches to
/// `ill_formed` with nothing written. Writes no NUL; allocates nothing.
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_into_result(
    symbol: &str,
    label_prefix: &str,
    base_ptr: impl Into<Reg>,
    base_len: impl Into<Reg>,
    suffix: &[u8],
    dst: impl Into<Reg>,
    cap: impl Into<Reg>,
    ill_formed: &str,
    done: &str,
    vregs: &mut Vregs,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    let (base_ptr, base_len, dst, cap): (Reg, Reg, Reg, Reg) =
        (base_ptr.into(), base_len.into(), dst.into(), cap.into());
    emit_validate_base(
        symbol,
        base_ptr,
        base_len,
        ill_formed,
        instructions,
        relocations,
    );
    // With nothing after it the root stays `/`; the arm then joins a value onto
    // it without a second `/` (`GrowKind::HostPath`), matching the copying call.
    let base_len = if suffix.is_empty() {
        base_len
    } else {
        Reg::from(emit_root_elided_len(
            label_prefix,
            base_ptr,
            base_len,
            None,
            vregs,
            instructions,
        ))
    };
    let total = vregs.next();
    let out = vregs.next();
    let copy_src = vregs.next();
    let copy_index = vregs.next();
    let copy_byte = vregs.next();
    let skip = format!("{label_prefix}_into_skip");
    instructions.extend([
        abi::add_immediate(&total, base_len, suffix.len()),
        abi::compare_registers(&total, cap),
        abi::branch_gt(&skip),
        abi::move_register(&out, dst),
    ]);
    emit_copy_counted(
        base_ptr,
        base_len,
        &out,
        &copy_src,
        &copy_index,
        &copy_byte,
        &format!("{label_prefix}_into_copy"),
        instructions,
    );
    for &b in suffix {
        emit_store_byte_advance(b, &out, &copy_byte, instructions);
    }
    instructions.extend([
        abi::label(&skip),
        abi::move_register(RESULT_VALUE_REGISTER, &total),
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
        abi::branch(done),
    ]);
}

/// The `*Base` helper's failure tails: `fail` returns [`BASE_UNAVAILABLE`] and
/// `ill_formed` [`BASE_ILL_FORMED`], neither raising. Emits `done` last.
pub(super) fn emit_into_fail_tail(
    fail: &str,
    ill_formed: &str,
    done: &str,
    instructions: &mut Vec<CodeInstruction>,
) {
    for (label, result) in [(fail, BASE_UNAVAILABLE), (ill_formed, BASE_ILL_FORMED)] {
        instructions.extend([
            abi::label(label),
            abi::move_immediate(RESULT_VALUE_REGISTER, "Integer", "0"),
            abi::subtract_immediate(
                RESULT_VALUE_REGISTER,
                RESULT_VALUE_REGISTER,
                result.unsigned_abs() as usize,
            ),
            abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
            abi::branch(done),
        ]);
    }
    instructions.push(abi::label(done));
}

/// The Windows `*Base` body: the known folder written straight into `dst`
/// through `CodegenPlatform::emit_known_folder_into` (no arena buffer), then
/// `suffix` after it. The `*Base` contract (shared with POSIX,
/// [`emit_into_result`]) is "the result was written exactly when the returned
/// length is <= `cap`", so the in-place arm's reserve-and-retry loop can trust it.
///
/// The hook writes the folder and a NUL only when `folder_len + 1 <= cap'`:
/// - with a non-empty `suffix`, `cap' = cap + 1 - suffix.len()` (0 when that is
///   negative), so the hook writes exactly when `folder ++ suffix` fits `cap` —
///   the NUL lands where `suffix`'s first byte then goes;
/// - with an empty `suffix` (the user folders) the NUL needs a byte of its own,
///   so `cap' = cap`, and when it did not fit the helper returns `folder_len + 1`
///   (> `cap`) so the caller asks again with room for it.
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_windows_known_folder_into(
    ctx: &AbiCtx,
    symbol: &str,
    query: &str,
    suffix: &[u8],
    dst: impl Into<Reg>,
    cap: impl Into<Reg>,
    fail: &str,
    ill_formed: &str,
    done: &str,
    vregs: &mut Vregs,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> {
    let (dst, cap): (Reg, Reg) = (dst.into(), cap.into());
    let hook_cap = vregs.next();
    let folder_len = vregs.next();
    let total = vregs.next();
    let out = vregs.next();
    let byte = vregs.next();
    let cap_ready = format!("{symbol}_kf_cap_ready");
    let skip = format!("{symbol}_kf_into_skip");
    let report = format!("{symbol}_kf_into_report");
    if suffix.is_empty() {
        instructions.push(abi::move_register(&hook_cap, cap));
    } else {
        instructions.extend([
            abi::add_immediate(&hook_cap, cap, 1),
            abi::subtract_immediate(&hook_cap, &hook_cap, suffix.len()),
            abi::compare_immediate(&hook_cap, "0"),
            abi::branch_ge(&cap_ready),
            abi::move_immediate(&hook_cap, "Integer", "0"),
            abi::label(&cap_ready),
        ]);
    }
    instructions.extend([
        abi::move_register(abi::c_arg(0), dst),
        abi::move_register(abi::c_arg(1), &hook_cap),
    ]);
    ctx.platform.emit_known_folder_into(
        query,
        symbol,
        ctx.platform_imports,
        instructions,
        relocations,
    )?;
    instructions.extend([
        abi::move_register(&folder_len, abi::return_register()),
        abi::compare_immediate(&folder_len, "0"),
        abi::branch_lt(fail),
    ]);
    if suffix.is_empty() {
        // Written iff `folder_len + 1 <= cap`; otherwise report one more than
        // was needed-without-NUL, which is > `cap`.
        instructions.extend([
            abi::move_register(&total, &folder_len),
            abi::add_immediate(&out, &folder_len, 1),
            abi::compare_registers(&out, cap),
            abi::branch_le(&report),
            abi::move_register(&total, &out),
            abi::label(&report),
            abi::label(&skip),
        ]);
    } else {
        instructions.extend([
            abi::add_immediate(&total, &folder_len, suffix.len()),
            abi::compare_registers(&total, cap),
            abi::branch_gt(&skip),
            abi::add_registers(&out, dst, &folder_len),
        ]);
        for &b in suffix {
            emit_store_byte_advance(b, &out, &byte, instructions);
        }
        instructions.push(abi::label(&skip));
    }
    // The folder was written exactly when the total fits `cap`; validate the bytes
    // the arm is about to copy, as the copying call does.
    let unwritten = format!("{symbol}_kf_into_unwritten");
    instructions.extend([
        abi::compare_registers(&total, cap),
        abi::branch_gt(&unwritten),
    ]);
    emit_validate_base(
        symbol,
        dst,
        &folder_len,
        ill_formed,
        instructions,
        relocations,
    );
    instructions.extend([
        abi::label(&unwritten),
        abi::move_register(RESULT_VALUE_REGISTER, &total),
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
        abi::branch(done),
    ]);
    Ok(())
}
