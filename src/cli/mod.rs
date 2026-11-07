pub mod build;
pub mod dbg;
pub mod dispatch;
pub mod doc;
pub mod fmt;
pub mod help;
pub mod info;
pub mod init;
pub mod man;
pub mod pkg;
pub mod repo;
pub mod resolve;
pub mod spec;
pub mod version;

use std::path::{Path, PathBuf};

/// A CLI subcommand's terminal error, carrying the message to print. `Usage`
/// maps to process exit code `2` (a malformed invocation), `Failed` to exit code
/// `1` (the command ran but did not succeed). Shared by every `run_*_command`;
/// the package- and repo-facing aliases `pkg::PkgCommandError` /
/// `repo::RepoCommandError` name this same type (bug-340 B2).
pub(crate) enum CommandError {
    Usage(String),
    Failed(String),
}

/// Map a subcommand's terminal [`CommandError`] onto its process exit code and
/// abort. The single home for what were six byte-identical error-dispatch arms
/// in `main` (bug-340 B2).
pub(crate) fn dispatch_command_error(err: CommandError) -> i32 {
    // `pkg` builds the project on the way to packaging it, so its stream can
    // carry located diagnostics; close it like `build` does (bug-505).
    crate::rules::report_suppressed_diagnostics();
    match err {
        CommandError::Usage(message) => {
            eprintln!("error: {message}");
            2
        }
        CommandError::Failed(message) => {
            eprintln!("error: {message}");
            1
        }
    }
}

/// Write `bytes` to the exclusively-created staging path `staged`, flushing to
/// disk, and remove the partial file on any error. This is the shared
/// write-and-sync half of [`stage_package_blob`] and [`install_vendor_file`]:
/// each caller computes its own `.part` path (they differ in naming and in
/// whether the name is validated) and later promotes it with
/// [`commit_staged_package`].
fn stage_bytes(staged: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(staged)
        .map_err(|err| format!("failed to create '{}': {err}", staged.display()))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|err| {
            let _ = std::fs::remove_file(staged);
            format!("failed to write '{}': {err}", staged.display())
        })
}

/// Write an untrusted package blob into `packages_dir` under a fresh, exclusively
/// created name, and return that staging path.
///
/// The blob is attacker-controlled until it has been verified, so it must never
/// land on `packages/<name>.mfp` first: `fs::write` follows symlinks, so a
/// pre-planted link at the destination would be written *through*. `create_new`
/// refuses to open an existing path (symlink or not), and the staged file is
/// promoted only after it verifies.
pub(crate) fn stage_package_blob(
    packages_dir: &Path,
    name: &str,
    blob: &[u8],
) -> Result<PathBuf, String> {
    crate::manifest::package::validate_package_name(name)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let staged = packages_dir.join(format!(".{name}.mfp.{}.{nanos}.part", std::process::id()));
    stage_bytes(&staged, blob)?;
    Ok(staged)
}

/// Promote a staged package onto its final `packages/<name>.mfp` path. A rename
/// replaces a symlink sitting at the destination rather than writing through it.
pub(crate) fn commit_staged_package(staged: &Path, destination: &Path) -> Result<(), String> {
    std::fs::rename(staged, destination).map_err(|err| {
        let _ = std::fs::remove_file(staged);
        format!("failed to install '{}': {err}", destination.display())
    })
}

/// Stage an untrusted blob, verify it where it lies, and only then install it.
/// Returns the refusal detail when the package does not verify; nothing is left
/// behind in either case.
pub(crate) fn install_verified_package(
    packages_dir: &Path,
    name: &str,
    blob: &[u8],
    ident_key: Option<&str>,
) -> Result<PathBuf, String> {
    let staged = stage_package_blob(packages_dir, name, blob)?;
    let classification = build::classify_installed_package(&staged, ident_key);
    if classification.state != build::PackageVerification::Verified {
        let _ = std::fs::remove_file(&staged);
        return Err(classification
            .refusal
            .map(|(_, detail)| detail)
            .unwrap_or_else(|| "package did not verify".to_string()));
    }
    let destination = packages_dir.join(format!("{name}.mfp"));
    commit_staged_package(&staged, &destination)?;
    Ok(destination)
}

/// Place a downloaded, already hash-verified vendor library file at
/// `dir/filename`, using the same stage-verify-rename discipline as
/// [`install_verified_package`] (plan-48-B §4.4). The bytes arrive from
/// `fetch_blob`, which re-hashes them against the content address, so they are
/// trusted by the time they reach here; staging under an exclusively created
/// `.part` name (bug-27) still matters because `dir/filename` could be a
/// pre-planted symlink, and `fs::write` would follow it.
///
/// `filename` must be a validated bare filename (the caller re-checks the
/// section-10 `source` rule); it is joined onto `dir` without further escaping.
pub(crate) fn install_vendor_file(
    dir: &Path,
    filename: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir)
        .map_err(|err| format!("failed to create '{}': {err}", dir.display()))?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let staged = dir.join(format!(".{filename}.{}.{nanos}.part", std::process::id()));
    stage_bytes(&staged, bytes)?;
    let destination = dir.join(filename);
    commit_staged_package(&staged, &destination)?;
    Ok(destination)
}

/// Resolve the local key/session store scoped to a specific repository URL.
///
/// Local credentials are keyed only by owner name, so a single owner used
/// against two different repositories would otherwise collide on the same
/// `keys/` and `session/` files. Scoping the store under a hash of the repo
/// URL keeps each repository's keys and sessions isolated:
///   ~/.mfb/<hash>/keys/**
///   ~/.mfb/<hash>/session/**
/// where `<hash>` is the SHA-256 (hex) of the repo URL.
///
/// The base directory is `LocalPaths::from_env`'s, read by the same
/// `store_base_from_env` (MFB_HOME, else the platform home directory plus
/// `.mfb`; empty is unset, the base is always absolute); the repo hash is
/// appended as an additional path component.
pub(crate) fn local_paths_for_repo(
    repo_url: &str,
) -> Result<mfb_repository::local::LocalPaths, String> {
    let base = mfb_repository::local::store_base_from_env()?;
    let hash = mfb_repository::crypto::fingerprint(repo_url.as_bytes());
    Ok(mfb_repository::local::LocalPaths::new(base.join(hash)))
}

/// Does this answer mean yes? **Only** a case-insensitive `y` or `yes`, after
/// trimming. Everything else — an empty line, `n`, EOF, or arbitrary text — is
/// no (plan-60-B §4.1).
///
/// Split out from `confirm` so the decision itself is unit-testable without a
/// terminal; `confirm` is then a thin TTY-gated shell around it.
pub(crate) fn answer_is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Ask a yes/no question, defaulting to **no** (plan-60-B §4.1).
///
/// `assume_yes` short-circuits without printing or reading anything — the caller
/// has already told the user what will happen.
///
/// A non-interactive stdin is an **error**, not a silent no: these prompts guard
/// destructive changes, and a script that pipes input deserves to be told its
/// answer was never read rather than having the operation quietly skipped.
pub(crate) fn confirm(question: &str, assume_yes: bool) -> Result<bool, String> {
    use std::io::IsTerminal;
    confirm_inner(question, assume_yes, std::io::stdin().is_terminal())
}

/// The confirmation decision with terminal-ness injected, so the non-interactive
/// refusal can be tested without depending on the ambient stdin. Only the
/// `is_terminal == true` branch reads stdin — and it is reachable solely when a
/// real terminal is present. Threading `is_terminal` in (rather than reading
/// `stdin().is_terminal()` here) is what lets a test that itself runs from a
/// terminal drive the non-terminal path deterministically instead of falling
/// through to the blocking `read_line` and hanging.
fn confirm_inner(question: &str, assume_yes: bool, is_terminal: bool) -> Result<bool, String> {
    use std::io::Write;

    if assume_yes {
        return Ok(true);
    }
    if !is_terminal {
        return Err(
            "refusing to prompt for confirmation in a non-interactive session; pass --yes to proceed"
                .to_string(),
        );
    }

    print!("{question} [y/N]: ");
    // The prompt has no trailing newline, so it sits in the line buffer until
    // flushed — without this the user is asked nothing and sees a bare cursor.
    std::io::stdout()
        .flush()
        .map_err(|err| format!("failed to write prompt: {err}"))?;

    let mut answer = String::new();
    // A read error and EOF both mean "no answer given", which defaults to no.
    match std::io::stdin().read_line(&mut answer) {
        Ok(0) | Err(_) => Ok(false),
        Ok(_) => Ok(answer_is_yes(&answer)),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    // `local_paths_for_repo` reads process-global env vars; serialize the
    // env-mutating tests so they cannot race each other. `pub(crate)` so
    // `cli::repo`'s tests can join the same serialization domain — they mutate
    // the same two variables (plan-60-A).
    pub(crate) static ENV_LOCK: Mutex<()> = Mutex::new(());

    /// Set `name` to `value`, returning a guard that restores the prior value
    /// (or removes it) on drop. Centralizing the restore keeps the branchy
    /// save/restore logic in one place.
    pub(crate) struct EnvVarGuard {
        name: &'static str,
        previous: Option<String>,
    }

    impl EnvVarGuard {
        pub(crate) fn set(name: &'static str, value: &str) -> Self {
            let previous = std::env::var(name).ok();
            std::env::set_var(name, value);
            Self { name, previous }
        }

        pub(crate) fn unset(name: &'static str) -> Self {
            let previous = std::env::var(name).ok();
            std::env::remove_var(name);
            Self { name, previous }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => std::env::set_var(self.name, value),
                None => std::env::remove_var(self.name),
            }
        }
    }

    /// plan-60-B §4.1: the prompt defaults to **no**. These prompts guard
    /// destructive changes, so anything that is not an explicit yes must not be
    /// read as consent — including the empty line a user gets by pressing Enter.
    #[test]
    fn answer_is_yes_only_for_an_explicit_yes() {
        for yes in ["y", "Y", "yes", "YES", "Yes", " y ", "yes\n", "  YES\r\n"] {
            assert!(answer_is_yes(yes), "`{yes:?}` should be yes");
        }
        for no in [
            "",      // bare Enter — the default-no property
            " ",     //
            "\n",    //
            "n",     //
            "N",     //
            "no",    //
            "NO",    //
            "yep",   // near-miss, not an exact yes
            "ya",    //
            "yess",  //
            "y e s", //
            "sure",  // affirmative in English, but not the documented answer
            "1",     //
            "true",  //
        ] {
            assert!(!answer_is_yes(no), "`{no:?}` should be no");
        }
    }

    /// plan-60-B §4.1: `assume_yes` must short-circuit before any I/O. Asserted
    /// by construction rather than by observation — the test suite's stdin is
    /// not a terminal, so if `confirm` reached the TTY check it would return
    /// `Err` instead of `Ok(true)`. That makes this a real proof that the
    /// short-circuit precedes the terminal check.
    #[test]
    fn confirm_with_assume_yes_never_reads_stdin() {
        assert_eq!(confirm("delete everything?", true), Ok(true));
    }

    /// plan-60-B §4.1: a non-interactive session is an error, not a silent no.
    /// A script whose piped answer would never be read deserves to be told so.
    #[test]
    fn confirm_refuses_to_prompt_without_a_terminal() {
        // Drive the non-terminal path explicitly (`is_terminal = false`) rather
        // than relying on the ambient stdin being redirected: through the public
        // `confirm`, a run launched from a real terminal would reach the blocking
        // `read_line` and hang forever. `confirm_inner` never reads stdin here.
        let err = confirm_inner("proceed?", false, false).expect_err("must refuse, not guess");
        assert!(err.contains("non-interactive"), "{err}");
        // ...and it names the escape hatch, or the user is stuck.
        assert!(err.contains("--yes"), "{err}");
    }

    /// The prompt-and-read path is guarded behind `is_terminal`, so requesting
    /// confirmation with no terminal never blocks on input — the exact hang this
    /// guard exists to prevent. (`is_terminal = true` is deliberately not unit
    /// tested: it would read the real stdin.)
    #[test]
    fn confirm_inner_without_terminal_never_reads_stdin() {
        assert!(confirm_inner("proceed?", false, false).is_err());
        assert_eq!(confirm_inner("proceed?", true, false), Ok(true));
    }

    #[test]
    fn local_paths_for_repo_uses_mfb_home_when_set() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _mfb = EnvVarGuard::set("MFB_HOME", "/tmp/mfb-home-test");
        let paths = local_paths_for_repo("https://registry.example").expect("paths");
        // The store is scoped under MFB_HOME/<repo-hash>.
        let hash = mfb_repository::crypto::fingerprint("https://registry.example".as_bytes());
        assert!(paths
            .keys_dir()
            .starts_with(PathBuf::from("/tmp/mfb-home-test").join(&hash)));
    }

    #[test]
    fn local_paths_for_repo_falls_back_to_home_dot_mfb() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _mfb = EnvVarGuard::unset("MFB_HOME");
        let _home = EnvVarGuard::set("HOME", "/tmp/home-test");
        let paths = local_paths_for_repo("repo").expect("paths");
        let hash = mfb_repository::crypto::fingerprint("repo".as_bytes());
        assert!(paths
            .keys_dir()
            .starts_with(PathBuf::from("/tmp/home-test").join(".mfb").join(&hash)));
    }

    #[test]
    #[cfg(unix)]
    fn local_paths_for_repo_errors_when_home_unset() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _mfb = EnvVarGuard::unset("MFB_HOME");
        let _home = EnvVarGuard::unset("HOME");
        assert!(local_paths_for_repo("repo")
            .unwrap_err()
            .contains("HOME is not set"));
    }

    /// bug-949: an empty `MFB_HOME` is unset (the store falls back to
    /// `HOME/.mfb`), never the relative `<repo-hash>/` under the current
    /// directory.
    #[test]
    fn local_paths_for_repo_treats_an_empty_mfb_home_as_unset() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _mfb = EnvVarGuard::set("MFB_HOME", "");
        let _home = EnvVarGuard::set("HOME", "/tmp/home-949");
        let paths = local_paths_for_repo("repo").expect("paths");
        let hash = mfb_repository::crypto::fingerprint("repo".as_bytes());
        assert_eq!(
            paths.keys_dir(),
            PathBuf::from("/tmp/home-949/.mfb").join(&hash).join("keys")
        );
    }

    /// bug-949: an empty `HOME` (and an empty `USERPROFILE`) is "not set",
    /// never the relative `.mfb/<repo-hash>/` under the current directory.
    #[test]
    fn local_paths_for_repo_treats_an_empty_home_as_not_set() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _mfb = EnvVarGuard::unset("MFB_HOME");
        let _home = EnvVarGuard::set("HOME", "");
        let _profile = EnvVarGuard::set("USERPROFILE", "/tmp/profile-949");
        let paths = local_paths_for_repo("repo").expect("paths");
        let hash = mfb_repository::crypto::fingerprint("repo".as_bytes());
        assert_eq!(
            paths.keys_dir(),
            PathBuf::from("/tmp/profile-949/.mfb")
                .join(&hash)
                .join("keys")
        );
        let _profile = EnvVarGuard::set("USERPROFILE", "");
        assert!(local_paths_for_repo("repo")
            .unwrap_err()
            .contains("HOME is not set"));
    }

    /// bug-949: a relative `MFB_HOME` would put the store under the current
    /// directory, so it is refused.
    #[test]
    fn local_paths_for_repo_refuses_a_relative_mfb_home() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _mfb = EnvVarGuard::set("MFB_HOME", "relative/store");
        let _home = EnvVarGuard::set("HOME", "/tmp/home-949");
        let err = local_paths_for_repo("repo").unwrap_err();
        assert!(err.contains("MFB_HOME must be an absolute path"), "{err}");
    }

    #[test]
    #[cfg(windows)]
    fn local_paths_for_repo_falls_back_to_userprofile() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _mfb = EnvVarGuard::unset("MFB_HOME");
        let _home = EnvVarGuard::unset("HOME");
        let profile = std::env::var("USERPROFILE").expect("Windows user profile");
        let paths = local_paths_for_repo("repo").expect("paths");
        let hash = mfb_repository::crypto::fingerprint("repo".as_bytes());
        assert!(paths
            .keys_dir()
            .starts_with(PathBuf::from(profile).join(".mfb").join(hash)));
    }

    #[test]
    fn staging_rejects_traversing_names_before_writing_anything() {
        let dir = tempfile::tempdir().expect("temp dir");
        let packages = dir.path().join("packages");
        std::fs::create_dir_all(&packages).expect("packages dir");
        for name in ["../evil", "..", "/etc/passwd", ".hidden", "a/b", "a\\b", ""] {
            assert!(
                stage_package_blob(&packages, name, b"blob").is_err(),
                "name `{name}` must be rejected"
            );
        }
        // Nothing escaped, and nothing was staged.
        assert!(!dir.path().join("evil.mfp").exists());
        assert_eq!(std::fs::read_dir(&packages).expect("read dir").count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn staging_never_writes_through_a_symlink_at_the_destination() {
        let dir = tempfile::tempdir().expect("temp dir");
        let packages = dir.path().join("packages");
        std::fs::create_dir_all(&packages).expect("packages dir");
        let victim = dir.path().join("victim");
        std::fs::write(&victim, b"original").expect("victim");
        let destination = packages.join("shape.mfp");
        std::os::unix::fs::symlink(&victim, &destination).expect("symlink");

        let staged = stage_package_blob(&packages, "shape", b"attacker").expect("stage");
        assert_ne!(staged, destination);
        assert_eq!(std::fs::read(&victim).expect("victim"), b"original");

        // Committing replaces the symlink itself, never its target.
        commit_staged_package(&staged, &destination).expect("commit");
        assert_eq!(std::fs::read(&victim).expect("victim"), b"original");
        assert_eq!(std::fs::read(&destination).expect("dest"), b"attacker");
        assert!(!destination.is_symlink());
    }

    #[test]
    fn unverified_package_is_never_left_on_the_destination_path() {
        let dir = tempfile::tempdir().expect("temp dir");
        let packages = dir.path().join("packages");
        std::fs::create_dir_all(&packages).expect("packages dir");
        // Not a valid .mfp, so classification cannot reach Verified.
        let error = install_verified_package(&packages, "shape", b"not a package", None)
            .expect_err("garbage must not verify");
        assert!(!error.is_empty());
        // No destination file, and no staging leftovers.
        assert!(!packages.join("shape.mfp").exists());
        assert_eq!(std::fs::read_dir(&packages).expect("read dir").count(), 0);
    }

    #[test]
    fn stage_package_blob_errors_when_the_directory_is_missing() {
        // A valid name, but the packages directory does not exist, so the
        // exclusive `create_new` open fails before anything is written.
        let dir = tempfile::tempdir().expect("temp dir");
        let missing = dir.path().join("no-such-packages-dir");
        let err = stage_package_blob(&missing, "shape", b"blob").expect_err("open must fail");
        assert!(err.contains("failed to create"), "got: {err}");
    }

    #[test]
    fn commit_staged_package_errors_when_the_rename_fails() {
        // The staged file was never created, so the promoting rename fails and the
        // installer surfaces the error (having tried to clean up the phantom stage).
        let dir = tempfile::tempdir().expect("temp dir");
        let staged = dir.path().join("phantom.part");
        let destination = dir.path().join("shape.mfp");
        let err = commit_staged_package(&staged, &destination).expect_err("rename must fail");
        assert!(err.contains("failed to install"), "got: {err}");
        assert!(!destination.exists());
    }

    #[test]
    fn install_verified_package_propagates_a_staging_failure() {
        // A traversing name is rejected while staging; `install_verified_package`
        // returns that failure via `?` rather than proceeding to classify/commit.
        let dir = tempfile::tempdir().expect("temp dir");
        let packages = dir.path().join("packages");
        std::fs::create_dir_all(&packages).expect("packages dir");
        let err = install_verified_package(&packages, "../evil", b"blob", None)
            .expect_err("traversing name must be rejected");
        assert!(!err.is_empty());
        // Nothing was staged or installed.
        assert_eq!(std::fs::read_dir(&packages).expect("read dir").count(), 0);
    }

    #[test]
    fn local_paths_for_repo_scopes_by_repo_url() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _mfb = EnvVarGuard::set("MFB_HOME", "/tmp/mfb-scope-test");
        let a = local_paths_for_repo("https://one.example").expect("a");
        let b = local_paths_for_repo("https://two.example").expect("b");
        // Different repo URLs hash to distinct store directories.
        assert_ne!(a.keys_dir(), b.keys_dir());
    }

    #[test]
    fn install_refuses_a_structurally_valid_but_unsigned_package() {
        // A well-formed but UNSIGNED `.mfp` stages and parses cleanly, so
        // classification reaches `Unsigned` (state != Verified) with no refusal
        // detail — the installer removes the stage and returns the default
        // "did not verify" message rather than committing it.
        let fixture =
            Path::new("tests/syntax/packages/package-trap-builtin/golden/trap_builtin_pkg.mfp");
        let blob = std::fs::read(fixture).expect("unsigned package fixture must exist");
        let dir = tempfile::tempdir().expect("temp dir");
        let packages = dir.path().join("packages");
        std::fs::create_dir_all(&packages).expect("packages dir");
        let err = install_verified_package(&packages, "trap_builtin_pkg", &blob, None)
            .expect_err("an unsigned package must not verify");
        assert!(!err.is_empty());
        // Nothing was installed and no staging leftovers remain.
        assert!(!packages.join("trap_builtin_pkg.mfp").exists());
        assert_eq!(std::fs::read_dir(&packages).expect("read dir").count(), 0);
    }

    // ---- install_vendor_file (plan-48-B §4.4, plan-68-B B5) ----

    /// The happy path: the bytes are staged under a `.part` name and renamed onto
    /// `dir/filename`, creating `dir` if needed and leaving no staging residue.
    #[test]
    fn install_vendor_file_stages_and_installs_bytes() {
        let dir = tempfile::tempdir().expect("temp dir");
        // `dir` does not exist yet, so the create_dir_all path runs.
        let target = dir.path().join("libdir");
        let dest = install_vendor_file(&target, "libfoo.so", b"vendor bytes").expect("install");
        assert_eq!(dest, target.join("libfoo.so"));
        assert_eq!(std::fs::read(&dest).expect("dest"), b"vendor bytes");
        // Exactly one file, and no leftover `.part` staging file.
        let names: Vec<String> = std::fs::read_dir(&target)
            .expect("read dir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names, vec!["libfoo.so".to_string()]);
    }

    /// The whole reason for staging under a fresh `.part` name: a pre-planted
    /// symlink at `dir/filename` must never be written through — the rename
    /// replaces the symlink rather than following it.
    #[cfg(unix)]
    #[test]
    fn install_vendor_file_never_writes_through_a_symlink() {
        let dir = tempfile::tempdir().expect("temp dir");
        let target = dir.path().join("libdir");
        std::fs::create_dir_all(&target).expect("target dir");
        let victim = dir.path().join("victim");
        std::fs::write(&victim, b"original").expect("victim");
        std::os::unix::fs::symlink(&victim, target.join("libfoo.so")).expect("symlink");

        let dest = install_vendor_file(&target, "libfoo.so", b"attacker").expect("install");
        // The symlink target is untouched, and the installed file is a real file.
        assert_eq!(std::fs::read(&victim).expect("victim"), b"original");
        assert_eq!(std::fs::read(&dest).expect("dest"), b"attacker");
        assert!(!dest.is_symlink());
    }

    /// A directory that cannot be created (a regular file blocks a path
    /// component) is surfaced as a "failed to create" error.
    #[test]
    fn install_vendor_file_errors_when_the_directory_cannot_be_created() {
        let dir = tempfile::tempdir().expect("temp dir");
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, b"x").expect("blocker");
        // `blocker` is a file, so `blocker/sub` cannot be created as a directory.
        let target = blocker.join("sub");
        let err = install_vendor_file(&target, "libfoo.so", b"bytes")
            .expect_err("an uncreatable directory must error");
        assert!(err.contains("failed to create"), "got: {err}");
    }
}
