# bug-1569: an `EXPORT FUNC … OF T` / `EXPORT TYPE … OF T` in a package builds with no diagnostic and is silently absent from the package's exports — the importer only learns of it as "Package `shapes` does not export `ident`"

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Footgun (documented restriction enforced by silence; misleading downstream diagnostic)

Status: Open
Regression Test: tests/syntax/packages/exported-template-invalid (a `kind: package` project declaring `EXPORT FUNC ident OF T` and `EXPORT TYPE Box OF T`; one located diagnostic each at the declaration)

Found by: bug hunt 2026-11-11 (D)

`mfb spec language templates` §3 states the restriction plainly: "An ordinary library cannot
export an open template for specialization over an importer-defined type … This is a current
restriction, not a promise about a future language version." The compiler enforces it by
omission: `into_project` emits only items whose `template_params` is empty
(`src/monomorph/lower/mod.rs:into_project`, the `HirItem::Type(type_decl) if
type_decl.template_params.is_empty()` / `HirItem::Function(function) if
function.template_params.is_empty()` arms), so an `EXPORT`ed open template never reaches the
`.mfp` export table — and nothing says so. The package author sees `Wrote package to
./build/packages/shapes.mfp`; the consumer sees `SYMBOL_UNKNOWN_IDENTIFIER: Package `shapes`
does not export `ident``, which points at the wrong project and the wrong cause.

**The single correct behavior a fix produces:** a top-level `EXPORT` on a declaration with
template parameters, in a `kind: "package"` project, is a located compile error at that
declaration (recommended wording: "an open template cannot be exported; publish concrete
wrappers — see `mfb spec language templates`"), the way `EXPORT_IN_EXECUTABLE` already refuses a
misplaced `EXPORT` at its line.

References:

- `mfb spec language templates` §3 "Current package limitation" and "Publishing a concrete
  template-backed API" (`identityInteger` wrapper pattern).
- `mfb spec language modules-and-packages` — `EXPORT` "is the flag that writes a symbol into
  the compiled `.mfp` public API".

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

`packages/shapes/src/lib.mfb` (package project with a description):

```
EXPORT FUNC ident OF T(v AS T) AS T
  RETURN v
END FUNC
EXPORT TYPE Box OF T
  v AS T
END TYPE
```

Consumer declaring the `file:packages/shapes` dependency, `src/main.mfb`:

```
IMPORT io
IMPORT shapes
FUNC main AS Integer
  io::print(toString(shapes::ident(5)))
  LET b = shapes::Box[1]
  io::print(toString(b.v))
  RETURN 0
END FUNC
```

- Observed:
  ```
  Wrote package to ./build/packages/shapes.mfp
  uses shapes - [Unsigned]
  ./src/main.mfb:4 error[2-201-0011 SYMBOL_UNKNOWN_IDENTIFIER]: identifier could not be resolved
                 Package `shapes` does not export `ident`.
  ./src/main.mfb:5 error[2-201-0011 SYMBOL_UNKNOWN_IDENTIFIER]: identifier could not be resolved
                 Package `shapes` does not export `Box`.
  ```
  No diagnostic for `packages/shapes/src/lib.mfb`.
- Expected: a located error at `lib.mfb:1` and `lib.mfb:4` when the package is built; the
  consumer never gets to its misleading report.

Contrast: the spec's wrapper pattern — `PRIVATE FUNC identity OF T` plus
`EXPORT FUNC identityInteger(v AS Integer)` — builds and the consumer's
`shapes::identityInteger(7)` prints `7` (measured in the same probe project).

## Root Cause

`src/monomorph/lower/mod.rs:into_project` filters open templates out of the lowered project by
construction; no pass checks `visibility == Export && !template_params.is_empty()`. The
`EXPORT_IN_EXECUTABLE` check (`src/ir/verify` / resolver, rule 2-203-0103) is the natural
sibling and runs on the right items, but only asks about the project kind.

## Goal

- An `EXPORT`ed template declaration in a package is a located error; the package does not build.
- `PUBLIC`/`PRIVATE` templates in a package stay legal (used by the package's own wrappers).

### Non-goals (must NOT change)

- Lifting the restriction (exporting open templates) — separate design.
- `EXPORT_IN_EXECUTABLE` behaviour.

## Blast Radius

- The `EXPORT` visibility check site — fixed by this bug (new rule).
- `tests/rt-behavior/packages/*` — audit for a package fixture that already exports a template
  (would start failing); none expected.

## Fix Design

Add a rule (e.g. `EXPORT_TEMPLATE_UNSUPPORTED`) next to `EXPORT_IN_EXECUTABLE`, fired for every
top-level `TYPE`/`UNION`/`FUNC` with non-empty `template_params` and `EXPORT` visibility in a
package project; message names the wrapper pattern. Add it to the rules table and
`mfb spec language templates` §3.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the syntax fixture (package project) expecting two located errors.

Acceptance: fixture builds clean today (no diagnostics) and therefore fails.
Commit: —

### Phase 2 — the fix

- [ ] New rule + check; spec §3 sentence naming the rule.

Acceptance: fixture passes; packages rt fixtures unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `cargo test --test rules_table`, `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

Acceptance: only the rules golden and the new fixture move.
Commit: —

## Validation Plan

- Regression test(s): the fixture above.
- Runtime proof: the probe package no longer builds; with the wrapper pattern it does.
- Doc sync: `src/docs/spec/language/03_templates.md` §3.
- Landing gate: rules table test, packages harness, artifact gate.
- Full tier: scheduled background run.

## Open Decisions

- Error vs warning. Recommend error: the export is a no-op either way, and a warning would
  still leave the consumer's misleading report.

## Summary

One new visibility rule; no semantic change.
