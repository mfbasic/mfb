//! `tls::poll` — descriptor entry (native OS-seam).
//!
//! `poll` is **return-type-overloaded on argument shape**: a scalar `Socket`
//! yields `Boolean` (a readiness query), a `List OF RES tls.Socket` yields a
//! borrowed `Socket` (the readiness multiplex). That is two distinct
//! `Implementation`s — the datetime/net idiom — so the registry's generic
//! overload/return resolution answers it with no custom resolver. The list
//! overload declares the code-form alias `pollList`: `builder_values` rewrites a
//! `tls.poll(List …)` NIR call to `tls.pollList`, and the generic OS dispatch
//! routes that alias to this member's lowering (which branches on the call name to
//! the portable list driver).

use crate::codegen::registry::{
    Body, DefaultValue, Implementation, Parameter, RegistryFunction, RegistryPackage,
};
use crate::types::ParameterType;

const INTRO: &str = r#"Test whether a TLS socket has application data ready to read, or wait for the first ready socket among many."#;
const DESC: &str = r#"`tls::poll` reports whether a connected `Socket` is readable — that is, whether
a following `tls::read` or `tls::read` can proceed without blocking. It returns
`TRUE` when application bytes are available (or the connection has reached a
terminal readable state — peer close or error — where a read returns promptly), and
`FALSE` when nothing became readable before the deadline. The socket stays open
and nothing is read, so a `TRUE` result leaves the bytes
in place for the next read.

**Readiness includes bytes buffered inside the TLS layer, not just raw transport
state.** A single TLS record can carry many application bytes: one decrypt drains a
record and buffers the remainder, so a `Socket` may hold decrypted bytes ready to
read while the underlying transport is idle. `tls::poll` accounts for this — it is
`TRUE` whenever the next read would return bytes, whether they are already buffered
or still on the wire.

`timeoutMs` bounds the wait, in milliseconds, following the language timeout
convention. When it is **omitted, `poll` blocks** until the socket becomes readable
and then returns `TRUE` (omit = unbounded). `0` is a non-blocking check that returns
immediately with the socket's current readiness. A positive value waits up to that
long. A negative `timeoutMs` is rejected with `ErrInvalidArgument`.

Given a `List OF RES tls::Socket`, `tls::poll` becomes a **readiness multiplex**: it
blocks until at least one socket in the list is readable, then returns the first
ready one (lowest list index). The returned `Socket` is an **alias** of the one
in the list — closing it closes that one — so the list still closes every socket
exactly once on scope exit. An empty list is rejected with `ErrInvalidArgument`;
because the multiplex yields a resource with no not-ready value, expiry raises
`ErrTimeout` (a producing call). The elements must be marked `RES`. Each socket
in the list is checked as the single-socket form checks its one: a closed one
raises `ErrResourceClosed`, and one handed to another thread with
`thread::transfer` raises `ErrResourceMoved`."#;
const EX: &str = r#"Check whether encrypted data is waiting without blocking (pass `0` for the immediate
check — omitting the timeout would instead block until the socket is readable):

```
IMPORT encoding
IMPORT tls
IMPORT io

FUNC main AS Integer
  RES sock = tls::connect("example.com", 443)
  tls::write(sock, "GET / HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n")
  IF tls::poll(sock, 0) THEN
    io::print(encoding::utf8Decode(tls::read(sock, 4096)))
  END IF
  tls::close(sock)
  RETURN 0
END FUNC
```

Wait for the first ready socket among several (the readiness multiplex). The
returned socket is an alias of one in the list — the list still closes both:

```
IMPORT encoding
IMPORT tls
IMPORT io
IMPORT collections

FUNC main AS Integer
  RES a = tls::connect("example.com", 443)
  RES b = tls::connect("example.com", 443)
  MUT socks AS List OF RES tls::Socket = []
  socks = collections::append(socks, a)
  socks = collections::append(socks, b)
  tls::write(b, "GET / HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n")
  RES ready AS tls::Socket = tls::poll(socks)
  io::print(encoding::utf8Decode(tls::read(ready, 64)))
  RETURN 0
END FUNC
```"#;

use crate::codegen::engine::builder::{CodeBuilder, ValueResult};
use crate::codegen::registry::AbiCtx;

/// `abi_function` body for `tls::poll` — calls the shared `lower_tls_*_helper`
/// family dispatcher and finalizes.
pub(crate) fn lower_poll(
    builder: &mut CodeBuilder,
    _args: &[ValueResult],
    ctx: &AbiCtx,
) -> Result<ValueResult, String> {
    let symbol = builder.current_symbol.clone();
    let (instructions, relocations, stack_size) = if ctx.call == "tls.pollList" {
        super::gen_shared::lower_tls_poll_list_helper(&symbol, ctx.platform_imports, ctx.platform)?
    } else {
        super::gen_shared::lower_tls_poll_helper(&symbol, ctx.platform_imports, ctx.platform)?
    };
    builder.instructions.extend(instructions);
    builder.relocations.extend(relocations);
    builder.stack_size = stack_size;
    Ok(super::gen_shared::void_result(ctx.call))
}

pub(crate) fn register(pkg: &mut RegistryPackage) {
    let timeout = |desc: &'static str| Parameter {
        name: "timeoutMs",
        desc,
        aliases: &[],
        ty: ParameterType::Integer,
        default: DefaultValue::Fill {
            type_name: ParameterType::Integer,
            expr: super::SENTINEL,
        },
    };
    pkg.add_function(RegistryFunction {
        name: "poll",
        intro: INTRO,
        desc: DESC,
        example: EX,
        // Return-type-overloaded (Boolean vs Socket): the per-position render
        // yields None, so the union phrasing rides on this hand-authored hint.
        expected_arguments: Some("Socket, Integer or List OF RES Socket, Integer"),
        internal_only: false,
        implementations: vec![
            // Scalar readiness query: `poll(Socket[, timeoutMs]) AS Boolean`.
            Implementation {
                params: vec![
                    Parameter {
                        name: "sock",
                        desc: "An open TLS socket, as returned by `tls::connect` or `tls::accept`. The handle stays open — this only tests readiness and reads no data.",
                        aliases: &[],
                        ty: ParameterType::named(super::TLS_SOCKET_TYPE_ID),
                        default: DefaultValue::None,
                    },
                    timeout(
                        "Optional. Omit to block until the socket is readable; `0` is an immediate non-blocking check; a positive value waits up to that many milliseconds. Must not be negative.",
                    ),
                ],
                return_type: ParameterType::Boolean,
                errors: vec!["ErrInvalidArgument", "ErrNetworkFailed", "ErrOutOfMemory", "ErrResourceClosed", "ErrResourceMoved", "ErrTlsFailed"],
                body: Body::abi_function(lower_poll),
            },
            // Readiness multiplex: `poll(List OF RES tls.Socket[, timeoutMs]) AS
            // Socket` (borrowed). Emits the `tls.pollList` code form.
            Implementation {
                params: vec![
                    Parameter {
                        name: "socks",
                        desc: "A non-empty list of open TLS sockets. Each stays open and the list still closes it. An empty list raises `ErrInvalidArgument`.",
                        aliases: &[],
                        // bug-526: the element carries the `RES` marker, built
                        // directly — exactly as `tcp::poll` builds it. It used to
                        // be a bare `Named`, on the reasoning that
                        // `ParameterType::parse` strips `RES ` off a list element
                        // so the concrete argument unifies as
                        // `ListOf(Named("tls.Socket"))` anyway. True about
                        // `parse`, and the wrong conclusion: matching is
                        // RES-*transparent*, so a constructed `Res` node unifies
                        // against the same argument AND survives into the rendered
                        // signature. Without it `mfb man tls poll` printed
                        // `List OF tls::Socket`, which does not compile
                        // (`TYPE_RESOURCE_REQUIRES_RES`).
                        ty: ParameterType::list_of(ParameterType::Res(Box::new(
                            ParameterType::named(super::TLS_SOCKET_TYPE_ID),
                        ))),
                        default: DefaultValue::None,
                    },
                    timeout(
                        "Optional. Omit to block until a socket is readable; `0` is an immediate non-blocking scan; a positive value waits up to that many milliseconds. Must not be negative.",
                    ),
                ],
                return_type: ParameterType::named(super::TLS_SOCKET_TYPE_ID),
                errors: vec!["ErrInvalidArgument", "ErrNetworkFailed", "ErrOutOfMemory", "ErrResourceClosed", "ErrResourceMoved", "ErrTimeout", "ErrTlsFailed"],
                body: Body::abi_function_aliased(lower_poll, &["pollList"]),
            },
        ],
    });
}
