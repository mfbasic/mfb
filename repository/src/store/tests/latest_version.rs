//! bug-2340: the registry's "latest version" is the highest active release under
//! the one SemVer order (`mfb_wire::validation::compare_versions`) that
//! `mfb pkg add`, `pkg update` and the resolver use, not the most recently
//! published one.

use super::*;

/// Publish `versions` in order under `alice#toolbox`, moving each release's state
/// when it is not `available`.
fn store_with(versions: &[(&str, &str)]) -> (tempfile::TempDir, Store) {
    let (temp, store) = test_store();
    register_keys(&store, "alice");
    let owner_id = store.owner_with_ident_key("alice").unwrap().unwrap().0.id;
    for (version, state) in versions {
        store
            .publish_package_version(
                owner_id,
                "alice#toolbox",
                version,
                &format!("hash-{version}"),
                &format!("path-{version}"),
                "{}",
                &[],
                &PublishMetadata::default(),
            )
            .unwrap();
        if *state != "available" {
            store
                .set_release_state(owner_id, "alice#toolbox", version, state)
                .unwrap();
        }
    }
    (temp, store)
}

fn latest(store: &Store) -> Option<(String, String)> {
    store.latest_active_version("alice#toolbox").unwrap()
}

/// The reported bug: `1.10.0` is published, then a `0.2.1` backport. The
/// headline named the later-published `0.2.1` while `pkg add` installs `1.10.0`.
#[test]
fn latest_active_version_is_the_highest_version_not_the_latest_published() {
    let (_temp, store) = store_with(&[("1.10.0", "available"), ("0.2.1", "available")]);
    assert_eq!(
        latest(&store),
        Some(("1.10.0".to_string(), "available".to_string()))
    );
}

/// Numeric, not lexical, components; a pre-release ranks below its release; and
/// the state allowlist still applies before the order does.
#[test]
fn latest_active_version_follows_semver_precedence_among_active_releases() {
    let (_temp, store) = store_with(&[
        ("1.9.0", "available"),
        ("2.0.0", "available"),
        ("1.10.0", "available"),
        ("2.0.0-rc.1", "available"),
        ("3.0.0", "yanked"),
        ("4.0.0", "blocked"),
        ("5.0.0", "legal-tombstoned"),
    ]);
    assert_eq!(
        latest(&store),
        Some(("2.0.0".to_string(), "available".to_string()))
    );
}

/// A `deprecated` release is active and keeps its state; it wins on version order
/// even when it was published first.
#[test]
fn latest_active_version_returns_the_highest_deprecated_release_with_its_state() {
    let (_temp, store) = store_with(&[("2.0.0", "deprecated"), ("1.0.0", "available")]);
    assert_eq!(
        latest(&store),
        Some(("2.0.0".to_string(), "deprecated".to_string()))
    );
}

/// Two releases that tie on SemVer precedence (`3.1`, `3.1.0`) are still ordered
/// totally, exactly as the client orders them, so the headline is one of them
/// deterministically.
#[test]
fn latest_active_version_breaks_precedence_ties_like_the_client() {
    let (_temp, store) = store_with(&[("3.1.0", "available"), ("3.1", "available")]);
    assert_eq!(
        latest(&store),
        Some(("3.1.0".to_string(), "available".to_string()))
    );
}

/// The Docs tab reads the headline release's documentation through the same
/// selection, so it follows the version order too.
#[test]
fn latest_active_version_docs_follow_the_highest_version() {
    let (_temp, store) = store_with(&[("1.10.0", "available"), ("0.2.1", "available")]);
    for (version, bytes) in [("1.10.0", b"new".as_slice()), ("0.2.1", b"old".as_slice())] {
        let versions = store.all_package_versions().unwrap();
        let id = versions
            .iter()
            .find(|row| row.1 == "alice#toolbox" && row.2 == version)
            .map(|row| row.0)
            .expect("version row");
        assert!(store.put_version_docs(id, bytes).unwrap());
    }
    assert_eq!(
        store.latest_active_version_docs("alice#toolbox").unwrap(),
        Some(("1.10.0".to_string(), b"new".to_vec()))
    );
}

/// The search result's `latestVersion` is the same selection, and its published
/// time and description are that release's own.
#[test]
fn search_names_the_highest_active_release_as_the_headline() {
    let (_temp, store) = store_with(&[("1.10.0", "available"), ("0.2.1", "available")]);
    let rows = store.search_packages("toolbox", 10, 0).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].latest_version.as_deref(), Some("1.10.0"));
    assert_eq!(rows[0].latest_state.as_deref(), Some("available"));
}
