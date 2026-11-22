# bug-2340: the registry's "latest version" (web headline, search `latestVersion`, Docs tab) is the most recently published active release, so after a backport it names `0.2.1` while `mfb pkg add` installs `1.10.0`

> **Cause (coordinator, phase 45).** `compare_versions` lives in the `mfb` binary crate and the registry's `Store::latest_active_version` orders by `published_at` in SQL. Fix: move the SemVer comparator to `mfb_wire::validation` (beside `validate_version`), have both the CLI and the registry call it, and order in Rust after the allowlisted query, so `pkg add` and the registry headline can never disagree.

Last updated: 2026-11-21
Effort: medium (1h–2h; the shared comparator has to move out of the `mfb` binary crate)
Severity: MED
Class: Correctness

Status: Fixed (bug-staging-64)
Regression Test: `repository/src/store/tests/latest_version.rs` (`latest_active_version_is_the_highest_version_not_the_latest_published`, and its siblings for precedence, deprecated, ties, Docs and search) and `repository/src/server/tests/pages.rs` `package_detail_names_the_highest_release_not_the_latest_published`; 7 of them failed before the fix (`cargo test --release -p mfb_repository --lib -- latest_version package_detail_names_the_highest`)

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

## Fix (bug-staging-64)

- `compare_versions`, `is_prerelease` and their helpers (`split_version`, `compare_version_components`,
  `compare_prerelease_tags`) moved verbatim from `src/cli/resolve/mod.rs` to `wire/src/validation.rs`
  (`mfb_wire::validation`, beside `validate_version`). The CLI re-imports them
  (`pub(crate) use mfb_wire::validation::{compare_versions, is_prerelease}` in `src/cli/resolve/mod.rs`), so `select_node`,
  `pkg update` and `pkg add` call the same function as before. Their four unit tests moved with them to the wire crate unchanged
  (written by bug-1808/bug-1807 for the comparator; they protect SemVer precedence; the only dependents were the functions
  themselves).
- `Store::latest_active_version` (`repository/src/store/versions.rs`) now reads every `available`/`deprecated` release (the SQL
  allowlist is unchanged) and takes the maximum in Rust with `compare_versions`. `latest_active_release` is the one selection;
  `Store::search_packages` (`store/browse.rs`) called its own copy of the `ORDER BY created_at DESC LIMIT 1` query for the
  search result's `latestVersion`, published time and description, and now calls that selection, so the package page, the search
  result and the Docs tab (`latest_active_version_docs`, built on `latest_active_version`) cannot disagree with each other or
  with `pkg add`. The two callers keep their own fault messages (`failed to load latest active version`, `failed to prepare
  latest-version query`, `failed to read latest version`; `faults_versions.rs` and `faults_browse.rs` pin them and are unchanged).
- Spec: `package-manager repository-protocol` (new paragraph on the headline "latest version") and `tooling lockfile`
  ("Version ordering" names the registry as a user; citations repointed to `wire/src/validation.rs`).
- Not in scope, filed as bug-2400: the package detail's `author`/`url`/`description` and `/search`'s description match still use the
  most recently published release.

Existing goldens expected to move: none (no fixture or golden in `tests/`, `examples/` or `repository/tests` mentions
`latestVersion`, `latest_active_version` or the comparator: `grep -rln "latestVersion\|latest_active_version\|compare_versions"
tests examples scripts repository/tests` is empty).
