# bug-1705: `mfb pkg add` exits 1, not 2, for the usage errors the spec assigns exit 2 — `--no-pin` on a `file://` target ("a usage error") and a target that is neither a `file://` URL nor an `<owner>#<package>` ident

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Spec drift (exit-code contract; scripts keying on 2 vs 1 misclassify a bad invocation as a failed add)

Status: Open
Regression Test: (proposed) tests/cli/pkg-add-usage-exit-codes — `mfb pkg add file:///…/x.mfp --no-pin` and `mfb pkg add bogus` both exit 2; `--pin --no-pin` (already 2) and a missing file (1) as contrast

Found by: bug hunt 2026-11-11 (K)

`mfb spec tooling` ("`pkg` and `repo` Subcommands" and the exit-code table) gives `pkg add`
"0 ok; 2 usage; 1 failed", and the "`pkg add` Pin Inference" section says: "A file:// add is
always pin: true and --no-pin on one is a usage error". The implementation exits 1 for that
case and for a malformed target, while `--pin --no-pin`, a missing argument and an unknown
flag exit 2 — so the usage class is split across both codes.

**The single correct behavior a fix produces:** every invocation the spec calls a usage error
exits 2 (`--no-pin` on `file://`, malformed target), leaving 1 for runtime failures (file
does not exist, already declared, closure cannot be located).

References:

- `mfb spec tooling` — exit-code table row `pkg add … 0 ok; 2 usage; 1 failed`; "`pkg add` Pin Inference": "--no-pin on one is a usage error"; "Each subcommand's arity error and the fallthrough unknown pkg command exit 2; runtime failures exit 1."

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`, macOS aarch64, inside a fresh `mfb init` project, `U=file:///tmp/bughunt/pkg/shapes/shapes.mfp` an existing unsigned package).

| invocation | stderr | observed exit | spec |
| --- | --- | --- | --- |
| `mfb pkg add $U --no-pin` | `error: mfb pkg add --no-pin cannot apply to a file:// package: there is no registry version stream to float along` | **1** | 2 (usage) |
| `mfb pkg add bogus` | `error: mfb pkg add expects a file:// URL or an <owner>#<package>[@version] ident, got `bogus`` | **1** | 2 (usage) |
| `mfb pkg add /tmp/…/shapes.mfp` (no scheme) | same "expects a file:// URL …" | **1** | 2 (usage) |
| `mfb pkg add file:local.mfp` | same | **1** | 2 (usage) |
| `mfb pkg add $U --pin --no-pin` | `error: mfb pkg add cannot take both --pin and --no-pin` | 2 | 2 ✓ |
| `mfb pkg add` | `error: mfb pkg add requires exactly one <url>` | 2 | 2 ✓ |
| `mfb pkg add $U --wat` | `error: unknown flag `--wat`` | 2 | 2 ✓ |
| `mfb pkg add file:///tmp/bughunt/pkg/nonexist.mfp` | `error: package file '…' does not exist` | 1 | 1 ✓ (runtime) |
| `mfb pkg add $U --pin` | `Added package shapes 0.1.0 to ./project.json (pinned)` | 0 | 0 ✓ |

Sibling subcommands measured as contrast: `pkg validate`, `pkg info`, `pkg doc` with no argument all exit 2.

## Root Cause

`src/cli` `run_pkg_command`'s add path (the function that prints "expects a file:// URL or an
<owner>#<package>[@version] ident" and "--no-pin cannot apply to a file:// package") returns
through the generic runtime-failure exit (1) rather than the usage exit (2) that the
`--pin --no-pin` and arity branches use. Grep: `rg -n "cannot apply to a file://" src/cli`.

## Goal

- The two usage branches exit 2.

### Non-goals (must NOT change)

- Messages; exit 1 for real failures; the pin-inference semantics.

## Blast Radius

- `src/cli` pkg add argument validation — fixed by this bug.
- `pkg update <ident>` with a malformed ident (`error: registry ident must use <owner>#<package>`, exit 1 observed) — same class, same fix if the spec's "2 usage" applies (it does: `pkg update … 0 ok; 2 usage; 1 conflict or failed`).

## Fix Design

Return the usage exit from the target-shape and `--no-pin`-on-file branches; add the two
cases to the CLI exit-code test.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] CLI test asserting exit 2 for the two invocations (fails at HEAD with 1).

Commit: —

### Phase 2 — the fix

- [ ] Change the exit code in the two branches (and `pkg update`'s malformed-ident branch).

Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `cargo test --test <cli exit-code test>`; `scripts/test-accept.sh`.

Commit: —

## Validation Plan

- Regression test: the CLI test.
- Runtime proof: the table above re-run shows 2 in the first four rows.
- Doc sync: none (spec already states the contract).

## Open Decisions

- None.

## Summary

Exit-code plumbing only; no behavior beyond the status byte changes.
