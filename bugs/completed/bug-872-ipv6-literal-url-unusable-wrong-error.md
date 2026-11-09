# bug-872: an IPv6-literal URL parses but cannot be used — `tcp::connect("::1")` raises ErrAddressNotFound (spec: ErrAddressInvalid), and http's Host header would drop the brackets

Last updated: 2026-11-09
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed (bug-staging-39, agent b)
Regression Test: `cargo test --release --test rt_port_out_of_range -- ipv6_literal_host_is_address_invalid_on_every_entry_point`

`net::toUrl("http://[::1]:18083/v6")` parses as specified (`host = "::1"`, brackets stripped,
renders back as `http://[::1]:18083/v6`). The transports layer is IPv4-only by design, and
the spec says an IPv6 literal is *rejected with `ErrAddressInvalid` rather than silently
mis-parsed*. It actually raises `ErrAddressNotFound` (77070002, "could not be resolved").
That is a different code with a different meaning ("DNS said no" versus "this address form is
unsupported"), so a program that branches on the documented code misbehaves.

Latent second defect, unreachable while connect fails:
`src/codegen/builtins/http/helper_host_header.rs:__http_hostHeader` writes `url.host` raw,
so an IPv6 URL would send `Host: ::1:18083`. RFC 9110 §7.2 / RFC 3986 §3.2.2 require
`[::1]:18083`.

Correct behavior: `tcp::connect` (and `tls::connect`, `udp`) with an IPv6 literal raises
`ErrAddressInvalid` (77070001). `http::read` of an IPv6 URL raises the same. When IPv6 is
added, `Host` re-brackets a host containing `:` (as `toString(Url)` already does).

References:

- src/docs/spec/stdlib/17_transports.md: "Addresses are IPv4. `net::lookup` returns only
  IPv4 results, the emitters use `AF_INET`, and an IPv6 literal is rejected with
  `ErrAddressInvalid` rather than silently mis-parsed."
- src/docs/spec/stdlib/06_url.md §IPv6 host handling (brackets stripped from `host`)
- Transports is batch B06's topic; found here via the http/url topics.

## Failing Reproduction

`/tmp/hardening/B04/v6/src/main.mfb`:

```
IMPORT io
IMPORT tcp

FUNC main() AS Nothing
  RES s AS tcp::Socket = tcp::connect("::1", 18083, 2000) TRAP(e)
    io::print("tcp::connect(::1) FAIL " & toString(e.code) & " " & e.message)
    RETURN
  END TRAP
END FUNC
```

- Observed: `tcp::connect(::1) FAIL 77070002 Network host name or address could not be resolved.`
  (The same code for `"[::1]"` and `"0:0:0:0:0:0:0:1"`. `http::read(net::toUrl("http://[::1]:18083/v6"))`
  → `FAIL 77070002`, with a Python IPv6 listener on `::1` that never saw a connection.)
- Expected: `FAIL 77070001` (ErrAddressInvalid).

## Root Cause

Hypothesis: the connect path hands the literal to the IPv4-only resolver
(`net::lookup`, `src/codegen/builtins/net/func_lookup.rs`), which finds no A record and
reports not-found, instead of first classifying the text as an IPv6 literal (contains `:`)
and rejecting it. Host-header half: `__http_hostHeader` above.

## Goal

- An IPv6 literal to any transport connect/bind → 77070001.
- `__http_hostHeader` brackets a host containing `:`.

### Non-goals (must NOT change)

- No IPv6 support is being added here.

## Blast Radius

- `tcp::connect`, `tls::connect`, `udp` send/bind, `net::lookup` on a literal; `http` client via `tcp`/`tls`.

## Addendum (batch B06)

- `tls::connect("::1")` raises `ErrTlsFailed` (77070008) on macOS — the TLS transport has the same IPv6-literal gap (measured by the review agent, `/tmp/hardening/B06/ip6`).

## Cause (coordinator, bug-staging-39)

Rule (spec transports: addresses are IPv4; an IPv6 literal is rejected with `ErrAddressInvalid` rather than
mis-parsed): every transport connect/bind classifies its host text before resolving, and an IPv6 literal raises
77070001. It lives in the shared host-to-address step the transports use before `net::lookup`; the fix puts the
classification there once (not per transport). The Host header's re-bracketing of a host containing `:`
(`__http_hostHeader`) follows `toString(Url)`'s existing rule; reuse it.

## Fix (bug-staging-39)

The shared step is the endpoint check every host/port entry point already ran before any resolver, socket or
allocation work: bug-876's `emit_port_range_check` (`src/codegen/os/socket/shared/mod.rs`), called once per
emitter (posix `connectTcp`/`listenTcp`, `net::lookup`, `udp` bind and send, `tls` connect/listen on OpenSSL,
Network.framework and Schannel). It is replaced by `emit_endpoint_check(host_off, port_off, invalid, ..)`: the
same port test plus a scan of the host `String` for `:` (no host name or dotted-decimal address holds one), both
branching to the label that already raised `ErrAddressInvalid` with nothing to release. Each call site now passes
the host slot it had already stored; no per-transport rule is added, and `emit_port_range_check` is deleted.

`__http_hostHeader` re-brackets a host containing `:` — `toString(Url)`'s rule (`__net_urlToString`), restated
because http's injected source cannot reach net's private helpers (`helper_index_of.rs`'s note).

Spec: `stdlib transports` (the endpoint check, citation renamed), `stdlib http` (the `Host` row). Man: the `host`
parameter of `tcp::connect`, `tcp::listen`, `tls::connect`, `tls::listen`, `udp::bind`, `net::lookup`.

Measured:
- `cargo test --release --test rt_port_out_of_range` — 3 passed, macOS aarch64 (RED before: `tcp::connect`
  77070002, `net::lookup` 77070002, `tls::connect`/`tls::listen` 77070008 / 77050008).
- One box run, 2226 (Debian 12 aarch64 glibc, OpenSSL backend; 2223 refused the connection): a probe built here
  with `--target linux-aarch64` printed 77070001 for all seven entry points × four IPv6 spellings, and the
  `127.0.0.1` control kept its old answers (77070003 refused / `lookup` 0).
- Not run: Windows (Schannel `tls`, Win32 `tcp`/`udp`): the same `emit_endpoint_check` call, unmeasured there.
- The `Host`-header half is not observable at runtime: no IPv6 connect can succeed (non-goal), and the request
  is only written after the connect. Checked in the emitted IR only (`mfb build -q -ir` of a probe calling
  `http::read(net::toUrl("http://[::1]:8080/v6"))`: `#http_hostHeader` carries the `"["` literal); the same
  probe's run prints `read FAIL 77070001` (was 77070002).

Expected golden movement (not regenerated): `tests/byte-identity/{net,tcp,udp,tls}` native code (every
emitter gained the host scan; `.ir` unchanged there, the check is in the native helper), `tests/byte-identity/http`
and the six http-embedding `.ir` fixtures (`__http_hostHeader` body), plus any fixture whose `.ncode` golden
includes a socket helper.
- `CARGO_TARGET_DIR=/tmp/bs39-b-target bash scripts/test-fast.sh --test rt_port_out_of_range --artifact net
  --artifact tcp --artifact udp --artifact tls --artifact http`: `rt_port_out_of_range` 3 passed; reds are
  `artifact-{net,tcp,udp,tls}` (5 `.ncode` sums each, `.ir` unchanged) and the http set already predicted for
  bug-865/866/867 (`artifact-http`, `build_replay`'s six `.ir` fixtures).
