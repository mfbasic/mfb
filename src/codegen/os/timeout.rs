//! The timeout convention's one normalization (spec `language builtin-functions`
//! §18.4, "Timeout convention").
//!
//! Every built-in that can wait takes an optional trailing `timeoutMs` and reads it
//! the same way: omitted (padded with [`TIMEOUT_UNBOUNDED_SENTINEL`]) waits with no
//! bound, `0` is one attempt, `> 0` waits that long, and any other negative value is
//! `ErrInvalidArgument`. A wait helper routes its `timeoutMs` through
//! [`route_timeout`] before it computes a deadline, and a helper whose host call takes
//! a C `int` then bounds the value with [`clamp_timeout_to_c_int`]. What a family does
//! on each path (its block-forever call, its deadline arithmetic, its error exit) is
//! its own; which path a value takes is decided here, once.

use crate::codegen::engine::types::CodeInstruction;
use crate::codegen::error::constants::TIMEOUT_UNBOUNDED_SENTINEL;
use crate::target::shared::abi::{self, Reg};

/// The longest wait a host taking a C `int` millisecond count can express. A larger
/// `timeoutMs` handed to such a call would be read through its low 32 bits: `2^32 + 50`
/// as 50 ms, and a value with bit 31 set as a negative (block-forever) bound (bug-239,
/// bug-1450).
pub(crate) const TIMEOUT_C_INT_MAX: &str = "2147483647";

/// Route the `timeoutMs` held in `timeout`: the unbounded sentinel branches to
/// `unbounded`, every other negative value branches to `invalid` (the caller raises
/// `ErrInvalidArgument` there), and a value `>= 0` falls through. `scratch` is
/// clobbered; `timeout` is not.
pub(crate) fn route_timeout(
    timeout: impl Into<Reg>,
    scratch: impl Into<Reg>,
    unbounded: &str,
    invalid: &str,
) -> [CodeInstruction; 5] {
    let (timeout, scratch): (Reg, Reg) = (timeout.into(), scratch.into());
    [
        abi::move_immediate(scratch, "Integer", TIMEOUT_UNBOUNDED_SENTINEL),
        abi::compare_registers(timeout, scratch),
        abi::branch_eq(unbounded),
        abi::compare_immediate(timeout, "0"),
        abi::branch_lt(invalid),
    ]
}

/// Bound a non-negative `timeout` (one [`route_timeout`] let through) to
/// [`TIMEOUT_C_INT_MAX`] in place. A value already in range branches to `in_range`;
/// a larger one is replaced and falls through, so the caller places `in_range`
/// (or a branch to wherever both continue) right after. `scratch` is clobbered.
pub(crate) fn clamp_timeout_to_c_int(
    timeout: impl Into<Reg>,
    scratch: impl Into<Reg>,
    in_range: &str,
) -> [CodeInstruction; 4] {
    let (timeout, scratch): (Reg, Reg) = (timeout.into(), scratch.into());
    [
        abi::move_immediate(scratch, "Integer", TIMEOUT_C_INT_MAX),
        abi::compare_registers(timeout, scratch),
        abi::branch_le(in_range),
        abi::move_register(timeout, scratch),
    ]
}
