//! bug-1814: `mfb repo link` only ever ships or installs the registry's CURRENT ident.
//!
//! After a rotation on machine A, machine B holds the retired key. Started on B, the
//! link used to hand A that retired key and overwrite A's current one, leaving no
//! machine with the account identity. The documented re-link (started on A) still works
//! and names the auth key it replaced.

use std::process::{Command, Stdio};

#[path = "../common/mod.rs"]
mod common;
use common::*;

/// `mfb repo link --start <owner>` on `home`; the pairing code it displays.
fn start_link(repo: &RepoProcess, home: &std::path::Path) -> std::process::Output {
    run_mfb(repo, home, &["repo", "link", "--start", "alice"])
}

fn pairing_code(start: &std::process::Output) -> String {
    String::from_utf8_lossy(&start.stdout)
        .lines()
        .map(str::trim)
        .find(|line| line.len() == 29 && line.bytes().filter(|byte| *byte == b'-').count() == 4)
        .expect("pairing code in output")
        .to_string()
}

/// `mfb repo link <owner>` on `home`, typing `code`.
fn fetch_link(repo: &RepoProcess, home: &std::path::Path, code: &str) -> std::process::Output {
    let mut link = Command::new(mfb_exe())
        .args(["repo", "link", "alice"])
        .env("MFB_REPO_URL", &repo.url)
        .env("MFB_HOME", home.join(".mfb"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn repo link");
    {
        use std::io::Write;
        link.stdin
            .as_mut()
            .unwrap()
            .write_all(format!("{code}\n").as_bytes())
            .unwrap();
    }
    link.wait_with_output().expect("repo link")
}

fn ident_of(repo: &RepoProcess, home: &std::path::Path) -> String {
    std::fs::read_to_string(mfb_repo_home(repo, home).join("keys/alice.ident.prv"))
        .unwrap()
        .trim()
        .to_string()
}

fn succeeds(output: &std::process::Output, what: &str) {
    assert!(
        output.status.success(),
        "{what} failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_link_started_on_a_machine_a_rotation_left_behind_is_refused() {
    let repo_dir = tempfile::tempdir().unwrap();
    let home_a = tempfile::tempdir().unwrap();
    let home_b = tempfile::tempdir().unwrap();
    let repo = start_repo(repo_dir.path());

    // A registers and links B; both hold the same ident.
    succeeds(
        &run_mfb(&repo, home_a.path(), &["repo", "register", "alice"]),
        "register",
    );
    succeeds(
        &run_mfb(&repo, home_a.path(), &["repo", "auth", "alice"]),
        "auth A",
    );
    let start = start_link(&repo, home_a.path());
    succeeds(&start, "link --start on A");
    succeeds(
        &fetch_link(&repo, home_b.path(), &pairing_code(&start)),
        "link on B",
    );
    assert_eq!(
        ident_of(&repo, home_a.path()),
        ident_of(&repo, home_b.path())
    );

    // A rotates: A holds the current ident, B the retired one.
    succeeds(
        &run_mfb(&repo, home_a.path(), &["key", "rotate", "alice"]),
        "rotate on A",
    );
    let current = ident_of(&repo, home_a.path());
    assert_ne!(current, ident_of(&repo, home_b.path()));

    // The reversed link: started on B, it is refused before any pairing exists.
    succeeds(
        &run_mfb(&repo, home_b.path(), &["repo", "auth", "alice"]),
        "auth B",
    );
    let reversed = start_link(&repo, home_b.path());
    assert!(
        !reversed.status.success(),
        "a retired ident must not be sealed"
    );
    let stderr = String::from_utf8_lossy(&reversed.stderr);
    assert!(
        stderr.contains("is not the registry's current ident")
            && stderr.contains("re-link this machine from one that holds the current key"),
        "{stderr}"
    );
    assert_eq!(ident_of(&repo, home_a.path()), current);

    // The documented re-link, started on A, installs the current ident on B and names
    // the auth key it replaced there.
    let previous_auth_b = crypto_fingerprint_of(&repo, home_b.path());
    succeeds(
        &run_mfb(&repo, home_a.path(), &["repo", "auth", "alice"]),
        "re-auth A",
    );
    let start = start_link(&repo, home_a.path());
    succeeds(&start, "link --start on A after rotation");
    let relink = fetch_link(&repo, home_b.path(), &pairing_code(&start));
    succeeds(&relink, "re-link on B");
    assert_eq!(ident_of(&repo, home_b.path()), current);
    let stdout = String::from_utf8_lossy(&relink.stdout);
    assert!(
        stdout.contains(&format!(
            "previous auth key {previous_auth_b} for owner alice was replaced"
        )) && stdout.contains(&format!("`mfb machine revoke alice {previous_auth_b}`")),
        "{stdout}"
    );
}

/// The fingerprint of `home`'s auth public key, as `mfb machine revoke` takes it.
fn crypto_fingerprint_of(repo: &RepoProcess, home: &std::path::Path) -> String {
    let encoded =
        std::fs::read_to_string(mfb_repo_home(repo, home).join("keys/alice.auth.pub")).unwrap();
    let key = mfb_repository::crypto::decode_bytes(encoded.trim(), "auth key").unwrap();
    mfb_repository::crypto::fingerprint(&key)
}
