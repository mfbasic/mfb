# bug-1910: `MFB_MOUSE_INJECT` loses every report after an unreadable one — the inject loop never drains the bytes the decoder flushes back

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (test affordance)

Status: Open
Regression Test: (proposed) tests/canvas/rt_canvas_hit.rs — inject `ESC[<0;0;0M ESC[<0;141;131M` and expect one `Down` event at (140, 130); the same pair on stdin to a `term::` program already does this

Found by: bug hunt 2026-11-11 (d4)

The SGR decoder hands an unreadable report (bug-971: a zero coordinate, a missing field, a
parameter past the clamp) back as pass-through bytes: it returns `DECODE_PASS` with the
first byte and leaves the rest owed in its buffer (`MOUSE_STATE_DRAIN_POS_OFFSET`), and
`emit_decode_byte` "May only be called when nothing is owed". The real read path drains
those bytes before it decodes the next one. `MFB_MOUSE_INJECT`'s loop
(`src/codegen/term/core/term/mouse.rs:emit_mouse_inject`) ignores the action and feeds the
next byte straight in, so after the first unreadable report the decoder is mid-flush and
never recognises another report: every later event of the variable is lost.

The variable is shipped "in every build, not only `--debug`" (its own doc comment) because
`tools/canvas-bench`'s `hit` benchmark needs it, and it is how `rt_canvas_hit` proves
`overID`; a test that injects one deliberately malformed report to check bug-971's rejection
alongside valid ones would silently see none of the valid ones.

**The single correct behavior a fix produces:** injected bytes go through exactly the state
machine the read path does — after each `DECODE_PASS`, the owed bytes are drained (and
dropped, as pass-through bytes already are for injection) before the next byte is decoded —
so an injected stream yields the same events as the same bytes on stdin.

References:

- `src/codegen/term/core/term/mouse.rs:emit_mouse_inject` doc: "Walk the NUL-terminated value
  one byte at a time, exactly as the read path will, so the same state machine sees the
  same sequence of bytes." and "it exercises the **real** decoder rather than bypassing it".
- `src/codegen/io/mouse/decode.rs:emit_decode_byte` doc: "May only be called when nothing is
  owed".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. A console program
that enables `term::` mouse reporting and prints each `term::pollMouse` event's kind (10
polls; source in bug-1908's reproduction):

```
E=$'\e'
printf '%s' "${E}[<0;0;0M${E}[<2;5;5M" | ./build/p1.out          # stdin
MFB_MOUSE_INJECT="${E}[<0;0;0M${E}[<2;5;5M" ./build/p1.out       # injected
MFB_MOUSE_INJECT="${E}[<2;5;5M" ./build/p1.out                    # injected, valid only
```

- Observed: stdin — one `Down` event (the valid report); injected pair — **no event**;
  valid report alone — one `Down` event.
- Expected: one `Down` event in both injected runs, as on stdin.

The canvas twin (`--app`, `MFB_HEADLESS=1 MFB_CANVAS_SYNC=1`): `ESC[<0;0;0M ESC[<2;5;5M` prints
nothing; `ESC[<2;5;5M ESC[<0;0;0M ESC[<2;6;6M ESC[<2;7;7M` prints only the first event
(`Down b=R x=4.00 y=4.00`), losing both reports after the zero-coordinate one.

## Root Cause

`src/codegen/term/core/term/mouse.rs:emit_mouse_inject`: the loop body is
`emit_decode_byte(&byte, &action, &out_byte, …)` then `cursor += 1` — `action` is never
tested, and nothing calls the drain (`decode.rs`'s owed-byte walker, the function that reads
`MOUSE_STATE_DRAIN_POS_OFFSET`) when it is `DECODE_PASS`.

## Goal

- The three commands above print one `Down` event each.

### Non-goals (must NOT change)

- The read path, and bug-971's rejection of an unreadable report.

## Blast Radius

- `emit_mouse_inject` — the only injector (`term::enableMouse` and `canvas::enableMouse` both
  call it). Fixed here.
- Windows has no injector (`PlatformFamily::Windows` returns early); `MFB_WINAPP_INPUT` is a
  separate path, not checked.
