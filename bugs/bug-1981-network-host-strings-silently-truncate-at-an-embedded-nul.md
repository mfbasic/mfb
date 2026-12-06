> **Cause (coordinator, phase 53).** `os/socket/shared/endpoint.rs:lower_net_endpoint_helper` hands the host String's bytes to `getaddrinfo`, which stops at an embedded NUL; `emit_endpoint_check` validates the port but never the host bytes. Rule: `fs` rejects the same input. Fix: one check in the shared endpoint marshalling (compare the byte length with the NUL-terminated length) so every net member raises `ErrInvalidArgument`.

# bug-1981: `net::lookup`, `net::ping`, `tcp::listen`/`connect` and `udp::bind` silently truncate the `host` String at an embedded NUL — `"127.0.0.1\0garbage"` resolves, binds and connects as `127.0.0.1`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Footgun (silent truncation of an argument; inconsistent with `fs`, which rejects the same input)

Status: Open
Regression Test: (proposed) tests/rt-behavior/net/host-embedded-nul-rt — `net::lookup`, `net::ping`, `tcp::listen`, `tcp::connect`, `udp::bind` each called with `"127.0.0.1\0garbage"` under an inline `TRAP`; every line must print `ErrInvalidArgument` (77050002)
Found by: bug hunt 2026-11-11 (h4)

MFBASIC Strings carry an explicit length and may contain `\0`
(`mfb spec language lexical-structure` §2.3: "MFBASIC string operations use the explicit byte
length and preserve embedded NUL payloads. Boundary behavior is member-specific: fs::open/openFile
reject embedded NUL paths"). Every network member that takes a `host AS String` hands the String
block's bytes to `getaddrinfo` as a C string, so the resolver sees only the prefix before the
first NUL: `"127.0.0.1\0garbage"` is a 17-scalar String the program never meant as an address,
yet it resolves, binds a listener, connects a client, binds a datagram socket and pings — all
reporting success. `fs` rejects the identical shape with `ErrInvalidArgument`; `net`/`tcp`/`udp`
neither reject it nor document the truncation (`mfb man net lookup`: "Passed to the host resolver
as written"; `mfb spec stdlib net`/`tcp` say nothing about NUL).

This is the `net` sibling of bug-1622 (`process::spawn`/`shell` truncate argv, `cwd` and env at a
NUL; filed as a bug because `process` documents no boundary). `os::getEnv`/`setEnv` are *not*
siblings: `mfb spec stdlib os` documents their truncation as the contract.

**The single correct behavior a fix produces:** a `host` containing an embedded NUL raises
`ErrInvalidArgument` (77050002) before any resolver or socket call — the same boundary `fs`
applies to a path — for `net::lookup`, `net::ping` (String form), `tcp::listen`, `tcp::connect`
(String forms), `udp::bind`, `tls::connect`/`tls::listen` (String forms) and `http::server`'s
`host`. (If the owner prefers the `os` ruling — truncation is the contract — then the `net`, `tcp`,
`udp`, `tls` specs and the `host` parameter prose must say so; today they are silent.)

References:

- `mfb spec language lexical-structure` §2.3 (string NUL boundary is member-specific; `fs`
  rejects).
- `mfb man net lookup` — `host`: "Passed to the host resolver as written; a malformed or
  unresolvable value raises an error."
- `mfb man fs readText` — "An empty path, or one containing a NUL byte, raises
  ErrInvalidArgument" (the contrast).
- bug-1622 (open) — the `process` sibling.
- bug-876 (completed) — `emit_endpoint_check` already validates the port up front at the same
  spot where a NUL scan of the host would go.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.
Project `/tmp/bughunt/argval/p6` (`mfb build -q . && ./build/p6.out`), `src/main.mfb`:

```
IMPORT io
IMPORT net
IMPORT tcp
IMPORT udp
IMPORT fs
IMPORT collections

FUNC show(label AS String, code AS Integer, msg AS String) AS Nothing
  io::print(label & " -> ERR " & toString(code) & " " & msg)
END FUNC

FUNC main() AS Nothing
  LET host AS String = "127.0.0.1\0garbage"
  io::print("len(host) = " & toString(len(host)))
  LET found AS List OF net::Address = net::lookup(host, 80) TRAP(e)
    show("net::lookup", e.code, e.message)
    RECOVER []
  END TRAP
  io::print("net::lookup -> " & toString(len(found)) & " address(es), host field = " & collections::get(found, 0).host)
  RES l = tcp::listen(host, 0) TRAP(e)
    show("tcp::listen", e.code, e.message)
    RETURN
  END TRAP
  io::print("tcp::listen -> bound " & tcp::localAddress(l).host & ":" & toString(tcp::localAddress(l).port))
  RES c = tcp::connect(host, tcp::localAddress(l).port, 500) TRAP(e)
    show("tcp::connect", e.code, e.message)
    RETURN
  END TRAP
  io::print("tcp::connect -> connected")
  RES u = udp::bind(host, 0) TRAP(e)
    show("udp::bind", e.code, e.message)
    RETURN
  END TRAP
  io::print("udp::bind -> bound")
  LET p = net::ping(host, 300) TRAP(e)
    show("net::ping", e.code, e.message)
    RETURN
  END TRAP
  io::print("net::ping -> status ok = " & toString(p.status = net::PingStatus.Ok))
  LET t AS String = fs::readText("/etc/hosts\0garbage") TRAP(e)
    show("fs::readText (contrast)", e.code, e.message)
    RECOVER ""
  END TRAP
END FUNC
```

- Observed (exit 0):

```
len(host) = 17
net::lookup -> 1 address(es), host field = 127.0.0.1
tcp::listen -> bound 127.0.0.1:61931
tcp::connect -> connected
udp::bind -> bound
net::ping -> status ok = TRUE
fs::readText (contrast) -> ERR 77050002 Argument value is not valid for the requested operation.
```

- Expected: the five network lines each print `-> ERR 77050002 …`, like the `fs` contrast; no
  socket is created.

Contrast cases that behave correctly today: an empty host (`net::lookup("")` →
`ErrAddressNotFound`; `net::ping("")` → `ErrAddressInvalid`), a host with a space
(`tcp::listen(" 127.0.0.1", 0)` → `ErrAddressInvalid`), a malformed literal (`"999.1.1.1"` →
`ErrAddressInvalid`), an out-of-range port (`ErrAddressInvalid`, bug-876) — every other
malformed `host` is refused up front; only the NUL case is accepted and silently shortened.

## Root Cause

Hypothesis (near-certain from the lowering): `src/codegen/os/socket/shared/endpoint.rs:lower_net_endpoint_helper`
passes the host String block's byte pointer straight to `getaddrinfo(host, service, &hints, &res)`
(the `// getaddrinfo(host, service, &hints, &res)` block). A String block is NUL-terminated, so a
block whose payload also contains `\0` is read by libc as the prefix. `emit_endpoint_check`
(bug-876) validates the port at that spot but never scans the host bytes for `\0`
(or compares `strlen` with the stored length). `net::lookup`'s and `net::ping`'s resolver paths
share the same marshalling (`net::ping("127.0.0.1\0x")` succeeded in the same sweep).

## Goal

- A host whose stored length exceeds its C-string length raises `ErrInvalidArgument` before
  `getaddrinfo` in every String-host member of `net`, `tcp`, `udp`, `tls` and `http::server`.
- `mfb spec stdlib net` (and the `host` parameter prose of the affected members) states the
  boundary, as `fs` does.

### Non-goals (must NOT change)

- `os::getEnv`/`setEnv`/`hasEnv` truncation (documented contract in `mfb spec stdlib os`).
- `net::Address` records obtained from `tcp::localAddress`/`net::lookup` (compiler-owned,
  cannot carry a NUL).
- Any resolver behavior for hosts without NUL.

## Blast Radius

- `net::lookup`, `net::ping` (String form), `tcp::listen`, `tcp::connect` (String forms),
  `udp::bind` — observed to truncate; fixed by this bug.
- `tls::connect`/`tls::listen` (String forms), `http::server`/`serverSSL` `host` — same
  marshalling path; latent, not measured (TLS needs a certificate to observe success).
- `tls::connect`'s `serverName` — a separate C-string marshal (SNI); same hazard, not
  measured (the handshake fails against a refused port before SNI is observable).
- `fs::*` paths — unaffected (already reject).
- `process::*` — bug-1622.
