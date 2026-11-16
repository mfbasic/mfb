//! `io::setBuffered` — descriptor entry + authored docs.
//!
//! Per-member file. `io` lowers through per-function `Body::abi_function`
//! clean-room lowerings (plan-101): [`lower_set_buffered`] emits its vreg body
//! directly into the builder — the wrapper finalizes it (crypto's shape). No
//! separate emitter, no adapter, no pre-finalized hatch.

use crate::codegen::engine::builder::*;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::util::*;
use crate::codegen::error::constants::*;
use crate::codegen::memory::data::*;
use crate::codegen::registry::{
    AbiCtx, Body, DefaultValue, Implementation, Parameter, RegistryFunction, RegistryPackage,
};
use crate::target::shared::abi;
use crate::types::ParameterType;

/// `abi_function` body for `io::setBuffered(enabled)`: the `enabled` flag arrives
/// in argument register 0; toggle the thread stdout buffering flag (draining on
/// disable), or no-op in app mode. A failed disable-drain raises `ErrWriteFailed`
/// and leaves buffering on with the bytes still pending, as a failed `io::flush`
/// does (bug-723; `fs::setBuffered`'s contract). Emits its vreg stream into
/// `builder`; the wrapper finalizes.
pub(crate) fn lower_set_buffered(
    builder: &mut CodeBuilder,
    _args: &[ValueResult],
    ctx: &AbiCtx,
) -> Result<ValueResult, String> {
    const FRAME_SIZE: usize = 16;
    let symbol = builder.current_symbol.clone();
    let enable = format!("{symbol}_enable");
    let output_error = format!("{symbol}_output_error");
    let done = format!("{symbol}_done");
    if ctx.build_mode.is_app() {
        builder.instructions.push(abi::move_immediate(
            RESULT_TAG_REGISTER,
            "Integer",
            RESULT_OK_TAG,
        ));
    } else {
        let mut vregs = Vregs::new();
        let v0 = vregs.next();
        builder.instructions.extend([
            abi::compare_immediate(abi::return_register(), "0"),
            abi::branch_ne(&enable),
            abi::branch_link(STDOUT_DRAIN_SYMBOL),
        ]);
        builder
            .relocations
            .push(internal_branch(&symbol, STDOUT_DRAIN_SYMBOL));
        builder.instructions.extend([
            // The drain kept any bytes it could not write; clearing the flag now
            // would strand them where no later drain looks (bug-723).
            abi::compare_immediate(abi::return_register(), "0"),
            abi::branch_ne(&output_error),
            abi::store_u64(abi::ZERO, ARENA_STATE_REGISTER, ARENA_OUT_ENABLED_OFFSET),
            abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
            abi::branch(&done),
            abi::label(&enable),
            abi::move_immediate(&v0, "Integer", "1"),
            abi::store_u64(&v0, ARENA_STATE_REGISTER, ARENA_OUT_ENABLED_OFFSET),
            abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
            abi::branch(&done),
            abi::label(&output_error),
        ]);
        raise_error_into(
            &symbol,
            "ErrWriteFailed",
            &mut builder.instructions,
            &mut builder.relocations,
        );
        builder.instructions.push(abi::label(&done));
    }
    builder.instructions.push(abi::return_());
    builder.stack_size = FRAME_SIZE;
    Ok(ValueResult {
        origin: None,
        type_: ParameterType::Nothing,
        location: Operand::from("void"),
        text: "io.setBuffered".to_string(),
    })
}

const INTRO: &str = r#"Enable or disable opt-in standard-output buffering for this thread"#;
const DESC: &str = r#"`io::setBuffered` turns standard-output buffering on or off for the calling
thread and returns nothing. Buffering is **off by default**, so without this call
every `io::write` and `io::print` reaches the operating system immediately.
`io::isBuffered` reports the current setting for the calling thread.

Passing `TRUE` turns buffering on; nothing is written until output arrives. From
then on output is accumulated in a 4 KiB buffer and issued in blocks, collapsing a write-heavy loop from one host write per call to roughly
one per full buffer. A chunk larger than the whole buffer is written directly
after the buffer is drained, so ordering is never disturbed, and if the buffer
cannot be set up the write falls back to going out directly — buffering is an
optimization, never a correctness dependency.

Passing `FALSE` **drains any pending bytes first** and then clears the flag. If
that write fails the call raises `ErrWriteFailed` and buffering stays on with the
unwritten bytes still pending, exactly as a failed `io::flush` leaves them, so a
later `io::flush` or `io::setBuffered(FALSE)` tries again from where this one
stopped.

While buffering is on, held output is also drained when the buffer fills, on
`io::flush`, before any standard-input read — so a buffered prompt always appears
before the program blocks — and when the thread that wrote it finishes (for the
main thread, at program exit). That final drain is best-effort: if the write
fails, the held output is lost and no error is raised — the program still exits
normally. Call `io::flush` before returning when you need a write failure
reported. A Ctrl-C or termination signal ends the program through the same final
drain: output that already reached standard output is never written a second
time, but bytes that were being written at that moment can be lost. The setting
is per thread: each
thread has its own buffer and its own enabled flag, and one thread's choice is
invisible to another. Standard error is never buffered, so this call affects
standard output only. In app mode the buffer is inert and this call does nothing.
A hard crash can lose output that was written but not yet drained."#;
const EX: &str = r#"Buffer a write-heavy loop and flush once at the end:

```
IMPORT io

FUNC main() AS Nothing
  io::setBuffered(TRUE)
  MUT i AS Integer = 0
  WHILE i < 100000
    io::print(toString(i))
    i = i + 1
  END WHILE
  io::flush()
END FUNC
```"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "setBuffered",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: None,
        internal_only: false,
        implementations: vec![Implementation {
            params: vec![Parameter {
                name: "enabled",
                desc: "`TRUE` to enable standard-output buffering for this thread (a repeat `TRUE` changes nothing and keeps any pending output); `FALSE` to drain any pending output and disable it (a repeat `FALSE` has nothing to drain and cannot fail).",
                aliases: &[],
                ty: ParameterType::Boolean,
                default: DefaultValue::None,
            }],
            return_type: ParameterType::Nothing,
            errors: vec!["ErrWriteFailed"],
            body: Body::abi_function(lower_set_buffered),
        }],
    });
}
