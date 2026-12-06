> **Cause (coordinator, phase 51).** `io/input/reader.rs:emit_engine` arms the 25 ms escape timer for every "need more" and finalises with `FLAG_FINAL`; the decoder does not say whether the incomplete token is an ambiguous escape or an incomplete UTF-8 scalar. Fix: the decoder reports which, and only the ambiguous kind is timed.

# bug-1787: a multi-byte UTF-8 key whose bytes reach the terminal more than ~25 ms apart is dropped by `io::readKey`/`readGrapheme`/`readScalar` — the 25 ms escape disambiguation delay is applied to an incomplete UTF-8 sequence, which is never ambiguous

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (silent key loss on slow or chunked terminal links)

Status: Fixed (bug-staging-70)
Regression Test: `tests/runtime/rt_readkey_split_utf8_waits.rs` (pty): `a_character_split_past_the_escape_delay_is_read_whole` (`日` in pieces 80 ms apart, `😀` in three pieces 80 and 150 ms apart, then `q`; with the reference compiler the characters are lost and only `q` is read) and `a_lone_escape_is_still_reported_after_the_delay`; engine tests in `src/codegen/io/input/reader_tests.rs` (`a_character_split_past_the_delay_is_one_key`, `the_pieces_of_a_four_byte_character_each_wait`, `half_a_character_that_never_completes_times_out_and_is_kept`, `an_escape_is_still_decided_after_the_delay`) and the decoder corpus (`src/codegen/io/input/corpus.rs`: every truncated-scalar prefix answers `NeedScalar` without `FINAL` and is dropped with it)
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

## Resolution

The decoder has a second "need more" answer, `STATUS_NEED_SCALAR` (the model's `Outcome::NeedScalar`): the front of the buffer is a valid lead byte and some of its continuation bytes. `emit_text`'s truncated exit returns it (also behind Alt prefixes, as the model's `alt_prefixed` does); the ambiguous prefixes (a lone ESC, an introducer, a base character a combining mark may follow, a CR) keep `STATUS_NEED_MORE`. The engine (`reader.rs:emit_engine`) sends `NeedScalar` straight to the call-deadline wait on every source, so the 25 ms timer is never armed for it and `FINAL` is only set at the end of the input, which drops the fragment as before. The cluster case is unchanged: a base character followed by half a mark is still `NeedMore` (the mark may or may not join), and once the delay ends the base is delivered and the fragment waits as `NeedScalar`.

One existing corpus case changed expectation, with its reason: `split euro waits` (`\xe2\x82`, no `FINAL`) expected `NeedMore`; it still expects "wait, do not decide", but the answer is now the specific `NeedScalar`. It was written for bug-699 phase 1 to pin that a truncated scalar is not decided without `FINAL`, the model and the emitted decoder both run it, and nothing else reads it; the bug's own Fix Design ("the decoder reports which") is the proof.

Specs `stdlib io-input` (*The input delay*) and the `io::readKey` man prose say the delay is for the ambiguous prefixes only. No existing golden moves except the input decoder's emitted code in programs that decode keys: every fixture using `io::readKey`/`readGrapheme`/`readScalar`/`readLine`/`input` on the four POSIX targets (and Windows, whose console reader shares the decoder) changes its `.ncode`/`.ncodesum`/`.nobj`/`.mir`; `.ir`/`.ast`/`.nir`/`.nplan` do not.

## Open Decisions

- None.

## Summary

The 25 ms escape delay also finalises half-arrived UTF-8 keys, which are then skipped as
ill-formed. Only ambiguous prefixes should time out; an incomplete scalar should wait.
