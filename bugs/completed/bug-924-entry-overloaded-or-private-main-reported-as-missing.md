# bug-924: Overloaded (or `PRIVATE`) `main` is reported as "must declare an entry point named `main`"; the "exactly one" diagnostic is unreachable

Last updated: 2026-10-05
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed (bug-staging-41, agent b)
Coordinator note: repro measured by the review agent only (HEAD 28a15a153 build); the coordinator did not re-run it.
Regression Test: tests/syntax/project/project-entry-overloaded, project-entry-private, project-entry-overloaded-bad-param; `cargo test --release --bin mfb -- manifest::entry`

## Cause (coordinator, bug-staging-41)

The rule: a mangled name (an overload's concrete name, a `PRIVATE` file-scoped name) is internal. Every user-facing
decision and message uses the declared name. `src/manifest/entry.rs:validate_entry_point` runs on the concrete
(monomorphized) HIR and compares `function.name` with `main`, so renamed overloads and PRIVATE-mangled mains are
invisible and the "exactly one" row is unreachable. The fix identifies functions by their declared source name.
Either the HIR carries it, or validation runs on the elaborated pre-monomorph HIR; pick the one that keeps the
`ir::EntryPoint` result intact, for both `src/cli/build` and `src/audit`. Decision (coordinator, obvious answer):
a `PRIVATE main` is rejected with a specific diagnostic ("the entry point `main` must not be PRIVATE"). PRIVATE
means nothing outside the file calls it, and the runtime calls the entry from outside. The spec's manifest
entry-point table gains that row. Same cause as bug-1040, so the same agent fixes both.

The manifest spec's entry-point table lists "more than one matching function →
must declare exactly one entry point". In a real build that row can never fire.
`validate_entry_point` runs on the **concrete (monomorphized) HIR**, where
overloads have already been renamed to their concrete mangled names, so neither
overload of `main` is named `main`. The user then gets the opposite message:

```
FUNC main() AS Integer … END FUNC
FUNC main(args AS List OF String) AS Integer … END FUNC
→ error[2-200-0011 PROJECT_ENTRY_INVALID] Executable project must declare an entry point named `main`.
```

The same happens for a single `PRIVATE FUNC main()`, or for two `PRIVATE` mains in
different files. Private names are mangled too, so a declared `main` is "missing".
The spec does not say a `PRIVATE` entry is ineligible.

**Correct behavior:** two `main` overloads report the documented
"Executable project must declare exactly one entry point named `main`; found
multiple matching declarations." at the second declaration. A `PRIVATE main`
either works as the entry or gets a specific diagnostic ("the entry point must
not be PRIVATE"). The spec states which.

References:

- `src/docs/spec/tooling/01_project-manifest.md` *Entry Point Validation* table.

## Failing Reproduction

```
mkdir -p /tmp/e/src && cd /tmp/e
printf '{"name":"e","version":"0.1.0","mfb":"1.0","kind":"executable","sources":[{"root":"src"}]}' > project.json
printf 'FUNC main() AS Integer\n  RETURN 0\nEND FUNC\nFUNC main(args AS List OF String) AS Integer\n  RETURN 1\nEND FUNC\n' > src/main.mfb
mfb build
printf 'PRIVATE FUNC main() AS Integer\n  RETURN 0\nEND FUNC\n' > src/main.mfb
mfb build
```

- Observed (both): `./project.json:1 error[2-200-0011 PROJECT_ENTRY_INVALID] … Executable project must declare an entry point named `main`.`
- Expected: the "exactly one entry point" message at `src/main.mfb:4` for the overloads, and a specific message (or success) for the PRIVATE case.

Contrast: `main()` plus `main(a AS Integer)`, where one overload has an invalid
parameter, also reports "must declare an entry point named `main`" rather than
the documented "parameter `a` must have type List OF String".

## Root Cause

`src/cli/build/mod.rs` calls
`validate_entry_point(&options.location, &manifest, &concrete_hir)`. The audit
path (`src/audit/mod.rs:run`) does the same. In `src/manifest/entry.rs:validate_entry_point`,
`function.name != entry` then skips every renamed overload
(`src/monomorph/helpers.rs:overload_concrete_name`) and every PRIVATE-mangled
name. The unit test `validate_entry_point_rejects_multiple_matching_declarations`
(`src/manifest/mod.rs`) passes only because it validates the **pre-monomorph**
HIR (`crate::hir::elaborate(&ast)`), which is not what production feeds it.

## Goal

- The documented multiple-match message is produced by `mfb build` for overloaded `main`, and a CLI test pins it.

### Non-goals (must NOT change)

- The single-entry success path, and the `ir::EntryPoint` it returns.

## Blast Radius

- `src/manifest/entry.rs:validate_entry_point`: match on the declared source name (pre-mangle) or run on the elaborated HIR.
- `src/audit/mod.rs:run`: same call, so the fix covers both.
- `src/cli/init.rs` (calls it on a fresh project): unaffected.

## Open Decisions

- Is a `PRIVATE FUNC main` a legal entry point? Recommend: diagnose it explicitly.

## Fix (bug-staging-41, agent b)

The rule restored: a mangled name is internal; the entry is identified by its declared name. `HirFunction` now
carries `declared_name`, set once in `hir::elaborate_function` from `internal_name::display_name` (the documented
inverse of `mangle_private`) and never renamed by the monomorphizer, which only rewrites `name`. Chosen over
validating the pre-monomorph HIR because `scope_privates` mangles a `PRIVATE main` before the HIR exists, so the
elaborated HIR would still miss it. `validate_entry_point` matches on `declared_name`, rejects a `PRIVATE` match
("Executable entry `main` must not be PRIVATE.", coordinator decision), and returns the matching function's
concrete `name` in `ir::EntryPoint` (for the one accepted declaration that is the same `main` as before, so the
build and audit paths are unchanged). Deleted: the `function.name != entry` match and the `entry.to_string()`
entry name.

Measured (macOS aarch64, `target/release/mfb build -q .` in `/tmp/bs41b/e{1,2,3}`):
- Before: all three → "must declare an entry point named `main`" at `./project.json:1`.
- After: overloads → "must declare exactly one entry point named `main`; found multiple matching declarations." at
  `src/main.mfb:4`; `PRIVATE main` → "must not be PRIVATE" at `src/main.mfb:1`; `main()` + `main(a AS Integer)` →
  "parameter `a` must have type List OF String" at `src/main.mfb:4`.
- New fixtures `tests/syntax/project/project-entry-{overloaded,private,overloaded-bad-param}`:
  `bash scripts/test-accept.sh target/release/mfb /tmp/bs41b-accept 'project-entry*'` → 51 ran, only the three
  new goldens missing (then created); the 48 existing entry fixtures unchanged.
- Unit: `cargo test --release --bin mfb -- manifest::entry` → 14 passed (new: renamed overloads, concrete entry
  name, PRIVATE entry).

Expected golden movement: none for existing fixtures (the success path and its `ir::EntryPoint` are unchanged).
