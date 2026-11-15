//! bug-1814: a machine link only ever ships or installs the registry's CURRENT ident.
//!
//! After a rotation on machine A, machine B still holds the retired key. Linked the
//! wrong way round (`--start` on B, fetch on A), the link used to overwrite A's current
//! ident with B's retired one, leaving no machine with the account's identity.

use super::*;

/// The paths of every request a stub saw, in order.
fn paths_seen(stub: &Stub) -> Vec<String> {
    stub.requests
        .lock()
        .unwrap()
        .iter()
        .map(|request| path_of(request).to_string())
        .collect()
}

/// A pairing-fetch stub relaying `ident` (sealed under `code`) while the registry names
/// `current` as the owner's ident.
fn fetch_stub(registry: &Registry, code: &str, ident: (&[u8], &[u8]), current: &[u8]) -> Stub {
    let (public, private) = ident;
    let mut plaintext = private.to_vec();
    plaintext.extend_from_slice(public);
    let (blob, salt) = crypto::seal_pairing_blob(code, &plaintext).unwrap();
    registry
        .routes()
        .ok("/idents/alice", current_ident_body("alice", current))
        .ok(
            "/machines/link/fetch",
            serde_json::json!({
                "owner": "alice",
                "blob": crypto::encode_bytes(&blob),
                "salt": crypto::encode_bytes(&salt),
                "authFingerprint": "af",
            })
            .to_string(),
        )
        .serve()
}

/// `--start` on a machine whose ident a rotation retired refuses, and parks nothing.
#[test]
fn link_start_refuses_to_seal_a_past_ident() {
    let _env = crate::local::tests::env_guard();
    let registry = Registry::new();
    let (_temp, paths) = temp_paths();
    let past = seed_ident(&paths, "alice");
    let (current, _) = crypto::generate_keypair();
    let stub = registry
        .routes()
        .ok("/idents/alice", current_ident_body("alice", &current))
        .ok(
            "/machines/link",
            serde_json::json!({"owner": "alice", "expiresAt": 4242}).to_string(),
        )
        .serve();

    let err = link_start(&stub.url, &paths, "alice").unwrap_err();
    assert!(
        err.contains(&format!(
            "this machine's ident for 'alice' ({}) is not the registry's current ident ({})",
            crypto::fingerprint(&past),
            crypto::fingerprint(&current)
        )),
        "{err}"
    );
    assert!(
        err.contains("re-link this machine from one that holds the current key"),
        "{err}"
    );
    assert!(
        !paths_seen(&stub)
            .iter()
            .any(|path| path == "/machines/link"),
        "a past ident must never be parked: {:?}",
        paths_seen(&stub)
    );
}

/// The reversed link's fetch half: this machine holds the current ident and the
/// relayed one is the retired key. Nothing local changes.
#[test]
fn link_fetch_refuses_to_replace_a_local_ident_the_registry_holds_as_current() {
    let _env = crate::local::tests::env_guard();
    let registry = Registry::new();
    let (_temp, paths) = temp_paths();
    let current = seed_ident(&paths, "alice");
    let current_private = local::read_ident_private_key(&paths, "alice").unwrap();
    let (auth_public, auth_private) = crypto::generate_keypair();
    local::write_auth_keypair(&paths, "alice", &auth_public, &auth_private).unwrap();
    let (past_public, past_private) = crypto::generate_keypair();
    let code = "abcde-fghij";
    let stub = fetch_stub(&registry, code, (&past_public, &past_private), &current);

    let err = link_fetch(&stub.url, &paths, "alice", code).unwrap_err();
    assert!(
        err.contains(&format!(
            "the linked machine sent an ident for 'alice' ({}) that is not the registry's \
             current ident ({}); nothing was installed",
            crypto::fingerprint(&past_public),
            crypto::fingerprint(&current)
        )),
        "{err}"
    );
    assert!(
        err.contains("revoke it with `mfb machine revoke alice "),
        "{err}"
    );
    assert_eq!(
        local::read_ident_public_key(&paths, "alice").unwrap(),
        current
    );
    assert_eq!(
        local::read_ident_private_key(&paths, "alice").unwrap(),
        current_private
    );
    assert_eq!(
        local::read_auth_public_key(&paths, "alice").unwrap(),
        auth_public
    );
}

/// A fresh machine is never handed a retired key either.
#[test]
fn link_fetch_refuses_a_past_ident_on_a_fresh_machine() {
    let _env = crate::local::tests::env_guard();
    let registry = Registry::new();
    let (_temp, paths) = temp_paths();
    let (current, _) = crypto::generate_keypair();
    let (past_public, past_private) = crypto::generate_keypair();
    let code = "abcde-fghij";
    let stub = fetch_stub(&registry, code, (&past_public, &past_private), &current);

    assert!(link_fetch(&stub.url, &paths, "alice", code).is_err());
    assert!(!paths.ident_private_key_path("alice").exists());
    assert!(!paths.auth_private_key_path("alice").exists());
}

/// Non-goal kept: the documented re-link of a stale machine FROM a current one
/// replaces the retired key with the current key, with no extra flag.
#[test]
fn link_fetch_installs_the_current_ident_over_a_past_one() {
    let _env = crate::local::tests::env_guard();
    let registry = Registry::new();
    let (_temp, paths) = temp_paths();
    seed_ident(&paths, "alice");
    let (current_public, current_private) = crypto::generate_keypair();
    let code = "abcde-fghij";
    let stub = fetch_stub(
        &registry,
        code,
        (&current_public, &current_private),
        &current_public,
    );

    let response = link_fetch(&stub.url, &paths, "alice", code).expect("re-link");
    assert_eq!(
        response.ident_fingerprint,
        crypto::fingerprint(&current_public)
    );
    assert_eq!(
        local::read_ident_public_key(&paths, "alice").unwrap(),
        current_public
    );
    assert_eq!(
        local::read_ident_private_key(&paths, "alice").unwrap(),
        current_private
    );
}
