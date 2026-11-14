# bug-1810: `mfb pkg install` applies `mfb.lock` entries that contradict `project.json` — a lock-only edit installs another publisher's package under a declared name, or a release below the declared ABI floor, and reports success

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Security (supply chain: the lock is not bound to the manifest it claims to lock)

Status: Open
Regression Test: (proposed) `src/cli/resolve/tests/` — `install_refuses_a_lock_entry_whose_ident_or_key_differs_from_project_json` and `install_refuses_a_floating_selection_below_the_declared_floor`

Found by: bug hunt 2026-11-11 (h6)

`mfb pkg install` treats `mfb.lock` as authoritative for everything except the request
tuple that `projectHash` covers. `projectHash` hashes `project.json`'s
`(name, ident, version, pin, source)` — it says nothing about the lock's own
`ident`/`selected`/`hash`/`identKey` fields. `install` then:

- fetches the locked `hash`, compares the blob's header to the **lock's**
  `ident`/`selected`/`name`, and verifies it against the **lock's** `identKey` — never
  against the `ident` and `identKey` pin `project.json` declares for that name;
- never checks that a floating dependency's `selected` is at least its declared
  `version` (the ABI floor).

A change that touches only `mfb.lock` (the file reviewers skip in a pull request; the
install code itself notes "`package.name` comes from `mfb.lock`, which an attacker who
ships a repo controls") therefore keeps `projectHash` valid and makes `pkg install`:

1. install `bob#shape@9.9.9` — a different owner's package that happens to be named
   `shape` — as `packages/shape.mfp` for a project that declares `alice#shape` pinned to
   alice's key: `Installed shape 9.9.9 (available)`, exit 0. The next `mfb build` refuses
   it as `[Tampered]` (`PACKAGE_IDENT_KEY_UNTRUSTED`), so the build is the only gate; the
   good `packages/shape.mfp` has already been overwritten.
2. install `alice#shape@0.1.0` for a dependency declared floating with floor `0.2.1`:
   exit 0, and `mfb build` accepts it (`uses shape - [Verified]`). Only
   `mfb audit --locked` warns (`AUDIT-DEP-OUTDATED`, 0 errors). A registry-free downgrade
   below the floor the manifest promises.

**Correct behavior:** before fetching, `install` refuses a lock entry whose `ident` is not
the `project.json` ident for that `name`, whose `identKey` is not the declared pin (or a
key the pin reaches — the same chain rule `pkg verify` applies), whose `requested` is not
the declared `version`, or whose `selected` is below the declared floor
(`compare_versions(selected, version) < 0`) / differs from a pinned version.

References:

- `mfb spec tooling lockfile`: install "re-verif[ies] the trust chain against the locked
  `identKey`"; "`requested` is the declared version/ABI anchor"; drift is classified only
  "on a `projectHash` mismatch".
- `mfb spec tooling project-manifest` (`identKey`): "the pinned ident public key — the trust
  anchor … every later build verifies the installed `.mfp` against this pin".
- `mfb spec tooling cli-reference`, "`pkg add` Pin Inference": "Under `pin: false`,
  `version` is an ABI floor".
- bug-491 (completed): bound the fetched blob to the lock; this is the next link — the
  lock to the manifest.

## Failing Reproduction

mfb and mfb-repo at HEAD f9945411b3, loopback registry (`MFB_REPO_URL=http://127.0.0.1:47731`,
`MFB_HOME=/tmp/bughunt/registry/home`). `app2b` is a project created with
`mfb pkg add 'alice#shape'` (floating, floor `0.2.1`, locked `1.10.0`, identKey alice's
`ed25519:7rQRK69-…`). bob publishes his own package `bob#shape@9.9.9` whose
`project.json` `name` is `shape`.

Case 1 — another owner's package:

```
cp -r app2b appL && cd appL && rm -rf build packages
# edit only mfb.lock: ident bob#shape, selected 9.9.9, hash a58e6dfd… (bob#shape 9.9.9),
# identKey/identFingerprint = bob's
mfb pkg install; echo "install exit $?"
mfb build .
```

```
Installed shape 9.9.9 (available)
install exit 0
uses shape - [Tampered]
error[6-605-0003 PACKAGE_IDENT_KEY_UNTRUSTED]: package identKey does not match the pinned trust anchor
               package `shape` failed verification (the package identKey does not match the identKey pinned in project.json); refusing to build
```

Case 2 — below the floor:

```
cp -r app2b appM && cd appM && rm -rf build packages
# edit only mfb.lock: selected 0.1.0, hash 0a6b92bf… (alice#shape 0.1.0)
mfb pkg install; echo "install exit $?"
mfb build -q .
mfb audit --locked . | grep -E 'AUDIT-(DEP|LOCK)|errors'
```

```
Installed shape 0.1.0 (available)
install exit 0
uses shape - [Verified]
Wrote executable to ./build/app2b.out
  errors: 0
  warning AUDIT-DEP-OUTDATED package `shape` does not satisfy requested version 0.2.1
```

- Expected: both `pkg install` runs fail before fetching, naming the field of the lock
  entry that contradicts `project.json`; nothing in `packages/` changes.

## Root Cause

`src/cli/resolve/mod.rs:install`: after `projectHash` (which `crate::audit::project_hash`
computes from the manifest only) matches, the loop uses `package.ident`, `package.selected`,
`package.name` and `package.ident_key` from the lock with no lookup of the manifest entry;
`install_verified_package(&packages_dir, &package.name, &blob, Some(&package.ident_key))`
anchors on the lock's key. `src/cli/resolve/drift.rs:classify_drift` (the only
manifest-vs-lock comparison) runs only on a hash mismatch.

## Goal

- `install` cross-checks every lock entry against the manifest's declaration of the same
  `name` (ident, requested == version, pin semantics, floor, identKey reachable from the
  pin) and fails on any contradiction, before any fetch.

### Non-goals (must NOT change)

- A legitimate lock whose `identKey` differs from the pin through a verified rotation or
  transfer (the resolver rewrites the pin in that case, so manifest and lock agree).
- The bug-491 header-vs-lock comparison.

## Blast Radius

- `src/cli/resolve/mod.rs:install` — fixed by this bug.
- `src/build` package classification (`[Tampered]`) — already catches case 1; unaffected.
- `src/audit` `--locked` — reports case 2 as a warning only; whether it should be an error
  is an Open Decision.

## Open Decisions

- Should `mfb audit --locked` make an installed release below a floating floor an error?
  Recommended yes once `install` refuses to produce that state.

## Summary

The lock is checked against the blob and the blob against the lock, but the lock is never
checked against the manifest. Small code, but it touches the install gate every CI run
goes through.
