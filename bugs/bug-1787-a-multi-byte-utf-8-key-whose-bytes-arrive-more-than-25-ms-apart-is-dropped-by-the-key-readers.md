> **Cause (coordinator, phase 51).** `io/input/reader.rs:emit_engine` arms the 25 ms escape timer for every "need more" and finalises with `FLAG_FINAL`; the decoder does not say whether the incomplete token is an ambiguous escape or an incomplete UTF-8 scalar. Fix: the decoder reports which, and only the ambiguous kind is timed.

# bug-1787: a multi-byte UTF-8 key whose bytes reach the terminal more than ~25 ms apart is dropped by `io::readKey`/`readGrapheme`/`readScalar` — the 25 ms escape disambiguation delay is applied to an incomplete UTF-8 sequence, which is never ambiguous

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (silent key loss on slow or chunked terminal links)

Status: Open
Regression Test: (proposed) tests/runtime/rt_readkey_split_utf8_waits.rs — pty harness writes `\xe6`, sleeps 60 ms, writes `\x97\xa5`, then `q`; assert `readKey` returns `日` then `q` (today it returns only `q`)
Found by: bug hunt 2026-11-11 (g6)

The read engine applies one timer to every "need more" answer from the decoder on a
keyboard source: after `INPUT_DELAY_MS` (25 ms) it decodes again with `FINAL`
(`src/codegen/io/input/mod.rs:INPUT_DELAY_MS`, `reader.rs` "The input delay"). That is
the right trade for a lone `ESC` (is it the Escape key or the start of `ESC [ A`?) — the
curses `ESCDELAY`. But the same timer fires for a UTF-8 lead byte whose continuation
bytes have not arrived yet, and under `FINAL` the decoder classifies the truncated
sequence as "an ill-formed maximal subpart → skip", then the continuation bytes arrive
alone and are skipped as ill-formed too. The key is gone, silently.

A truncated UTF-8 sequence is not ambiguous: a lead byte `C2..F4` can only be followed by
its continuation bytes, so waiting for them (up to the call's own deadline, as the engine
already does for a `SOURCE_DATA` pipe) costs nothing and loses nothing. Terminals usually
write a key's bytes in one burst, but over ssh/mosh with packet coalescing, serial
consoles, slow VPNs, or a terminal multiplexer forwarding input, a 3- or 4-byte key
(CJK, emoji) does get split across reads tens of milliseconds apart — and the reader then
drops exactly the keys non-ASCII users type.

**Correct behavior:** when the front of the buffer is an incomplete but valid UTF-8
prefix, the engine waits for the rest of the sequence for as long as the call allows (or
until end of input), applying `FINAL` only when the prefix cannot be completed. The
25 ms timer stays for `ESC` and for the base-character/combining-mark lookahead.

References:

- `mfb man io readKey`: "Escape needs a moment … a lone Escape is reported 25
  milliseconds after it arrives" — the delay is documented for Escape alone; nothing says
  a half-arrived character is thrown away.
- `mfb man io readKey`: "Keys io::KeyName has no name for … are read and skipped, as are
  bytes that are not valid UTF-8" — a split `日` is valid UTF-8 that merely has not all
  arrived.
- `mfb spec stdlib io-input` §"The read engine" — "The input delay. When the decoder
  needs more on a keyboard, the engine waits for the deciding byte at most
  `INPUT_DELAY_MS` (25 ms) … then decodes again with `FINAL`"; and for data "it waits for
  as long as the call allows: the rest of the sequence is on its way".
- `src/codegen/io/input/mod.rs:INPUT_DELAY_MS` doc comment: "Terminals write an escape
  sequence in one burst, so its tail follows within microseconds" — true of escape
  sequences the terminal synthesises; not of bytes relayed over a network link.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`; repo HEAD
57f6705b0e), macOS aarch64, under a pseudo-terminal. Project from `mfb init`,
`src/main.mfb`:

```
IMPORT io

FUNC main() AS Nothing
  WHILE TRUE
    LET k AS io::Key = io::readKey(2500) TRAP(e)
      io::print("ERR " & toString(e.code))
      RETURN
    END TRAP
    io::print(toString(k.key) & " g=[" & k.grapheme & "]")
    IF k.grapheme = "q" THEN RETURN
  END WHILE
END FUNC
```

Driver `/tmp/bughunt/tty/split.py` (pty.fork; writes `\xe6`, sleeps `gap`, writes
`\x97\xa5`; then `\xf0\x9f\x98`, sleeps `gap`, writes `\x80`; then `q`):

```
$ for g in 2 10 20 60; do python3 split.py build/p.out $g; done
gap 2 ms  -> Unicode g=[日] | Unicode g=[😀] | Unicode g=[q]
gap 10 ms -> Unicode g=[日] | Unicode g=[😀] | Unicode g=[q]
gap 20 ms -> Unicode g=[日] | Unicode g=[q]                 <- 😀 lost
gap 60 ms -> Unicode g=[q]                                   <- both lost
```

- Observed: with a gap of 20 ms or more the split key is skipped; no error, no
  replacement character — the program simply never sees the key.
- Expected: `日` and `😀` reported at every gap (the call had 2.5 s left).

Contrast cases that work: the same bytes from a pipe (`SOURCE_DATA`) wait for the rest
of the sequence as the spec says; a split *escape sequence* (`ESC` then `[A` 60 ms later)
is documented to come apart (Escape, then `[`, `A`) and does; `io::readLine` is unaffected
(it reads a whole line and validates afterwards).

## Root Cause

`src/codegen/io/input/reader.rs:emit_engine` — the keyboard branch arms the pending
timer for *any* "need more" token and, when it expires, re-invokes the decoder with
`FLAG_FINAL`. `src/codegen/io/input/decode/mod.rs` under `FLAG_FINAL` treats an incomplete
UTF-8 prefix as an ill-formed maximal subpart (`d.unless_flag(FLAG_FINAL, &exits.need_more)`
then skip). The decoder does not distinguish "incomplete escape sequence" (ambiguous,
time out) from "incomplete UTF-8 scalar" (unambiguous, must wait), so the engine cannot
either.

## Goal

- A UTF-8 lead byte at the front of the keyboard buffer waits for its continuation bytes
  until the call's deadline/EOF; `日` split by 60 ms is one key.
- A lone `ESC` is still the Escape key after 25 ms; a base character still waits only
  25 ms for a combining mark.

### Non-goals (must NOT change)

- Pipe/file (`SOURCE_DATA`) decoding, which already waits.
- Skipping of genuinely ill-formed UTF-8 (a continuation byte with no lead, an overlong
  form) — those are still skipped at once.
- The 25 ms constant for ESC.

## Blast Radius

- `decode/mod.rs` "need more" exits for the UTF-8 arm — fixed by this bug (report a
  distinct "need more, unambiguous" token, or have the engine inspect the lead byte).
- `reader.rs:emit_engine` keyboard timer — consult the new distinction.
- The mouse decoder's lone-Esc wait (`mouse.rs`) — unchanged.
- `src/codegen/io/input/corpus.rs` decoder corpus — add split-UTF-8 cases with and
  without `FINAL`.

## Fix Design

Two-level "need more": the decoder's UTF-8 arm exits with `NEED_MORE_SCALAR` (never
finalised early) while the escape/combining arms keep `NEED_MORE`. The engine arms the
25 ms timer only for the latter. Rejected: raising the constant — any constant loses keys
on a slower link and makes Escape slower.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Decoder corpus case: `\xe6` with `FINAL` set must not skip when the prefix is a
      valid lead (RED today); pty test with the 60 ms gap (RED today).

Acceptance: both fail as described.
Commit: —

### Phase 2 — the fix

- [ ] Decoder/engine change above.

Acceptance: Phase 1 tests pass; the Escape-timing tests in `reader_tests.rs` still pass.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `cargo test` for `src/codegen/io/input`; `scripts/artifact-gate.sh <mfb> all`
      (pipe-fed acceptance goldens must not shift).

Acceptance: gates green; repro passes at 60 ms.
Commit: —

## Validation Plan

- Regression test(s): corpus case + pty test.
- Runtime proof: `split.py` at 60 ms prints `日`, `😀`, `q`.
- Doc sync: `mfb spec stdlib io-input` "The input delay" — state that the delay applies to
  ambiguous prefixes only; `mfb man io readKey` "Escape needs a moment" unchanged.
- Landing gate: input unit tests + artifact gate.
- Full tier: the scheduled background run.

## Open Decisions

- None.

## Summary

The 25 ms escape delay also finalises half-arrived UTF-8 keys, which are then skipped as
ill-formed. Only ambiguous prefixes should time out; an incomplete scalar should wait.
