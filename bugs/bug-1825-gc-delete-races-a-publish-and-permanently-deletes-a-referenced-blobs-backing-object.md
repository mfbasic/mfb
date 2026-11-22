# bug-1825: `mfb-repo gc --delete` racing a publish deletes a now-referenced blob's backing object, leaving a permanent dangling reference (GET /blob 404, package uninstallable)

> **Cause (coordinator, phase 45).** `gc::run` (`repository/src/gc.rs`) decides `blob_is_reachable == false`, deletes the backing object, and only then removes the row, so a publish that commits its `package_version_blobs` edge in that gap leaves a live reference to a deleted object, which is then classed reachable forever. Fix: make reachability and the delete one atomic step (row first under a transaction that a live edge aborts, object deleted only after it commits), not a retry or a sleep.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness
Status: Open
Regression Test: repository/src/gc/tests/mod.rs `a_blob_referenced_between_the_recheck_and_the_delete_keeps_its_object`
Found by: bug hunt 2026-11-11 (b7)

`gc --delete` re-checks each candidate with `blob_is_reachable` and, if still
unreachable, deletes the backing object **and then** the DB row
(`blobs.delete(...)` then `store.forget_blob(...)`, object-before-row per spec).
The re-check narrows but does not close the window between the check and the
object delete. A native vendor blob can legitimately be uploaded (`PUT /blob`),
sit past the grace period as an orphan, and only *then* be referenced by a
publish — the "slow publisher" the code's own comment calls a legitimate
candidate. If that publish commits its `package_version_blobs` edge in the
window between gc's `blob_is_reachable` (returns false) and `blobs.delete`, gc
deletes the backing object; the follow-up `forget_blob` DELETE is refused by the
foreign key (the edge now exists) so the **row is kept** — but the object is
already gone.

The FK is documented as "the backstop for the remainder", but it only protects
the row, not the already-deleted object. The end state is a live
`package_version_blobs` edge pointing at a `package_blobs` row whose file no
longer exists: `GET /blob/<hash>` returns 404, the referencing package version
can never be installed (the client's `install_vendor_blobs` treats a missing
vendor blob as fatal), and because the row+edge now make the hash *reachable*,
no future gc ever reports or re-handles it — the loss is permanent and silent.

The single correct behavior a fix produces: a blob that any live version
references is never collected — its backing object survives — even when the
reference lands during the sweep. (Either serialize collection against publish,
or re-check reachability atomically with the object delete / delete the row
first under a transaction that an FK-live edge aborts before the object is
touched.)

References:

- `src/docs/spec/package-manager/01_repository-protocol.md` "Blob garbage
  collection": "Package artifacts and vendor blobs are both protected, including
  references from yanked versions." and "Deletion removes the backing object
  before the database row."
- `repository/src/gc.rs:run` (the `still_unreachable` → `blobs.delete` →
  `forget_blob` sequence).
- `repository/src/store/blobs.rs:blob_is_reachable` (doc: "narrows that window
  from the length of the whole sweep to the gap between this query and the
  delete ... `forget_blob`'s foreign key is the backstop for the remainder") —
  the backstop guards the row, not the object.
- audit-3 REPO-52 (a different gc-evasion class; this is the inverse: gc
  *over*-collecting a referenced blob).

## Failing Reproduction

A native blob older than the grace period, referenced by a version edge that
commits in gc's check→delete window (the edge insert is exactly the operation
`publish_package_version` performs). Driven 400 times with a ~4 ms offset so the
edge lands mid-sweep:

```
# local mfb-repo at HEAD f9945411b3; DB=repo.db DATA=data, package_versions.id=1 exists
for each iteration:
  - write data/<h>.bin, INSERT package_blobs(hash=<h>, kind='native', created_at = now-10h)
  - launch:  mfb-repo gc --dbpath DB --datapath DATA --delete --grace-hours 1
  - after ~4ms, from another connection: INSERT package_version_blobs(package_version_id=1, hash=<h>)  -- commits
  - inspect: does the edge exist while the .bin file is gone?
```

- Observed (iteration 63 of 400):
  ```
  DANGLING: edge=True row=True file=False  edgeres=['edge-committed']
  hash a6b7d3e2536567c6cbf8b36fde0bc201b2575dc03facba9c0e2899c037f65e41
  # data/<hash>.bin  ->  No such file or directory
  # package_blobs row present (kind=native); package_version_blobs edge present
  GET /blob/<hash>  ->  404
  mfb-repo gc (dry run) now: "No unreachable blobs ... Reachable: 3 blobs"
  ```
  The referenced blob's object is permanently deleted, `GET /blob` 404s, and gc
  now classes the hash as reachable so it is never re-examined.

- Expected: the blob that became referenced during the sweep keeps its backing
  object (never collected), so `GET /blob` still serves it and the version stays
  installable.

Contrast (works correctly today): when the edge is already present *before* gc's
re-check, `blob_is_reachable` returns true and gc skips the blob with "a publish
referenced it during this sweep" — the object is kept. The bug is only the
sub-millisecond window where the edge commits *after* the re-check but *before*
the object delete.

## Root Cause

`repository/src/gc.rs:run`: after `blob_is_reachable` returns `Ok(false)` it
calls `blobs.delete(&row.hash, kind)` (removes the object) and only then
`store.forget_blob(&row.hash)` (removes the row, where the FK can abort). A
publish commits its `package_version_blobs` edge in that gap: the object delete
has no reachability interlock, and the FK that *would* refuse the row delete
fires after the object is already gone. Because `reachable_blobs`/
`unreachable_blobs` compute reachability from the (now-present) edge, the
dangling row is permanently classed reachable and never re-collected. The
spec's safety claim ("vendor blobs are protected, including references from
yanked versions") and the `blob_is_reachable` doc's "FK is the backstop" both
assume the backstop covers the object; it does not.
