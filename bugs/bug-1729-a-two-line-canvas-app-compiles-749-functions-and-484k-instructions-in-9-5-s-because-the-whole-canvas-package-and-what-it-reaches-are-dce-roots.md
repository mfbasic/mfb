> **Cause (coordinator, phase 50).** `optimizer/opt1/callgraph.rs:roots` adds every `#canvas_*` function the program carries, because the backends reach some by symbol and gate their emission on which `canvas` calls the module makes, so the whole package and its reach (PNG, inflate, glyph cache) is compiled. Rule: bug-1728's (a by-symbol entry is a root only when emitted code branches to it). Fix: whoever emits a by-symbol reference declares it, one registry function gathers them as roots, and any gate that assumed the whole package checks the symbol; relocation validation keeps a miss loud.

# bug-1729: a two-line canvas app (`app::setMode(Canvas)`, `canvas::present([])`) compiles 749 functions / 483,836 instructions in 9.5 s and 465 MB — the whole `canvas` package and everything it reaches (PNG decoder, DEFLATE inflater, colour tables, glyph cache) is a DCE root

Last updated: 2026-11-11
Effort: large (3h–1d)
Severity: MED
Class: Other (compile-time performance and executable size)

Status: Open — partly fixed in bug-staging-69 (the root rule); the size Goal is NOT met (see Resolution). Remaining: the renderer reaches every item kind through `__canvas_drawGeometry` (needs the renderer split under Open Decisions), and the colour / `compress` tables are global initializers (bug-1728's owner decision)
Regression Test: tests/codegen/codegen_canvas_by_symbol_roots.rs

Found by: bug hunt 2026-11-11 (d6)

`optimizer::opt1::callgraph` keeps "every function of the `canvas` package … the program
carries" as a root, by design: the graphics thread enters `#canvas_renderLoop` by symbol
and the hand-written app backends consume other `#canvas_*` functions by symbol and gate
their own emission on which `canvas` calls the module makes, and "a canvas program left
with part of it … fails to build on every app backend". The consequence is that the
smallest possible canvas program — set the mode, present an empty scene — lowers 483
user-level functions (749 NIR functions before DCE; DCE removes 267 from the *other*
packages) and 483,836 machine instructions: `#canvas_sceneOffsets` 25,908,
`#canvas_drawGeometry` 19,786 + 19,726 (two variants), `#color_nameTable` 12,029,
`#compress_inflateCore` 9,100, `#canvas_paintHeader` ×3 ≈ 25,000, `#canvas_glyphEvict`
6,442, `#canvas_pngDecode`, … The build takes 9.45 s of CPU and 465 MB; every canvas
program, however small, pays it on every build, and bug-1907's canvas-demo numbers
(84 s) sit on top of this floor. A hello world that imports nothing builds in 0.03 s.

**The single correct behavior a fix produces:** the canvas root set is the functions the
*selected* backends enter by symbol (`render_loop_symbol`, the window-callback entries,
`signalRedraw`, …) — an explicit list the backends own — plus what those reach; a program
that never loads an image does not compile the PNG decoder or the inflater, and one that
never draws text does not compile the glyph cache, so the two-line app lowers a fraction
of the package and builds in ≈ 1 s.

References:

- `src/optimizer/opt1/callgraph.rs` module doc (the `canvas` root paragraph: "So the
  package stays whole; what it reaches is kept") and `roots`.
- `runtime::canvas::render_loop_symbol` (the one by-symbol entry the doc names).
- bugs/bug-1907-….md — canvas-demo 84 s / 2.7 GB, of which this bug is the fixed cost.
- bugs/bug-1728-….md — the sibling root problem for `crypto` / `color` (different root
  rule: `natively_called_helpers` and global initialisers).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64, loaded host
(`user` is the comparable number). `project.json` with `"mode": "app"`:

```
IMPORT app
IMPORT canvas

FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  canvas::present([])
END FUNC
```

`/usr/bin/time -l mfb build -vv .`:

```
HIR functions (concrete)   749
NIR functions              750
NIR statements            4478
machine instructions    483836
Interprocedural / global DCE (call-graph): 267
        9.45 user         0.22 sys
    464781312  maximum resident set size
```

Span tree (wall, loaded host): `codegen+link` 26,972 ms — `emitting native code`
22,670 ms, of which `lower_function` 14,869 ms over 483 items (`register allocation`
6,878 ms, `emit ops` 3,431 ms, `finalize frame` 2,355 ms), `merge packages` 1,481 ms,
`linking executable` 1,409 ms, `encoding image` 1,212 ms; `verify rules` 1,639 ms;
`resolve` 1,248 ms. Slowest functions: `#canvas_drawGeometry` 1,690 ms,
`#canvas_sceneOffsets` 811 ms, `#compress_inflateCore` 496 ms, `#canvas_geometryOf`
374 ms, `#canvas_glyphEvict` 267 ms, `#canvas_pngDecode` 209 ms.

- Observed: 9.45 s `user`, 465 MB, 483,836 instructions for a program whose own code is
  two statements; the PNG decoder, the DEFLATE inflater (`compress` is not even imported
  by the program) and the colour name table are compiled and linked.
- Expected: build time and size proportional to what the program and the selected
  backend can reach — the retained-scene publish path and the renderer for an empty
  scene; no image decoding, no glyph cache.

Contrast: `funcs_uncalled` (2,000 unused USER functions) → 49 instructions, 0.11 s: user
code and non-canvas packages are pruned correctly. `IMPORT compress` alone → 34
instructions (free), yet here `#compress_inflateCore` is kept through `canvas`.

## Root Cause

`callgraph.rs:roots` adds every `#canvas_*` function of the module as a root (and the
merged-package copies). The rationale is that the backends reference some canvas
functions by symbol and gate their emission on the presence of canvas calls, and that a
partial package was never tested. From the full set, `reachable_from` keeps everything
the package can reach: `canvas::loadImage` → `pngDecode` → `compress::inflateCore`;
text items → the glyph cache; colour names → `#color_nameTable`.

This is a documented conservative choice, not an oversight — the bug is that the
conservatism costs 9 s and half a megabyte on every canvas build, and the package has
grown (749 functions) past the point where "whole" is acceptable as a floor.

## Goal

- The two-line app lowers ≤ ~150 functions / ≤ ~100k instructions and builds in ≤ ~2 s
  `user` on an idle host.
- Every app-backend fixture (`tests/syntax/app/*`, `.app.ncodesum` goldens) still builds
  on every target; a canvas program that calls `getSize` but never `present` still builds
  (the failure mode the doc describes).

### Non-goals (must NOT change)

- The by-symbol entries themselves and their ABI.
- Non-app builds (no `canvas` → nothing changes).

## Blast Radius

- `callgraph.rs:roots` — fixed: replace "all `#canvas_*`" by an explicit per-backend
  list of by-symbol entries (owned next to the code that references them:
  `runtime::canvas::render_loop_symbol`, the macOS/GTK/Win32 callback entries, the Metal /
  Vulkan presenters, the `--debug` render profile), gathered through one registry
  function like `natively_called_helpers`.
- The backends' emission gates ("on which `canvas` calls the module makes") — audit each
  so a partially-retained package does not leave a dangling by-symbol reference; the
  existing `NativeCodePlan::validate` relocation check turns any miss into a build
  failure, not a miscompile.
- `#color_nameTable` via canvas — also covered by bug-1728's pure-global pruning.

## Fix Design

Enumerate the by-symbol canvas entries explicitly (each backend declares the symbols it
emits references to), make them the canvas roots, and let reachability prune the rest.
Build every app fixture on every backend (the remote matrix, `.ai/remote_systems.md`) to
prove no dangling symbol. Rejected: keeping the whole package (status quo); lazy
per-item-kind renderer compilation (bigger change — `drawGeometry` handles every
`DrawItem` variant in one function, so pruning by item kind would need the renderer
split first; note as follow-up).

## Phases

### Phase 1 — failing test + audit

- [x] `tests/codegen/codegen_canvas_by_symbol_roots.rs` (failed against main: `_mfb_ifn_canvas_5FpngDecode is compiled into a program that loads no image`).
- [x] Grep every backend for `#canvas_` / `canvas_` symbol references and list them with
      their gating condition.

Commit: —

### Phase 2 — the fix

- [x] Explicit canvas by-symbol root list; `roots` uses it.
- [x] Any backend gate that assumed the whole package is present is rewritten to check
      the symbol's presence.

Commit: —

### Phase 3 — validation

- [x] Every app-mode project builds on every app target; `examples/canvas-demo` builds.
- [ ] `scripts/artifact-gate.sh <mfb> all` and the golden regeneration (the coordinator's).

Commit: —

## Validation Plan

- Regression test: the budget test.
- Runtime proof: the two-line app opens a window and presents an empty scene; canvas-demo
  runs unchanged.
- Doc sync: `callgraph.rs` module doc; `planning/optimizations.md` DCE row.
- Landing gate: landing tier + app fixtures on all backends.
- Full tier: required before landing (cross-backend link risk).

## Open Decisions

- Whether `drawGeometry`'s per-item-kind renderer should be split so unused item kinds
  prune too — recommended as a follow-up plan, not this bug.

## Summary

The risk is entirely in the by-symbol audit across backends that cannot be tested on
CI; the relocation validator makes a miss loud. The payoff is ~9 s and ~0.5 MB off every
canvas build.

## Resolution

A by-symbol entry is a root only when the code that enters it is emitted, declared by whoever
emits the reference:

- **The render loop.** The one MFBASIC function emitted code enters by symbol is
  `#canvas_renderLoop`, from the graphics-thread trampoline. Its registry helper declares the
  trampoline's gate (`runtime::canvas::GRAPHICS_START_MEMBERS`, `canvas.startGraphics`) as
  `natively_called_by`, so `natively_called_helpers_for` (bug-1728) roots it. The "every
  `#canvas_*`" root in `callgraph.rs:roots` is gone.
- **The gates that had only seen a whole package**, each found by building narrow programs:
  `module_uses_canvas` was a list of the members that present; it is now "calls a `canvas::`
  runtime helper, or drops a value through one". The window hooks branch to
  `canvas::signalRedraw`; the plan now emits it and its imports (`APP_TOOLKIT_CALLS`). A drop of
  a `canvas::DrawItem` closes an image or a font through its record variants;
  `produced_resource_closes` now counts the resources a global or binding reaches through record
  fields. The error-message and empty-string gates were three lists of member names; they are now
  the canvas runtime, with the messages read from the member descriptors
  (`registry::package_declared_errors`).

Before the gate changes, narrow programs failed on every app target with, in turn,
`native code string literal '…' has no data object` (`setGroup`/`removeGroup` only),
`internal relocation target '_mfb_rt_canvas_canvas_destroyImage' is not defined`
(`tests/syntax/resources/loop-body-resource-reference-valid`) and `native code string literal
'Resource handle is already closed.' has no data object` (a program that only builds items).

### Measured (macOS aarch64, the two-line app, `mfb build -vv`; main vs fixed)

- machine instructions 471,464 → 372,783; call-graph DCE removals 267 → 416 of 750 NIR functions.
- `user` time 6.50–7.55 s → 6.31–6.44 s on a loaded machine (two runs each): no reliable gain.
- `-ncode` per target after: 400,910 (linux-aarch64) to 449,710 (windows-x86_64) instructions;
  macOS aarch64 502,595 → 402,562.
- `canvas::pngDecode` and `compress::inflateCore` are no longer compiled.

**The Goal's ≤ ~150 functions / ≤ ~100k instructions / ≤ ~2 s is NOT met**, and a root change
cannot meet it. What remains is reached: the render loop reaches every item kind through
`__canvas_drawGeometry` (so the glyph cache too), and `#color_nameTable` / `#color_srgbTable`
and the `compress` tables are called by global initializers (bug-1728's remaining half). The
glyph cache needs the renderer split recorded under Open Decisions.

### Checks

- `codegen_canvas_by_symbol_roots` 2/2; `unused_import_is_free` 3/3; `rt_canvas_graphics_thread`
  23/23; `rt_canvas_group_ownership` 19/19; `rt_canvas_present_deep_copy` 9/9; `rt_canvas_pointer`
  2/2; the four `codegen_canvas_*` interpreter binaries 16/16.
- Every committed app-mode project (33) built on macos-aarch64, linux-aarch64, linux-x86_64 and
  windows-x86_64: 76 builds ok, the other 56 are 14 `-invalid` fixtures that main refuses too.
- `-nplan` of 1941 committed projects, main against fixed: no project gains a runtime symbol or
  import; only canvas projects lose some.
- Headless runs of four narrow programs print the same as main's, and a presented frame's
  `MFB_CANVAS_DUMP` is byte-identical.

### Tests changed

`optimizer::opt1::callgraph::tests::by_symbol_callees_are_roots` asserted the whole-package root
(written with call-graph DCE, 56df70bf83, and updated by bug-1728; it protects "a by-symbol callee
survives DCE"; nothing else depends on the canvas half). This bug is that the canvas half is wrong:
two statements compiled `canvas::pngDecode`. Only its canvas lines changed, and a second test pins
that the render loop is not a root without `canvas.startGraphics`.

### Goldens expected to move

`tests/syntax/app/app-mouse-surface/golden/`: `.macos-aarch64.app.nir`, `.macos-aarch64.app.nplan`
and the four `.app.ncodesum`. The program imports `canvas`, so the unreached half of the package is
gone: `-nir` functions 500 → 250 with none added or changed, 2 runtime helpers removed; `-nplan` 52
runtime symbols and 489 platform imports removed, none added or changed. No other committed native
golden belongs to a program that imports `canvas`.

## Follow-up (coordinator, phase 50): a compile-time regression in the root-rule change

`produced_resource_closes` (extended by this fix to walk globals and bindings) expanded every
declared type again for each binding, so N union-typed locals of an N-member union cost O(N^2):
`mfb build` of `codegen_union_variants_query_linear`'s locals shape took 1.73 s / 42.5 s of CPU at
N = 400 / 1,600 against 0.61 s / 6.0 s before. The walk now expands each (type, bare) once per
module: 0.60 s / 5.9 s. Found by that test in the full suite after landing.

