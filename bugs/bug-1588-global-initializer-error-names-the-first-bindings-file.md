# bug-1588: an error in a module-level initializer reports the first global binding's file, not its own (`src/main.mfb` for `src/other.mfb`; `builtins/json.mfb` under `mfb test`)

> **Cause (coordinator, phase 43).** `lower_global_initializer` (`src/target/shared/nir/lower.rs`) builds one synthetic `#mfb_init_globals_*` function and gives it the first binding's file; the error stamp takes `ErrorLoc.filename` from the function while line/column come from the raise site. Fix: carry each binding's own file into the stamp (one function per file, or a per-binding file on the raise location), not a special case for `main.mfb` or `builtins/json.mfb`.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (wrong `Error.source.filename` / uncaught-report `Location`)

Status: Open
Regression Test: (proposed) tests/rt-behavior/errors/global-initializer-error-location-rt — two source files, the failing initializer in the second; and a `mfb test` variant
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
