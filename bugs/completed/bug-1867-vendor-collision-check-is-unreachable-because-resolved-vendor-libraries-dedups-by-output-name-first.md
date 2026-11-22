# bug-1867: `NATIVE_LIBRARY_VENDOR_COLLISION` can never fire — `resolved_vendor_libraries` deduplicates by output filename before the collision check runs, so a project `a-b` vendoring `c.dylib` and a dependency `a` vendoring `b-c.dylib` both load whichever `a-b-c.dylib` was copied last

> **Cause (coordinator, phase 44).** `resolved_vendor_libraries` (`src/cli/build/native_libs.rs`) dedups by `dlopen_name` before `copy_vendor_libraries` checks for two different locators with one output name, so `NATIVE_LIBRARY_VENDOR_COLLISION` is unreachable; the dedup exists only to merge the two Linux libc flavours that resolve to one shared file. Fix: dedup only identical resolved locators (same hash), leaving different libraries with one output name to the existing collision check.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (silent wrong-library load; the guard rail the spec relies on is dead code)

Status: Fixed (bug-staging-63)
Regression Test: `tests/cli/cli_build_vendor_collision.rs` — `two_units_whose_vendor_outputs_share_a_name_are_refused` (project `a-b` vendoring `c.dylib`, source dependency `a` vendoring `b-c.dylib`: `NATIVE_LIBRARY_VENDOR_COLLISION`, no executable) and the control `the_same_two_libraries_under_a_unit_name_with_no_collision_still_build`; the existing `colliding_output_names_with_*` unit tests in `src/cli/build/tests/outputs.rs` still pass

Found by: bug hunt 2026-11-11 (c8)

A vendored native library is copied into the flat `build/vendor/` directory as
`<declaring-unit>-<source>`. Project names may contain `-` (`[A-Za-z0-9_][A-Za-z0-9_.-]*`,
`mfb spec tooling project-manifest`), and so may vendor filenames, so the prefix does not
make the output name unique: unit `a-b` with source `c.dylib` and unit `a` with source
`b-c.dylib` both copy to `a-b-c.dylib`. The spec acknowledges this residual case and says
`NATIVE_LIBRARY_VENDOR_COLLISION` "catches" it. It does not: the collision check in
`copy_vendor_libraries` compares entries of a list that was already deduplicated by that very
output name, so the second entry is gone before the check looks for it. The build succeeds,
one file overwrites the other, and both `LINK` blocks `dlopen` the same bytes — one of them
the wrong library.

**The single correct behavior a fix produces:** the build refuses with
`NATIVE_LIBRARY_VENDOR_COLLISION` naming both declaring units and the colliding output name
whenever two resolved vendor locators produce the same `dlopen_name` with different hashes;
same name with the same hash remains accepted (idempotent copy).

References:

- `mfb spec language native-libraries` → *How a vendored library is found at run time*:
  "Only a project that shares its own name with one of its dependencies could still collide,
  which `NATIVE_LIBRARY_VENDOR_COLLISION` catches" — the diagnostic is the documented guard.
- `mfb spec diagnostics rule-codes` `2-203-0122` — "two declaring units vendor different
  native libraries that copy to the same output filename".
- `src/cli/build/native_libs.rs:copy_vendor_libraries` comment: "This check should never
  fire; it is the guard rail that lets the prefix be trusted".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64),
`MFB_HOME=/tmp/bughunt/pkgrules/home`. Two one-function dylibs built with clang:
`tiny.c` (`tiny_add` returns `a + b`) and `tiny2.c` (`tiny_add` returns `a + b + 1000`).

- Package `a` (`/tmp/bughunt/pkgrules/a`, `kind: package`): `libraries.tiny` =
  `{ os: macos, type: vendor, source: "b-c.dylib" }` (+ linux/windows system entries);
  `vendor/b-c.dylib` is the `+1000` build; `LINK "tiny" AS t` / `EXPORT FUNC add`.
- Executable `a-b` (`/tmp/bughunt/pkgrules/a-b2`): `packages: [a]` (`file:../a`),
  `libraries.own` = `{ os: macos, type: vendor, source: "c.dylib" }`, `vendor/c.dylib` is the
  plain build; `LINK "own" AS t` and `main` prints `t::add(40, 2)` then `a::add(40, 2)`.

```
$ mfb build .
Building a (package) for macos-aarch64
Wrote package to ./build/packages/a.mfp
uses a - [Unsigned]
Building a-b (executable) for macos-aarch64
Wrote executable to ./build/a-b.out
$ ls build/vendor
a-b-c.dylib
$ shasum -a 256 build/vendor/a-b-c.dylib vendor/c.dylib ../a/vendor/b-c.dylib
edf6c141…b85791  build/vendor/a-b-c.dylib
edf6c141…b85791  vendor/c.dylib
2f37357e…e54211  ../a/vendor/b-c.dylib
$ ./build/a-b.out
own: 42
pkg a: 42
```

- Observed: no diagnostic; one output file; package `a`'s binding runs the project's library
  (`pkg a: 42`, the `+1000` build should print `1042`). With the two `LINK` blocks sharing the
  logical name `tiny` (`/tmp/bughunt/pkgrules/a-b`) the roles flip — `own: 1042` — because
  bug-1711's first-table-wins resolution picks the other entry; either way exactly one file is
  copied and nothing is reported.
- Expected: `error[2-203-0122 NATIVE_LIBRARY_VENDOR_COLLISION]` naming `a-b` and `a` and
  `"a-b-c.dylib"`, and no executable.

Contrast: the same two projects with the executable renamed `proj` emit `proj-c.dylib` and
`a-b-c.dylib` and each binding prints its own result (bounded by bug-1711 when the logical
names are equal).

## Root Cause

`src/cli/build/native_libs.rs:resolved_vendor_libraries` collects every resolved vendor
locator and pushes each one only `if !vendored.iter().any(|existing| existing.dlopen_name ==
library.dlopen_name)` — a dedup keyed solely on the output filename, meant to collapse the two
Linux libc flavors that resolve to one shared file. Two *different* libraries with the same
output name are collapsed by the same test, so the list handed to
`src/cli/build/native_libs.rs:copy_vendor_libraries` never contains both. The collision check
there (`library.dlopen_name == other.dlopen_name && library.locator.hash !=
other.locator.hash`) therefore cannot find a pair and `show_general_diagnostic(
"NATIVE_LIBRARY_VENDOR_COLLISION", …)` is unreachable from a real build. The `--target
linux-*` dual-flavor path hits the same dedup, so this is not macOS-specific.

## Goal

- `resolved_vendor_libraries` keeps an entry whose `dlopen_name` matches an existing one only
  when the hash also matches (true duplicate); a same-name/different-hash pair survives to
  `copy_vendor_libraries` and trips `NATIVE_LIBRARY_VENDOR_COLLISION`, failing the build
  before any file is copied.

### Non-goals (must NOT change)

- The `<declaring-unit>-<source>` output naming and the RPATH layout.
- Deduplication of genuinely identical files (same name, same hash) across the two Linux libc
  flavors — the copy must stay idempotent.
- Do not "fix" by changing the separator or forbidding `-` in names without a spec change.

## Blast Radius

- `src/cli/build/native_libs.rs:resolved_vendor_libraries` — fixed by this bug (the dedup).
- `src/cli/build/native_libs.rs:copy_vendor_libraries` — the dead check becomes live;
  message text unchanged.
- `src/cli/build/native_libs.rs:verify_vendor_hashes` (the hash verify over the same list) —
  unaffected: it verifies whichever entries survive; after the fix both entries are verified.
- bug-1711 (same logical name across units) — related but distinct: that is about which
  *locator* a logical name resolves to; this is about the *output filename* after resolution.

## Resolution (bug-staging-63)

`resolved_vendor_libraries` (`src/cli/build/native_libs.rs`) now dedups on `(dlopen_name, locator.hash)`, i.e. only a
genuinely identical library (the two Linux libc flavors resolving to one locator), so two different libraries sharing an
output name both survive. The collision check was extracted as `check_vendor_collisions` and is run at the end of
`resolved_vendor_libraries`, i.e. BEFORE codegen: the build is refused with `NATIVE_LIBRARY_VENDOR_COLLISION` naming both units
and `a-b-c.dylib`, and no executable is written (running it only inside `copy_vendor_libraries`, as before, would have
refused after `write_executable` had already produced the binary; `copy_vendor_libraries` still calls it, as the last guard before
a file is overwritten, which keeps its existing unit tests meaningful). Spec: `mfb spec language native-libraries`
(the paragraph that said the diagnostic "should never occur").
Existing goldens expected to move: none (guess, not gate-measured: a collision needs two units with one output name and different bytes, which no fixture is known to build; the full artifact gate was not run, per the rules, so the coordinator's gate run is the proof).
