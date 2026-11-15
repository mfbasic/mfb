# bug-1802: `canvas::setGroup` does not take over an image that reaches it through a function's result — the caller's scope closes it and the group silently draws nothing

> **Cause (coordinator, phase 29).** Rule: spec §15 plan-116-J: a CONSUMING parameter consumes every resource reachable from its argument; `canvas::setGroup` takes the images its items draw.
> Place: `src/ir/verify/resources/mod.rs`, the consuming-parameter block: it moves `consumed_contained(op, locals, contains)` over `contains_closure`, and `contains` is built only from container constructions the verifier sees locally (list/record literals); a call result (`pic(img)`) gets no `contains` edge to its resource arguments.
> Fix: a call whose result type can hold a resource gets a `contains` edge from the result to each resource-bearing argument it was passed (what the callee could have placed in it), through the same `contains` table, so the consuming parameter finds and moves the image; no callee-name test. Confirm the existing rule in spec §15/§14.9 before coding; if the spec says a function result owns nothing it was passed, STOP and report (owner ruling). Moved image: the scope-drop close is removed and later use is flagged `TYPE_USE_AFTER_MOVE`.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (silent wrong output; resource ownership)

Status: Open — STOPPED in phase 29 (bug-staging-48, agent B): the spec says the opposite; owner ruling needed
Regression Test: (proposed) tests/canvas/rt_canvas_group_ownership.rs case `an_image_built_into_an_item_by_a_helper_is_the_groups` (SYNC + DUMP, 10×10 green square expected)
Found by: bug hunt 2026-11-11 (P)

`canvas::setGroup`'s `items` parameter is consuming (plan-116-J): every image and font
reachable from the argument becomes the group's, the caller's binding is moved
(`TYPE_USE_AFTER_MOVE` on a later use), and codegen drops the caller's scope-close. That
only works when the verifier can *see* the resource inside the argument. When the item is
built by a helper function — `canvas::setGroup("g", [pic(img)])` with
`FUNC pic(img AS canvas::Image) AS canvas::DrawItem` returning a `canvas::Picture` — the
verifier's `contains` relation does not link `img` to the call's result, so `img` is not
moved: the caller can keep using it (no diagnostic) and, worse, the caller's scope-drop
**closes** it. The installed group then draws nothing, silently. Building items through
small helper functions is the normal shape of a canvas program (the repository's own
`tests/canvas/rt_canvas_hit.rs` prelude does it), so this is easy to hit.

`mfb man canvas setGroup` (`items`): "An image or font named here becomes the group's to
close: it stays usable for as long as the group is installed, and you do not close it
yourself." **Correct behavior:** the group draws the image in both the helper and the inline
form; and naming `img` after the `setGroup` is either rejected (`TYPE_USE_AFTER_MOVE`) in
both forms or allowed in both — never "allowed, then the group goes blank".

References:

- `mfb man canvas setGroup`; `mfb man canvas types` (`canvas::Image`: "One call takes the
  handle instead of aliasing it")
- `.ai/canvas-threading.md` §13 "A group OWNS the images and fonts its items name (plan-116-J)"
  — names the loop-body false negative as deliberate, not this one.

## Failing Reproduction

mfb at HEAD 41f8ed5e24, macOS aarch64. Project `/tmp/bughunt/gfx/cases/g_installViaHelper`,
built `mfb build -app --debug .`, run
`MFB_HEADLESS=1 MFB_CANVAS_SYNC=1 MFB_CANVAS_DUMP=f.rgba ./build/g_installViaHelper.app/Contents/MacOS/g_installViaHelper`:

```
IMPORT app
IMPORT canvas
IMPORT color
IMPORT io
IMPORT collections
IMPORT vector

FUNC at(x AS Float, y AS Float) AS vector::Float2
  RETURN vector::Float2[x := x, y := y]
END FUNC

FUNC pic(img AS canvas::Image) AS canvas::DrawItem
  MUT r AS canvas::Rectangle
  r = WITH r { position := vector::Float2[x := 0.0, y := 0.0], size := canvas::Size[width := 10.0, height := 10.0], paint := canvas::fill(color::rgb(255, 255, 255)) }
  LET p AS canvas::DrawItem = canvas::Picture[id := "", shape := r, clip := canvas::PictureClip.ClipOnly, fit := canvas::PictureFit.Stretch, image := img]
  RETURN p
END FUNC

FUNC installViaHelper() AS Nothing
  LET px AS List OF Byte = [toByte(0), toByte(255), toByte(0), toByte(255)]
  RES img AS canvas::Image = canvas::createImage(1, 1, px)
  canvas::setGroup("g", [pic(img)])
END FUNC

FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  MUT items AS List OF canvas::DrawItem = []
  installViaHelper()
  MUT g AS canvas::Group
  g = WITH g { name := "g", position := at(0.0, 0.0) }
  items = collections::append(items, g)
  canvas::present(items)
  io::print("presented " & toString(len(items)))
END FUNC
```

Pixel census of the 900×640 dump (`collections.Counter` over RGBA quads):

- Observed: `[(b'\x00\x00\x00\xff', 576000)]` — all black, the group draws nothing.
- Expected: `[(b'\x00\x00\x00\xff', 575900), (b'\x00\xff\x00\xff', 100)]` — a 10×10 green square.

Contrast — `installDirect`, identical except the `Picture` is built inline in the same
function (`LET p AS canvas::DrawItem = canvas::Picture[… image := img]`, then
`canvas::setGroup("g", [p])`): the dump is exactly the expected census above. And in the
inline form, naming `img` after the `setGroup` is `2-203-0055 TYPE_USE_AFTER_MOVE`; in the
helper form (`/tmp/bughunt/gfx/cases/grp1`: `LET list = [pic(img)]`, `setGroup("g", list)`,
then `canvas::getSize(img)`, `canvas::removeGroup("g")`, `canvas::getBytes(img)`) it compiles
and runs, printing `after setGroup size=1.00` and `after remove bytes=4`.

## Root Cause

`src/ir/verify/resources/mod.rs` — the consuming-parameter block ("plan-116-J: a CONSUMING
PARAMETER consumes every resource reachable from its argument"): it moves
`consumed_contained(op, locals, contains)` closed over `contains_closure`. `contains` is
built from container constructions the verifier sees locally (list literals, record
literals); a call result (`pic(img)`) gets no `contains` edge to its resource arguments, so
nothing reachable is found and nothing is moved. The scope-drop close of `img` therefore
stays, and runs when `installViaHelper` returns; the group's `Picture` then names a closed
image and draws nothing (`mfb man canvas`: "closing an image a scene still draws makes that
item draw nothing").

## Goal

- A call whose result type can hold a resource (`DrawItem`, a record/list with `RES`
  fields) and that receives a resource argument is treated as possibly containing it
  (conservative `contains` edge from the result to each resource argument).
- The helper reproduction draws the green square; naming `img` after the consuming call is
  `TYPE_USE_AFTER_MOVE` in both forms.

### Non-goals (must NOT change)

- bug-852's rule: a consuming call inside a loop body is not carried round the back edge.
- `canvas::present` does not take ownership.

## Blast Radius

- Every consuming parameter (`pkg.add_consuming_parameter`): today only
  `canvas::setGroup` `items` (`src/codegen/builtins/canvas/func_set_group.rs`).
- `canvas::Font` in a `Text` built by a helper — same mechanism; guess, not run.

## Fix Design

Add conservative `contains` edges for call results in the resource verifier (result →
every resource-typed argument and every resource reachable from container arguments).
Risk: false positives where a helper merely *reads* the image (e.g. returns a `Size`) —
restrict the edge to result types that can structurally hold the argument's resource type.

## Validation Plan

- Regression test: proposed `rt_canvas_group_ownership` case (dump census) plus a
  `tests/syntax` case for `TYPE_USE_AFTER_MOVE` through a helper.
- Landing gate: `cargo test --test rt_canvas_group_ownership`, the resources syntax goldens.

## Summary

The ownership transfer is correct when visible and silently absent when the item is built
by a function — which is how most programs build items. The verifier needs the
conservative edge; the runtime side is already right.

## Phase 29 stop (agent B, 2026-11-15)

The Cause note said: confirm the rule in the spec first, and STOP if the spec says a
function result owns nothing it was passed. `mfb spec app canvas`, "A named group is the
exception", says (`src/docs/spec/app/06_canvas.md`):

> "Naming" is structural: … Any other call is opaque: a function's result is not assumed
> to hold its arguments, so `collections::filter(items, keep)` neither moves nor hands over
> what `items` named.

The code says the same in both twins (`ir/verify/link.rs:held_resources` doc: "An opaque
**call** does not … recording that it might would move bindings the program still owns";
`codegen/resource/cleanup/builder_resource_cleanup.rs:collect_consumed_locals` doc: a
deactivation for a local that merely fed a call "would leave a resource this scope still
owns unclosed — a leak"). `mfb spec language resource-management` §15 allows a returned
value to reach a caller-passed handle (which keeps its owner), but says nothing about a
consuming parameter treating a call result as holding its arguments. The fix therefore
changes a stated contract and needs the owner's ruling.

Measured, so the ruling has data:

- The repro shape reproduces with a `Font` in a `Text` built by a helper (`label(face) AS
  canvas::DrawItem`, then `canvas::setGroup("held", [label(face)])` in a function that
  returns): `glyphs=0` in the stats line, and naming `face` after the `setGroup` builds.
- A candidate fix exists (not committed): a call to a project FUNCTION (not a registry
  builtin, whose placements stay `builtin_placing_operand_indices`) whose declared result
  can reach a resource holds every argument, in both twins: `ir/verify/link.rs:collect_held`
  (`self.functions` + `contains_resource_or_thread`) and
  `codegen/resource/cleanup/builder_resource_cleanup.rs:collect_consumed_locals` (a
  `holds_arguments` predicate, `CodeBuilder::call_result_may_hold_arguments` =
  `self.functions` + `model_type_reaches_resource`), threaded through
  `codegen::resource_containment`. With it, two new cases in
  `tests/canvas/rt_canvas_group_ownership.rs` pass (`an_item_built_by_a_helper_is_the_groups`:
  glyphs > 0; `a_font_handed_over_through_a_helper_is_moved`: one `TYPE_USE_AFTER_MOVE`)
  and both fail without it (`cargo test --release --test rt_canvas_group_ownership --
  an_item_built_by_a_helper a_font_handed_over_through_a_helper`, with and without
  `MFB_TEST_EXE` set to the pre-fix binary). The patch is kept at
  `/tmp/bs48b-1802-stopped.patch` (applies to bs48-agent-b at the bug-1814 parent).
- Its cost, which is what the spec sentence protects: a helper that takes an image or font
  and returns a `DrawItem` that does NOT hold it makes `setGroup` move the caller's binding
  (a false `TYPE_USE_AFTER_MOVE` on a later use) and drop its scope close (a leak, since the
  group never names it). Restricting the edge to result types that can hold the argument's
  own resource type narrows this but does not remove it.

Owner question: may a project function's result be assumed to hold the resources its
arguments hold, for a consuming parameter only (and the canvas spec sentence change to
say so)? Or does the helper form stay unsupported, with a diagnostic instead?
