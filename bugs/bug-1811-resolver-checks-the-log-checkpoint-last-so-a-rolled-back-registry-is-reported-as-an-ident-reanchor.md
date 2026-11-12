# bug-1811: the resolver verifies the transparency-log checkpoint only after selection and trust checks, so a rolled-back registry is reported as `PACKAGE_IDENT_REANCHORED` ("verify out of band") instead of `registry log ROLLBACK`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Security (wrong diagnosis of a registry attack; work done on unverified state)

Status: Open
Regression Test: (proposed) `tests/` package-resolution harness — restore an older registry database after a transfer and run `mfb pkg update` in a project whose pin moved across the transfer; stderr must name `registry log ROLLBACK`

Found by: bug hunt 2026-11-11 (h6)

`mfb pkg update` / `pkg add` (through `resolve`) fetch every `/index`, select versions,
download blobs, and run the full transfer-chain trust check before they contact the log.
`client::verify_log_consistency` — the rollback/fork gate — is the last call in
`resolve`. When the registry has been rolled back, the earlier steps fail first with an
error that blames the package owner:

```
error: PACKAGE_IDENT_REANCHORED: refusing to lock `alice#shape`@1.10.0: the pinned identKey (fingerprint 67ec81…) is on no owner's ident chain for alice#shape: the ident changed with NO chain link from it
```

The spec's remedy for that code is to "verify out-of-band" and re-add — i.e. it invites the
user to re-establish trust from first use against the very registry that just served a
rolled-back state. The real cause, which the client is fully able to detect, is never
shown. A project whose pin was not affected by the rolled-back history gets the correct
`registry log ROLLBACK: checkpoint size 22 is smaller than the pinned size 27` from the same
registry state, so the diagnosis depends on which project happens to be resolved.

**Correct behavior:** `resolve` fetches and verifies the checkpoint (rollback, fork,
consistency) **before** it reads any index or blob, so a rolled-back or forked registry is
always reported as `REGISTRY_LOG_ROLLBACK`/fork and no trust verdict is computed from its
data.

References:

- `mfb spec package-manager repository-protocol`, "Transparency Log": "a smaller size is a
  ROLLBACK and the same size with a different root is a FORK, both hard errors";
  "Ident Rotation": `PACKAGE_IDENT_REANCHORED` "telling the user to verify out-of-band".
- `mfb spec tooling cli-reference`: `repo publish` refuses "to upload at all if the
  checkpoint fetch detects a rollback or fork (REGISTRY_LOG_ROLLBACK)" — the publish path
  already checks first.

## Failing Reproduction

mfb and mfb-repo at HEAD f9945411b3, loopback registry (`MFB_REPO_URL=http://127.0.0.1:47731`,
`MFB_HOME=/tmp/bughunt/registry/home`).

1. Back up the registry database (`sqlite3 repo.db ".backup repo.good.db"`) while
   `alice#shape` is owned by alice.
2. `mfb repo transfer 'alice#shape' bob`, `mfb repo transfer-accept 'alice#shape@bob'`,
   bob publishes `2.0.0`; in `app1` (floating on `alice#shape`) `mfb pkg update` moves the
   pin to bob's key with `notice: ownership of alice#shape moved to bob through a signed
   transfer`. The client's pinned checkpoint is now size 27.
3. Stop the server, put `repo.good.db` back (checkpoint size 22), restart.

```
cd app1  && mfb pkg update; echo "exit $?"
cd app2b && mfb pkg update; echo "exit $?"     # a project still pinned to alice
```

- Observed:

  ```
  error: PACKAGE_IDENT_REANCHORED: refusing to lock `alice#shape`@1.10.0: the pinned identKey (fingerprint 67ec819e5b7184041f542046364482f4599f53485e2e81f4fdebf702beb20032) is on no owner's ident chain for alice#shape: the ident changed with NO chain link from it
  exit 1
  error: registry log ROLLBACK: checkpoint size 22 is smaller than the pinned size 27
  exit 1
  ```

- Expected: both print `registry log ROLLBACK: checkpoint size 22 is smaller than the pinned
  size 27`.

## Root Cause

`src/cli/resolve/mod.rs:resolve`: the per-dependency `client::fetch_index`, the selection
fixpoint (`select_node`, `load_import_edges` → `fetch_blob`) and
`super::pkg::verify_registry_release` all run before
`let checkpoint = client::verify_log_consistency(&repo_url, &paths)?;` near the end.
`src/cli/pkg/add.rs:add_package_from_registry` likewise runs `verify_registry_release` before
`apply_manifest_change` reaches `resolve`.

## Goal

- The checkpoint is verified first in `resolve` and in `add_package_from_registry`; the
  reproduction prints ROLLBACK for both projects.

### Non-goals (must NOT change)

- The checkpoint recorded in `mfb.lock` (it may be the one fetched first).
- The REANCHORED verdict for a genuine re-anchor on an honest registry.

## Blast Radius

- `src/cli/resolve/mod.rs:resolve`, `src/cli/pkg/add.rs:add_package_from_registry` — fixed.
- `src/cli/pkg/verify.rs` pin-follow — same ordering question; check when fixing.
- `mfb repo publish` — already checks the checkpoint before uploading.

## Summary

An ordering fix; the value is that the user is told "the registry rolled back" rather than
"the owner's key changed".
