# bug-1806: `mfb pkg add <owner>#<pkg>@<version>` installs and pins whatever version the served blob is — a registry can answer `@1.10.0` with an older signed release and the add succeeds

Last updated: 2026-11-11
Effort: small (<1h)
Severity: HIGH
Class: Security (version substitution / downgrade on the explicit-version add path)

Status: Open
Regression Test: (proposed) `src/cli/pkg/tests/mod.rs` — `registry_add_refuses_a_blob_whose_header_version_differs_from_the_requested_version` (a fake index mapping `1.10.0` to the `0.1.0` blob must fail the add and leave `project.json`/`mfb.lock` untouched); end to end in the `tests/` package-add integration harness against a loopback `mfb-repo` whose `package_versions.hash` row is rewritten

Found by: bug hunt 2026-11-11 (h6)

The user names an exact version: `mfb pkg add alice#shape@1.10.0`. The client looks
`1.10.0` up in the registry's `/index`, downloads the blob that row's `hash` names, and
checks that the blob's header **ident** is `alice#shape` — but never that its header
**version** is `1.10.0`. It then writes the dependency with `version: header.version` and
`pin: true`. So a registry (or anyone holding its online key) that maps the `1.10.0` row to
the content hash of any older release the same owner ever signed — `0.1.0` here — gets
that older release installed, pinned, and locked, with exit 0 and no warning. The only
trace is the version number in the success line, which the user is unlikely to compare
with what they typed.

All the signature checks pass, because they bind the attestation and proof to the
ident/version **read out of the same file** (bug-491's analysis): the old release is a
genuine, correctly signed release. The index's version array is not signed (the known
withholding gap, bug-189 SUP-03 / the spec's "Current implementation deviation"), but
withholding a version only makes `@1.10.0` fail with "registry has no version `1.10.0`".
This bug is worse: the explicitly requested version is silently *replaced*. bug-491 closed
exactly this hole on `mfb pkg install` (header ident/version/name compared to the lock);
the `pkg add` path still compares the ident only. The floating `pkg add` (no `@version`)
is caught later, because the resolver's lock records the index version and `install`
compares the header against it (contrast below).

**Correct behavior:** `pkg add …@V` refuses, before writing anything, a downloaded blob
whose header version is not `V` (and, for a floating add, whose header version is not the
index row that was selected), naming both versions — the same three-way check
(`ident`, `version`, `name`) `resolve::install` applies against the lock.

References:

- `mfb spec package-manager repository-protocol`, "Install Path": "nothing is installed
  until every link verifies"; "The client picks the requested version (any
  non-blocked/legal-tombstoned state)".
- `mfb spec package-manager signing`, "The proof and the attestation": the statements pin
  "the exact package identity (ident + version)".
- `mfb spec tooling cli-reference`, "`pkg add` Pin Inference": `alice#shape@1.4.0` writes
  version `1.4.0`, pinned.
- bug-491 (completed): the same comparison added to `install`; its own text notes that
  the `pkg add` path compared the ident.

## Failing Reproduction

mfb and mfb-repo at HEAD f9945411b3 (`/tmp/bughunt-target/release/{mfb,mfb-repo}`), macOS
aarch64, a loopback registry with its data under `/tmp/bughunt/registry`:

```
mfb-repo --dbpath /tmp/bughunt/registry/repo.db --datapath /tmp/bughunt/registry/data --listen 127.0.0.1:47731 &
export MFB_HOME=/tmp/bughunt/registry/home MFB_REPO_URL=http://127.0.0.1:47731
mfb repo register alice && mfb repo auth alice
mfb init-pkg shape      # publish 0.1.0, 0.2.0, …, 1.10.0 with `mfb repo publish alice .`
# The malicious registry: the 1.10.0 row now names the 0.1.0 blob (0a6b92bf… = shape 0.1.0).
sqlite3 /tmp/bughunt/registry/repo.db \
  "update package_versions set hash='0a6b92bfdb80d294e14a45f9362c7ab93617d418ceab94dc6af78437cc2696e2' where id=5"   # id 5 = alice#shape 1.10.0
mfb init appA && cd appA
mfb pkg add 'alice#shape@1.10.0'; echo "exit $?"
grep -E 'requested|selected' mfb.lock
```

- Observed:

  ```
  Resolution:
    + shape 0.1.0 (available)
  Installed shape 0.1.0 (available)
  Added package shape 0.1.0 from alice#shape to ./project.json (pinned)
  exit 0
        "requested": "0.1.0",
        "selected": "0.1.0",
  ```

  `project.json` now pins `"version": "0.1.0"`, `"pin": true`.
- Expected: the add fails, e.g. `error: registry served alice#shape version 0.1.0 for the
  requested version 1.10.0; refusing to add`, and `project.json`, `mfb.lock` and
  `packages/` are unchanged.

Contrast (same tampered registry):

- `mfb pkg add 'alice#shape'` (floating) in a fresh project: the resolver selects `1.10.0`
  from the index, and `install` refuses — `error: package `shape` does not match mfb.lock:
  the registry served `alice#shape` version 0.1.0 (name `shape`), but the lock pins
  `alice#shape` version 1.10.0 (name `shape`); refusing to install`.
- `mfb pkg install` from an existing lock fetches by the locked hash and is unaffected.
- Serving another package's blob (`alice#ver`) under `alice#shape` is refused by the
  existing ident comparison.

## Root Cause

`src/cli/pkg/add.rs:add_package_from_registry`:

```rust
let chosen = select_index_version(&index, requested_version)?;
let blob = mfb_repository::client::fetch_blob(&repo_url, &chosen.hash)?;
let header = mfb_repository::package::parse_mfp_package(&blob)…;
if header.ident != full_ident { return Err(…) }        // ident only
…verify_registry_release(…, chosen, &blob, Anchor::FirstUse)  // content hash == chosen.hash: passes
let dependency = ProjectPackageDependency { version: header.version.clone(), pin, … };
```

`verify_registry_release` → `mfb_repository::trust::VerifiedChain::verify_release` checks
the content hash against the index row and the key/author, never the version. The
dependency is then built from `header.version`, so `apply_manifest_change`'s resolver pins
and locks the substituted version consistently with itself — the later `install`
comparison has nothing left to catch.

## Goal

- `pkg add …@V` fails with a message naming V and the served version when the header
  version is not V; nothing on disk changes.
- A floating `pkg add` likewise refuses a blob whose header version differs from the
  index row it was fetched for (today it is only caught later by `install`, after
  `project.json`/`mfb.lock` were already rewritten).

### Non-goals (must NOT change)

- The honest path: `pkg add …@V` with a matching blob still pins `V`.
- The pin inference table (`@version` implies `pin: true`, flags override).
- Do not "fix" it by writing `chosen.version` instead of `header.version` — that would
  record `1.10.0` over a 0.1.0 artifact; the artifact must be refused.

## Blast Radius

- `src/cli/pkg/add.rs:add_package_from_registry` — fixed by this bug.
- `src/cli/resolve/mod.rs:install` — already compares ident/version/name (bug-491).
- `src/cli/resolve/mod.rs:resolve` / `load_import_edges` — read import tables from blobs
  fetched by index hash without comparing the header version; the lock it writes records
  the index version, so `install` catches a mismatch afterwards. Latent: worth the same
  check so a mismatch is reported before the lock is written.
- `src/cli/pkg/update.rs` — writes the requested version and lets `resolve`/`install`
  check it; unaffected.

## Fix Design

After the ident comparison in `add_package_from_registry`, also require
`header.version == chosen.version` (and keep the ident check), returning an error that
names both. Reuse one helper with `install`'s three-way comparison so the two entry
points cannot drift again. Add the same check in `resolve` where a selection's blob is
first parsed, so a substituted blob is reported before `mfb.lock` is written.

## Validation Plan

- Regression test: the proposed unit test with a fake index; the integration harness
  case against a loopback registry with the rewritten row.
- Runtime proof: the reproduction above prints the refusal and leaves `appA` unchanged.
- Doc sync: `repository-protocol` "Install Path" — say the add binds the downloaded header
  to the requested ident **and version**.

## Summary

One missing comparison on the one install entry point that writes the version from the
artifact. Low fix risk; the interesting part is making `add` and `install` share the check.
