# bug-941: `mfb audit --locked` always fails a project with no registry dependencies, the state where `pkg update` deletes `mfb.lock`

Last updated: 2026-11-07
Effort: small (<1h)
Severity: MEDIUM
Class: Footgun

Status: Fixed
Regression Test: `src/audit/collect/findings/tests/mod.rs` `an_absent_lock_with_nothing_to_lock_is_no_finding_under_locked`, `src/audit/tests/exits.rs` `locked_without_a_lock_exits_zero_when_nothing_needs_locking`; acceptance fixture `tests/syntax/packages/audit-locked-missing` (a fresh `mfb init`-shaped project, `--locked`)

**Owner decision (2026-10-05):** with zero registry dependencies, a missing `mfb.lock` raises no finding under
`--locked`, and audit exits 0. A present lock is checked as today. A project that does declare
registry dependencies keeps `AUDIT-LOCK-MISSING` under `--locked`. The lockfile and audit spec
topics agree on this.

Two spec topics disagree, and the code follows the one that makes `--locked`
impossible to satisfy:

- The lockfile topic says a project with no registry dependencies "has nothing to
  lock". It says "An absent lock is a valid, correctly configured state, not a
  missing file", and that `mfb pkg update` "removes a stale `mfb.lock`". Measured:
  `pkg update` deletes the lock and prints `No registry dependencies to resolve;
  mfb.lock is not needed.`
- The `--locked` policy table (same topic) and the audit-format catalogue raise
  `AUDIT-LOCK-MISSING` (**error**) whenever `--locked` is set and `mfb.lock` is
  absent, with no exception for a project that needs no lock.

So `mfb audit --locked`, the documented CI gate, fails (exit 1) on every freshly
`mfb init`-ed project, on every project whose packages are all local `file://`
copies, and after `mfb pkg remove` takes the last registry dependency. The user
cannot fix it: the only command that would write the lock deletes it again. A CI
pipeline has to drop `--locked`, which also drops the staleness gate for projects
that do have registry dependencies.

**Proposed behavior (UNCLEAR, owner decision):** with zero registry dependencies,
an absent `mfb.lock` raises no finding under `--locked`. A present one is checked
as today, or reported as unneeded. The alternative is to keep the error and make
`pkg update` write an empty lock. That contradicts the lockfile topic's "absent lock
is a valid state" and bug-925's direction.

References:

- `src/docs/spec/tooling/03_lockfile.md` *Projects with no registry dependencies*
  and *`--locked` policy* (row "`mfb.lock` absent | no finding |
  `AUDIT-LOCK-MISSING`, severity **error**").
- `src/docs/spec/tooling/04_audit-format.md` finding table row `AUDIT-LOCK-MISSING`.
- `src/docs/spec/tooling/07_cli-reference.md` command table: `audit` exits `1` on
  error findings.
- Related, not a duplicate: bug-925 (`pkg install` with no registry deps but a
  leftover lock).


## Cause (coordinator, bug-staging-34)

- Rule: a project needs `mfb.lock` exactly when it declares registry dependencies (lockfile topic; owner decision 2026-10-05 in this doc).
- Where: `src/audit/collect/findings.rs:lockfile_findings` raises `AUDIT-LOCK-MISSING` from `locked && !present` alone, while `src/cli/resolve.rs` decides the same question with `registry_dependency_count`.
- Fix: both sides ask one shared predicate (move or reuse `registry_dependency_count`, never a second copy); with zero registry dependencies an absent lock raises nothing under `--locked`. Update the `--locked` policy table in `03_lockfile.md` and the `AUDIT-LOCK-MISSING` row in `04_audit-format.md`.

## Failing Reproduction

```
mfb init /tmp/nolock && cd /tmp/nolock
mfb pkg update;            echo "update=$?"; ls
mfb audit --locked >/dev/null; echo "audit=$?"
mfb audit --locked | grep AUDIT-LOCK
```

- Observed (binary /tmp/hardening/mfb-head, HEAD 28a15a153):
  ```
  No registry dependencies to resolve; mfb.lock is not needed.
  update=0
  project.json  src
  audit=1
    error AUDIT-LOCK-MISSING mfb.lock is required by --locked but was not found (mfb.lock)
  ```
  The JSON report has `"lockfile": {"present": false, "locked": true, …}`.
- Expected: `audit=0` with no `AUDIT-LOCK-*` finding, because the project declares
  no registry dependency and the toolchain itself says no lock is needed.

Contrast: a project with one `file://` package (`mfb pkg add
file:///…/k1.mfp`) behaves the same (`AUDIT-LOCK-MISSING`, exit 1). Without
`--locked`, both report `Lockfile: absent` and no finding.

## Root Cause

`src/audit/collect/findings.rs:lockfile_findings` emits `AUDIT-LOCK-MISSING`
whenever `lockfile.locked && !lockfile.present`. It does not consult the registry-dependency
count, which `src/cli/resolve.rs` uses (`registry_dependency_count`) to decide that
no lock is needed.

## Goal

- The audit and the lock-writing commands agree on when a lock is required.
- A fresh `mfb init` project passes `mfb audit --locked`.

### Non-goals (must NOT change)

- `AUDIT-LOCK-MISSING`, `-STALE` and `-MALFORMED` for projects that do declare
  registry dependencies.

## Blast Radius

- `lockfile_findings` is fixed by this bug.
- `03_lockfile.md` *`--locked` policy* table and `04_audit-format.md` row: the spec
  text changes with the fix.
- `src/cli/resolve.rs:install` has the inverse inconsistency (filed as bug-925).

## Fix (bug-staging-34)

`is_registry_dependency` and `registry_dependency_count` moved from
`src/cli/resolve/closure.rs` to `src/manifest/package.rs` (beside
`project_package_dependency`), unchanged; the resolver imports them from there, and
`src/audit/collect/findings.rs:lockfile_findings` raises `AUDIT-LOCK-MISSING` only when
`registry_dependency_count(manifest) > 0`. One predicate, no second copy.

- Tests: the two new tests above were RED with the predicate disabled and GREEN with it.
  `lock_missing_when_required` and `src/audit/tests/exits.rs:an_error_finding_exits_one` used a
  project with no registry dependency to stand for "a lock is required", which the owner
  decision above disproves; each now declares one registry dependency
  (`ada#shape`), keeping the behaviour they protect (missing required lock = error, exit 1).
- CLI: `mfb init` + `mfb pkg update` + `mfb audit --locked` exits 0 with no `AUDIT-LOCK-*`
  line (the pre-change binary exits 1).
- Golden expected to move (not regenerated): `tests/syntax/packages/audit-locked-missing/golden/audit_locked_missing.audit`,
  its `--locked` run. The fixture declares no packages, so `lockfile_findings` no longer
  raises `AUDIT-LOCK-MISSING`: `errors: 1` -> `errors: 0`, the `Findings:` block with the
  `AUDIT-LOCK-MISSING` line goes away, `[exit 1]` -> `[exit 0]`
  (`scripts/test-accept.sh target/release/mfb /tmp/bs34a-accept2 'audit-*'`: that one mismatch,
  the other 9 pass).
- Spec: `03_lockfile.md` (presence table, `--locked` policy table, the shared predicate) and
  `04_audit-format.md` (`--locked` row, `AUDIT-LOCK-MISSING` row); man `tooling/audit.md`
  `--locked` row.
