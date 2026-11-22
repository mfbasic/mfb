# bug-2401: `PUT /blob/<hash>` answers `200` for a hash whose object exists but whose `package_blobs` row does not, so the upload records nothing and the following publish cannot reference it

Last updated: 2026-11-22
Effort: small (<1h)
Severity: LOW
Class: Correctness (self-healing gap; not reproduced at runtime, read from the code)

Status: Open
Regression Test: (proposed) `repository/src/server/tests/validate.rs` — an object `<hash>.bin` present with no `package_blobs` row: `PUT /blob/<hash>` records the row (answers `201` or `200` with the row present), so `blob_kind(<hash>)` is `Some("native")` afterwards

Found by: bug-1825 fix (bug-staging-64)

`repository/src/server/blobs.rs:put_blob` treats `blob_store.exists(hash, Native)` as "already stored" and returns `200` before
`record_native_blob`, so it never looks at the row (`grep -n "Idempotent: re-uploading" -A8 repository/src/server/blobs.rs`).
Publish's vendor check is also object-based (`validate_package_request` probes `blob_store.exists`), while the version→blob edge
that publish commits has a foreign key onto the `package_blobs` row. An object without a row therefore passes upload and
validation and then fails the publish's edge insert, and the same upload can never repair it.

Before bug-1825 the collector's order made the opposite state (row, no object) the only crash residue, and that state heals:
the re-upload stages, finds the row, promotes. bug-1825 moved the row delete before the object delete (the object is only deleted
after the commit), so a crash in that gap can now leave an object with no row, and any pre-existing object without a row (the
spec: "Files without `package_blobs` rows are outside the candidate set") has the same shape. The fix belongs in `put_blob`:
"already stored" is object AND row, otherwise stage → row → promote as for a new blob.

Not fixed here: it changes what `PUT /blob` answers for that state, beyond bug-1825.
