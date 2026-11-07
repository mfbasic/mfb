//! `app::shouldClose` — report whether the user has asked the app to close
//! (bug-972, owner decision 2026-10-05).
//!
//! A close request — the window's close button, Cmd-Q or the app menu's Quit on
//! macOS, Alt-F4, the taskbar's or the window manager's close — never ends the
//! process. Each backend's UI thread intercepts its close path, refuses it and
//! sets one process-global word, [`APP_CLOSE_SYMBOL`]; the program reads it with
//! `app::shouldClose()` and exits when it chooses, normally by returning from
//! `main`, which runs `_mfb_shutdown` (buffered output drained, `RES` cleanup, the
//! `--debug` report, the program's own exit status).
//!
//! The data object is two words, each written by one thread only:
//!
//! * word 0, `requested` — `0` until the first close request, `1` from then on.
//!   Written only by the UI thread (a second request stores the same `1`), read by
//!   any program thread: it is process-global storage, not arena state, so a
//!   `thread::` worker polling it sees what the main program would.
//! * word 1, `finished` — `0` while the program runs, `1` once its worker reached
//!   the app finish helper. Written only by the worker, read by the UI thread's
//!   close handlers: after the program has finished there is no program left to
//!   deliver the request to, and a `--debug` build's window, kept open to show
//!   the last output, closes and quits as it always did.
//!
//! One plain aligned word each: a reader sees the old or the new value, and either
//! was true a moment ago.

// --- codegen tier imports (migration) ---
use crate::codegen::engine::builder::*;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::types::*;
use crate::codegen::engine::util::*;
use crate::codegen::error::constants::*;
use crate::codegen::memory::data::*;
use crate::codegen::registry::{AbiCtx, Body, Implementation, RegistryFunction, RegistryPackage};
use crate::target::shared::abi;
use crate::types::ParameterType;

/// The close-request state: `{ u64 requested; u64 finished }`. See the module doc.
pub(crate) const APP_CLOSE_SYMBOL: &str = "_mfb_rt_app_close";
/// Byte offset of the `requested` word in [`APP_CLOSE_SYMBOL`].
pub(crate) const APP_CLOSE_REQUESTED: usize = 0;
/// Byte offset of the `finished` word in [`APP_CLOSE_SYMBOL`].
pub(crate) const APP_CLOSE_FINISHED: usize = 8;

/// The close-request data object. Every `--app` build carries it, whether or not
/// the program calls `app::shouldClose`: every backend's close handlers write it.
pub(crate) fn app_close_data_object() -> CodeDataObject {
    CodeDataObject {
        symbol: APP_CLOSE_SYMBOL.to_string(),
        kind: "raw".to_string(),
        layout: "mfb.runtime.app_close.v1 { u64 requested; u64 finished }".to_string(),
        align: 8,
        size: 16,
        value: "00".repeat(16),
    }
}

/// `app::shouldClose()` — load the `requested` word (`0`/`1`) as the `Boolean`
/// result. A plain load: the UI thread is never asked.
pub(crate) fn lower_should_close(
    builder: &mut CodeBuilder,
    _args: &[ValueResult],
    _ctx: &AbiCtx,
) -> Result<ValueResult, String> {
    let symbol = builder.current_symbol.clone();
    let mut vregs = Vregs::new();
    let addr = vregs.next();
    push_symbol_address(
        &symbol,
        APP_CLOSE_SYMBOL,
        addr,
        &mut builder.instructions,
        &mut builder.relocations,
    );
    builder.instructions.extend([
        abi::load_u64(RESULT_VALUE_REGISTER, addr, APP_CLOSE_REQUESTED),
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
        abi::return_(),
    ]);
    Ok(ValueResult {
        origin: None,
        type_: ParameterType::Nothing,
        location: Operand::from("void"),
        text: "app.shouldClose".to_string(),
    })
}

const INTRO: &str = r#"Report whether the user has asked the app to close"#;
const DESC: &str = r#"`app::shouldClose` returns `TRUE` once the user has tried to close the app, and
`FALSE` before that. It takes no arguments and always succeeds.

Closing the window does not end a running program. The window's close button,
Cmd-Q or the app menu's **Quit** on macOS, Alt-F4 or the taskbar's close on
Windows, and the window manager's close on Linux all leave the window open and
the program running; they only make `app::shouldClose` return `TRUE`. The program
decides when to stop, normally by returning from `main`. That ends it the way any
finished program ends: buffered file output is written, resources are closed, a
`--debug` build prints its report, and the exit status is the program's own.

A program that never asks keeps running until it finishes by itself, however
often the user tries to close it. Asking again changes nothing: once `TRUE`, the
answer stays `TRUE`, and further close attempts are ignored. Any thread may ask;
every thread gets the same answer.

In `app::Mode.None` there is no window to close, but quitting the app where the
system still offers it (the Dock on macOS) is a close request like any other. When
the app runs without a display there is nothing to close, and the answer stays
`FALSE`. A signal sent to the
process, such as an interrupt or a terminate, is not a close request and does
not change the answer."#;
const EX: &str = r#"Do a unit of work at a time, and stop early and cleanly when the user closes the window:

```
IMPORT app
IMPORT io
IMPORT os

FUNC main AS Nothing
  MUT ticks AS Integer = 0
  WHILE NOT app::shouldClose() AND ticks < 100
    ticks = ticks + 1
    os::sleep(10)
  END WHILE
  IF app::shouldClose() THEN
    io::print("closed by the user after " & toString(ticks) & " ticks")
  ELSE
    io::print("finished all " & toString(ticks) & " ticks")
  END IF
END FUNC
```"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "shouldClose",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: None,
        internal_only: false,
        implementations: vec![Implementation {
            params: vec![],
            return_type: ParameterType::Boolean,
            errors: vec![],
            body: Body::abi_function(lower_should_close),
        }],
    });
}
