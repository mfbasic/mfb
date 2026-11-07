# bug-1310: `mfb audit` cannot audit a project with a source-directory dependency: exit 3 without a stale `.mfp`, `AUDIT-DEP-MISSING` with one

Last updated: 2026-11-07
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness

Status: Open
Regression Test: tests/cli/cli_audit_front_end.rs (proposed: a source-dependency case)

Found while fixing bug-850/bug-919 (bug-staging-34, agent A). Audit now runs the build's
own front end (`src/cli/build/front_end.rs:front_end`), but it still does not compile
source-directory dependencies first (`build_source_dependencies`), which `mfb build` does.
Two separate problems block that, and both need an owner decision on the report contract:

1. **The nested dependency build writes to stdout.** `build_source_dependency_interfaces`
   (already used by `mfb doc`) runs `build_project` on each dependency, which prints
   `Wrote package to ./build/packages/<name>.mfp` on stdout at every verbosity. In audit that
   line lands before the report, so `mfb audit --format json` stops being valid JSON.
   (`mfb doc` has the same stray line today.)
2. **The report has no model of a source dependency.** `src/audit/collect` reads only
   `packages/<name>.mfp`: a dependency declared by `source: "file:packages/dep"` is listed as
   `dep =0.1.0 missing` with `error AUDIT-DEP-MISSING declared package `dep` is not installed
   under packages/` (exit 1), and its `EXPORT MUT` is never reported as
   `AUDIT-PKG-STATE-EXPORTED-MUT` (the bug-850 Blast Radius item).

**Correct behavior (owner decision needed):** audit accepts every project `mfb build`
accepts (`04_audit-format.md`, first paragraph). Open questions: how a source dependency
appears in `dependencies[]`/`packages[]` (status, path, verifier), whether its exported MUT is
surfaced, and how the nested build stays off audit's stdout.


**Owner decision (2026-11-07):** (a) a source-directory dependency is listed in `dependencies[]`/`packages[]` with a new status `source`, its path, and no verifier (there is no signed `.mfp`). Coordinator, following from the spec and not a new contract: (b) its `EXPORT MUT` raises `AUDIT-PKG-STATE-EXPORTED-MUT` like an installed package's (`13_modules-and-packages.md`: exported MUT "must be surfaced by audit tooling"); (c) a nested source-dependency build prints nothing on stdout, in `mfb audit` and `mfb doc` alike.


## Cause (coordinator, bug-staging-35)

- Rule: audit accepts every project `mfb build` accepts (`04_audit-format.md`, first paragraph), source-directory dependencies included; the owner's ruling and the coordinator's follow-ons are recorded above.
- Where: `src/audit/mod.rs:run` never builds source dependencies; `src/cli/build/mod.rs:build_project` prints `Wrote package to` unconditionally, also for a nested dependency build; `src/audit/collect` models a dependency only as `packages/<name>.mfp`.
- Fix: audit builds source dependencies through the same call the build uses; a nested dependency build is silent on stdout (one rule for audit and `mfb doc`); the collector models a dependency by its manifest source (status `source`, path, no verifier), and EXPORTED-MUT reads the dependency's compiled interface, whichever source it came from. Update the audit-format spec (schema + finding catalogue) and man.

## Failing Reproduction

```
mkdir -p /tmp/sd/app/src /tmp/sd/app/packages/dep/src && cd /tmp/sd/app
printf '{"name":"dep","version":"0.1.0","mfb":"1.0","kind":"package","description":"d","sources":[{"root":"src","role":"lib","include":["**/*.mfb"]}]}' > packages/dep/project.json
printf 'EXPORT MUT state AS Integer = 7\n' > packages/dep/src/lib.mfb
printf '{"name":"app","version":"0.1.0","mfb":"1.0","kind":"executable","entry":"main","packages":[{"name":"dep","version":"=0.1.0","source":"file:packages/dep","direct":true,"requiredBy":[]}],"sources":[{"root":"src","role":"main","include":["**/*.mfb"]}]}' > project.json
printf 'IMPORT io\nIMPORT dep\nFUNC main() AS Nothing\n  io::print(toString(dep::state))\nEND FUNC\n' > src/main.mfb
mfb build -q . && ./build/app.out          # prints 7
rm -rf build; mfb audit . ; echo exit=$?    # no build/packages/dep.mfp
mfb build -q . ; mfb audit . ; echo exit=$? # with the build's dep.mfp left behind
```

- Observed: without `build/`, audit exits 3 with
  `error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH] ... (Unknown)` (the resolver finds no `.mfp`).
  With the build's `.mfp` left behind it exits 1 with `AUDIT-DEP-MISSING`, and no
  EXPORTED-MUT line. Measured on the bs34-agent-a tree; with audit calling
  `build_source_dependency_interfaces` first, `mfb audit --format json` printed
  `Wrote package to ./build/packages/dep.mfp` before `{`.
- Expected: exit 0 with the report (and, per the owner's decision, the dependency's
  exported-MUT warning).

## Root Cause

- `src/audit/mod.rs:run` does not call `build_source_dependencies` (deliberately left out by
  bug-850, see `src/cli/build/front_end.rs` module doc).
- `src/cli/build/mod.rs:build_project` prints the `Wrote package to` line unconditionally,
  also for a nested source-dependency build.
- `src/audit/collect` resolves dependencies only through `packages/<name>.mfp`.

## Blast Radius

- `src/audit/mod.rs:run`, `src/audit/collect/*` (dependency/package entries, findings).
- `src/cli/doc.rs` (`mfb doc`) has the same stray stdout line.
