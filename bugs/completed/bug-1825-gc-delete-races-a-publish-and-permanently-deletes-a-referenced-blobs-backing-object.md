# bug-1825: `mfb-repo gc --delete` racing a publish deletes a now-referenced blob's backing object, leaving a permanent dangling reference (GET /blob 404, package uninstallable)

> **Cause (coordinator, phase 45).** `gc::run` (`repository/src/gc.rs`) decides `blob_is_reachable == false`, deletes the backing object, and only then removes the row, so a publish that commits its `package_version_blobs` edge in that gap leaves a live reference to a deleted object, which is then classed reachable forever. Fix: make reachability and the delete one atomic step (row first under a transaction that a live edge aborts, object deleted only after it commits), not a retry or a sleep.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness
Status: Fixed (bug-staging-64)
Regression Test: repository/src/gc/tests/mod.rs `a_blob_referenced_between_the_recheck_and_the_delete_keeps_its_object` (fails before the fix: `gc deleted the backing object of a blob a publish referenced`; `cargo test --release -p mfb_repository --lib -- a_blob_referenced_between`) and repository/src/store/tests/blobs.rs `forget_unreferenced_blob_waits_for_an_in_flight_publish_and_then_sees_its_edge`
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

## Fix (bug-staging-64)

`Store::forget_unreferenced_blob` (`repository/src/store/blobs.rs`) re-checks reachability and deletes the `package_blobs` row
inside one `BEGIN IMMEDIATE` transaction (the write lock is taken before the check, so a publish either committed its edge
first and the blob is skipped, or finds the row gone and its edge insert is refused by the foreign key). `gc::run` calls it
instead of `blob_is_reachable` + `blobs.delete` + `forget_blob`, and deletes the backing object only after the commit; a failed
object delete puts the row back (`Store::restore_blob_row`) so the next run retries. `forget_blob`, the unconditional
FK-guarded row delete, is gone: it was the second half of the object-first sequence.

Cost of the new order (the Cause note's ruling; the old plan-49 §4.4 order was chosen for the opposite failure): a crash
between the row commit and the object delete leaves an object with no row, outside the candidate set. That is a disk leak, not
a dangling reference. Spec: `package-manager repository-protocol` "Blob garbage collection" (ordering, atomicity and the
residual) and the `gc.rs`/`BlobStore::delete` doc comments.

Existing tests whose premise this changes (proof they pinned the bug, not a contract):

- `gc/tests/mod.rs` `a_failed_row_delete_is_reported_and_the_next_run_self_heals` (written for plan-49 §4.4, `git log -S`) staged a
  refused row delete with a trigger and asserted the OBJECT WAS ALREADY GONE and the message `deleted object for ... but failed to
  remove its row`. A refused row delete is precisely what a publish that referenced the blob causes (its own comment says so), so
  that assertion is the dangling state this bug reports. Only those lines were corrected: the refused delete now leaves object
  and row intact (`skipped blob wedgedhash: could not collect it atomically`), and the rerun frees the 7 bytes. Its structure (trigger
  staging, second run completes, no error) is unchanged.
- `store/tests/blobs.rs` `forget_blob_is_idempotent_and_fk_guarded` tested the removed `forget_blob`; it became
  `forget_unreferenced_blob_is_idempotent_and_refuses_a_referenced_blob` with the same three assertions (a second call removes
  nothing; a referenced blob is not collected and keeps its row).
- Unchanged and passing: `a_failed_object_delete_leaves_the_row_in_place`, `interrupted_delete_is_recollected`,
  `a_publish_landing_mid_sweep_saves_a_listed_candidate` (message kept), and the rest of `gc::tests`.

Existing goldens expected to move: none. gc output is unit-tested; the one integration test that runs `mfb-repo gc`
(`tests/cli/cli_repo_install.rs` `repo_gc_reclaims_an_orphaned_blob_and_leaves_live_packages_installable`, found with
`grep -rln "mfb-repo gc" tests scripts`) has no golden, and was run after the fix.
