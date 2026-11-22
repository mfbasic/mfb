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
            err_println!("error: {message}");
            2
        }
        CommandError::Failed(message) => {
            err_println!("error: {message}");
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

    out_print!("{question} [y/N]: ");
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
pub(crate) mod tests;
