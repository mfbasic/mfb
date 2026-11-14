# bug-1704: a user package named like a built-in package (`io`, `strings`) is accepted by `mfb init-pkg`, builds, and is accepted by `mfb pkg add` — the consumer's build then prints `uses io - [Unsigned]` yet `IMPORT io` silently binds the built-in, so the installed package's exports are unreachable (`Built-in package `io` does not export `io.shadowed``)

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Footgun (no diagnostic at any of three refusal points; silent shadowing by the built-in)

Status: Open
Regression Test: (proposed) tests/cli/pkg-add-builtin-name-refused (a `.mfp` whose header name is `io`; `mfb pkg add file://…` exits 1 naming the built-in) and a package-build fixture `tests/syntax/packages/package-named-like-builtin-invalid` (project.json `"name": "io"`, `kind: "package"` refused)

Found by: bug hunt 2026-11-11 (K)

`mfb spec language modules-and-packages` resolves `IMPORT x` by trying the built-in set
first ("1. A built-in package supplied by the toolchain, such as io; resolution returns
immediately"), and forbids an import *alias* that "conflict[s] with … a built-in package
name". Nothing enforces the same for a package's own `name`: `mfb init-pkg io` scaffolds
`"name": "io"`, `mfb build` writes `io.mfp`, `mfb pkg add file:///…/io.mfp` records it and
copies it to `packages/io.mfp`, and the consumer's build merges it (`uses io - [Unsigned]`)
— but every `io::` in source resolves to the built-in, so the package can never be used and
the user is told the *built-in* lacks the function they just exported. A package named
`strings` behaves the same.

**The single correct behavior a fix produces:** a `kind: "package"` project whose `name` is a
built-in package name is refused at the package build (located at `project.json`'s `name`),
and `mfb pkg add` refuses a `.mfp` whose header name is a built-in package name — so the
only reachable state is one where `IMPORT name` can bind the package.

References:

- `mfb spec language modules-and-packages` — import resolution order (built-in first, "returns immediately"); alias/built-in conflict rule; "The complete built-in package set is listed in ./mfb spec language builtin-functions".
- `mfb spec tooling project-manifest` — `name` validation (identifier rules; no built-in exclusion today).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`, macOS aarch64, `MFB_HOME=/tmp/bughunt/pkg/home`).

```
mfb init-pkg names/io            # Created MFBASIC package project at names/io ; "name": "io"
cat > names/io/src/lib.mfb <<'EOF'
EXPORT FUNC print(s AS String) AS Integer
  RETURN 99
END FUNC
EXPORT FUNC shadowed() AS Integer
  RETURN 7
END FUNC
EOF
(cd names/io && mfb build -q .)   # Wrote package to ./io.mfp     (exit 0)
mfb init app5 && cd app5
mfb pkg add file:///tmp/bughunt/pkg/names/io/io.mfp   # Added package io 0.1.0 to ./project.json (pinned)   (exit 0)
```

Consumer `src/main.mfb`:

```
IMPORT io
FUNC main() AS Integer
  io::print("hello")
  io::print(toString(io::shadowed()))
  RETURN 0
END FUNC
```

- Observed (`mfb build -q .`):
  ```
  uses io - [Unsigned]
  ./src/main.mfb:4 error[2-201-0011 SYMBOL_UNKNOWN_IDENTIFIER]: identifier could not be resolved
                 Built-in package `io` does not export `io.shadowed`.
  ```
  (`io::print("hello")` on line 3 was accepted — it is the built-in's `print`, not the package's.)
- Expected: refusal at `mfb build` of the package (and/or at `mfb pkg add`) naming the conflict; no state in which `uses io` and "Built-in package `io`" are both printed.

Contrast: `mfb init-pkg names/9lives` rewrites the name to `lives`, and `my-pkg` to `my_pkg`, so init-pkg already sanitises names for importability — it just does not know the built-in set.

## Root Cause

- `src/cli` init-pkg name derivation sanitises to an identifier but does not consult `builtins`' package list.
- The package build's manifest validation (`src/manifest`, `name` rules) checks identifier shape only.
- `mfb pkg add` (`src/cli` `run_pkg_command` add path) accepts any header name.
- The importer's `IMPORT` resolution is correct per spec (built-in wins) — the problem is upstream acceptance.

## Goal

- `mfb build` of a `kind: "package"` project named after a built-in package is a located `PROJECT_JSON_*` diagnostic; `mfb pkg add` of such a `.mfp` exits 1 with a message naming the built-in; `mfb init-pkg <builtin>` either refuses or picks a non-conflicting name and says so.

### Non-goals (must NOT change)

- Executable projects may keep any name (an executable is never imported).
- Import resolution order.

## Blast Radius

- `src/manifest` name validation — fixed by this bug (package kind only).
- `mfb pkg add` file:// path — fixed by this bug.
- `mfb init-pkg` — fixed by this bug.
- bug-823 (completed; exported *type* named like a built-in type) — sibling rule for types; unaffected.

## Fix Design

One predicate `builtins::is_builtin_package(name)` consulted at the three entry points above.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the two fixtures named in Regression Test.

Commit: —

### Phase 2 — the fix

- [ ] Add the checks at build (package kind), `pkg add`, `init-pkg`.

Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/test-accept.sh`; update `mfb spec tooling project-manifest` with the new `name` rule.

Commit: —

## Validation Plan

- Regression test: the fixtures.
- Runtime proof: the reproduction stops at the package build with a located error.
- Doc sync: `mfb spec tooling project-manifest` (`name` rules) and `mfb spec tooling` pkg add section.

## Open Decisions

- Refuse at `init-pkg` vs. rename with a notice — recommended: refuse (a rename hides the user's intent).

## Summary

Three acceptance points lack one predicate; low risk, spec update required.
