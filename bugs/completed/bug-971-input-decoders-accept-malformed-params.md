# bug-971: the SGR mouse decoder and the key decoder accept malformed/overflowing numeric parameters — 2-field and 0-coordinate mouse reports become events at row/column -1, an oversized modifier parameter reports every modifier

Last updated: 2026-10-05
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed (bs36-agent-a)
Coordinator note: measured by the review agent only (Linux runs in podman, or a macOS window screenshot); the coordinator did not re-run it.
Regression Test: `rt_native_term_runtime::bug_971_a_malformed_mouse_report_reaches_the_program_unchanged`; five
`codegen::io::input::corpus` cases (run against the model, the emitted decoder and every backend's lowering)

Two console-input decoders turn malformed sequences into plausible-looking events
instead of treating them as "not a recognised report":

1. **SGR mouse** (`term::enableMouse(TRUE)`): `ESC [ < 0 ; 5 M` (only two fields) is
   delivered as `Down Left r-1 c4`; `ESC [ < 0 ; 0 ; 0 M` (SGR is 1-based; 0 is not a
   valid coordinate) as `Down Left r-1 c-1`. A program handing `row`/`column` "straight
   to `term::moveTo` or `term::drawText`" (as `mfb man term pollMouse` advises) gets a
   negative cell.
2. **Key decoder** (`io::readKey`): a modifier parameter past the clamp,
   `ESC [ 1 ; 999999999999999999999 A` or `ESC [ 1 ; 18446744073709551617 A`, is
   reported as `Up` with **shift, ctrl, alt and meta all TRUE** (the parameter is clamped
   to `PARAM_MAX` = 1 000 000 000, whose low bits are all set). An oversized *key*
   number (`ESC [ 99999999999999999999999 u`) is, by contrast, dropped.

The single correct behavior (proposed): a report missing a field, with a zero
coordinate, or with a parameter that overflowed its clamp is not a recognised report —
dropped (or passed through) rather than synthesized into an event.

References:

- `src/docs/spec/app/04_term-backend.md` "The mouse decoder and the read path":
  "Bytes that are not a recognised report reach the program unchanged"; coordinates
  are zero-based cells.
- `src/docs/spec/stdlib/22_io-input.md` "The decoder" (silent on overflow).


## Cause (coordinator, bug-staging-36)

- Rule: a report the decoder cannot read as a valid mouse or key report (a missing field, a zero coordinate, a parameter past its clamp) is treated exactly as any other unrecognised escape sequence is today. It never becomes a synthesized event. Coordinator decision on the doc's "dropped (or passed through)": whatever the decoder already does for an unrecognised sequence, so there is one rule.
- Where: `src/codegen/io/mouse/decode.rs:emit_parse_and_enqueue` (`emit_parse_decimal` never fails; an absent field becomes 0, then -1) and `src/codegen/io/input/decode.rs` (a clamped parameter goes through `emit_modifier_bits` as if valid).
- Fix: the parse reports failure (missing digits, value 0 where 1-based, overflow past the clamp), and both decoders route a failed parse to their existing unrecognised-sequence path.

## Failing Reproduction

Mouse: `/tmp/hardening/B17/mo1` (term::on, enableMouse, loop `readKey(30)` + drain
`pollMouse`, log, quit on `q`):

```
mfb build mo1
python3 /tmp/hardening/B17/pty_run.py mo1/build/p1.out 10 40 \
  '[["send","\u001b[?62;c"],["sleep",0.1],["send","\u001b[<0;0;0M"],["send","\u001b[<0;5M"],["send","q"]]'
```

- Observed: `mouse Down Left r-1 c-1 ...`, `mouse Down Left r-1 c4 ...`.
- Expected: no mouse events for either.

Keys: `/tmp/hardening/B17/k1` (term::on, readKey loop) with the terminal answering the
kitty probe:

```
python3 /tmp/hardening/B17/pty_run.py k1/build/p1.out 10 40 \
  '[["send","\u001b[?0u\u001b[?62;c"],["sleep",0.1],["send","\u001b[1;999999999999999999999A"],["send","\u001b[113u"]]'
```

- Observed: `Up||Press|sTRUEcTRUEaTRUEmTRUE`.
- Expected: dropped, or `Up` with no modifiers — not every modifier.

Contrast (correct): `ESC [ < 0 ; 5 ; 3 M` → `Down Left r2 c4`; `ESC [ 1 ; 5 : 1 C` →
`Right` with ctrl; `ESC [ 1 ; 65 A` → `Up`, no modifiers (caps-lock bit ignored).

## Root Cause

- `src/codegen/io/mouse/decode.rs:emit_parse_and_enqueue` parses three decimals with
  `emit_parse_decimal`, which never fails: an absent field yields 0, then
  `subtract_immediate(x, x, 1)` makes it -1. No field-count or `>= 1` check.
- `src/codegen/io/input/decode.rs`: parameters clamp at `PARAM_MAX`; the clamped
  modifier then goes through `emit_modifier_bits` as if valid.

## Goal

- Malformed mouse reports and overflowed parameters produce no event.

## Blast Radius

- App backends inject well-formed reports (their own encoder), so only console input
  (a terminal, a pipe, `MFB_MOUSE_INJECT`) can reach these paths.


## Resolution (bs36-agent-a, 2026-11-07)

- One clamp per parameter kind, shared: `CSI_PARAM_MAX` (1 000 000 000) and `SS3_PARAM_MAX` (1 000 000) now live in
  `src/codegen/io/input/mod.rs`; the key decoder, its Rust model and the SGR mouse decoder all read them. A
  parameter past its clamp is unreadable, which is what makes the sequence unrecognised.
- Key decoder (`src/codegen/io/input/decode/csi.rs`, and the model `src/codegen/io/input/model.rs`, which is the
  specification the emitted code is tested against): `emit_parse_params` sets `Params::overflow` (still holding the
  accumulator at the clamp so it cannot wrap) and `emit_csi` takes the CSI's existing skip exit with it, the same
  `Skip(consumed)` an unknown final gets. SS3: an overflowed modifier skips the key lookups and takes the existing
  unrecognised-final path (`Skip` for a final in `0x40..=0x7E`, Alt+O otherwise). The model's `decimal` answers
  `None` past the clamp; `parse_params` answers `None` for the whole.
- SGR mouse decoder (`src/codegen/io/mouse/decode.rs`): `emit_parse_decimal` fails a field with no digit, one past
  `CSI_PARAM_MAX` (checked after every digit, so the multiply cannot wrap), a first/second field with no `;`
  after it, or a third field with anything after it; `emit_parse_and_enqueue` fails a `0` coordinate. A failure
  branches to the decoder's existing `flush` path, so the bytes reach the program unchanged, exactly as `ESC [ Z`
  does — nothing is enqueued.
- RED (main c0ef47f596): the mouse probe `/tmp/bs36a/m1` (the test's program and input) printed `CHARS:abbbbbbc`
  and seven events including `Down Left -1,4`, `Down Left -1,-1` and `Down Left 0,1000000000`; fixed: the malformed
  bytes in `CHARS:` and the one well-formed event `Down Left 2,4`. Key decoder: the new corpus cases failed on the
  emitted decoder before the emitted change (`CSI modifier past the clamp is dropped: got [Token(... key: Up ...
  mods: 15 ...)]`) and pass now, against the model, the emitted decoder, the random model/emitted agreement test and
  every backend's lowering.
- Spec `app term-backend` (the mouse decoder paragraph) and `stdlib io-input` (the decoder) updated.

### Expected golden moves (coordinator)

The emitted `_mfb_rt_input_decode` grows by the overflow checks (+10 instructions on macos-aarch64); nothing else
moves in the fixtures checked (`test-accept` over app-mouse-surface, app-window-surface, macos-app-mode-term: pass):

- `tests/syntax/app/macos-app-mode-io/golden/macos_app_mode_io.macos-aarch64.app.ncode` — only `_mfb_rt_input_decode`
  differs (3004 → 3014 instructions); its `windows-x86_64.app.ncodesum` likely moves for the same reason (not
  checked on this host).
- `tests/byte-identity/io/golden/io_codegen_cover_rt.{linux-aarch64,linux-riscv64,linux-x86_64,macos-aarch64,windows-x86_64}.ncodesum`
  (`scripts/artifact-gate.sh target/release/mfb io`: 5 diffs); `term`'s artifact gate passes.
