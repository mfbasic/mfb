# bug-1817: `mfb pkg update` silently replaces the locked content hash of an unchanged version — a registry that serves different (validly signed) bytes for `9.9.9` gets them installed with no change marker

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Security (lockfile does not detect a same-version content swap)

Status: Open
Regression Test: (proposed) `src/cli/resolve/tests/` — `update_refuses_a_new_hash_for_an_already_locked_version` (lock `x@1.0.0 = A`, index `x@1.0.0 = B` → error naming both hashes; lock unchanged)

Found by: bug hunt 2026-11-11 (h6)

`mfb.lock` records, per dependency, the selected version **and** its content hash.
When `pkg update` re-resolves and selects the same version it already locked, it takes
the hash from the current `/index` and overwrites the lock entry without comparing it to
the old one. The Resolution summary prints the entry as unchanged (`    shape 9.9.9`, no
`~`), the new bytes are installed, and the next build runs them.

A same-version swap is possible with genuinely signed bytes: every `mfb build --sign`
fetches a fresh attestation for `ident@version` and signs with a one-off key, and the
proof/attestation "do not contain a content hash; publication separately rejects an
already-published version" (signing spec). So the owner — or anyone who held the owner's
credentials at some point — can mint a second signed artifact for an already-published
version, and a registry that serves it (compromised, coerced, or showing different users
different content) passes every check `pkg update` makes. The transparency log would
expose it, but only under the opt-in `mfb pkg verify --proof`; the default update/build
path never looks. Locking content is the job a lockfile exists to do (cargo refuses
"checksum for `foo v1.0.0` changed").

**Correct behavior:** when `pkg update` selects a version whose ident/version is already
in `mfb.lock` with a different `hash`, it fails with an error naming the version and both
hashes (a registry that changed published bytes is an incident, not an update), leaving
`mfb.lock` and `packages/` untouched. A version that is newly selected is unaffected.

References:

- `mfb spec tooling lockfile`: the lock records "the content hash"; "`hash` identifies the
  blob installed by `pkg install`".
- `mfb spec package-manager signing`, "Key roles": "possession of that signing private key
  and valid statements can sign different bytes for that same identity/version. The
  statements do not contain a content hash; publication separately rejects an
  already-published version."
- `mfb spec package-manager repository-protocol`, "Blob": blobs are content-addressed and
  immutable.

## Failing Reproduction

mfb and mfb-repo at HEAD f9945411b3, loopback registry (`MFB_REPO_URL=http://127.0.0.1:47731`,
`MFB_HOME=/tmp/bughunt/registry/home`). bob published `bob#shape@9.9.9`
(`answer()` returns 666, hash `a58e6dfd…`).

```
mfb init appS && cd appS && mfb pkg add 'bob#shape'      # lock: 9.9.9 = a58e6dfd…
# main.mfb prints shape::answer()
mfb build -q . && ./build/appS.out                      # 666
# a second signed 9.9.9 (answer() returns 777), built by bob, never published:
cd ../bobshape && mfb build --sign bob .                 # shape.mfp, sha256 5d5c0863…
# the registry now serves it for 9.9.9:
cp shape.mfp data/5d5c0863….mfp
sqlite3 repo.db "insert into package_blobs(hash,path,kind,created_at) values('5d5c0863…','…/data/5d5c0863….mfp','package',1794512249);
                 update package_versions set hash='5d5c0863…' where version='9.9.9' and package_id=(select id from packages where ident='bob#shape');"
cd ../appS && mfb pkg update; echo "exit $?"
grep '"hash"' mfb.lock; mfb build -q . && ./build/appS.out
mfb pkg verify --proof
```

- Observed:

  ```
  666
  Resolution:
      shape 9.9.9 (available)
  Installed shape 9.9.9 (available)
  Wrote 1 resolved package(s) to mfb.lock
  exit 0
        "hash": "5d5c086386f42f9b5dc49bbed41e788aa7a434e414d978f49a6c27aa547a0974",
  777
  shape @ 9.9.9 : OK (9.9.9) [Verified] (no publish proof)
  error[6-605-0004 PACKAGE_ATTESTATION_INVALID]: … publish log leaf does not match bob#shape@9.9.9: the registry served an entry for different contents
  ```

  Only the opt-in `--proof` notices; `pkg update`, `pkg install`, `mfb build` and plain
  `pkg verify` all accept the new bytes.
- Expected: `pkg update` fails, e.g. `error: the registry now serves bob#shape@9.9.9 as
  5d5c0863…, but mfb.lock recorded a58e6dfd…; a published version's contents changed —
  refusing to update`, and `mfb.lock` keeps `a58e6dfd…`.

## Root Cause

`src/cli/resolve/mod.rs:resolve` builds the new `Lock` from the index alone
(`LockedPackage { hash: selection.hash.clone(), … }`). `src/cli/resolve/closure.rs`
(`apply_manifest_change`, reached from `update`) does read the previous lock — "so the
diff below can compare against it" — but only for `src/cli/resolve/lockfile.rs:print_lock_diff`,
which compares `selected` alone (`Some(before) if before.selected != package.selected`
→ `~`; otherwise the unchanged `    name version` line), then `write_lock` overwrites the
hash. Nothing in the update path compares hashes across runs.

## Goal

- `pkg update` (bare and targeted) refuses a changed hash for an ident@version present in
  the existing lock; the reproduction ends with the lock and `packages/shape.mfp`
  unchanged.

### Non-goals (must NOT change)

- Moving to a different version (`~ shape 9.9.9 -> 9.9.10`) records the new hash.
- `pkg install`, which already fetches by the locked hash.

## Blast Radius

- `src/cli/resolve/closure.rs:apply_manifest_change` (shared by `pkg update`, `pkg add`,
  `pkg remove`) — fixed by this bug: compare `previous` and the new lock per ident@version
  before any write.
- `src/cli/resolve/lockfile.rs:print_lock_diff` — should show a hash change if the owner
  decides to allow it with a flag.

## Summary

The lock already holds the evidence; `update` throws it away instead of comparing.
