//! The `GET /index/<owner>#<package>` response, assembled in ONE place (bug-1815).
//!
//! The install client reads every JSON response through a 1 MiB cap
//! ([`MAX_JSON_RESPONSE_BYTES`]) and the index carries every release of a package
//! with its exported-symbol ABI map, so a package whose releases grow past that
//! size becomes uninstallable for good: releases are never removed. The publish
//! guard ([`ensure_index_stays_readable`]) refuses the release that would cross
//! the cap, and it measures it by assembling the response THIS handler serves
//! (with the release it is about to commit appended) and serialising it the way
//! the HTTP layer does, so the number it refuses at cannot drift from the number
//! the endpoint produces.

use super::*;
use crate::store::PackageVersionRow;

/// Serialises "measure the index, then commit the release" across publishes.
/// Without it two concurrent publishes to one package could each fit and
/// together cross the client's cap. One registry process owns its database, so a
/// process-wide lock is the whole of the interlock.
pub(super) static PUBLISH_INDEX_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A release that is about to be committed, appended to the index only for the
/// purpose of measuring it.
pub(super) struct PendingRelease {
    pub(super) row: PackageVersionRow,
    pub(super) log_entry: LogEntry,
}

/// Build the index response for `ident`. With `pending`, the response is the one
/// the endpoint WOULD serve once that release is committed.
pub(super) fn assemble_index(
    store: &Store,
    ident: &str,
    pending: Option<&PendingRelease>,
) -> Result<IndexResponse, (StatusCode, Json<ErrorResponse>)> {
    let Some((owner_part, package_part)) = ident.split_once('#') else {
        return Err(bad_request("ident must use <owner>#<package>".to_string()));
    };
    if owner_part.is_empty() || package_part.is_empty() {
        return Err(bad_request("ident must use <owner>#<package>".to_string()));
    }
    let Some((owner_record, ident_key)) =
        store.owner_with_ident_key(owner_part).map_err(internal)?
    else {
        return Err(bad_request("unknown owner".to_string()));
    };
    let mut versions = Vec::new();
    for row in store.list_package_versions(ident).map_err(internal)? {
        let log_entry = store
            .publish_log_entry(ident, &row.version)
            .map_err(internal)?
            .map(|entry| LogEntry {
                index: entry.index,
                leaf_hash: hex::encode(entry.leaf_hash),
            });
        versions.push(index_version(row, log_entry)?);
    }
    if let Some(pending) = pending {
        versions.push(index_version(
            pending.row.clone(),
            Some(pending.log_entry.clone()),
        )?);
    }
    let (server_public, server_private) = store.server_keypair().map_err(internal)?;
    let name_binding = crypto::sign(
        &server_private,
        &crypto::name_binding_message(&owner_record.owner_display, &ident_key.fingerprint),
    )
    .map_err(internal)?;
    let mut transfers = Vec::new();
    for record in store.transfer_history(ident).map_err(internal)? {
        let Some((to_record, to_key)) = store
            .owner_with_ident_key(&record.to_owner)
            .map_err(internal)?
        else {
            return Err(internal(format!(
                "transfer recipient {} has no current ident key",
                record.to_owner
            )));
        };
        let to_binding = crypto::sign(
            &server_private,
            &crypto::name_binding_message(&to_record.owner_display, &to_key.fingerprint),
        )
        .map_err(internal)?;
        transfers.push(TransferLink {
            sequence: record.sequence,
            from_owner: record.from_owner,
            from_ident_key: record.from_ident_key.as_deref().map(metadata_key),
            to_owner: record.to_owner,
            to_ident_key: record.to_ident_key.as_deref().map(metadata_key),
            release_digest: record.release_digest,
            offer_signature: record.offer_signature.as_deref().map(crypto::encode_bytes),
            accept_signature: record.accept_signature.as_deref().map(crypto::encode_bytes),
            offered_at: record.offered_at,
            accepted_at: record.accepted_at,
            to_binding: OwnerBinding {
                owner: to_record.owner_display,
                ident_key: metadata_key(&to_key.public_key),
                ident_fingerprint: to_key.fingerprint,
                name_binding_signature: crypto::encode_bytes(&to_binding),
            },
        });
    }
    Ok(IndexResponse {
        ident: ident.to_string(),
        owner: owner_record.owner_display,
        ident_key: metadata_key(&ident_key.public_key),
        ident_fingerprint: ident_key.fingerprint,
        name_binding_signature: crypto::encode_bytes(&name_binding),
        server_fingerprint: crypto::fingerprint(&server_public),
        versions,
        transfers,
    })
}

fn index_version(
    row: PackageVersionRow,
    log_entry: Option<LogEntry>,
) -> Result<IndexVersion, (StatusCode, Json<ErrorResponse>)> {
    let abi_index = serde_json::from_str(&row.abi_index).unwrap_or_else(|_| serde_json::json!({}));
    let epoch = u32::try_from(row.transfer_epoch)
        .map_err(|_| internal(format!("release {} has a negative epoch", row.version)))?;
    Ok(IndexVersion {
        version: row.version,
        hash: row.hash,
        published_at: row.published_at,
        state: row.state,
        abi_index,
        log_entry,
        publisher: row.publisher_display.map(|owner| Publisher {
            owner,
            ident_fingerprint: row.publisher_ident_fingerprint,
        }),
        epoch,
    })
}

/// The number of body bytes the HTTP layer sends for `index` (axum's `Json`
/// serialises with `serde_json`, compactly): the figure the client's cap judges.
pub(super) fn index_wire_len(index: &IndexResponse) -> Result<usize, String> {
    serde_json::to_vec(index)
        .map(|bytes| bytes.len())
        .map_err(|err| format!("failed to serialise the package index: {err}"))
}

/// Refuse a release that would make its package's index larger than the client
/// will read (bug-1815). `release` is the row the publish is about to commit.
///
/// The check is exact up to the release's own `publishedAt` timestamp. It is only
/// race-free when the caller holds the publish lock across this check and the
/// commit (`publish_package` does); releases are never removed, so a package
/// refused here stays publishable only under fewer exported symbols or another
/// name, which the message says.
pub(super) fn ensure_index_stays_readable(
    store: &Store,
    ident: &str,
    release: &PendingRelease,
) -> Result<(), (StatusCode, Json<ErrorResponse>)> {
    let index = assemble_index(store, ident, Some(release))?;
    let len = index_wire_len(&index).map_err(internal)? as u64;
    if len > MAX_JSON_RESPONSE_BYTES {
        return Err(bad_request(format!(
            "publishing {ident}@{} would make the package index {len} bytes, over the \
             {MAX_JSON_RESPONSE_BYTES}-byte limit clients read; the index lists every release \
             with its exported-symbol ABI table and releases are never removed, so reduce the \
             number of exported symbols or publish under a new package name",
            release.row.version
        )));
    }
    Ok(())
}

/// [`ensure_index_stays_readable`] for the release `publish_package` is about to
/// commit; the row it will write (`available`, stamped now, the next log index,
/// this publisher and ownership epoch) and the log entry it will get. The log
/// leaf hash is a fixed 64 hex characters, so only its width matters here.
pub(super) fn ensure_release_fits_index(
    store: &Store,
    claims: &SessionClaims,
    request: &PackageArtifactRequest,
    hash: &str,
    abi_index: &str,
) -> Result<(), (StatusCode, Json<ErrorResponse>)> {
    let release = pending_release(store, claims, request, hash, abi_index)?;
    ensure_index_stays_readable(store, &request.ident, &release)
}

/// The release `publish_package` is about to commit, as the index will list it.
pub(super) fn pending_release(
    store: &Store,
    claims: &SessionClaims,
    request: &PackageArtifactRequest,
    hash: &str,
    abi_index: &str,
) -> Result<PendingRelease, (StatusCode, Json<ErrorResponse>)> {
    let publisher = store
        .owner_with_ident_key(&claims.sub)
        .map_err(internal)?
        .map(|(owner, _key)| owner.owner_display);
    let epoch = store
        .transfer_history(&request.ident)
        .map_err(internal)?
        .len();
    Ok(PendingRelease {
        row: PackageVersionRow {
            version: request.version.clone(),
            hash: hash.to_string(),
            published_at: now_unix(),
            state: "available".to_string(),
            abi_index: abi_index.to_string(),
            publisher_display: publisher,
            publisher_ident_fingerprint: Some(request.ident_fingerprint.clone()),
            transfer_epoch: epoch as i64,
        },
        log_entry: LogEntry {
            index: store.log_size().map_err(internal)?,
            leaf_hash: "0".repeat(64),
        },
    })
}
