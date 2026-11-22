# bug-2380: `mfb test` on a `"mode": "app"` project whose code uses `canvas::` fails to link: `_mfb_macapp_canvas_blit is not defined` / `runtime helper requires _free import`

Last updated: 2026-11-22
Effort: medium (a console build has no `canvas` presentation runtime to link; either the console backend lowers `canvas::` calls to a trap, or the test driver is built another way)
Severity: MED
Class: Correctness (documented command unusable for every canvas app project)

Status: Open
Regression Test: (proposed) `tests/cli/cli_test_app_mode.rs` — a `"mode": "app"` project with `IMPORT canvas` and a function calling `canvas::present([])`, one passing `TCASE`, runs under `mfb test` and prints `Tests: 1  Pass: 1  Fail: 0`

Found by: bug-1947 fix (bug-staging-63), probing the real-world instances its doc names

bug-1947 made the `mfb test` driver always a console build (`src/cli/build/mod.rs:build_project`: `app_mode` is the
project's declared mode AND NOT a test build; the front end's `IMPORT app`/`IMPORT canvas` gate keeps the
declared mode). That fixes an app project that does not use `canvas::` (the 1947 repro, `app::setTitle`
reached from a case, `--coverage`). It does not fix a project whose program contains `canvas::` calls: the console
backend does not define the canvas presentation runtime, so the link fails.

## Failing Reproduction

mfb at HEAD of bs63-agent-a (after bug-1947), macOS aarch64. `mfb init cv`, add `"mode": "app"` to project.json,
`src/main.mfb`:

```
IMPORT io
IMPORT app
IMPORT canvas

FUNC draw() AS Nothing
  canvas::present([])
END FUNC

FUNC main() AS Nothing
  draw()
  io::print("x")
END FUNC

TESTING
  TGROUP "g"
    TCASE "c"
      expectInteger(1, 1)
    END TCASE
  END TGROUP
END TESTING
```

`mfb test cv` prints `error: native code internal relocation target '_mfb_macapp_canvas_blit' is not defined`, rc=1
(measured: `/tmp/bs63a/apptest`). The case does not call `draw`; the program containing it is enough.

Real projects (measured with `rsync -a --exclude build examples/<p>/ /tmp/x_<p>/ && cd /tmp/x_<p> && mfb test .`):

- `examples/dungeon`: `error: native code internal relocation target '_mfb_macapp_canvas_blit' is not defined`
- `examples/weather`, `examples/canvas-demo`: `error: runtime helper requires _free import`
- `examples/fractals` with a `TESTING` block appended: the `_mfb_macapp_canvas_blit` error.

`app::setTitle`/`app::setMode` code links and runs fine in the console driver (measured); only `canvas::` does not.

## Root Cause (guess, not yet traced)

A canvas call lowers to app-mode presentation helpers (`_mfb_macapp_canvas_*`) that only an app-mode build links; the
console build has no definition for them and no `ErrWrongMode` lowering for `canvas::` (the plan-62-E gate that
exists is the other direction: `term::` in an app build). Before bug-1947 the same projects failed earlier with
`Permission denied`.

## Goal

- `mfb test` on a canvas app project builds its driver and runs its cases, with a `canvas::` call that a case
  reaches failing as a trappable error (`ErrWrongMode`) rather than a link error.

### Non-goals (must NOT change)

- `mfb build` of an app project (the sealed bundle), and the console-build rejection of `IMPORT app`/`canvas`.

## Fix Design

Open: the console backend (all five native targets) needs an `ErrWrongMode` lowering for `canvas::` natives, which is a
new observable contract (a console binary containing canvas calls), or the driver must be an app-mode build run
without opening a window. Needs an owner decision before work starts.
