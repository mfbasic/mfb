# bug-1153: `examples/browser/app` does not build: `astrings.AttrSpan` constructor "not visible from this file"

Last updated: 2026-11-01
Effort: small–medium (localize first)
Severity: MED
Class: Compiler (front end: visibility)

Status: Fixed (bug-staging-31, agent A1)
Regression Test: tests/runtime/rt_builtin_record_package_home.rs (both dependency forms; the refusal of a program's own `astrings::AttrSpan[…]`)

Found by plan-171-J's census (`tools/ncode-census/ncode-census.sh`), which builds every corpus
project: `examples/browser/app` fails on every target with the start compiler `c2c2cea1f`, so
the failure is not plan-171-J's. Repro (the census script's package order, by hand):

```
cp -r examples/browser/{dom,fetch,display,app} /tmp/br/   # then drop each build/
mfb build -q /tmp/br/dom
# copy dom.mfp into fetch/, display/, app/ packages/; build fetch and display;
# copy fetch.mfp and display.mfp into app/packages/
mfb build -q /tmp/br/app
error: TYPE_MEMBER_NOT_VISIBLE: Constructor `astrings.AttrSpan` is not visible from this file.
```

The host target fails the same way, so it is a front-end check, not codegen. No source file of
the browser example names `AttrSpan` (`grep -rn AttrSpan examples/browser` → nothing): the
constructor reaches the app through a package (`display` uses `astrings`), and the visibility
check (`src/ir/verify/values.rs`) treats it as the app's own reference.

**The correct behavior a fix produces:** `examples/browser/app` builds on every target, and a
program that names `astrings.AttrSpan` itself still gets the diagnostic.

References: `README.md` of `tools/ncode-census` ("All 57 projects build for the first three"
targets at `f5eb4b557`), `src/ir/verify/values.rs`, `src/codegen/builtins/astrings/`.


## Cause (coordinator, bug-staging-31)

- Regression from bug-848 (phase 10, reproduced by the coordinator with main's compiler at 9cbb59fec: dom -> fetch -> display build, app fails).
- Rule (bug-848's own): visibility is judged from where the ACCESSING code is declared, a (package, file) pair. A constructor inside the `display` package's code is `display`'s access, never the importing app's; a builtin package's EXPORTed type is constructible by any code that imports it.
- Where: the constructor-visibility check (`src/ir/verify/compat.rs`, "Constructor `{type}` is not visible from this file"; `TypeEnv::visible_from_here`): for the merged `display` function that constructs `astrings.AttrSpan`, the check reads the wrong declaring package/file (the app's), or the builtin type carries no package so it fails the comparison.
- Fix: the accessing function's own `package`/file (bug-848's `IrFunction::package`) and the builtin type's real visibility decide; no exemption by type or package name. Regression: a fixture with a package that constructs a builtin package's record, built by an importer; `examples/browser/app` builds; a program naming `astrings.AttrSpan` itself still gets the diagnostic if the type is not visible to it.


## Fix (bug-staging-31, agent A1)

**Root cause.** bug-848 homed every declaration of a merged package in that package
(`prefix_package_symbols` set `package = <id>.<name>` on all of them) and every declaration
of the project being built in `""`. A builtin package's injected source is compiled into
EVERY unit that imports it, so the program and `display` each carried a copy of the
`astrings` companion and of its non-`EXPORT` `astrings.AttrSpan`. `merge_package` collapses
the two type copies by name, first wins: the program's, homed `""`. `display`'s copy of the
span encoder (`#astrings_encodeAttr`, homed `<id>.display`) then failed `visible_from_here`
against a `PUBLIC` type homed `""`. The same identity let a program's OWN code construct
`astrings::AttrSpan[…]` (measured: main `9cbb59fec` builds it).

**Rule restored where it lives.** A builtin package's injected source is that builtin
package's code whichever unit carries the copy. `ir::package::home_declarations` homes
every function, binding and type of a unit in the unit, except a declaration whose file is
a builtin's injected source (`Registry::injected_source_package`: the registry stamps every
file it injects `builtins/<package>.mfb` or `builtins/<helper>.mfb`, and resolves the
helper to its owning package). Lowering (`lower_augmented_project`, unit `""`) and the merge
(`prefix_package_symbols`, unit `<id>.<name>`) both call it, so every copy of the companion
and the type it constructs share one home (`astrings`). The file is the coordinate that
survives the `.mfp` wire (the package identity does not), so no format change. No check's
outcome is special-cased; the visibility question is unchanged.

**Contract.** `mfb spec language types` §4 states it. A program's own
`astrings::AttrSpan[…]` is now `TYPE_MEMBER_NOT_VISIBLE` (the doc's stated behaviour).

**Verification.** RED with the staging compiler (`MFB_TEST_EXE=<staging mfb> cargo test
--release --test rt_builtin_record_package_home`: 2 failed, 1 passed); GREEN 3/3 with the
fix; `rt_package_field_visibility` 7/7; `examples/browser/app` builds through the census
order (dom -> fetch/display -> app) with the fixed compiler.

**Expected golden moves: none.** `IrFunction/IrBinding/IrType::package` is not in the IR
JSON dump (`src/ir/json.rs` has no `package` key) nor on the wire, and no corpus program
constructs a non-`EXPORT` builtin record (`grep -rln "AttrSpan\[\|MdState\[" tests examples
benchmark packages` -> only the new test).
