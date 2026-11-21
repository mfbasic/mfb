# bug-1780: a run-time error raised inside a generic builtin helper (`collections::findIndex`, `findLastIndex`, …) reports `Location: src/main.mfb:<helper line>` — a line the user's file does not have

> **Cause (coordinator, phase 41).** Root cause is in the doc's own 'Root Cause' section: `src/monomorph/lower/mod.rs:into_project` re-hosts a source-generic builtin helper into the user's first file (`user_files`, the bug-911 comment) so its `ErrorLoc` filename is the user's file while its line/column are the helper body's; `instantiate.rs:lower_function` keeps the compile-time attribution right. Fix: keep the helper's own origin file (`builtins/collections.mfb`) for the run-time location, the shape non-generic helpers already have.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (wrong `Error.source.filename` / uncaught-report `Location`)

Status: Fixed (bug-staging-60, agent B)
Regression Test: tests/rt-behavior/errors/generic-builtin-helper-error-location-rt

Found by: bug hunt 2026-11-11 (O)

When a *source-generic* builtin member (`FUNC __collections_findIndex OF T(...)`, written in
MFBASIC under `src/codegen/builtins/collections/*.rs`) raises at run time, the uncaught-error
report (and `e.source.filename` under `TRAP`) names the **user's first source file** with the
**helper body's** line and column: a 7-line `src/main.mfb` is reported as the raise site
`src/main.mfb:197:8`. A non-generic builtin helper raising the same way names its own injected
file (`builtins/encoding.mfb:802:10` for `encoding::punycodeDecode`), and a user-written
template function names its own file and line correctly. Only the toolchain's generic helpers
are mislocated.

**The single correct behavior a fix produces:** the report names the file the helper body was
written in — `builtins/collections.mfb:<line>:<col>`, the same shape the non-generic helpers
already use — never a user file with a line it does not contain.

References:

- `mfb spec language error-model` §8.7: "`Location` is the original source file, line and
  column; propagation preserves that origin." §8.5a: `ErrorLoc.filename`.
- `mfb man collections findLastIndex` — "ErrNotFound (77050004) rather than returning a
  sentinel index" (so the raise is expected; only its location is wrong).
- Sibling: bug-1588 (a global initializer's error names the first bindings file) — a
  different mechanism (`order_builtin_bindings_first`), same symptom family.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64), project
from `mfb init`:

```
IMPORT io
IMPORT collections

FUNC main() AS Nothing
  LET xs = [1, 2, 3]
  io::print(toString(collections::findLastIndex(xs, LAMBDA(x AS Integer) -> (x < 0))))
END FUNC
```

- Observed (`wc -l src/main.mfb` → 7):
  ```
  Thread:   0x00000000
  Error:    7-705-0004
  Message:  Requested item, key, file, or resource was not found.
  Location: src/main.mfb:197:8
  ```
- Expected: `Location: builtins/collections.mfb:<line>:<col>` (the `FAIL` inside
  `__collections_findLastIndex`), the shape the non-generic helpers use.

Contrast cases (same build):

| Raise site | Observed `Location` | Verdict |
| --- | --- | --- |
| `collections::findIndex(xs, LAMBDA(x AS Integer) -> (x < 0))` (generic helper, miss) | `src/main.mfb:179:8` in an 18-line file | wrong ✗ |
| `encoding::punycodeDecode(strings::repeat("é", 40000))` (non-generic helper) | `builtins/encoding.mfb:802:10` | correct ✓ |
| user template `FUNC pick OF T(xs AS List OF T) AS T` that `FAIL`s on line 8 | `src/main.mfb:8:8` | correct ✓ |

## Root Cause

`src/monomorph/lower/mod.rs:into_project` (the bug-911 comment above `user_files`): "A template
the toolchain declares (a built-in package's injected source, the prelude) has no user file: its
instantiations go into the first file, as they always have". `host(...)` only maps *user* files
(`!file.internal`), so every instantiation of an internal template lands in `files[0]`, and the
later stages keyed on a function's file — including `IrFunction::file`, which is the runtime
`ErrorLoc` filename — see `src/main.mfb`, while the raise's line/column are the helper body's own.
`src/monomorph/lower/instantiate.rs:lower_function` keeps the *compile-time* attribution right
(`function_files`, `internal_origin`), but that does not reach the runtime location. The
non-generic helpers are immune because they are never re-hosted: they stay in their injected
`builtins/<pkg>.mfb` file.

## Goal

- An error raised inside any `OF T` builtin helper reports `builtins/<pkg>.mfb:<line>:<col>` in
  the uncaught report and in `e.source.filename` / `e.source.line`.
- The report never names a user file with a line beyond that file's length.

### Non-goals (must NOT change)

- Where the instantiation is *emitted* for scoping/visibility (bug-911's placement rules), the
  compile-time diagnostic attribution (bug-107), `HirFunction::instantiated_at`.
- User-template error locations (already correct).

## Blast Radius

`grep -rln 'source-generic' src/codegen/builtins` — every source-generic member is affected:
`collections::{findIndex, findLastIndex, drop, take, chunks, window, flatten, groupBy, toSet,
distinct, isDisjoint, isSubset, isSuperset, union, intersection, difference,
symmetricDifference, partition, sort, sortBy, zip, merge, mapValues, any, all}` and
`canvas::systemFonts` — any `FAIL` inside them (e.g. `chunks(xs, 0)`, `window(xs, 0)`) is
mislocated the same way.

## Fix Design

Carry the template's declaring file into the instantiation's runtime location: either host
internal-template instantiations in the template's own injected file (make `host` map internal
files too, with the first-file fallback only for the prelude), or stamp the instantiation's
`IrFunction::file` from `function_files[concrete_name]` (which `instantiate.rs` already records
as `template_file`) instead of from the hosting file. Rejected: rewriting the line numbers to a
user line — the raise is not in the user's file.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the rt-behavior fixture above; assert the `Location` file is `builtins/collections.mfb`.

Acceptance: fixture fails with `src/main.mfb:197:8`.
Commit: —

### Phase 2 — the fix

- [ ] Give internal-template instantiations their declaring file as `IrFunction::file`.

Acceptance: fixture passes; `tests/syntax/**` goldens that print instantiation placement are
unchanged.
Commit: —

### Phase 3 — validation

- [ ] `scripts/test-accept.sh` for the errors/collections areas; the spec `error-model` needs no
      text change (the contract already says "original source file").

Commit: —

## Validation Plan

- Regression test: the fixture above.
- Runtime proof: the repro's report names `builtins/collections.mfb`.
- Doc sync: none expected.

## Summary

Risk is in `into_project`'s hosting rule: changing where internal instantiations are hosted touches
import/visibility resolution (bug-911), so prefer stamping only the runtime file. Nothing in
user-template handling moves.

## Fix (bug-staging-60, agent B)

The hosting rule stays (bug-911's placement is untouched); only the function's own file changes.
`instantiate.rs:lower_function` already knew the template's declaring file (`function_files`); it now
records it on the instantiation (`HirFunction::origin_file`, set exactly when `internal_origin` is),
and `ir/lower/decls.rs:lower_function` lowers such a function with `context.current_file` set to it, so
`IrFunction::file`, the `ErrorLoc` of every `FAIL`/raise in the body, and the lambdas the body
makes all name `builtins/collections.mfb`, restoring the hosting file after. This is the file stamp
a non-generic injected helper already has, so verify/package homing (`home_declarations`,
`injected_source_package`) already know it.

Measured: the repro prints `Location: builtins/collections.mfb:197:8`; a source package using
`sortBy`/`zip`/`chunks`/`findIndex`, built into an app (probe in /tmp, not committed), builds, runs
and reports `builtins/collections.mfb` (before: `src/lib.mfb`). Regression test: the fixture above
(`findLastIndex`, `findIndex`, `chunks` name `builtins/collections.mfb`; a user template still names
`src/main.mfb`).

Existing goldens that move (measured: `scripts/test-accept.sh` over `*generic*`, `*template*`,
`func_collection_*`, `func_collections_*`, `collection-*`, the fixture names `test-fast`'s `replay_shard_*`
failures list, and `bug642*`, `bug911*`, `bug107*`): the `fail` ops' `ErrorLoc` filename in these `.ir`
goldens, `src/main.mfb` -> `builtins/collections.mfb`: byte-identity/collections/collections_codegen_cover_rt;
rt-behavior/collections/{collections-artifact-coverage-rt, generic-hof-template-record-element-rt,
bug752-res-element-callbacks-rt, chunks-string-native-rt, collection-accelerator-declines-rt,
empty-literal-seeded-by-declared-type-rt, findlast-native-rt, negative-index-rule-rt,
window-string-native-rt}; rt-behavior/resources/bug643-collection-helpers-keep-caller-handles-rt;
rt-error/collections/{func_collection_findLastIndex_not_found, func_collection_findLastIndex_out_of_range}
(`.ir`), and rt-error/collections/func_collection_findLastIndex_not_found `build.log`:
`Location: src/main.mfb:183:10` -> `Location: builtins/collections.mfb:183:10` (the golden pinned the
bug). Native goldens (`.ncode`/`.nir` filename strings) of every fixture instantiating a
source-generic helper whose body can fail are expected to move the same way and were NOT swept
(coordinator proves and regenerates).
