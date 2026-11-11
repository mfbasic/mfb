# bug-1330: a resource bound with `LET` at the top level, or returned through a bare `AS <resource>`, is not refused

Last updated: 2026-11-07
Effort: medium (1h–2h)
Severity: LOW
Class: Missing diagnostic

Status: Fixed (bs36-agent-a)
Regression Test: `tests/syntax/resources/bug1330_resource_requires_res_positions_invalid` (acceptance) and
`ir::verify::tests::res_marker_positions` (3 new unit tests)

Found by bs35-agent-a while fixing bug-1031 (bug-staging-35). bug-1031 is the other direction of the same marker
rule (`RES` on a non-resource); this one is the missing marker on a resource.

`mfb spec language resource-management`: "A resource is bound with the **`RES`** keyword — the ownership axis — and
never with `LET`/`MUT`", and "A function returns a resource with an explicit `AS RES <Type>` return" (a bare
`List OF File` return "is rejected for the missing `RES` marker"). A local `LET f AS fs::File = mk()` is refused with
`TYPE_RESOURCE_REQUIRES_RES`. The same missing marker builds without a diagnostic on a top-level binding and on a
function's return type.


## Cause (coordinator, bug-staging-36)

- Rule: a binding or return whose type is a resource (or resource union) is written `RES`; a bare `AS <resource>` is `TYPE_RESOURCE_REQUIRES_RES` at every position, as a local binding already is (`mfb spec language resource-management`).
- Where: `src/ir/verify/resources/mod.rs` has the shared marker check (`check_res_marker`, from bug-1031) that emits both `TYPE_RESOURCE_REQUIRES_RES` and `TYPE_RES_REQUIRES_RESOURCE`; bug-1031 carried the `RES` marker into the IR (`IrBinding::resource`, `IrFunction::return_resource`) but the top-level binding and return positions only read it for the `RES`-on-data direction.
- Fix: those positions run the same shared check in both directions. Grep every committed fixture, example and builtin `.mfb` for a bare resource return or top-level `LET` first; each one the rule now refuses is a source bug to correct (cite the spec in the commit), never an exemption.

## Failing Reproduction

Measured 2026-11-07 with main's compiler (`/tmp/main-dbg-target/release/mfb`, main at bfa6f8a02, macOS aarch64),
`/tmp/main-dbg-target/release/mfb build .`:

```
IMPORT io
IMPORT fs
LET g AS fs::File = fs::openFile("/tmp/g933/data.txt")
FUNC mk() AS fs::File
  RETURN fs::openFile("/tmp/g933/data.txt")
END FUNC
FUNC main AS Integer
  LET f AS fs::File = mk()
  RETURN 0
END FUNC
```

- Observed: one diagnostic, `./src/main.mfb:8 error[2-203-0082 TYPE_RESOURCE_REQUIRES_RES]` (the local). Lines 3
  and 4 report nothing.
- Expected: `TYPE_RESOURCE_REQUIRES_RES` on lines 3 and 4 as well.

## What is known

- The IR keeps no `RES` marker for a top-level binding or a return: `IrBinding::type_` and `IrFunction::returns`
  are the bare type, so `src/ir/verify` cannot tell `AS RES fs::File` from `AS fs::File` there. bug-1031's fix
  carries the marker into the IR (`IrBinding::resource`, `IrFunction::return_resource`) for the `RES`-on-data half;
  this half needs the same marker read the other way.
- Blast radius not measured: committed fixtures or examples that return a resource through a bare `AS <resource>`
  start failing once this is refused; grep before fixing.


## Resolution (bs36-agent-a, 2026-11-07)

- `src/ir/verify/resources/mod.rs:check_res_marker` is now the one decision in BOTH directions: not marked and the
  type (with any `STATE` set aside) is a resource or resource union → `TYPE_RESOURCE_REQUIRES_RES`; marked and
  provably data → `TYPE_RES_REQUIRES_RESOURCE`. Each caller passes the wording for its position. The local binding
  (`ops.rs`) and the field/element slot (`res_axis_slot`) lose their own copies of the bare half (messages unchanged);
  the top-level binding, the FUNC return and the native `LINK` return gain it.
- The package path: a decoded `.mfp` does not carry `IrBinding::resource` / `IrFunction::return_resource`
  (bug-1031), so `false` there is not evidence of a missing `RES`. `check_declared_res_marker` asks the bare half
  for those two positions only on the source path (`TypeEnv::source_path`); the native `LINK` return's marker is
  encoded (`link_codec`) and is checked on both paths. `the_package_path_does_not_read_an_absent_marker_as_bare`
  pins it.
- RED: `/tmp/main-dbg-target/release/mfb build -ast -ir tests/syntax/resources/bug1330_resource_requires_res_positions_invalid`
  reports line 31 only; GREEN reports 14, 15, 18, 22, 31. The unit tests failed with the bare branch disabled
  (2 FAILED) and pass with it.
- Spec `language resource-management` (the `RES` marker paragraph and the return sentence), `language
  bindings-and-scope` and `mfb man variable` updated.

### Sources the rule now refuses (corrected; proof: `mfb spec language resource-management` "A function returns a resource with an explicit `AS RES <Type>` return")

Found by building all 1851 committed projects (`find tests examples packages repository benchmark -name
project.json`) with main's and this compiler and diffing the `TYPE_RESOURCE_REQUIRES_RES` lines, plus a grep of
inline test sources (`.rs`) for bare resource / resource-union returns. No top-level bare `LET` exists anywhere.

- builtin canvas source: `__canvas_loadFont`, `__canvas_loadFontBytes`, `__canvas_loadFontNamed`
  (`func_load_font.rs`), `__canvas_loadImage` (`func_load_image.rs`), `__canvas_loadSystemFont`
  (`func_system_fonts.rs`) → `AS RES canvas::Font/Image`. The marker reaches only the verifier and the AST dump;
  the canvas fixtures' `.ir`/`.nir`/`.nplan` goldens are unchanged (`test-accept` over `app-mouse-surface`,
  `canvas-append-unconsumed-valid`).
- `examples/canvas-demo/src/main.mfb` `loadFace`.
- fixtures: `tests/rt-behavior/native/native-declared-resource-union-rt` (`pick`),
  `tests/rt-behavior/resources/bug141_resource_union_return` (`openIt`), `tests/rt-behavior/threads/thread-drop-cleanup`
  (`makeThread`); `tests/codegen/lowering_programs/trap_union_state.mfb`, `bug-1081-module-level-list-of-res-reassigned.mfb`.
- inline test sources: `src/codegen/builtins/tests/produced_union_close.rs`, `resource_union_default.rs`,
  `src/codegen/resource/tests/resource_fixtures.rs`, `tests/runtime/rt_resource_union_box_owner.rs`,
  `rt_resource_union_reclaim.rs`, `rt_scope_drop_leaks/unbound_results_and_gets.rs` (`opener`, and the b593 probe's
  templated return).

Each was written before the bare half existed (git log -S: canvas plan-98-G/plan-147-B, the fixtures bug-141,
bug-851, the 2026-07 reorganisation, the test sources bug-1012/1028/593/429 and plan coverage commits); each
protects runtime behaviour of a resource return, which `AS RES` does not change (the marker reaches no lowering).

### Expected golden moves (coordinator)

The three edited fixtures' `.ast` gain `"returnResource": true, "returnState": null` on the corrected function and
nothing else (`build_replay::replay_shard_11`/`_16`/`_20` fail on exactly these):
`thread-drop-cleanup/golden/thread_drop_cleanup.ast`, `bug141_resource_union_return/golden/bug141_resource_union_return.ast`,
`native-declared-resource-union-rt/golden/native_declared_resource_union_rt.ast`. No existing diagnostics golden
gains the error (the corpus diff above found none outside the new fixture).
