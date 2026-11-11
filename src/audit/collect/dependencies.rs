use super::*;

/// How a declared dependency reaches the build, by the same rules the build
/// uses: an installed `packages/<name>.mfp` wins, then a source directory the
/// build compiles ([`crate::cli::build::source_dependency_dir`]); anything else
/// is not available to it.
pub(super) enum DependencyForm {
    /// `packages/<name>.mfp`.
    Installed(PathBuf),
    /// Compiled from `dir` into the build's package cache (bug-1310). `interface`
    /// is the compiled `.mfp`, `None` when the directory's own manifest names a
    /// different package, so nothing was written under this name.
    Source {
        dir: PathBuf,
        interface: Option<PathBuf>,
    },
    Missing,
}

pub(super) fn dependency_form(
    project_dir: &Path,
    dependency: &crate::manifest::package::ProjectPackageDependency,
) -> DependencyForm {
    let installed = project_dir
        .join("packages")
        .join(format!("{}.mfp", dependency.name));
    if installed.is_file() {
        return DependencyForm::Installed(installed);
    }
    match crate::cli::build::source_dependency_dir(project_dir, dependency) {
        Some(dir) => DependencyForm::Source {
            dir,
            interface: crate::manifest::package::resolved_package_file(
                project_dir,
                &dependency.name,
            ),
        },
        None => DependencyForm::Missing,
    }
}

/// The artifact the build resolves `dependency` against, and how the report
/// names it: `packages/<name>.mfp` for an installed package, the source
/// directory (project-relative when it lies under the project) for a source
/// dependency. `None` when there is none.
pub(super) fn dependency_artifact(
    project_dir: &Path,
    dependency: &crate::manifest::package::ProjectPackageDependency,
) -> Option<(PathBuf, String)> {
    match dependency_form(project_dir, dependency) {
        DependencyForm::Installed(file) => {
            Some((file, format!("packages/{}.mfp", dependency.name)))
        }
        DependencyForm::Source {
            dir,
            interface: Some(interface),
        } => Some((interface, source_dir_display(project_dir, &dir))),
        DependencyForm::Source {
            interface: None, ..
        }
        | DependencyForm::Missing => None,
    }
}

fn source_dir_display(project_dir: &Path, dir: &Path) -> String {
    dir.strip_prefix(project_dir)
        .unwrap_or(dir)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Version, signature and content hash read from a `.mfp` header, for a
/// dependency entry.
fn header_fields(
    package_file: &Path,
) -> Option<(crate::manifest::package::MfpHeader, String, Option<String>)> {
    let header = crate::manifest::package::read_mfp_header(package_file).ok()?;
    let signature = crate::cli::pkg::signature_type_name(header.signature_type);
    let content_hash = crate::target::package_mfp::package_content_hash_file(package_file)
        .ok()
        .map(|hash| crate::cli::pkg::hex_bytes(&hash));
    Some((header, signature, content_hash))
}

pub(super) fn collect_dependencies(
    project_dir: &Path,
    manifest: &HashMap<String, JsonValue>,
) -> Vec<DependencyEntry> {
    let Some(packages) = manifest
        .get("packages")
        .and_then(|value| value.get::<Vec<JsonValue>>())
    else {
        return Vec::new();
    };

    let mut entries: Vec<DependencyEntry> = packages
        .iter()
        .filter_map(crate::manifest::package::project_package_dependency)
        .map(|dependency| {
            let mut resolved_version = None;
            let mut content_hash = None;
            let mut signature = None;
            let status = match dependency_form(project_dir, &dependency) {
                DependencyForm::Installed(package_file) => match header_fields(&package_file) {
                    Some((header, header_signature, header_hash)) => {
                        resolved_version = Some(header.version.clone());
                        signature = Some(header_signature);
                        content_hash = header_hash;
                        verify_status_label(crate::cli::pkg::package_dependency_status(
                            &dependency,
                            &header.name,
                            &header.ident,
                            &header.version,
                        ))
                    }
                    None => "invalid".to_string(),
                },
                // Built from source by this same command, so there is no
                // installed artifact to check against the request: the
                // compiled interface only supplies what was resolved.
                DependencyForm::Source { interface, .. } => {
                    if let Some((header, header_signature, header_hash)) =
                        interface.as_deref().and_then(header_fields)
                    {
                        resolved_version = Some(header.version);
                        signature = Some(header_signature);
                        content_hash = header_hash;
                    }
                    "source".to_string()
                }
                DependencyForm::Missing => "missing".to_string(),
            };

            DependencyEntry {
                name: dependency.name,
                ident: dependency.ident,
                requested_version: dependency.version,
                resolved_version,
                pin: dependency.pin,
                source: dependency.source,
                signature,
                content_hash,
                status,
            }
        })
        .collect();

    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

#[cfg(test)]
#[path = "dependencies/label_tests.rs"]
mod label_tests;

fn verify_status_label(status: crate::cli::pkg::PackageVerifyStatus) -> String {
    match status {
        crate::cli::pkg::PackageVerifyStatus::Ok => "ok",
        crate::cli::pkg::PackageVerifyStatus::NeedsUpdate => "needs-update",
        crate::cli::pkg::PackageVerifyStatus::InvalidPackage => "invalid",
    }
    .to_string()
}

pub(super) fn collect_packages(
    project_dir: &Path,
    manifest: &HashMap<String, JsonValue>,
) -> Vec<PackageEntry> {
    let Some(packages) = manifest
        .get("packages")
        .and_then(|value| value.get::<Vec<JsonValue>>())
    else {
        return Vec::new();
    };

    let mut entries = Vec::new();
    for dependency in packages
        .iter()
        .filter_map(crate::manifest::package::project_package_dependency)
    {
        // A source dependency's interface is an unsigned build intermediate:
        // there is no verifier for it (bug-1310 owner ruling).
        let source = matches!(
            dependency_form(project_dir, &dependency),
            DependencyForm::Source { .. }
        );
        let Some((package_file, display)) = dependency_artifact(project_dir, &dependency) else {
            continue;
        };
        let header = crate::manifest::package::read_mfp_header(&package_file);
        let info = crate::binary_repr::read_package_info(&package_file);
        let content_hash = crate::target::package_mfp::package_content_hash_file(&package_file)
            .ok()
            .map(|hash| crate::cli::pkg::hex_bytes(&hash))
            .unwrap_or_default();

        match (header, info) {
            (Ok(header), Ok(info)) => entries.push(PackageEntry {
                name: header.name.clone(),
                version: header.version.clone(),
                path: display,
                signature: crate::cli::pkg::signature_type_name(header.signature_type),
                content_hash,
                verifier: (!source).then(|| "ok".to_string()),
                exports: info.export_count,
                imports: info.import_count,
                cleanups: info.cleanup_count,
            }),
            _ => entries.push(PackageEntry {
                name: dependency.name.clone(),
                version: String::new(),
                path: display,
                signature: "unknown".to_string(),
                content_hash,
                verifier: (!source).then(|| "failed".to_string()),
                exports: 0,
                imports: 0,
                cleanups: 0,
            }),
        }
    }

    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    /// Absolute path to a real, valid `.mfp` fixture in the repository.
    fn valid_mfp_fixture() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/rt-behavior/project/project-with-package-import-as/packages/package_import_as.mfp")
    }

    /// Build a manifest declaring one package named `name`.
    fn manifest_with(name: &str) -> HashMap<String, JsonValue> {
        let json = format!(
            "{{ \"packages\": [ {{ \"name\": \"{name}\", \"version\": \"1.0.0\", \"pin\": true, \"source\": \"file:x\" }} ] }}"
        );
        json.parse::<JsonValue>()
            .unwrap()
            .get::<HashMap<String, JsonValue>>()
            .unwrap()
            .clone()
    }

    #[test]
    fn no_packages_key_yields_empty() {
        let dir = tempdir().unwrap();
        assert!(collect_dependencies(dir.path(), &HashMap::new()).is_empty());
        assert!(collect_packages(dir.path(), &HashMap::new()).is_empty());
    }

    #[test]
    fn missing_mfp_is_status_missing() {
        let dir = tempdir().unwrap();
        let manifest = manifest_with("shape");
        let deps = collect_dependencies(dir.path(), &manifest);
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].status, "missing");
        // collect_packages skips a missing file entirely.
        assert!(collect_packages(dir.path(), &manifest).is_empty());
    }

    #[test]
    fn garbage_mfp_is_status_invalid_and_verifier_failed() {
        let dir = tempdir().unwrap();
        let packages = dir.path().join("packages");
        std::fs::create_dir_all(&packages).unwrap();
        std::fs::write(packages.join("shape.mfp"), b"not a package").unwrap();
        let manifest = manifest_with("shape");

        let deps = collect_dependencies(dir.path(), &manifest);
        assert_eq!(deps[0].status, "invalid");

        let pkgs = collect_packages(dir.path(), &manifest);
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].verifier.as_deref(), Some("failed"));
        assert_eq!(pkgs[0].signature, "unknown");
    }

    #[test]
    fn valid_mfp_reads_header_and_info() {
        let fixture = valid_mfp_fixture();
        if !fixture.exists() {
            return;
        }
        let dir = tempdir().unwrap();
        let packages = dir.path().join("packages");
        std::fs::create_dir_all(&packages).unwrap();
        // Install the fixture under the declared name so the header/content
        // read paths execute end-to-end.
        std::fs::copy(&fixture, packages.join("shape.mfp")).unwrap();
        let manifest = manifest_with("shape");

        let deps = collect_dependencies(dir.path(), &manifest);
        assert_eq!(deps.len(), 1);
        // A readable header populates the resolved version, signature and hash.
        assert!(deps[0].resolved_version.is_some());
        assert!(deps[0].signature.is_some());
        assert!(deps[0].content_hash.is_some());

        let pkgs = collect_packages(dir.path(), &manifest);
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].verifier.as_deref(), Some("ok"));
        assert!(!pkgs[0].content_hash.is_empty());
    }
}
