//! `tcp::poll` — descriptor entry (native OS-seam, plan-110-B). Return-type
//! overloaded: a scalar socket answers `Boolean`, a list answers with the first
//! ready `Socket` (borrowed). The list form lowers through the `tcp.pollList` code
//! form; `builder_values` selects by the first argument's shape.

use crate::codegen::registry::{Implementation, RegistryFunction, RegistryPackage};
use crate::types::ParameterType;

use crate::codegen::engine::builder::{CodeBuilder, ValueResult};
use crate::codegen::os::socket::{poll as gen_poll, shared as gen_shared};
use crate::codegen::registry::AbiCtx;

const INTRO: &str = r#"Wait until a socket — or one socket out of a list — is readable."#;

const DESC: &str = r#"`tcp::poll` reports readability without reading anything. It has two shapes.

Given a single `Socket` it answers a `Boolean`: `TRUE` if a following `tcp::read`
would return data (or observe the peer's close) without blocking, `FALSE` if the
deadline passed with nothing to read. Readiness is a *query*, so an expired
deadline is a `FALSE`, not an error.

Given a `List OF RES Socket` it answers with the first ready socket, scanning in
list order. The returned socket is an **alias** of the one in the list: the list still
still closes each of its members exactly once when it goes out of scope, so the result must
not be closed or transferred. This is the multiplex form — one call waits on many
connections instead of a thread per connection. An empty list raises
`ErrInvalidArgument`, and a deadline that expires with none ready raises
`ErrTimeout`, because unlike the scalar form there is no value that could mean
"nothing". Each socket in the list is checked as the scalar form checks its one:
a closed one raises `ErrResourceClosed`, and one handed to another thread with
`thread::transfer` raises `ErrResourceMoved`.

`timeoutMs` follows the language timeout convention (see `mfb spec language
builtin-functions` → "Timeout convention"). **Omitted, the call blocks** until
something is readable. `0` polls once and returns immediately. A positive value
bounds the wait (clamped to `2147483647`). A negative value raises
`ErrInvalidArgument`. A signal that interrupts the wait re-issues it against the
remaining time rather than returning early.

Readability includes the peer having closed: a closed peer makes the following
`tcp::read` raise `ErrConnectionClosed` immediately, which is "would not block".
So a `TRUE` here does not promise that bytes are available, only that `read` will
not wait — and a drain loop still needs the `TRAP` that `tcp::read` documents,
because polling cannot tell "data arrived" from "the stream ended"."#;

const EX: &str = r#"Wait up to a second for data on one socket:

```
IMPORT tcp
IMPORT net
IMPORT io

FUNC main AS Integer
  RES server = tcp::listen("127.0.0.1", 0)
  LET bound = tcp::localAddress(server)
  RES client = tcp::connect("127.0.0.1", bound.port)
  RES conn = tcp::accept(server)
  tcp::write(client, "hi")
  IF tcp::poll(conn, 1000) THEN
    io::print(toString(len(tcp::read(conn, 16))))
  END IF
  RETURN 0
END FUNC
```

Serve whichever of several connections speaks first. The list form returns the
socket that is ready, not a flag, and that socket is an alias of the one in the
list — reading from it reads that connection:

```
IMPORT tcp
IMPORT net
IMPORT io

FUNC main AS Integer
  RES server = tcp::listen("127.0.0.1", 0)
  LET bound = tcp::localAddress(server)

  RES clientA = tcp::connect("127.0.0.1", bound.port)
  RES connA = tcp::accept(server)
  RES clientB = tcp::connect("127.0.0.1", bound.port)
  RES connB = tcp::accept(server)

  ' Only the second client says anything.
  tcp::write(clientB, "over here")

  LET conns AS List OF RES tcp::Socket = [connA, connB]
  RES ready = tcp::poll(conns, 5000)
  LET chunk = tcp::read(ready, 4096)
  io::print("read " & toString(len(chunk)) & " bytes")
  RETURN 0
END FUNC
```

prints:

```
read 9 bytes
```"#;

const TIMEOUT_DESC: &str = "Optional. The maximum time to wait, in milliseconds. Omit to block until something is readable; `0` polls once; a positive value bounds the wait (clamped to `2147483647`); a negative value raises `ErrInvalidArgument`.";

/// `abi_function` body for `tcp::poll` — the list overload arrives under the
/// `tcp.pollList` code form, which builds a `pollfd[n]` over the list.
pub(crate) fn lower_poll(
    builder: &mut CodeBuilder,
    _args: &[ValueResult],
    ctx: &AbiCtx,
) -> Result<ValueResult, String> {
    let symbol = builder.current_symbol.clone();
    let (instructions, relocations, stack_size) = if ctx.call == "tcp.pollList" {
        gen_poll::lower_net_poll_list_helper(&symbol, ctx.platform_imports, ctx.platform)?
    } else {
        gen_poll::lower_net_poll_helper(&symbol, ctx.platform_imports, ctx.platform)?
    };
    builder.instructions.extend(instructions);
    builder.relocations.extend(relocations);
    builder.stack_size = stack_size;
    Ok(gen_shared::void_result(ctx.call))
}

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "poll",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: Some("Socket, Integer or List OF RES Socket, Integer"),
        internal_only: false,
        implementations: vec![
            Implementation {
                params: vec![
                    super::req(
                        "sock",
                        "An open connected socket to test for readability. The handle stays open — you still close it.",
                        &[],
                        super::socket(),
                    ),
                    super::opt("timeoutMs", TIMEOUT_DESC, ParameterType::Integer),
                ],
                return_type: ParameterType::Boolean,
                errors: vec!["ErrInvalidArgument", "ErrResourceClosed", "ErrResourceMoved"],
                body: super::native_body(lower_poll, &[]),
            },
            Implementation {
                params: vec![
                    super::req(
                        "socks",
                        "The sockets to wait on, scanned in list order. The list still closes each socket; an empty list raises `ErrInvalidArgument`.",
                        &[],
                        ParameterType::list_of(ParameterType::Res(Box::new(super::socket()))),
                    ),
                    super::opt("timeoutMs", TIMEOUT_DESC, ParameterType::Integer),
                ],
                return_type: super::socket(),
                errors: vec!["ErrInvalidArgument", "ErrOutOfMemory", "ErrResourceClosed", "ErrResourceMoved", "ErrTimeout"],
                body: super::native_body(lower_poll, &["pollList"]),
            },
        ],
    });
}
