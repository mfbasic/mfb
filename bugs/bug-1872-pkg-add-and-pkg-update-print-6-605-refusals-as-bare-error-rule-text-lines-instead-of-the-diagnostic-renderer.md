# bug-1872: `pkg add` / `pkg update` print their 6-605 refusals as `error: PACKAGE_IDENT_REANCHORED: …` / `error: PACKAGE_IDENT_KEY_UNTRUSTED: …` — the rule name embedded in free text — instead of the `error[6-605-NNNN RULE]: headline` rendering every other command uses

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Diagnostics (rule codes absent; same rule rendered two different ways by two commands)

Status: Open
Regression Test: (proposed) `tests/cli/` registry harness — after `mfb-repo reanchor` of the owner, `mfb pkg update` and a fresh `mfb pkg add <ident>` must print `error[6-605-0008 PACKAGE_IDENT_REANCHORED]` / `error[6-605-0003 PACKAGE_IDENT_KEY_UNTRUSTED]` with the registry headline, not `error: PACKAGE_…:`

Found by: bug hunt 2026-11-11 (c8)

`mfb build` and `mfb pkg verify` render a trust refusal through the diagnostic renderer:
`error[6-605-0008 PACKAGE_IDENT_REANCHORED]: owner ident changed with no chain link from the
pinned key; verify out-of-band` followed by the detail. The resolver used by `pkg add` and
`pkg update` formats the same refusal as a `String` that *starts with the rule name* and
hands it to the generic `error: {err}` printer. The result has no numeric code, no headline,
and a different shape from the same rule elsewhere, so log scrapers keyed on `6-605-` or on
`error[` miss it, and the user does not get the registry-provided headline that explains what
"re-anchored" means.

**The single correct behavior a fix produces:** `pkg add`/`pkg update` route rule-bearing
refusals through `rules::show_general_diagnostic(rule, detail)` so they print exactly as the
build prints them.

References:

- `mfb spec diagnostics` → rendering: a diagnostic is `<path:line >error[<code> <RULE>]:
  <headline>` + indented detail; unlocated ones omit the path. `show_general_diagnostic` is the
  renderer every other 6-605 emitter uses (`src/cli/build/packages.rs`, `src/cli/pkg/verify.rs`,
  `src/cli/pkg/publish.rs`).
- `mfb spec diagnostics rule-codes` `6-605-0008`, `6-605-0003`, `6-605-0009`.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64),
`MFB_HOME=/tmp/bughunt/pkgrules/home`, `MFB_REPO_URL=http://127.0.0.1:47790` (private
`mfb-repo`, owner `alice`, `alice#tinypkg@0.1.0` installed and pinned in
`/tmp/bughunt/pkgrules/sapp`). The operator then re-anchored the owner:
`mfb-repo reanchor --owner alice --ident-key <fresh key>`.

```
$ cd /tmp/bughunt/pkgrules/sapp && mfb pkg update
error: PACKAGE_IDENT_REANCHORED: refusing to lock `alice#tinypkg`@0.1.0: the pinned identKey (fingerprint 85c7f707…a200) is on no owner's ident chain for alice#tinypkg: the ident changed with NO chain link from it
$ cd /tmp/bughunt/pkgrules/ra && mfb pkg add alice#tinypkg
error: PACKAGE_IDENT_KEY_UNTRUSTED: refusing to add `alice#tinypkg`@0.2.0: release 0.2.0 is signed by an ident key (fingerprint 85c7f707…a200) that is not trusted for `alice`
```

- Observed: bare `error: <RULE>: <text>` lines; no `6-605-0008` / `6-605-0003`, no headline.
- Expected (as `mfb build` prints for the same condition, measured on
  `/tmp/bughunt/pkgrules/t3`):

```
error[6-605-0003 PACKAGE_IDENT_KEY_UNTRUSTED]: package identKey does not match the pinned trust anchor
               package `tinypkg` failed verification (…); refusing to build
```

The same bare rendering carries the rollback string (bug-1871: `error: registry log
ROLLBACK: …`), which has no rule name at all.

## Root Cause

The resolver's trust path (`src/cli/resolve/` — `close_dependency_set` /
`apply_closed_manifest` and the trust helpers they call) returns `Err(format!(
"PACKAGE_IDENT_REANCHORED: refusing to lock …"))`-style strings; `src/cli/pkg/add.rs` and
`src/cli/pkg/update.rs` print `Err(err)` with `eprintln!("error: {err}")`. The rule is text,
never a `show_general_diagnostic` call. (`grep -rn '"PACKAGE_IDENT_REANCHORED' src/cli` shows
the renderer call only in `src/cli/pkg/verify.rs` and `src/cli/build/packages.rs`.)

## Goal

- Resolver refusals carry `(rule, detail)` and the `pkg add`/`pkg update` entry points render
  them with `show_general_diagnostic`; the exit status stays 1.

### Non-goals (must NOT change)

- Which conditions are refused, or the detail text after the rule name.

## Blast Radius

- `src/cli/pkg/add.rs`, `src/cli/pkg/update.rs`, `src/cli/resolve/closure.rs` — fixed by
  this bug.
- `src/cli/pkg/verify.rs`, `src/cli/build/packages.rs`, `src/cli/pkg/publish.rs` — already
  render through the diagnostic renderer; unaffected.
- bug-1871 (`REGISTRY_LOG_ROLLBACK`) — shares the printer; fixing the printer alone does not
  fix 1871 because that string carries no rule name.
