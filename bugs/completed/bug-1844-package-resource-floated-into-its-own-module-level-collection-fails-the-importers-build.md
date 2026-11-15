# bug-1844: a package function that floats a resource into the package's own module-level `List OF RES` builds as a `.mfp`, but every importer's build dies with the internal error "floats to 'cache', which has no owned-list for it"

> **Cause (coordinator, phase 28).** Rule: package merging qualifies EVERY reference to a package global (`<id>.<package>.<name>`), including the ownership tables that name it.
> Place: `src/ir/package.rs:prefix_package_symbols` rewrites references through `visit_project_targets_mut` (bodies, parameter defaults, binding initializers) but NOT `Function::resource_owners`, which carries the float target as a name (`ResOwner::Float("cache")`); codegen's `is_module_global("cache")` then misses the qualified global and falls to the "has no owned-list" internal error.
> Fix: rewrite the collection names in `resource_owners` (every `ResOwner` variant that names a global) with the same prefixing, in that one function, so the merged package's module-owner path runs exactly as in-project; no internal-error text may reach the user.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (valid program rejected; internal error reaches the user; package-only — the same source builds and runs in-project)

Status: Fixed (bug-staging-47)
Regression Test: tests/runtime/rt_package_global_res_float.rs (`a_package_function_floating_a_resource_into_a_package_global_builds_in_the_importer`): a `file:` source package with a non-EXPORT `MUT cache AS List OF RES fs::File`, an `EXPORT MUT shared`, a `List OF H` (record with a RES field) and a `List OF FUNC(String) AS Nothing` of closures over a fresh RES; the importer calls each, prints `cache 1 2` / `shared 1 1` / `holders 1` / `handlers 1`, exits 0 with empty stderr, and every buffered file holds its text after exit

Found by: bug hunt 2026-11-11 (c4)

A package may hold package-level state in a `MUT` list of resources and let a function float a
freshly produced `RES` into it (`cache = collections::append(cache, f)`): §15 rule 2 says the
resource's cleanup scope floats to the collection's — here the module instance (bug-806's
module owner). Compiled in-project that is exactly what happens (see the contrast below). Compiled
as a package the `.mfp` builds cleanly, but the *importer's* build fails in native lowering with an
internal message that names the package's unqualified global, no file, no line, no rule id:

```
error: resource of type 'fs.File' floats to 'cache', which has no owned-list for it while lowering bind f AS fs.File
```

The user has no way to act on it: the source is correct, the package built, and the message
points at nothing they wrote. **The single correct behavior a fix produces:** the importer builds,
and the floated resource is owned by the merged package's module instance exactly as in-project
(closed once at teardown, buffered bytes flushed) — or, if module-level resource lists are meant to
be unsupported across a package boundary, the *package* build rejects them with a located
diagnostic and the importer never sees an internal error.

References:

- `mfb spec language resource-management` — "The owner of a resource", rule 2: a resource's scope
  floats up to a collection "whose scope is further out"; "a module-level binding ... floats it
  further up".
- `mfb spec language modules-and-packages` — "Exported top-level MUT is allowed only when written
  explicitly as EXPORT MUT; it is package state visible to importers".
- `mfb spec package resource-regions` — the per-function `resource_owners` map ("A Float owner
  can transfer cleanup responsibility to another binding") is what the `.mfp` carries.
- bugs/completed/bug-806-global-resource-aggregate-loses-cleanup-owner.md — introduced the
  module owner for resources stored into module-level aggregates ("Global records, nested
  lists/maps, imported package globals" are listed in its blast radius).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64), `MFB_HOME=/tmp/bughunt/pkgown/home`.

Package `/tmp/bughunt/pkgown/cachepkg` (`mfb init-pkg cachepkg`, then `src/lib.mfb`):

```
IMPORT fs
IMPORT collections

MUT cache AS List OF RES fs::File = []

EXPORT FUNC cacheOpen(path AS String) AS Integer
  RES f AS fs::File = fs::openFile(path, "w")
  fs::setBuffered(f, TRUE)
  fs::writeAll(f, "cached " & path)
  cache = collections::append(cache, f)
  RETURN len(cache)
END FUNC
```

Importer `/tmp/bughunt/pkgown/capp` (`mfb init capp`, `mfb pkg add file:///tmp/bughunt/pkgown/cachepkg/cachepkg.mfp`, `src/main.mfb`):

```
IMPORT io
IMPORT cachepkg
FUNC main() AS Integer
  io::print("cache " & toString(cachepkg::cacheOpen("/tmp/bughunt/pkgown/out/ca1.txt")) & " " & toString(cachepkg::cacheOpen("/tmp/bughunt/pkgown/out/ca2.txt")))
  RETURN 0
END FUNC
```

```
$ cd cachepkg && mfb build -q .
Wrote package to ./cachepkg.mfp
$ cd ../capp && mfb build -q . ; echo "exit $?"
uses cachepkg - [Unsigned]
error: resource of type 'fs.File' floats to 'cache', which has no owned-list for it while lowering bind f AS fs.File
exit 1
```

- Observed: the package builds; the importer's build fails with the bare internal error above
  (exit 1, no location, no rule id).
- Expected: the importer builds; running it prints `cache 1 2` and both files hold their
  `cached …` text after exit.

Same result for every variant tried (all at HEAD):

| Variant | Result |
| --- | --- |
| `EXPORT MUT cache` (importer also reads `len(respkg::cache)`), `/tmp/bughunt/pkgown/r1` | fails ✗ (same message) |
| non-EXPORT `MUT cache`, importer never names it (`capp`, above) | fails ✗ |
| source-directory dependency (`"source": "file:packages/cachepkg"`, `/tmp/bughunt/pkgown/capp2`) | fails ✗ |
| `MUT cache AS List OF H` with `TYPE H / f AS RES fs::File`, appending `H[f]` (`/tmp/bughunt/pkgown/capp3`) | fails ✗ |
| `MUT handlers AS List OF FUNC(String) AS Nothing`, appending `LAMBDA(s AS String) -> fs::writeAll(f, s)` over a fresh `RES f` (`/tmp/bughunt/pkgown/respkgI` → `iapp`) | fails ✗ — `floats to 'handlers', which has no owned-list for it` (the closure-carry dynamic owned-list of the module global is looked up by the same unqualified name) |
| **in-project**: the same `MUT cache` + `cacheOpen` + `main` in one executable (`/tmp/bughunt/pkgown/inproj1`) | works ✓ — prints `cache 1 2`, exit 0, `ca1.txt` contains `cached …` (flushed at teardown) |

## Root Cause

A function's float decisions travel in its `resource_owners` map as the *name* of the target
collection (`ResOwner::Float("cache")`, `src/ir/resource_escape.rs:ResOwner`). When a package is
merged, `src/ir/package.rs:prefix_package_symbols` renames every package global to
`<id>.<package>.<name>` and rewrites references through `visit_project_targets_mut` — which walks
function bodies, parameter defaults and binding initializers (`Target::Global`), but **not**
`Function::resource_owners`. The map keeps the unqualified `"cache"`.

At native lowering the float target is resolved by name: `owner_containers` is built from
`resource_owners` (`src/codegen/engine/function/function_lowering/mod.rs`, the
`ResOwner::Float(name) => Some(name.clone())` filter), and
`src/codegen/resource/module_owner.rs:is_module_global` asks
`self.globals.contains_key(name)`. The merged module has a global `<id>.cachepkg.cache`, not
`cache`, so the target is treated as a local collection; no local owned-list head named `cache`
exists, and `src/codegen/cleanup/owned/builder_owned_cleanup/owned_list.rs:emit_owned_list_push_as`
returns the `"floats to '{collection}', which has no owned-list for it"` error that the build
surfaces verbatim. In-project the global keeps its source name, so `is_module_global("cache")` is
true and the module-owner path runs — which is why the contrast case works.

(Hypothesis for the exact lookup site, by code reading; the renaming gap in
`prefix_package_symbols` is confirmed by reading `visit_project_targets_mut`, which has no
`resource_owners` arm.)

## Goal

- An importer of a package whose function floats a resource (or a resource-bearing record) into
  a package-level `MUT` collection builds, and the resource is owned by the merged package's
  module instance: closed exactly once at teardown, buffered writes flushed.
- No internal-error text reaches the user for this program.

### Non-goals (must NOT change)

- In-project module-level floats (bug-806's behavior) and their teardown order.
- Thread isolation: an ISOLATED worker's instance of the package still has its own `cache`.
- Do not "fix" this by refusing module-level `List OF RES` in packages at the *importer* — if a
  restriction is chosen it must be a located diagnostic at the package build.

## Blast Radius

- `src/ir/package.rs:prefix_package_symbols` / `visit_project_targets_mut` — every
  `ResOwner::Float(name)` whose `name` is a package global (list, map, record-list) — fixed by
  this bug.
- `ResOwner::Float(name)` naming a *local* collection — unaffected (locals are not renamed).
- `ResOwner::ReturnedCollectionAfterResource` and `Local` — carry no name, unaffected.
- Any other merge-time consumer of the float target name (e.g. `owner_containers` seeding in
  `function_lowering/mod.rs`) inherits the fix once the map is rewritten.

## Fix Design

Rewrite `resource_owners` in `prefix_package_symbols`: for each function, map
`ResOwner::Float(name)` where `own_globals.contains(name)` to the qualified
`<prefix>.<name>` (and honor `links.bindings` for a `link_once` global exactly as the body
references do). Alternative — teach `is_module_global` to strip identity prefixes — rejected: the
prefix exists to keep two same-named packages distinct, and a suffix match would re-merge them.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the rt-behavior fixture above (compiled `.mfp` and source-directory forms); confirm it
      fails with the internal error.
- [ ] Grep every reader of `resource_owners` for a by-name global lookup; record each in the
      blast radius.

Acceptance: the fixture fails for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Qualify `ResOwner::Float` targets in `prefix_package_symbols`.
- [ ] Verify the module owner closes the floated resources at teardown in the merged build
      (buffered text present after exit).

Acceptance: the fixture passes; `inproj1` unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all` and `scripts/test-accept.sh`; no golden other than the
      new fixture changes.

Acceptance: gates green.
Commit: —

## Validation Plan

- Regression test(s): the fixture above.
- Runtime proof: `capp`, `capp2`, `capp3`, `r1` build and print `cache 1 2`; files flushed.
- Doc sync: none expected (the spec already promises the float).
- Landing gate: landing tier + `cargo test --release --test binary_repr_tests`.
- Full tier: scheduled background run.

## Open Decisions

- None; the owner may prefer rejecting module-level RES lists in packages at the package build,
  but that requires a spec change to §13.

## Summary

The risk is in the merge rename, not the runtime: `resource_owners` is the one name-bearing
table `prefix_package_symbols` forgets, and every package with module-level resource state is
unusable by any importer until it is rewritten.

## Fix

Measured cause: as the Cause note says. `prefix_package_symbols` renamed the globals
and every body reference (`Target::Global`) but left `Function::resource_owners`'
`ResOwner::Float("cache")` bare, so codegen's module-global lookup missed
`<id>.cachepkg.cache`.

- `src/ir/package.rs:prefix_package_symbols`: after the reference rewrite, every
  `ResOwner::Float(name)` / `ResOwner::FloatBlocked(name)` naming one of the package's
  globals takes the same name the global takes (the `link_once` linked name, else the
  identity prefix); a local target is untouched. Nothing else changes: the module-owner
  path then runs exactly as in-project. (`FloatBlocked` never reaches lowering, but it
  names the same collection, so it is renamed with it.)

Runs:

- RED: the runtime test failed in the importer's build with `error: resource of type
  'fs.File' floats to 'cache', which has no owned-list for it while lowering bind f AS
  fs.File` (probe `/tmp/bs47b/p1844`, same). In-project twin `/tmp/bs47b/p1844i` (same
  source in one executable): prints the four lines, all five files flushed.
- GREEN: `cargo test --release --test rt_package_global_res_float --
  a_package_function_floating_a_resource_into_a_package_global_builds_in_the_importer`:
  ok. The probe built `--debug -O0`: rc 0, `arena.0.live_bytes 0`,
  `arena.0.double_free_skips 0`; all five files hold their text (closed once at teardown).
  No internal-error text: the build prints only `uses cachepkg` / `Wrote executable`.
- Every tracked project.json under tests/ and examples/ that declares `"packages"` (130),
  `mfb build -ncode -ir`, before vs after: log, exit, IR and ncode identical for all 130.
- `bash scripts/test-fast.sh --test rt_package_global_res_float`: first run FAILED at fmt
  (the new test file was not rustfmt-clean; no other step failed); after `rustfmt` of
  that file the rerun is ok (fmt, check, build, skips, tests).
- Spec: `mfb spec package resource-regions` states the rename; renders with no `[[`.

Goldens expected to move: none existing (the sweep above).
