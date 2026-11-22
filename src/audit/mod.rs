//! `mfb audit` — reports fallible call sites, auto-propagation, `TRAP` recovery,
//! resource cleanup, native links, permissions, dependency versions, lockfile
//! mismatches, and verifier status for an MFBASIC project.
//!
//! Audit reuses the same project loader, front-end pipeline, package reader, and
//! `.mfp` helpers that builds use, so its output matches real build behavior. It
//! never executes user code.

mod collect;
mod json;
mod report;
mod text;

/// The canonical hash of a project's declared dependency request set, reused
/// by the `mfb.lock` writer (plan-10-B2) so `mfb audit` sees a fresh lock as
/// current.
pub(crate) use collect::project_hash;

use std::path::PathBuf;

use collect::AuditInputs;
use report::Severity;

pub enum AuditFormat {
    Text,
    Json,
}

pub struct AuditOptions {
    pub location: PathBuf,
    pub format: AuditFormat,
    pub locked: bool,
}

/// Parses `audit` arguments. Unknown options and invalid `--format` values are
/// usage errors (exit code 2).
pub fn parse_options(args: Vec<String>) -> Result<AuditOptions, String> {
    let mut location = None;
    let mut format = AuditFormat::Text;
    let mut locked = false;
    let mut iter = args.into_iter();

    while let Some(arg) = iter.next() {
        if arg == "--format" {
            let Some(value) = iter.next() else {
                return Err("mfb audit --format requires text or json".to_string());
            };
            format = parse_format(&value)?;
        } else if let Some(value) = arg.strip_prefix("--format=") {
            format = parse_format(value)?;
        } else if arg == "--locked" {
            locked = true;
        } else if arg.starts_with('-') {
            return Err(format!("unknown audit option `{arg}`"));
        } else if location.replace(PathBuf::from(&arg)).is_some() {
            return Err("mfb audit accepts at most one [path]".to_string());
        }
    }

    Ok(AuditOptions {
        location: location.unwrap_or_else(|| PathBuf::from(".")),
        format,
        locked,
    })
}

fn parse_format(value: &str) -> Result<AuditFormat, String> {
    match value {
        "text" => Ok(AuditFormat::Text),
        "json" => Ok(AuditFormat::Json),
        other => Err(format!(
            "invalid --format value `{other}` (expected text or json)"
        )),
    }
}

/// Runs the audit and returns the process exit code:
/// `0` clean, `1` error-severity findings, `3` unreadable/malformed input.
pub fn run(options: &AuditOptions) -> i32 {
    let project_path = options.location.join("project.json");
    let Ok(manifest) = crate::manifest::validate_project_manifest(&project_path) else {
        return 3;
    };

    let project_name = manifest
        .get("name")
        .and_then(|value| value.get::<String>())
        .cloned()
        .expect("validate_project_manifest requires a string `name`");

    // bug-1310: compile the source-directory dependencies first, through the
    // call the build makes, so the front end resolves them against interfaces
    // this audit just derived. The nested builds print nothing on stdout: it is
    // the report's.
    if crate::cli::build::build_source_dependency_interfaces(&options.location, &manifest).is_err()
    {
        return 3;
    }

    // bug-1870: the package verification step the build runs before resolution,
    // so a dependency the build refuses (a `pin: true` version mismatch, a failed
    // signature chain) is refused here by name instead of being absent from the
    // resolver and cascading `Unknown` type errors onto the user's code.
    if crate::cli::build::verify_installed_packages(&options.location, &manifest).is_err() {
        return 3;
    }

    // bug-850/bug-919: the build's own front end, so audit accepts exactly the
    // projects `mfb build` accepts and rejects (exit 3) exactly the ones it
    // rejects — type errors from `ir::verify` included.
    let reporter = crate::cli::build::Reporter::new(crate::cli::build::Verbosity::Quiet);
    let Ok(front_end) = crate::cli::build::front_end(&crate::cli::build::FrontEndRequest {
        location: &options.location,
        manifest: &manifest,
        project_name: &project_name,
        // Audit has no `-app` flag: it checks the project as a plain
        // `mfb build` of it would, so the manifest's `mode` decides.
        app_mode: crate::manifest::build_mode_is_app(&manifest),
        debug: false,
        mode: crate::testing::CompileMode::Build,
        // The report is collected from the AST as parsed, so a file-local
        // PRIVATE name keeps its source spelling.
        snapshot: crate::cli::build::AstSnapshot::Parsed,
        reporter: &reporter,
    }) else {
        return 3;
    };
    let ast = front_end
        .snapshot
        .expect("the front end keeps the parsed AST it was asked for");
    let entry = front_end.entry;

    let inputs = AuditInputs {
        project_dir: &options.location,
        root_display: options.location.to_string_lossy().replace('\\', "/"),
        manifest: &manifest,
        ast: &ast,
        kind: crate::manifest::project_kind(&manifest).to_string(),
        entry: entry.map(|entry| entry.name),
        locked: options.locked,
    };

    let report = collect::collect(&inputs);
    let output = match options.format {
        AuditFormat::Text => text::render(&report),
        AuditFormat::Json => json::render(&report),
    };
    print!("{output}");

    if report
        .findings
        .iter()
        .any(|finding| finding.severity == Severity::Error)
    {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests;
