//! `thread::poll` — wait a bounded time for a message to be available.

use crate::codegen::error::constants::TIMEOUT_UNBOUNDED_SENTINEL;
use crate::codegen::registry::{Body, DefaultValue, Parameter, RegistryPackage};
use crate::types::ParameterType;

use super::{any, function, lowering, overload_errs, req};

const INTRO: &str = r#"Wait up to a time limit for a message to be ready to read."#;

const DESC: &str = r#"`poll` waits up to `timeoutMs` milliseconds for a message to be waiting on the
thread's message channel, and answers `TRUE` if one is there and `FALSE` if the
time ran out first. It returns as soon as a message arrives, so a generous limit
costs nothing when the message comes quickly.

It only looks — it does not take the message. A `TRUE` means the next
`thread::receive` has something to return; you still have to call it.

`poll` is how you stay responsive without committing to a wait: check for work,
and if there is none, go and do something else rather than blocking in
`thread::receive`. With a `timeoutMs` of `0` it is a bare "is anything there?"
that returns at once.

`timeoutMs` follows the language timeout convention (see `mfb spec language
builtin-functions` → "Timeout convention"). Omitted, `poll` waits with no
deadline until a message arrives, and answers `FALSE` only when the thread
finishes with nothing left to read. A negative value raises
`ErrInvalidArgument`.

`poll` is about the **message** channel only. It says nothing about resources
crossing on the resource channel, and nothing about whether the thread has
finished — for that, use `thread::isRunning`.

A `FALSE` is not a failure. It means nothing had arrived yet, and the thread may
well send something a moment later. `ErrResourceClosed` means the handle behind `t` was already closed, and `ErrResourceMoved` that it was handed to another thread with `thread::transfer`."#;

const EX: &str = r#"Check for a message before committing to a wait:

```
IMPORT io
IMPORT thread
IMPORT workers

FUNC main AS Integer
  RES t AS Thread OF String TO Integer = thread::start(workers::chatter, "hello")
  IF thread::poll(t, 1000) THEN
    LET greeting AS String = thread::receive(t, 1000)
    io::print(greeting)
    thread::send(t, "acknowledged")
  ELSE
    io::print("nothing arrived within a second")
  END IF
  LET n AS Integer = thread::waitFor(t)
  io::print(toString(n))
  RETURN 0
END FUNC
```"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(function(
        "poll",
        Some("Thread OF Msg TO Out, Integer"),
        (INTRO, DESC, EX),
        vec![overload_errs(
            vec![
                req(
                    "t",
                    &["thread"],
                    any(false),
                    "The thread whose message channel to check. The handle stays open.",
                ),
                // spec §18.4: the optional trailing `timeoutMs`; an omitted one is
                // padded with the unbounded sentinel.
                Parameter {
                    name: "timeoutMs",
                    desc: "Optional. How long to wait, in milliseconds, for a message to appear. Omit to wait with no deadline; `0` checks and returns at once; a negative value raises `ErrInvalidArgument`.",
                    aliases: &[],
                    ty: ParameterType::Integer,
                    default: DefaultValue::Fill {
                        type_name: ParameterType::Integer,
                        expr: TIMEOUT_UNBOUNDED_SENTINEL,
                    },
                },
            ],
            ParameterType::Boolean,
            Body::abi_function(lowering::lower_poll),
            vec!["ErrInvalidArgument", "ErrResourceClosed", "ErrResourceMoved"],
        )],
    ));
}
