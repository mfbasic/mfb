# bug-1588: an error in a module-level initializer reports the first global binding's file, not its own (`src/main.mfb` for `src/other.mfb`; `builtins/json.mfb` under `mfb test`)

> **Cause (coordinator, phase 43).** `lower_global_initializer` (`src/target/shared/nir/lower.rs`) builds one synthetic `#mfb_init_globals_*` function and gives it the first binding's file; the error stamp takes `ErrorLoc.filename` from the function while line/column come from the raise site. Fix: carry each binding's own file into the stamp (one function per file, or a per-binding file on the raise location), not a special case for `main.mfb` or `builtins/json.mfb`.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (wrong `Error.source.filename` / uncaught-report `Location`)

Status: Fixed (bug-staging-62, agent A)
Regression Test: `tests/runtime/rt_global_initializer_error_location.rs` (`cargo test --release --test rt_global_initializer_error_location`): the two-file repro (`src/other.mfb:1:9`), the first-file case (`src/main.mfb:2:9`), and both under `mfb test` (no `builtins/` path)
Found by: bug hunt 2026-11-11 (E)

A failing top-level `LET` initializer in any file but the first one that holds a
global reports the *first* such file as its location. Under `mfb test` the
synthesized driver pulls in `json` (for the mismatch renderers), whose globals come
first, so every failing initializer of the program under test is reported as
`builtins/json.mfb:<line>:<col>` — a file the user does not have — with the user's
line and column.

**Correct behavior:** `Location:` (and `Error.source.filename`) name the file of the
binding whose initializer failed: `src/other.mfb:1:9`, also under `mfb test`.

References:

- `mfb spec language error-model` §8.5a: "Every raise site carries its own location, which becomes `Error.source`"; §8.7: "`Location` is the original source file, line and column".
- `mfb man errors` "Program entry points" (the report names the source location).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build`, macOS aarch64). Project from `mfb init`:

`src/main.mfb`:
```
IMPORT io
LET g = toInteger("5")
FUNC main() AS Nothing
  io::print("m")
END FUNC
```

`src/other.mfb`:
```
LET h = toInteger("q7")
FUNC helper() AS Integer
  RETURN h
END FUNC
```

- Observed (`mfb build`, run):
  ```
  Thread:   0x00000000
  Error:    7-705-0003
  Message:  Text parse or non-finite numeric representation conversion failed.
  Location: src/main.mfb:1:9
  ```
  exit 255. Line 1 col 9 is `toInteger` in `other.mfb`; `main.mfb:1` is `IMPORT io`.
- Expected: `Location: src/other.mfb:1:9`.

Under `mfb test` (same project plus a `TESTING` block with one passing case), the
same program prints `Location: builtins/json.mfb:1:9`; with the failing initializer
moved to `src/main.mfb` line 2 it prints `Location: builtins/json.mfb:2:9`, where a
plain `mfb build` correctly prints `src/main.mfb:2:9`.

## Root Cause

`src/target/shared/nir/lower.rs:lower_global_initializer` builds one synthetic
`#mfb_init_globals_*` function for every binding and gives it a single `file`: the
first binding's non-empty file (comment: "Using the first binding's file also makes
global-init error origins point at the source"). The error-stamping path takes
`ErrorLoc.filename` from the function's file, while line/column come from the
raise site, so every binding after the first file's is stamped with the wrong file.

## Goal

- Each initializer's raise sites carry their own binding's file, in builds and under `mfb test`.

### Non-goals (must NOT change)

- bug-05's guarantee that the initializer's filename is a defined string constant.

## Fix Design

Carry the file per `StoreGlobal` (the binding already has `binding.file`) and stamp
raise sites from it, e.g. by switching the builder's current file at each store,
instead of one function-wide file.

## Validation Plan

- Regression test: the two-file repro (`Location: src/other.mfb:1:9`) and the `mfb test` variant (no `builtins/` path).
- Doc sync: none expected.

## Fix (bug-staging-62)

The rule already existed: a node's `NirSourceLoc::file` names a file other than its function's (leaf
inlining stamps it, `error_filename` reads it). `lower_global_initializer` now lowers each binding's value
through `lower_binding_value`, which stamps every location-bearing node of a binding whose file differs
from the function's with that binding's own file. No new NIR field and no per-file function (the
initializer order spans files, so splitting would break it); `bug-05`'s guarantee (the function still carries
a real file, so its filename constant exists) is untouched. The RED test failed 3 of 4 (the first-file case
passed) before the fix and passes 4 of 4 after.

Existing goldens expected to move: none. Measured: no fixture with a native/NIR golden
(`find tests -name project.json` then `ls golden | grep -E 'ncode|nir|mir|nobj|nplan'`) has a global binding in
a second file (only `callgraph-dce-rt` and `indexed-access-forms` hold bindings with such goldens, each one
file); the `Location: builtins/` lines in `tests/rt-error/*/golden/build.log` are raises inside builtin
function bodies, not initializers. Spec: `language modules-and-packages`, `architecture native-ir`.
