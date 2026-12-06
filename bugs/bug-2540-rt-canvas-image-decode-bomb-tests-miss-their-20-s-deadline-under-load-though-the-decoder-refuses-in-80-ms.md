> **Cause (coordinator, phase 53).** Several tests (`rt_canvas_image_decode` decompression bombs, the `rt_canvas_font` glyph bomb, `rt_canvas_golden` huge angles) fail when a deadline in WALL seconds is spent on a fresh binary's first launch on a saturated machine; the decoder itself is 0.08 s. Rule: the deadline must measure the program's work, not the machine's load. Fix: one shared helper under `tests/common` (child CPU time, or a start-up handshake before the clock starts) used by every such test; do not raise a constant, and a genuinely slow decoder must still fail.

# bug-2540: two `rt_canvas_image_decode` decompression-bomb tests miss their 20 s deadline in a loaded full-suite run, though the decoder refuses the file in 80 ms

Last updated: 2026-12-05
Severity: LOW
Class: Test (wall-clock deadline measures process start-up on a loaded machine)

Status: Open
Regression Test: the tests themselves (`a_header_the_file_is_too_small_to_fill_is_refused_without_reading_the_pixels`, `an_ihdr_declaring_more_pixels_than_any_image_may_have_is_refused_before_allocating`; a third, `idat_accumulation_is_linear_in_the_chunk_count`, failed once under load 50)

Found by: the full suite after phases 48, 50 and 51 (coordinator).

`tests/canvas/rt_canvas_image_decode.rs:decode_bounded` builds an app, starts it and fails the test with
"still decoding after 20s — a decompression bomb the decoder did not refuse" when the child has not exited by then.

Measured (macOS aarch64, 2026-12-05):

- The two tests failed in the full suite on `e6525456de` (load average 39) and `0985b94e0a` (one-minute load 10 at the start, 25-40 during the run) and in phase 48; the first full run on `2d9740991c` passed them.
- Run alone with `--test-threads=1` on `0985b94e0a`: both pass, 9.4 s for the pair (`cargo test --test rt_canvas_image_decode -- --test-threads=1 a_header_the_file an_ihdr_declaring`).
- The program they run, built by the pre-phase-50 compiler and by the phase-50 compiler, refuses the 40,000 x 40,000 header in 0.02 s of CPU (0.08 s wall at load 49) both times; only the first launch of a freshly built binary was slow (1.7-2.0 s at load 49, both compilers).

So the deadline is not measuring the decoder: a freshly built binary's first launch plus a saturated machine can exceed 20 s, and the failure message then names a bomb.

Expected: the test fails when the decoder is slow (the bug-509 cases: seconds to minutes of work, gigabytes) and not when the process is slow to start. A deadline on the child's CPU time (or a start-up handshake before the clock starts) separates the two; do not just raise the constant.

## Update (phase 52 full suite, `be167850a2`)

The same shape failed in two more binaries in a run whose load stayed under 13: `rt_canvas_font::loading_and_measure::a_glyph_whose_bitmap_would_exceed_the_raster_cap_is_skipped` ("canvas_glyph_bomb: still running after 30s") and `rt_canvas_golden::huge_angles` (two tests, 20 s). All three pass alone at load 11 (9.1 s and 16.5 s for the binaries' filtered runs). Every wall-clock deadline test that builds and launches a canvas app inside a many-test binary is exposed; the fix should be one shared helper (a CPU-time or start-up-handshake deadline) used by all of them.

