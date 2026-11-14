# bug-1845: `Error.source.filename` and the untrapped-error `Location:` for code inside an imported package is the package-relative display path (`src/lib.mfb`), indistinguishable from the importer's own `src/lib.mfb` or another package's

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: LOW
Class: Footgun (a runtime error cannot be located; the same string names three different files in one program)

Status: Open
Regression Test: (proposed) tests/rt-behavior/packages/error-source-names-package-rt — two `file:` packages whose source file is `src/lib.mfb` and an importer that also has `src/lib.mfb`; each raises an error through `error(...)`/a failing builtin; the golden prints `e.source.filename` for all three and expects three distinct strings, and the untrapped-error `Location:` line for a package error to carry the package.

Found by: bug hunt 2026-11-11 (c4)

`mfb man errors` says an Error's `source` "always points at the original failure site" and that
"`e.source.filename`, `e.source.line` and `e.source.char` name it". For code merged from a
compiled `.mfp` the filename recorded is the package's *own* display path — `src/lib.mfb` for
every package created by `mfb init-pkg` — with no package qualifier. In a program that imports two
packages (or one package plus its own `src/lib.mfb`), three different files report the identical
`src/lib.mfb:<line>:<char>`, and the untrapped-error banner (`Location: src/lib.mfb:70:10`) names a
path that does not exist in the importer's project at all. The debugger already solves the same
problem for function names (`mfb spec tooling debugger`: a package function is shown as
`<package>::<name>`), and builtin helpers already carry an origin prefix in `Location:`
(`builtins/<pkg>.mfb`, see bug-1780), so the filename is the one coordinate that stays ambiguous.

**The single correct behavior a fix produces:** an `ErrorLoc` for code homed in a merged package
names the package — e.g. `respkg/src/lib.mfb` or `respkg::src/lib.mfb` (owner's choice, recorded in
`mfb spec language error-model` and `mfb man errors`) — so that `e.source.filename` and the
`Location:` banner identify a unique file in the program; the importer's own files keep their
current display path.

References:

- `mfb man errors` — "The returned Error.source records the location of the error(...) call and
  is not rewritten as the error propagates, so it always points at the original failure site ...
  e.source.filename, e.source.line and e.source.char name it."
- `mfb spec language templates` — "A compile diagnostic or a runtime Error.source inside the body
  names the declaring file."
- `mfb spec tooling debugger`, "Classification and the written name" — `<16 hex>.<package>.<name>`
  is reduced to `<package>::<name>`: the compiler already has the package identity for every
  merged declaration (`src/ir/package.rs:home_declarations`, bug-848's `package` coordinate).
- bugs/bug-1780-generic-builtin-helper-runtime-error-located-in-the-users-first-file.md — the
  builtin-helper counterpart (`builtins/<pkg>.mfb` is the convention for non-user code).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64), `MFB_HOME=/tmp/bughunt/pkgown/home`.
Projects under `/tmp/bughunt/pkgown/`: package `respkg` (`src/lib.mfb`, line 70 is
`FAIL error(77050002, "negative: " & toString(n))` inside `EXPORT FUNC boom`), package `wrap`
(`src/lib.mfb`, imports `respkg`; line 17 is `FAIL error(77050003, "wrap's own failure")` inside
`EXPORT FUNC wrapOwnFail`; `EXPORT FUNC wrapBoom() AS Integer` returns `respkg::boom(-9)`), and the
importer `wapp2` (`mfb init wapp2`, `mfb pkg add file:///…/respkg/respkg.mfp`, `mfb pkg add file:///…/wrap/wrap.mfp`).

`wapp2/src/lib.mfb`:

```
IMPORT fs
FUNC appFail() AS Integer
  RETURN fs::size(fs::openFile("/nonexistent/app", "r"))
END FUNC
```

`wapp2/src/main.mfb`:

```
IMPORT io
IMPORT wrap
IMPORT respkg
FUNC show(tag AS String, e AS Error) AS Nothing
  io::print(tag & " " & toString(e.code) & " " & e.source.filename & ":" & toString(e.source.line) & ":" & toString(e.source.char))
END FUNC
FUNC main() AS Integer
  LET a = wrap::wrapBoom() TRAP(e)
    show("respkg-via-wrap", e)
    RECOVER 0
  END TRAP
  LET b = wrap::wrapOwnFail() TRAP(e)
    show("wrap", e)
    RECOVER 0
  END TRAP
  LET c = appFail() TRAP(e)
    show("app", e)
    RECOVER 0
  END TRAP
  LET d = respkg::deepFail()
  RETURN 0
END FUNC
```

```
$ mfb build -q . && ./build/wapp2.out; echo "exit $?"
respkg-via-wrap 77050002 src/lib.mfb:70:10
wrap 77050003 src/lib.mfb:17:8
app 77030001 src/lib.mfb:3:19
Thread:   0x00000000
Error:    7-705-0002
Message:  negative: -5
Location: src/lib.mfb:70:10

exit 255
```

- Observed: three different files — `respkg/src/lib.mfb`, `wrap/src/lib.mfb` and the importer's
  own `src/lib.mfb` — all print `src/lib.mfb`; the untrapped error's `Location:` names
  `src/lib.mfb:70`, a line that does not exist in the importer's 4-line `src/lib.mfb`.
- Expected: each `filename` identifies a unique file (the importer's stays `src/lib.mfb`; the
  package ones carry their package), and the banner's `Location:` does the same.

Contrast: the *in-project* twin (`/tmp/bughunt/pkgown/app2`, the package source copied into the
executable) prints the same `src/lib.mfb:70` — there it is correct, because the file really is
the project's `src/lib.mfb`.

## Root Cause

`Function::file` / `ErrorLoc` strings are the display paths computed by source selection at the
*package's* build (`mfb spec tooling source-selection`, root-relative) and serialized into the
`.mfp`; `src/ir/package.rs:prefix_package_symbols` namespaces functions, globals and types by the
identity prefix and homes declarations (`home_declarations` sets `function.package`), but leaves
`function.file` and every `NirSourceLoc`/error-location constant untouched, so the native error
record's filename is the package-relative path. (Mechanism by code reading of
`prefix_package_symbols`; the exact emission site of the filename constant is a hypothesis —
likely the error-location pool fed from `current_file` in
`src/codegen/engine/function/function_lowering/mod.rs`.)

## Goal

- `e.source.filename` for an error raised in merged package code names the package and the
  file; the untrapped-error `Location:` banner shows the same string.
- Importer files are unchanged; `mfb spec language error-model` / `mfb man errors` document the
  form.

### Non-goals (must NOT change)

- `line`/`char` values; compile-time diagnostic paths; the debugger's `<package>::<name>`
  function naming; the `.mfp` format (the qualification can happen at merge time).

## Blast Radius

- Every merged package's runtime error locations (`error(...)`, failing builtins, TRAP-rewrapped
  errors) — fixed by this bug.
- Builtin companion source homed in a builtin package (bug-1153) — keep its `builtins/<pkg>.mfb`
  spelling.
- bug-1780's generic-helper locations — separate root cause, unaffected.

## Fix Design

At merge (`prefix_package_symbols`, where `home_declarations` already knows the unit), rewrite
`function.file` (and binding/type files) of a merged package to `<package>/<display path>`; the
error-location pool inherits it. Rejected: qualifying at package build time (the package does not
know the import name the consumer will use, and the identity prefix is content-addressed, so the
package *name* is the right qualifier — it is unique per manifest within one project).

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the rt-behavior fixture above; confirm all three lines print `src/lib.mfb`.

Acceptance: fixture fails for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Qualify merged-package file paths at merge; update `mfb man errors` and
      `mfb spec language error-model` with the form.

Acceptance: fixture prints three distinct filenames; `Location:` carries the package.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Re-run `scripts/artifact-gate.sh <mfb> all` and `scripts/test-accept.sh`; any `.run` golden
      whose error comes from a `file:` package shifts only in the filename.

Acceptance: gates green with only the intended filename deltas.
Commit: —

## Validation Plan

- Regression test(s): the fixture above.
- Runtime proof: `wapp2` prints three distinct filenames.
- Doc sync: `mfb man errors`, `mfb spec language error-model`.
- Landing gate: landing tier + the acceptance harness.
- Full tier: scheduled background run.

## Open Decisions

- Spelling: `respkg/src/lib.mfb` (path-like, matches `builtins/<pkg>.mfb`) vs
  `respkg::src/lib.mfb` (matches the debugger's `respkg::name`). Recommend the path-like form.

## Summary

Low risk, high usability: one string rewrite at merge time; the engineering care is in keeping
builtin companion sources and bug-1780's helpers on their own conventions and in the golden
regeneration.
