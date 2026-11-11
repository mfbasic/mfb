# bug-1059: two GPU text tests in `rt_canvas_font` fail with main's compiler on the development Mac

Last updated: 2026-10-12
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Test (failing on main; cause not traced)

Status: Open
Regression Test: the two tests themselves

`cargo test --test rt_canvas_font` fails two of its 33 tests, the same two every run:
`a_transformed_text_run_reaches_the_gpu_and_matches_the_oracle` and
`text_on_the_gpu_matches_the_software_oracle`. The other 31 pass.

**Correct behavior:** both pass, as they did in the batch 20 gate.



**Owner decision (2026-11-07, morning):** do not test display sleep now. **Superseded the same day:** the owner allowed the test, and it was run (see *2026-11-07: display sleep does not reproduce it*). The bug stays open; the next failure's message settles the cause.

## Cause (coordinator, bug-staging-34)

- Cause not traced yet. Guesses only (display asleep, another session's canvas tests sharing the GPU); bug-1024 (completed) is the same two tests with unwritten tiles. The agent traces it first and reports the cause to the coordinator before fixing anything.
- Rule to restore: a GPU text test fails only when the GPU's output disagrees with the oracle. A machine state that cannot render or present must be detected and named in the failure (or the test must wait for it), never reported as a pixel mismatch, and never hidden by loosening the comparison.

## Failing Reproduction

Measured 2026-10-11 between 04:50 and 05:05 local time, macOS aarch64, with main's compiler
(`/tmp/main-dbg-target/release/mfb`, main at dcf790e9a) driving the test binary:

```
MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo test --test rt_canvas_font
```

Six runs, six times `test result: FAILED. 31 passed; 2 failed`. The batch 21 compiler gives the
same two failures (three runs, and the batch 21 gate, `/tmp/bs-bs21-cargo-test.log`). The messages:

```
the GPU's transformed glyph run disagrees with the oracle: 1134 of 576000 pixels differ (max
channel delta 255); first at (440, 146): got [0, 0, 0, 255], want [255, 255, 255, 255]

GPU text differs from the software oracle: Mismatch { differing_pixels: 4536, max_channel_delta:
220, first: Some((112, 264, [0, 0, 0, 255], [220, 40, 160, 255])), total_pixels: 576000 }
```

In both, the GPU frame is black where the oracle has text.

## What is known

- The same test target passed in the batch 20 gate about five hours earlier, on sources that
  differ from dcf790e9a only in bug documents, one spec line and a tools oracle
  (`/tmp/bs-bs20-cargo-test.log`, every step rc=0). So the compiler did not change between the
  pass and the failure; something about the machine did.
- Not traced. Guesses, none measured: the display was asleep (`pmset -g` shows `displaysleep 10`
  and the runs were unattended at night), or another session's canvas tests were using the GPU
  at the same time (a `cargo test --test rt_canvas_pointer --test rt_canvas_hit` from another
  worktree was running when the batch 21 gate started).
- If the cause is the environment, the tests should say so (skip with a reason, or fail with a
  message that names it) rather than report a pixel mismatch.

Found during batch 21.

## 2026-10-12: passed 5 of 5; see bug-1024

`cargo test --no-fail-fast --test rt_canvas_font gpu`, five runs at HEAD `555130a25`:
`2 passed` each, with the display awake (`ioreg -n IODisplayWrangler`:
`CurrentPowerState=4`) and load averages between 10 and 24. bug-1024 is the same two tests
failing with a different picture (unwritten `[0, 0, 0, 0]` tiles); take the two together.

## 2026-11-07: traced by bs34-agent-b (bug-staging-34); not reproduced, stays open

- **What the failing frames were.** The software frame of `GPU_TEXT` holds exactly **4,536** ink
  pixels (non-black, counted from a `MFB_CANVAS_DUMP` of the probe build, width 900), the failure's
  `differing_pixels`; the transformed test's 1,134 is the same for its one glyph. With the frame
  black (`[0, 0, 0, 255]`) wherever the oracle has ink, the failing GPU frames drew the background and
  **no glyph at all**: the whole text item was absent, not partly rasterised. (The test's own comment
  records the same 4,536 for the era when Metal's shader did not know the glyph kind.)
- **Not a missing font.** With `fixture.ttf` absent the program `TRAP`s out before `present` and
  writes no dump, so the test would fail at "canvas dump written", not with a pixel mismatch.
- **Not reproduced.** `cargo test --release --test rt_canvas_font -- text_on_the_gpu_matches_the_software_oracle
  a_transformed_text_run_reaches_the_gpu_and_matches_the_oracle`: 3 of 3 runs `2 passed`, at
  one-minute load averages 11.5, 69.9 and 31.7 (`uptime`). The probe app (`GPU_TEXT` built
  `--app --debug`): 5 sequential runs with `MFB_CANVAS_GPU=1 MFB_CANVAS_SYNC=1`, 0 differing pixels,
  `metalReady=TRUE gpuFrames=1 glyphs=1 profTexels=6084`.
- **Another process on the GPU: not the trigger as tested.** 12 instances of the probe app run at
  once: 12 of 12 dumps with 0 differing pixels.
- **Display sleep: untested.** It is the remaining guess (the 2026-10-11 runs were unattended at
  night with `displaysleep 10`), but testing it means sleeping the owner's display, which this pass
  did not do. `ioreg -n IODisplayWrangler` publishes no `CurrentPowerState` on this machine;
  `ioreg -r -d 1 -c IOMobileFramebufferAP` does (`[1,1,1,1,1]`, on, while these passed).
- **What changed.** Both tests' failure messages now end with the machine state
  (`rt_canvas_font.rs:gpu_machine_state`): the last frame's `metalReady`, `gpuFrames`, `glyphs`,
  `profTexels`, and the display's `CurrentPowerState` from `IODisplayWrangler` and
  `IOMobileFramebufferAP`, read with `ioreg` (nothing changed). No comparison was loosened and nothing
  is skipped. The next failure therefore says whether the glyph never reached the GPU
  (`glyphs=0`/`profTexels=0`) and whether the display was off.

## 2026-11-07: display sleep does not reproduce it

Owner-allowed run, main `bfa6f8a02`, main's compiler. `pmset displaysleepnow` at 10:38:18 HST; the power log
(`pmset -g log | grep "Display is turned"`) recorded `Display is turned off` then and no `on` until after the runs.
`cargo test --release --test rt_canvas_font -- text_on_the_gpu_matches_the_software_oracle
a_transformed_text_run_reaches_the_gpu_and_matches_the_oracle` with `MFB_TEST_EXE` set to main's `mfb`:
awake baseline `2 passed`, then three runs asleep (10:39:01, 10:39:21, 10:39:41), each `2 passed; 0 failed`.
A display that slept on its own (`displaysleep 10`, unattended overnight) was not tested.

The same run showed the phase-15 diagnostic could not see sleep: `IOMobileFramebufferAP` reported
`CurrentPowerState=1` on all five entries with the display off, and `IODisplayWrangler` publishes none. The
failure message now names the power log's last `Display is turned on|off` line instead
(`tests/canvas/rt_canvas_font.rs:gpu_machine_state`).
