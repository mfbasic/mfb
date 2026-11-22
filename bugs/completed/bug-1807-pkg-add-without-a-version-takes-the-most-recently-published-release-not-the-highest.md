# bug-1807: `mfb pkg add <owner>#<pkg>` takes the most recently *published* release as "newest" — after a backport, `--pin` pins `0.2.1` over `1.10.0`, and a floating add records the backport as its ABI floor while installing `1.10.0`

> **Cause (coordinator, phase 42).** `select_index_version` (`src/cli/pkg/`) implements 'newest' as the greatest `publishedAt`, so a published backport outranks a higher version. Fix: 'newest' is the highest version by the one comparator 1808 makes correct (`compare_versions`), among available/deprecated entries; publication time is at most the tie-break. Depends on 1808.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness

Status: Fixed (bug-staging-61, agent A)
Regression Test: `src/cli/pkg/tests/mod.rs` — `select_index_version_floating_picks_the_highest_version_not_the_latest_published`

Found by: bug hunt 2026-11-11 (h6)

A versionless `mfb pkg add alice#shape` picks "the newest version whose state is
available or deprecated". `select_index_version` implements "newest" as the greatest
`publishedAt`, not the greatest version. Publishing a maintenance release of an old line
(`0.2.1` after `1.10.0`) — the normal backport workflow — therefore changes what a plain
add means:

- `mfb pkg add alice#shape --pin` pins **0.2.1**, two major lines behind `1.10.0`.
- `mfb pkg add alice#shape` writes `version: 0.2.1` as the ABI floor and reports
  `Added package shape 0.2.1 … (floating)`, while the resolver — which does compare
  versions (`resolve::compare_versions`) — installs `1.10.0`. The printed version, the
  recorded floor and the installed release all disagree.

The three selection sites of one CLI use two orderings: `pkg add` (publish time),
`resolve::select_node` and `pkg update <ident>` (version order — `pkg update alice#shape
--yes` on the `--pin` project moves it to the highest release, 2.0.0, at once). Equal
`publishedAt` seconds (several publishes in one second) are broken by index order, so the
pick is also unstable for fast publishers.

**Correct behavior:** a versionless add picks the highest eligible release by the same
`compare_versions` order the resolver and `pkg update` use (ties impossible), so `--pin`
pins the newest version and a floating add's floor is the version it installs.

References:

- `mfb spec tooling cli-reference`, "`pkg add` Pin Inference": `mfb pkg add alice#shape`
  writes "newest floating-eligible", `--pin` the same "newest"; "Version selection":
  stage 2 "Newer — strictly greater than the currently declared version" (version order).
- `mfb spec tooling lockfile`: "The resolver picks, for every dependency, the **highest**
  install-eligible version".
- `mfb spec package-manager repository-protocol`, "Package Index": "for a floating add, the
  newest version whose state is available or deprecated".
- Note: `repository/src/store/versions.rs:latest_active_version` says it orders "by
  publish time, not semver — `max_by_key(published_at)` is how the install client
  selects" — the registry web UI copies this client choice, so fixing the client means
  deciding the web headline too (Open Decisions).

## Failing Reproduction

mfb and mfb-repo at HEAD f9945411b3, loopback registry (`MFB_REPO_URL=http://127.0.0.1:47731`,
`MFB_HOME=/tmp/bughunt/registry/home`). Publish `alice#shape` `0.1.0, 0.2.0,
1.0.0-beta.1, 1.0.0, 1.10.0, 1.9.0` (`mfb repo publish alice .` per version), wait a
second, then publish `0.2.1`:

```
mfb init app2  && cd app2  && mfb pkg add 'alice#shape' --pin
mfb init app2b && cd app2b && mfb pkg add 'alice#shape' && grep selected mfb.lock
```

- Observed:

  ```
  Resolution:
    + shape 0.2.1 (available)
  Installed shape 0.2.1 (available)
  Added package shape 0.2.1 from alice#shape to ./project.json (pinned)

  Resolution:
    + shape 1.10.0 (available)
  Installed shape 1.10.0 (available)
  Added package shape 0.2.1 from alice#shape to ./project.json (floating)
        "selected": "1.10.0",
  ```

  Before `0.2.1` existed, the same `--pin` add pinned `1.9.0` (published after `1.10.0`),
  not `1.10.0`.
- Expected: `--pin` pins `1.10.0`; the floating add records and prints `1.10.0`.

## Root Cause

`src/cli/pkg/add.rs:select_index_version`:

```rust
index.versions.iter()
    .filter(|entry| state_is_floating_eligible(&entry.state))
    .max_by_key(|entry| entry.published_at)
```

`src/cli/resolve/mod.rs:select_node` and `src/cli/pkg/update.rs:select_update_version`
order with `compare_versions`.

## Goal

- `select_index_version(index, None)` returns the `compare_versions`-greatest eligible
  release; the existing `select_index_version_floating_picks_newest_eligible` test still
  holds.

### Non-goals (must NOT change)

- Exact `@version` selection, state eligibility (yanked pin-only, blocked/tombstoned never).
- The resolver's own selection.

## Blast Radius

- `src/cli/pkg/add.rs:select_index_version` — fixed by this bug.
- `repository/src/store/versions.rs:latest_active_version` (web headline, search
  `latestVersion`, docs tab) — same publish-time order by deliberate mirroring; changes
  only if the Open Decision says so.
- `src/cli/resolve/mod.rs:select_node`, `src/cli/pkg/update.rs:select_update_version` —
  already version-ordered.

## Fix Design

Replace `max_by_key(published_at)` with `max_by(|a, b| compare_versions(&a.version,
&b.version))`. Whatever bug-1808 decides about prerelease ordering applies here through
the shared comparator.

## Open Decisions

- Should the registry web headline ("latest v…") follow the same version order? Recommended
  yes, so the page and `pkg add` agree, as the `latest_active_version` comment intends.

## Summary

A one-line ordering change in the client; the only judgment call is whether the server's
headline follows.

## Fix (bug-staging-61, agent A)

`select_index_version` (`src/cli/pkg/add.rs`) takes `max_by(compare_versions)` over the
floating-eligible entries: the comparator bug-1808 made correct, shared with
`select_node` and `select_update_version` (one ordering, no second one added). Ties are
impossible (the comparator is total), so equal `publishedAt` seconds no longer make the
pick index-order dependent.

A versionless add can therefore pick a pre-release when it is the highest version; the
recorded floor is then a pre-release, which the 1808 rule treats as permission to float
onto pre-releases. Preferring a stable release for a versionless add is a separate
contract the bug doc does not settle.

Open Decision (web headline): not changed here. `Store::latest_active_version`
(`repository/`) cannot call `compare_versions` (it lives in the `mfb` binary crate), so
following it needs the comparator moved to a shared crate; filed as bug-2340, and the
stale "this is how the install client selects" comment now says so.

Also seen, not changed: `src/cli/pkg/publish.rs` (`pkg publish --check` ABI comparison)
compares against `max_by_key(published_at)`, i.e. "the latest publication" rather than
the highest version; that is a different question (what changed since the last
publication), left as is.

Goldens expected to move: none.

Spec: `mfb spec tooling cli-reference` (pin inference table), `mfb spec package-manager
repository-protocol` (index selection), `mfb spec tooling lockfile` "Version ordering".
