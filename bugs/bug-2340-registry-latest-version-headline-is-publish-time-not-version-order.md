# bug-2340: the registry's "latest version" (web headline, search `latestVersion`, Docs tab) is the most recently published active release, so after a backport it names `0.2.1` while `mfb pkg add` installs `1.10.0`

> **Cause (coordinator, phase 45).** `compare_versions` lives in the `mfb` binary crate and the registry's `Store::latest_active_version` orders by `published_at` in SQL. Fix: move the SemVer comparator to `mfb_wire::validation` (beside `validate_version`), have both the CLI and the registry call it, and order in Rust after the allowlisted query, so `pkg add` and the registry headline can never disagree.

Last updated: 2026-11-21
Effort: medium (1h–2h; the shared comparator has to move out of the `mfb` binary crate)
Severity: MED
Class: Correctness

Status: Open
Regression Test: (proposed) `repository/src/server/tests/publish.rs` — `latest_active_version_is_the_highest_version_not_the_latest_published` (publish `1.10.0`, then `0.2.1` → `1.10.0`)

Found by: bug-1807 fix (its Open Decision: "should the registry web headline follow the same version order?")

`repository/src/store/versions.rs:Store::latest_active_version` orders by `published_at`
(its doc comment said that mirrors the install client). bug-1807 changed `pkg add` to
take the highest version by `src/cli/resolve/mod.rs:compare_versions`, so the headline
("latest v…"), the search result's `latestVersion` and the Docs tab (which uses
`latest_active_version_docs`) now name a different release than `mfb pkg add` installs
after a backport.

**Correct behavior:** one definition of "latest" in the registry and the client: the
highest eligible version under the SemVer-precedence order of `compare_versions`
(`mfb spec tooling lockfile`, "Version ordering").

## Root Cause

`compare_versions` lives in the `mfb` binary crate (`src/cli/resolve/mod.rs`); the
`mfb_repository` crate cannot call it, and the store selects with a SQL
`ORDER BY published_at`. Fixing it means moving the comparator to a crate both depend on
(`mfb_wire::validation` is the natural home, beside `validate_version`) and ordering in
Rust after the allowlisted query, not in SQL.

## Goal

- `latest_active_version` returns the `compare_versions`-greatest `available`/`deprecated`
  version; the `mfb` client and the registry share the one comparator.

### Non-goals (must NOT change)

- The state allowlist (`available`, `deprecated`).
- `package_detail`'s unfiltered version listing.
