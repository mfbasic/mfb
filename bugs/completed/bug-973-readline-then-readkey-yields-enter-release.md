# bug-973: in an `--app` window, `io::readKey` right after `io::readLine`/`io::input` (or a canvas `readLine`) first returns the Return key's `Release`, a release whose press was never reported

Last updated: 2026-11-07
Effort: small (<1h)
Severity: LOW
Class: Other (UNCLEAR — needs owner decision)

Status: Fixed
Regression Test: `src/codegen/io/input/reader_tests.rs` (`read_key_skips_the_release_of_a_press_a_line_read_consumed`,
`read_key_skips_a_release_whose_press_never_arrived`, `read_key_delivers_the_release_of_a_press_it_returned`)

**Owner decision (2026-10-05):** suppress it. Every app backend tracks pressed keys (as GTK already does with
`_mfb_gtkapp_keys_held`) and drops a key Release whose Press was consumed by a line read
(`io::readLine` / `io::input`) or was never delivered as a key event. The first `readKey` after
a line read returns the next real key event. Fixture: Return-down, Return-up, `a` after a
`readLine`. The first `readKey` is `a` Press.

`io::readLine` commits on the Return key-*down* (line mode). The program then calls
`io::readKey`, which switches the input mode to raw; the Return key-*up* arrives after
that, and the transcript's `keyUp:` "reports the release in raw mode only" — so it is
written to the pipe and becomes the first key event: `Enter`, `Release`. On the canvas
view releases are always reported, so the same happens there after a `readLine`.
With real typing, key-up follows key-down by ~100 ms, so a program that reads a line
and then waits for a key practically always sees this unpaired release first.

The behavior matches the spec text literally (release reported in raw mode), but the
event is spurious from the program's point of view (no matching Press was ever
delivered). Owner decision: suppress releases for keys whose press was consumed by a
line read (e.g. track pressed keys as GTK already does with `_mfb_gtkapp_keys_held`),
or document it.

References:

- `src/docs/spec/app/03_console-io.md` "Key events in the kitty form" and "Mode
  toggles".



**Coordinator decision (2026-11-07, from the owner's rule "all runtime logic should be the same on all targets"):** the Release-suppression rule lives in the shared reader in the worker, which is the one place that knows whether a Press was delivered to the program or consumed by a line read. It applies to every backend, the console included. A per-backend key set cannot satisfy the owner's 2026-10-05 rule (bs36-agent-b: the canvas line read consumes the Enter Press as a key event).

## Cause (coordinator, bug-staging-36)

- Rule (owner decision above): a key Release is delivered only when its Press was delivered as a key event. Every app backend tracks pressed keys, as GTK already does with `_mfb_gtkapp_keys_held`, and drops a Release whose Press a line read consumed or that was never delivered.
- Where: `src/target/macos_aarch64/app/keys.rs:emit_key_up_helper` checks only the current input mode; check the Windows backend the same way.
- Fix: one pressed-key set per backend, fed where a Press is delivered as an event, and the key-up path tests it. The doc's fixture: Return-down, Return-up, `a` after a `readLine`; the first `readKey` is `a` Press. Verify on macOS and Windows (box 206).

## Failing Reproduction

`/tmp/hardening/B17/ki` (input, readLine, 6× readKey, input) driven with posted key
events (`/tmp/hardening/B17/keypost`, CGEventPostToPid):

```
mfb build --app ki; ki/build/p1.app/Contents/MacOS/p1 & P=$!; sleep 1.5
./keypost $P t:abcX k:51 t:d k:36 s:200 t:line2 k:36 s:200 k:12 k:123 k:0:m
cat ki.log
```

- Observed: `input=[abcd]`, `readLine=[line2]`, then `key Enter|\n|Release|...`, then
  `q` Press, `q` Release, `Left` Press/Release, Cmd-`a` Press.
- Canvas (`/tmp/hardening/B17/ck`, `setMode(Canvas)`, readLine, readKey; posted
  `hi`, Return, `a`): `readLine len=2 bytes=6869`, then `key Enter|\n|Release`.
- Expected (proposed): first `readKey` is `q` (resp. `a`) Press.

## Root Cause

`src/target/macos_aarch64/app/keys.rs:emit_key_up_helper` checks only the current
input mode, not whether the key's press was delivered as a raw event.

## Blast Radius

- GTK: line-mode `key-released` "only marks the key up" (spec), so a press consumed in
  line mode should not produce a raw release — not measured.

## Resolution (2026-11-07)

The rule lives in the shared reader (coordinator decision above), so it holds on every
backend and the console with no surface change:

- `src/codegen/io/input/held.rs:emit_held_key_filter`, run by `readKey` on every token: a
  Press it returns records its key in a 16-word held set in the thread's input region
  (`INPUT_STATE_HELD_OFFSET`); a Release whose key is held is returned and clears it; any
  other Release is consumed and skipped. A key is named by its `KeyName`, or a Unicode key by
  its kitty key number.
- The decoder now records that number: `TOKEN_CODE` (token record 192 -> 200 bytes;
  `TOKEN_GRAPHEME_LEN`/`TOKEN_GRAPHEME` move to 64/72), set from a kitty `CSI … u` for a
  Unicode key, 0 otherwise. The grapheme cannot name the key: Shift held at the press and let
  go before the release gives `A` then `a`. The Rust model (`model.rs`) and the corpus carry
  the same field; the model-vs-emitted tests compare it.
- Region layout: held set at 232, buffered bytes at 360 (were at 224).

Verification:

- `cargo test --release --bin mfb -- codegen::io::input read_key_`: the three new reader tests
  fail with the filter compiled out (`#[cfg(any())]` on the call; "3 failed") and pass with
  it; the whole `codegen::io::input` set (decoder corpus, model vs emitted, readers) passes:
  33 passed.
- macOS (this Mac, `/tmp/bs36b-tools/keypost` posting `h i Return-down Return-up a q` with
  CGEventPostToPid; probe `readLine` then 3x `readKey`), console and canvas modes:
  main `readLine=[hi]`, `Enter Release`, `a Press`, `a Release`; fixed `readLine=[hi]`,
  `a Press`, `a Release`, `q Press`.
- Windows (box 206, `/it` task, PowerShell `SendKeys` "hi{ENTER}", "a", "q"), console and
  canvas modes: the same before/after as macOS.
- Console under a pty (`/tmp/bs36b-tools/pty973.py`: `hi\r`, then a stray
  `ESC[13;1:3u`, then `a`, `q`): main `Enter Release` first; fixed `a`, `q`.
- `test-fast` with every app/term/io binary (`cli_app_canvas_mode`, `cli_app_term_inactive_gate`,
  `cli_linux_app_mode`, `cli_macos_app_io_input_imports`, `cli_macos_app_term_draw_text`,
  `cli_win_app_term_fidelity`, `app_close_request`, `app_windows_window_size`, `app_special_keys`,
  `codegen_term_app_cursor`, `codegen_term_color_record_offsets`, `app_term_grid_clip`,
  `app_term_present_only_on_sync`, `rt_term_*`, `rt_io_key_readers`, `rt_native_term_runtime`,
  `rt_global_init_reads_stdin`, `rt_io_set_buffered_drain_failure`, `rt_gtk_term_utf8_grid`): all
  green; `--artifact term` clean; `--artifact io` diffs as expected (below).

Tests corrected (only the disproved lines; the owner rule is the proof):
`tests/runtime/rt_io_key_readers.rs` (bug-699 Phases 4/5, `7e554824c3`, `c724dab582`).
`read_key_decodes_every_encoding_on_a_pipe` decoded a kitty Left Release with no Left Press
before it; the input now presses Left first (`ESC[1;1:1D`) and the expectation gains
`Left Press`, so the release form is still decoded and reported.
`read_line_under_term_on_reads_the_line_in_the_terminals_ordinary_encoding` sent a lone
release after the line, which is now skipped; it sends `a`'s press and expects `<Unicode Press>`.
What both protect (the encodings decode; the flags are pushed again after the line) is
unchanged.

Spec: `stdlib/22_io-input.md` (region layout, the token's key number, the release rule, the
readers table), `app/03_console-io.md`. Man: `io::readKey` (`event`: a Release comes only
after its Press was returned).

Goldens expected to move (not regenerated): every native artifact of a program that reserves
the input buffer (the region layout, the decoder's token record, `readKey`'s body):
`tests/byte-identity/io/golden/io_codegen_cover_rt.{linux-aarch64,linux-riscv64,linux-x86_64,macos-aarch64,windows-x86_64}.ncode`
(`scripts/artifact-gate.sh <mfb> io`: 5 diffs; `thread` and `term`: 0 diffs);
`tests/syntax/app/app-mouse-surface` and `tests/syntax/app/macos-app-mode-io` native goldens
(already moving for bug-1332).

Deleted: nothing (the GTK `_mfb_gtkapp_keys_held` table stays: it is the repeat detector).

