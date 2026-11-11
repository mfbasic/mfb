//! bug-948: the owner-name limit (`OWNER_LIMIT`, 100 bytes) is the client's as
//! well as the server's, and a registration that fails part-way leaves no key
//! files behind.

use super::*;

/// The files under the key store's `keys/` directory (none when it is absent).
fn key_files(paths: &LocalPaths) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(paths.keys_dir()) else {
        return Vec::new();
    };
    let mut files: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    files
}

fn registered(owner: &str) -> String {
    serde_json::json!({
        "owner": owner,
        "authFingerprint": "af",
        "identFingerprint": "if",
    })
    .to_string()
}

#[test]
fn register_accepts_a_100_byte_owner_and_refuses_101_before_touching_anything() {
    let _guard = crate::local::tests::env_guard();
    let registry = Registry::new();
    let longest = format!("L{}", "a".repeat(99));
    assert_eq!(longest.len(), 100);
    let (_temp, paths) = temp_paths();
    let stub = registry
        .routes()
        .ok("/accounts/register", registered(&longest))
        .serve();
    register(&stub.url, &paths, &longest).expect("a 100-byte owner registers");
    assert_eq!(key_files(&paths).len(), 4, "{:?}", key_files(&paths));

    let too_long = format!("{longest}a");
    let (_temp, paths) = temp_paths();
    let stub = registry
        .routes()
        .ok("/accounts/register", registered(&too_long))
        .serve();
    let err = register(&stub.url, &paths, &too_long).unwrap_err();
    assert_eq!(err, "invalid owner name: owner name is too long");
    assert!(key_files(&paths).is_empty(), "{:?}", key_files(&paths));
    assert!(stub.requests.lock().unwrap().is_empty(), "nothing was sent");
}

#[test]
fn a_registration_whose_key_write_fails_leaves_no_key_files() {
    let _guard = crate::local::tests::env_guard();
    let registry = Registry::new();
    let (_temp, paths) = temp_paths();
    let stub = registry
        .routes()
        .ok("/accounts/register", registered("alice"))
        .serve();
    // The auth keypair is written, then the ident public key cannot be: a
    // directory stands where it goes.
    std::fs::create_dir_all(paths.ident_public_key_path("alice")).unwrap();
    let err = register(&stub.url, &paths, "alice").unwrap_err();
    assert!(err.contains("failed to write"), "{err}");
    assert!(key_files(&paths).is_empty(), "{:?}", key_files(&paths));
    assert!(
        stub.requests
            .lock()
            .unwrap()
            .iter()
            .all(|request| path_of(request) != "/accounts/register"),
        "a registration whose keys could not be stored is never sent"
    );
}

#[test]
fn a_registration_the_server_refuses_leaves_no_key_files() {
    let _guard = crate::local::tests::env_guard();
    let registry = Registry::new();
    let (_temp, paths) = temp_paths();
    let stub = registry
        .routes()
        .reply(
            "/accounts/register",
            409,
            "{\"error\":\"owner name 'alice' is already in use\"}",
        )
        .serve();
    register(&stub.url, &paths, "alice").unwrap_err();
    assert!(key_files(&paths).is_empty(), "{:?}", key_files(&paths));
}
