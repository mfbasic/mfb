//! bug-1815: `GET /index/<ident>` lists every release with its exported-symbol ABI
//! table, and the install client refuses a JSON response over
//! `MAX_JSON_RESPONSE_BYTES`. A release that would push the index past that size
//! is refused at publish time, because releases are never removed and the package
//! would otherwise be uninstallable for good.

use super::*;

/// A payload exporting `count` functions whose names are `function_number_NNNNN`
/// (about 92 bytes each in the index's `abiIndex` map).
fn payload_exporting(count: u32) -> Vec<u8> {
    let names: Vec<String> = (0..count)
        .map(|index| format!("function_number_{index:05}"))
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let exports: Vec<(u32, [u8; 32])> = (0..count)
        .map(|index| (index, [(index % 251) as u8; 32]))
        .collect();
    mfpc_container(&[
        (2, mfpc_string_pool(&refs)),
        (15, mfpc_abi_section(&exports)),
    ])
}

async fn served_index_len(h: &Harness) -> usize {
    let index = package_index(
        State(h.state.clone()),
        axum::extract::Path("alice#toolbox".to_string()),
    )
    .await
    .expect("index served")
    .0;
    serde_json::to_vec(&index).unwrap().len()
}

/// The reproduction: two releases of ~600 KB of ABI table each. The first fits;
/// the second would make the index over 1 MiB, so it is refused naming the limit
/// and the package stays installable.
#[tokio::test]
async fn publish_refuses_a_release_that_would_make_the_index_unreadable() {
    let h = harness();
    let keys = register_owner_with_all_keys(&h.store, "alice");
    let token = open_session(&h.store, "alice", &keys.auth_private);
    let payload = payload_exporting(6_000);

    let (_artifact, request) =
        signed_request(&h.state, &keys, &token, "1.0.0", payload.clone()).await;
    let published = publish_package(State(h.state.clone()), Json(request))
        .await
        .expect("the first release fits")
        .0;
    assert_eq!(published.version, "1.0.0");
    let before = served_index_len(&h).await;
    assert!(
        before as u64 <= MAX_JSON_RESPONSE_BYTES && before > 500_000,
        "{before}"
    );

    let (_artifact, request) = signed_request(&h.state, &keys, &token, "1.0.1", payload).await;
    let (status, message) = err_of(publish_package(State(h.state.clone()), Json(request)).await);
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        message.contains("alice#toolbox@1.0.1")
            && message.contains(&format!("{MAX_JSON_RESPONSE_BYTES}-byte limit")),
        "{message}"
    );

    // Nothing was committed: the index is what it was and is still readable.
    assert!(!h
        .store
        .package_version_exists("alice#toolbox", "1.0.1")
        .unwrap());
    assert_eq!(served_index_len(&h).await, before);
}

/// The guard measures the response the endpoint serves: for a release that is
/// accepted, the size predicted before the commit is the size served after it.
#[tokio::test]
async fn the_size_the_guard_measures_is_the_size_the_index_serves() {
    let h = harness();
    let keys = register_owner_with_all_keys(&h.store, "alice");
    let token = open_session(&h.store, "alice", &keys.auth_private);
    for version in ["1.0.0", "1.0.1"] {
        let (_artifact, request) =
            signed_request(&h.state, &keys, &token, version, payload_exporting(1_000)).await;
        let claims = verify_session_token(&h.store, &token).unwrap();
        // The ABI table is the part that grows, so predict with the real one.
        let abi =
            serde_json::to_string(&crate::abi::abi_index_json(&payload_exporting(1_000))).unwrap();
        let pending =
            pending_release(&h.store, &claims, &request, &request.content_hash, &abi).unwrap();
        let predicted =
            index_wire_len(&assemble_index(&h.store, "alice#toolbox", Some(&pending)).unwrap())
                .unwrap();
        let published = publish_package(State(h.state.clone()), Json(request))
            .await
            .expect("publish succeeds")
            .0;
        assert_eq!(published.version, version);
        assert_eq!(served_index_len(&h).await, predicted, "{version}");
    }
}
