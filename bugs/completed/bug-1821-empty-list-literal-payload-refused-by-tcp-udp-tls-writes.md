# bug-1821: `tcp::write`/`udp::send`/`tls::write` raise ErrInvalidArgument for a bare `[]` payload while the same empty list in a binding is sent

> **Cause (coordinator, phase 33).** Rule: a list literal written directly as a call argument takes its element type from the parameter it is passed to, as a declared binding (`LET e AS List OF Byte = []`) does, so its header is a byte list's.
> Place: `src/codegen/collection/layout/builder_collection_layout/mod.rs:refined_list_literal_type`: a literal whose declared type is `List OF Unknown` is refined from its first element, and an empty `[]` has nothing to learn from, so as a bare argument it is laid out with the Unknown element kind.
> Fix: the literal's expected type from the call's parameter reaches the layout (the same expected-type plumbing the declared binding uses), so `[]` at a `List OF Byte` parameter is a byte list; one change at the literal's typing, not a `tcp`/`udp`/`tls` special case. Note bug-1880 (stopped, owner choice) is the binder side of bare `[]`: do not change generic-parameter binding here.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program fails at run time; documented zero-length datagram cannot be written as a literal)

Status: Fixed (bs52 agent A)
Regression Test: tests/rt-behavior/udp/udp-tcp-write-empty-literal-rt (udp::send and tcp::write of a bare `[]` beside the bound empty list; its `.ir` golden pins both literals as `List OF Byte`)

Found by: bug hunt 2026-11-11 (Q)

`mfb man udp send` says "A zero-length payload is valid and sends a real, empty datagram".
`udp::send(sock, addr, [])` — the obvious way to write that — raises `ErrInvalidArgument`
(77050002) at run time, while `LET e AS List OF Byte = []` followed by
`udp::send(sock, addr, e)` succeeds and the peer receives a 0-byte datagram. The same split
exists for `tcp::write(sock, [])` and `tls::write(sock, [])`: the literal is refused, the
bound empty list is written. An empty `String` payload (`""`) is accepted by all three. The
type checker accepts the literal call (the parameter is `List OF Byte`), so the failure is
silent until run time and is indistinguishable from a genuinely bad argument.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64:

```
IMPORT io
IMPORT udp
IMPORT net

FUNC sendLiteralEmpty(s AS udp::Socket, dst AS net::Address) AS Nothing
  udp::send(s, dst, [])
  io::print("literal send ok")
  RETURN
  TRAP(err)
    io::print("literal send err " & toString(err.code))
    RETURN
  END TRAP
END FUNC

FUNC main() AS Nothing
  RES a AS udp::Socket = udp::bind("127.0.0.1", 0)
  RES b AS udp::Socket = udp::bind("127.0.0.1", 0)
  LET ba AS net::Address = udp::localAddress(b)
  LET emptyVar AS List OF Byte = []
  udp::send(a, ba, emptyVar)
  io::print("variable send ok")
  sendLiteralEmpty(a, ba)
  io::print("poll " & toString(udp::poll(b, 500)))
  LET d AS udp::Datagram = udp::receive(b, 100)
  io::print("received len " & toString(len(d.bytes)))
END FUNC
```

- Observed:

```
variable send ok
literal send err 77050002
poll TRUE
received len 0
```

- Expected: `literal send ok` and a second 0-byte datagram queued — `[]` and `emptyVar`
  are the same value of the same declared parameter type.

Same split, measured against a loopback peer (full probe at `/tmp/bughunt/misc/t1`,
`/tmp/bughunt/misc/tc`):

| call | literal `[]` | `LET e AS List OF Byte = []` then `e` | empty `""` |
| --- | --- | --- | --- |
| `udp::send(sock, addr, …)` | ErrInvalidArgument 77050002 ✗ | sent, peer receives 0 bytes ✓ | sent ✓ |
| `tcp::write(sock, …)` | ErrInvalidArgument 77050002 ✗ | ok ✓ | ok ✓ |
| `tls::write(sock, …)` (macOS) | ErrInvalidArgument 77050002 ✗ | ok ✓ | ok ✓ |

Contrast (works): `fs::writeAllBytes(f, [])`, `encoding::hexEncode([])`,
`encoding::base64Encode([])`, `compress::crc32([])` all accept the bare literal — they do
not run the header check below. Passing `[]` through a `List OF Byte` *parameter* of a user
function and then to `udp::send` also works (the parameter's declared type refines the
literal).

## Root Cause

Two pieces, both cited:

1. `src/codegen/collection/layout/builder_collection_layout/mod.rs:refined_list_literal_type`
   — a list literal whose declared type is `List OF Unknown` is refined from its first
   element's type, but "an empty `[]` has nothing to learn from". When `[]` is written
   directly as a call argument, its expression type is `List OF Unknown`, so the block is laid
   out and its header written with the Unknown element kind rather than
   `kind = list_block_kind(Byte)`, `valueType = BYTE`. A `LET e AS List OF Byte = []` has a
   declared element type, so its header is a byte list's.
2. `src/codegen/memory/marshal/write_payload.rs:push_write_payload_view` — the byte form of
   the three socket writes (bug-497/bug-508 defence) checks the block header before trusting
   the count and branches to `bad_payload` when it "is not a byte list"; each emitter
   (`tcp/gen_io.rs`, `udp/gen_io.rs`, `tls/gen_macos/client/write.rs`, and the openssl and
   schannel siblings) raises `ErrInvalidArgument` there. The Unknown-kind header from (1)
   fails that check.

The selector `builder_values/inline_calls.rs:net_write_payload_form` picks the byte form for
any `ListOf(_)`, so the literal reaches the header check rather than being retyped first.
The fs/encoding sites above are immune because they read the count from the header without
the kind check (and `[]` has count 0 regardless).

## Goal

- `tcp::write(s, [])`, `udp::send(s, a, [])`, `tls::write(s, [])` behave exactly like the
  same call with an empty `List OF Byte` binding: a 0-byte write / a real empty datagram.

### Non-goals (must NOT change)

- The bug-497/bug-508 header check itself: a `String` block handed to the byte form must
  still be refused. Do NOT fix by skipping the check when `count = 0`.
- Behaviour of non-empty literals (`[toByte(1)]` is already refined and works).
- `fs`/`encoding`/`compress` acceptance of `[]`.

## Blast Radius

- `udp::send`, `tcp::write`, `tls::write` (all backends) — fixed by this bug.
- Every other builtin whose byte-list argument is header-checked for kind — search
  `push_write_payload_view` callers and any other `list_block_kind(Byte)` comparison; guess:
  only the three writes today.
- `refined_list_literal_type` users for non-empty literals — unaffected.

## Fix Design

Refine the literal from the *parameter* type at the call site: when a collection literal is
lowered as a direct argument to a builtin (or user function) parameter typed `List OF T`,
treat that parameter type as the literal's declared type before `refined_list_literal_type`
runs (the same information the type checker used to accept the call). That gives `[]` a
`List OF Byte` header and fixes all three writes at once, and also removes the latent
"Unknown header" from any other builtin that might later check kinds.

Rejected: special-casing `count = 0` in `push_write_payload_view` (weakens the bug-497
guard and leaves the Unknown header for other consumers).

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Fixture: `udp` loopback; send `[]` literal and a bound empty list; receive both;
      golden expects two `len 0` datagrams. Add tcp and tls variants or one combined fixture.
- [ ] Audit header-kind checks for other byte-list consumers.

Acceptance: fixture fails with `77050002` today.
Commit: —

### Phase 2 — the fix

- [ ] Carry the parameter's declared element type into the literal lowering for direct
      arguments (`builder_collection_layout`/`lower_call`).

Acceptance: fixture green; `tests/rt-behavior/collections/*` goldens unchanged; bug-497's
pins (`codegen::builtins::tests::tcp_tls_error_declaration`, the OS-50 regression) still pass.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all`; `scripts/test-accept.sh`.

Acceptance: only the new fixture's golden is new.
Commit: —

## Validation Plan

- Regression test(s): Phase 1 fixture(s).
- Runtime proof: the reproduction prints `literal send ok` and receives two empty datagrams.
- Doc sync: none expected (udp/tcp/tls man pages already promise the behaviour).
- Landing gate: `scripts/test-gate.sh` for `tests/rt-behavior/{udp,tcp,tls}/*`.
- Full tier: scheduled background run.

## Open Decisions

- Where to refine: at argument lowering (recommended, fixes the class) vs. in each write
  emitter (rejected above).

## Summary

The risk is in the literal-lowering change touching every `List` literal argument; the
header check that found this is correct and stays. Only a bare `[]` argument changes.

## Fix (bs52 agent A)

**Where the literal is typed.** The Cause note's place (`refined_list_literal_type`, codegen
layout) is where the Unknown element kind shows, not where it is decided: the IR already
carries `{ "kind": "list", "type": "List OF Unknown", "values": [] }` for
`udp::send(a, ba, [])` and `List OF Byte` for the same `[]` at a user function's
`List OF Byte` parameter (`mfb build --ir` of `/tmp/bs52a-1821/p`). The literal takes its
type from the argument's expected type in IR lowering
(`ir/lower/call_args.rs:call_argument_expected_type`); a builtin overload set whose
overloads DISAGREE at the position (`udp::send`/`tcp::write`/`tls::write`'s payload,
`List OF Byte` | `String`) had no answer, so the literal lowered with none.

**The change.** `call_argument_expected_type` gains one rule after the generic one: for an
argument whose own type is only partly known (`List OF Unknown`; a bare `Unknown` decides
nothing), the concrete parameter type of the overload the actual argument types select
under STRICT matching, when every selected overload agrees
(`codegen/registry/lookup.rs:selected_parameter_type`, via
`builtins::selected_argument_type`). Strict, because the lenient dispatch matcher lets a
`String` parameter accept a list (measured: lenient binding accepted both `udp::send`
overloads for `List OF Unknown`). A GENERIC position still belongs to
`resolved_parameter_type` (bug-1880's binder side is untouched: the new rule returns `None`
the moment a selected overload is generic there). Nothing names tcp/udp/tls; the bug-497
header check is unchanged.

**Audit** (`grep -rln push_write_payload_view src`): the header-kind check exists only in
the socket writes (tcp, udp, and tls on openssl/schannel/macOS, client and server).

Runtime (macOS aarch64): the fixture printed before the fix `udp literal error 77050002`,
`datagram 2 missing`, `tcp literal error 77050002`; after it `udp literal sent`,
`datagram 2 len 0`, `tcp literal written`. `tls::write(s, [])` against a local TLS peer
(`/tmp/bs52a-1821/t`): `tls literal written`.

Doc sync: spec `architecture type-inference` (call-argument expected type, new rule 4). The
man pages already promise the behaviour.

## Goldens expected to move (the coordinator proves and regenerates)

None expected. `build_replay` (every `.ast`/`.ir` build golden replayed through `mfb build`,
in test-fast's `tests` step: `CARGO_TARGET_DIR=/tmp/bs52-a-target bash scripts/test-fast.sh
--accept udp-tcp-write-empty-literal-rt`) names exactly bug-1646's 21 astrings `.ir`
goldens and nothing else, so no existing fixture's IR changed; native code follows the IR,
so no native golden moves either. The new fixture's own goldens are new. test-fast: fmt,
check, build, skips, release-mfb, accept ok; `tests` red only on those `build_replay` shards.
