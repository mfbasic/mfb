//! `term::enableMouse` — abi_function member (native terminal I/O).
//!
//! Registers its own [`lower_enable_mouse`] `Body::abi_function` body; the
//! `abi_function` wrapper finalizes it. The heavy terminal emission stays in the
//! shared code layer (`code::lower_term_helper` / `emit_app_term_helper`).
//!
//! plan-94-B gives it its real body: the 1000/1002/1006 mode set/reset, the
//! event ring's allocation and release, and the process-global mouse-mode word
//! every app backend's UI-thread handler reads.

// --- codegen tier imports (migration) ---
use crate::codegen::engine::builder::{CodeBuilder, ValueResult};
use crate::codegen::registry::{
    AbiCtx, Body, DefaultValue, Implementation, Parameter, RegistryFunction, RegistryPackage,
};
use crate::types::ParameterType;

const INTRO: &str = r#"Turn mouse reporting on or off for the terminal surface"#;

const DESC: &str = r#"`term::enableMouse(TRUE)` asks the terminal to report mouse activity — button
presses and releases, drags (motion while a button is held) and wheel
scrolling — so that `term::pollMouse` can hand those events back to the
program. Motion with no button held is not requested from a terminal, so
`term::MouseKind.Move` never arrives there; a program that follows the mouse
sees it move only during a drag. `term::enableMouse(FALSE)` stops the reporting
again and discards any events that were reported but not yet taken by
`term::pollMouse`; drain them first if you want them.

Unlike the drawing calls, this one does not need `term::on`: it takes effect
whenever it is called, so a line-mode program can turn reporting on, poll with
`term::pollMouse`, and turn it off again without ever entering TUI mode.

Mouse reporting is **opt-in**. A program that never calls this sees exactly the
terminal behaviour it has always seen: no reporting is requested, the mouse
belongs to the terminal, and text selection and scrolling work as the user
expects. That is deliberate — taking the mouse away from the user is
disruptive, so a program has to ask.

The call is **best effort** about the terminal: it reports no error when the
terminal does not support mouse reporting. Not every terminal does, and in that
case `term::pollMouse` simply keeps reporting
`term::MouseKind.None` — which is the same thing it reports when the user is
not using the mouse, so a program that polls needs no separate check.

Two interactions are worth knowing. `io::readLine` and `io::input` **suspend**
mouse reporting while they read a line, because the terminal echoes during a line
read and a mouse report arriving then would be printed onto the screen in the
middle of what the user is typing; events are lost for the duration, which is the
right trade for a program that is asking someone to type. And a timed read
stays truthful: `io::readKey(0)` still returns a key only when there is one,
even though some of what the terminal now sends is taken off the stream as
mouse input and never becomes a key at all.

The Esc key still works while reporting is on, a moment later than usual. A
mouse report starts with the same Esc character the key sends, so after an Esc
the program waits up to 25 milliseconds to see whether a report follows. If
nothing does, `io::readKey` returns `io::KeyName.Escape`. Keys that send a
longer sequence, such as the arrow keys, arrive whole and in order, as they
always have.

Reporting is withdrawn for you when the program ends — on return from `main`,
an unhandled error, Ctrl-C, `SIGTERM`, `SIGHUP` or `SIGQUIT` — because the runtime
calls `term::off` then, and `term::off` turns mouse reporting off whether or not
TUI mode was on. It is also withdrawn while the program is stopped, and turned
back on when it continues.
Call `term::enableMouse(FALSE)` yourself when you want the mouse back while the
program is still running, for example before printing ordinary output. A
`kill -9` leaves the terminal reporting; `reset` at the shell recovers it. In an `mfb build --app` program, `term::enableMouse` — like every other `term::` call — raises `ErrWrongMode` unless the program is in `app::Mode.Console`; see `mfb man app`."#;

const EX: &str = r#"Ask for mouse events, then read one:

```
IMPORT term

FUNC main() AS Nothing
  term::on()
  term::enableMouse(TRUE)
  LET event = term::pollMouse()
  term::enableMouse(FALSE)
  term::off()
END FUNC
```

Turn reporting off again so the user gets the mouse back:

```
IMPORT io
IMPORT term

FUNC main() AS Nothing
  term::on()
  term::enableMouse(TRUE)
  term::enableMouse(FALSE)
  term::off()
  io::print("the mouse is the terminal's again")
END FUNC
```"#;

/// `abi_function` body for `term::enableMouse` — delegates to the shared
/// family-generic [`super::gen_shared::lower_term_helper`] with its own runtime-call
/// name (the app-vs-console dispatch and the heavy per-member emitters live in the
/// shared code layer).
pub(crate) fn lower_enable_mouse(
    builder: &mut CodeBuilder,
    _args: &[ValueResult],
    ctx: &AbiCtx,
) -> Result<ValueResult, String> {
    let symbol = builder.current_symbol.clone();
    let (instructions, relocations, stack_size) = super::gen_shared::lower_term_helper(
        ctx.call,
        &symbol,
        ctx.term_state_offset,
        ctx.presentation_mode_offset,
        ctx.mouse_state_offset,
        ctx.input_state_offset,
        ctx.build_mode,
        ctx.platform_imports,
        ctx.platform,
    )?;
    builder.instructions.extend(instructions);
    builder.relocations.extend(relocations);
    builder.stack_size = stack_size;
    Ok(super::gen_shared::void_result(ctx.call))
}

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "enableMouse",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: Some("Boolean"),
        internal_only: false,
        implementations: vec![Implementation {
            params: vec![Parameter {
                name: "enabled",
                desc: "`TRUE` to ask the terminal to report mouse activity, \
                       `FALSE` to stop asking.",
                aliases: &[],
                ty: ParameterType::Boolean,
                default: DefaultValue::None,
            }],
            return_type: ParameterType::Nothing,
            errors: vec!["ErrWrongMode"],
            body: Body::abi_function(lower_enable_mouse),
        }],
    });
}
