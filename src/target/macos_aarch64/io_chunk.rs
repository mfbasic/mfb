//! The per-call length clamp in front of macOS `write(2)` and `read(2)` (bug-1631).
//!
//! xnu refuses `nbyte > INT_MAX` with `EINVAL` before moving a byte, so a String
//! of 2 GiB or more handed to one call failed outright. Linux instead transfers at
//! most `MAX_RW_COUNT` per call and returns the short count, which every transfer
//! loop already retries. The macOS seams (`emit_write`, `emit_read_file`) clamp the
//! length to that same bound, so a large transfer is a short count here too and the
//! caller's loop finishes it. A caller that does not loop sees a short count, which
//! is what the POSIX contract allows any `write`/`read` to return.

use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::abi;

/// The most one macOS `write`/`read` is asked to move: Linux's `MAX_RW_COUNT`
/// (`INT_MAX & PAGE_MASK`), below the `INT_MAX` xnu accepts.
pub(crate) const MAX_IO_CHUNK: u64 = 0x7fff_f000;

/// `len = min(len, MAX_IO_CHUNK)` on the `write(fd, buf, len)`/`read(fd, buf, len)`
/// length argument (`mfb_arg(2)`, the seam's documented slot). The constant is
/// staged in `mfb_arg(3)`: not an argument of either call, and caller-saved, so
/// nothing live survives in it across the call this precedes.
pub(crate) fn emit_io_chunk_clamp(from: &str, instructions: &mut Vec<CodeInstruction>) {
    let within = format!("{from}_io_chunk_ok_{}", instructions.len());
    instructions.extend([
        abi::move_immediate(abi::mfb_arg(3), "Integer", &MAX_IO_CHUNK.to_string()),
        abi::compare_registers(abi::mfb_arg(2), abi::mfb_arg(3)),
        abi::branch_ls(&within),
        abi::move_register(abi::mfb_arg(2), abi::mfb_arg(3)),
        abi::label(&within),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::engine::types::CodegenPlatform;
    use std::collections::HashMap;

    /// A `mov_imm MAX_IO_CHUNK; cmp; b.ls; mov` clamp precedes the call to `callee`.
    fn assert_clamped(instructions: &[CodeInstruction], callee: &str) {
        let call = instructions
            .iter()
            .position(|i| i.op.mnemonic() == "bl" && i.get("target").as_deref() == Some(callee))
            .unwrap_or_else(|| panic!("no call to {callee}"));
        let chunk = MAX_IO_CHUNK.to_string();
        let clamp = instructions[..call].windows(4).any(|w| {
            w[0].op.mnemonic() == "mov_imm"
                && w[0].get("value").as_deref() == Some(chunk.as_str())
                && w[1].op.mnemonic() == "cmp"
                && w[2].op.mnemonic() == "b.ls"
                && w[3].op.mnemonic() == "mov"
        });
        assert!(
            clamp,
            "{callee}: the length is clamped to {chunk} before the call"
        );
    }

    #[test]
    fn write_and_read_clamp_the_length_to_max_io_chunk() {
        let platform = super::super::code::Platform;
        let imports: HashMap<String, String> = [
            ("_write".to_string(), "libSystem".to_string()),
            ("_read".to_string(), "libSystem".to_string()),
        ]
        .into_iter()
        .collect();
        let mut instructions = Vec::new();
        let mut relocations = Vec::new();
        platform
            .emit_write("t", &imports, &mut instructions, &mut relocations)
            .expect("emit_write");
        assert_clamped(&instructions, "_write");
        let mut instructions = Vec::new();
        platform
            .emit_read_file("t", &imports, &mut instructions, &mut relocations)
            .expect("emit_read_file");
        assert_clamped(&instructions, "_read");
    }
}
