use super::*;

/// Result of verifying one installed dependency (audit-1 PKG-01, plan-23 §3.5).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PackageVerification {
    /// `signature_type == 1` and the full §3.5 chain verifies against the
    /// pinned trust anchors.
    Verified,
    /// `signature_type == 0` — no signature present.
    Unsigned,
    /// A signed package that fails any link of the chain, or a malformed
    /// container. Always fatal.
    Tampered,
}

impl PackageVerification {
    pub(crate) fn label(self) -> &'static str {
        match self {
            PackageVerification::Verified => "Verified",
            PackageVerification::Unsigned => "Unsigned",
            PackageVerification::Tampered => "Tampered",
        }
    }
}

/// A classified dependency plus, when Tampered, the §3.5 refusal: the 6-605
/// rule name and a human detail line naming the broken chain link.
pub(crate) struct PackageClassification {
    pub(crate) state: PackageVerification,
    pub(crate) refusal: Option<(&'static str, String)>,
}

impl PackageClassification {
    fn ok(state: PackageVerification) -> Self {
        Self {
            state,
            refusal: None,
        }
    }

    fn tampered(rule: &'static str, detail: String) -> Self {
        Self {
            state: PackageVerification::Tampered,
            refusal: Some((rule, detail)),
        }
    }
}

/// Verify every declared dependency and print `uses <name> - [<state>]` for each
/// (audit-1 PKG-01). Verification is a hard build gate: all packages are checked
/// and reported first, then the build aborts with a non-zero exit if any package
/// is Tampered, or if an Unsigned package is not permitted by policy.
///
/// The trust anchor is the `identKey` pinned in the importing project's
/// `project.json` dependency entry — never the key embedded in the untrusted
/// file. Unsigned dependencies from a local source (`file:`/`local:`, or no
/// source) are permitted; unsigned dependencies from a remote source require the
/// `--unsigned` opt-in.
///
/// `announce` is the build's [`BuildOptions::announce`]: whether the per-package
/// `uses <name> - [<state>]` lines reach stdout. The refusals are diagnostics
/// and are reported either way.
pub(crate) fn verify_and_report_packages(
    project_dir: &Path,
    manifest: &HashMap<String, JsonValue>,
    allow_unsigned: bool,
    announce: bool,
) -> Result<(), ()> {
    verify_packages(project_dir, manifest, allow_unsigned, announce, true)
}

/// [`verify_and_report_packages`] without the manifest closure check
/// ([`refuse_inconsistent_closure`]): each declared dependency's `pin` version,
/// trust classification and local/remote unsigned policy only. The closure check
/// judges `project.json` as a whole rather than an installed package; `mfb audit`
/// runs this form (bug-1870) because it reports a declared-but-uninstalled or
/// unlocked dependency as a finding instead of refusing the manifest.
pub(crate) fn verify_declared_packages(
    project_dir: &Path,
    manifest: &HashMap<String, JsonValue>,
    allow_unsigned: bool,
    announce: bool,
) -> Result<(), ()> {
    verify_packages(project_dir, manifest, allow_unsigned, announce, false)
}

fn verify_packages(
    project_dir: &Path,
    manifest: &HashMap<String, JsonValue>,
    allow_unsigned: bool,
    announce: bool,
    check_closure: bool,
) -> Result<(), ()> {
    let Some(packages) = manifest
        .get("packages")
        .and_then(|value| value.get::<Vec<JsonValue>>())
    else {
        return Ok(());
    };

    let mut refusals: Vec<(&'static str, String)> = Vec::new();
    for entry in packages {
        let Some(object) = entry.get::<HashMap<String, JsonValue>>() else {
            continue;
        };
        let Some(name) = object.get("name").and_then(|value| value.get::<String>()) else {
            continue;
        };
        let source = object
            .get("source")
            .and_then(|value| value.get::<String>())
            .map(String::as_str)
            .unwrap_or_default();
        let trust_anchor = object
            .get("identKey")
            .or_else(|| object.get("ident_key"))
            .and_then(|value| value.get::<String>())
            .map(String::as_str);

        // bug-480: the shared resolver, so a dependency declared by source
        // directory — already compiled into this build's `build/packages/` cache
        // by `build_source_dependencies` — is reported like any other. It is
        // unsigned by construction and its source is local, so it is permitted
        // without `--unsigned`; nothing here becomes laxer for a `.mfp`
        // dependency, whose `packages/<name>.mfp` still wins the resolution.
        let Some(package_file) = crate::manifest::package::resolved_package_file(project_dir, name)
        else {
            // A missing dependency is reported by the later install check with a
            // more actionable message; do not emit a verification line for it.
            continue;
        };

        // bug-491: a `pin: true` dependency must be the version it is pinned to.
        //
        // `manifest::package::installed_package_files` has performed exactly this
        // comparison since it was written, but all three of its callers discard
        // the error (`let Ok(packages) = … else { return … }`) — deliberately, so
        // an unreadable package degrades instead of failing the build. The pin
        // mismatch rode the same `Result` and was therefore never enforced
        // anywhere, while a unit test asserting the error kept it looking live.
        // This is the gate that already refuses a build, so the check belongs
        // here; `installed_package_files` keeps its check for its own callers and
        // its own test.
        if object
            .get("pin")
            .and_then(|value| value.get::<bool>())
            .copied()
            .unwrap_or(false)
        {
            if let Some(pinned) = object
                .get("version")
                .and_then(|value| value.get::<String>())
            {
                match crate::manifest::package::read_mfp_header(&package_file) {
                    Ok(header) if header.version != *pinned => {
                        refusals.push((
                            "PACKAGE_PIN_MISMATCH",
                            format!(
                                "package `{name}` is pinned to version {pinned}, but the installed \
                                 package is version {}; refusing to build",
                                header.version
                            ),
                        ));
                    }
                    // An unreadable header is the classification's business, not
                    // this check's — it reports a far more actionable message
                    // below. Staying silent here keeps the two from double-
                    // reporting one broken file.
                    Ok(_) | Err(_) => {}
                }
            }
        }

        let classification = classify_installed_package(&package_file, trust_anchor);
        if announce {
            out_println!("uses {name} - [{}]", classification.state.label());
        }
        match classification.state {
            PackageVerification::Verified => {}
            PackageVerification::Unsigned => {
                if !source_is_local(source) && !allow_unsigned {
                    refusals.push((
                        "PACKAGE_UNSIGNED_REMOTE",
                        format!(
                            "package `{name}` is unsigned but its source is not local; pass --unsigned to allow it"
                        ),
                    ));
                }
            }
            PackageVerification::Tampered => {
                let (rule, detail) = classification
                    .refusal
                    .unwrap_or(("PACKAGE_SIGNATURE_INVALID", String::new()));
                refusals.push((
                    rule,
                    format!("package `{name}` failed verification ({detail}); refusing to build"),
                ));
            }
        }
    }

    // A package that failed verification is refused already; its import table is
    // untrusted input and says nothing the user can act on yet.
    let closure_refused =
        check_closure && refusals.is_empty() && refuse_inconsistent_closure(project_dir, manifest);

    for (rule, detail) in &refusals {
        rules::show_general_diagnostic(rule, detail);
    }
    if refusals.is_empty() && !closure_refused {
        Ok(())
    } else {
        Err(())
    }
}

/// bug-628: refuse a manifest whose `packages[]` is not the closure its packages'
/// import tables describe, and a declared package that does not provide what an
/// importer was compiled against. Reports every finding, located at the
/// `packages` field, and returns whether any was found.
///
/// The build only reports: rewriting `project.json` is `mfb pkg update`'s job,
/// and merging a package the manifest does not declare would build something the
/// manifest does not describe.
fn refuse_inconsistent_closure(project_dir: &Path, manifest: &HashMap<String, JsonValue>) -> bool {
    let project_path = project_dir.join("project.json");
    let contents = std::fs::read_to_string(&project_path).unwrap_or_default();
    let (line, column) = crate::manifest::field_position(&contents, "packages");
    let end = column + "\"packages\"".len();

    let mut findings: Vec<(&'static str, String)> = Vec::new();
    match crate::manifest::closure::check(project_dir, manifest) {
        Ok(issues) => findings.extend(issues.iter().map(|issue| {
            (
                "PACKAGE_DEPENDENCIES_INCONSISTENT",
                format!(
                    "{}; run `mfb pkg update` to rewrite project.json",
                    issue.message()
                ),
            )
        })),
        Err(err) => findings.push((
            "PACKAGE_DEPENDENCIES_INCONSISTENT",
            format!("cannot read the dependency closure: {err}"),
        )),
    }
    // A conflict is only meaningful between packages the manifest agrees on.
    if findings.is_empty() {
        findings.extend(
            crate::manifest::closure::conflicts(project_dir, manifest)
                .iter()
                .map(|conflict| {
                    (
                        "PACKAGE_VERSION_CONFLICT",
                        format!("{}; run `mfb pkg verify` for details", conflict.message()),
                    )
                }),
        );
    }
    for (rule, detail) in &findings {
        rules::show_diagnostic(rule, detail, &project_path, line, column, end);
    }
    !findings.is_empty()
}

/// A dependency `source` that resolves to a file on disk the project controls,
/// rather than a remote/registry fetch. Unsigned local dependencies are the
/// common local-development case and are permitted without `--unsigned`.
pub(super) fn source_is_local(source: &str) -> bool {
    source.is_empty() || source.starts_with("file:") || source.starts_with("local:")
}

/// Classify an installed `.mfp` (audit-1 PKG-01) by the plan-23 §3.5 chain.
/// Any parse error is treated as Tampered — a malformed container on the
/// trusted import path is never benign.
///
/// Anchors: the `identKey` pinned in the importing project's `project.json`
/// (never the file-embedded key) and the registry key pinned as `server.pub`.
/// The chain walks pinned server key → attestation → pinned ident → proof →
/// one-off signing key → bytes; any swapped byte or key breaks a link, and
/// each broken link maps to its own 6-605 diagnostic.
pub(crate) fn classify_installed_package(
    path: &Path,
    trust_anchor: Option<&str>,
) -> PackageClassification {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) => {
            return PackageClassification::tampered(
                "PACKAGE_INVALID",
                format!("failed to read '{}': {err}", path.display()),
            );
        }
    };
    let package = match mfb_repository::package::parse_mfp_package(&bytes) {
        Ok(package) => package,
        Err(err) => return PackageClassification::tampered("PACKAGE_INVALID", err),
    };
    if package.signature_type == 0 {
        return PackageClassification::ok(PackageVerification::Unsigned);
    }
    // §3.5 step 1 — the header identKey must be the pinned ident key. A
    // signed package with no pinned anchor cannot be trusted (the
    // file-embedded key is attacker-controlled).
    let Some(trust_anchor) = trust_anchor else {
        return PackageClassification::tampered(
            "PACKAGE_IDENT_KEY_UNTRUSTED",
            "the importing project pins no identKey for this signed package".to_string(),
        );
    };
    let pinned_ident = match decode_trust_anchor(trust_anchor) {
        Ok(pinned_ident) => pinned_ident,
        Err(err) => {
            return PackageClassification::tampered(
                "PACKAGE_IDENT_KEY_UNTRUSTED",
                format!("the pinned identKey is malformed: {err}"),
            );
        }
    };
    let header_ident =
        match mfb_repository::package::decode_metadata_key(&package.ident_key, "identKey") {
            Ok(header_ident) => header_ident,
            Err(err) => {
                return PackageClassification::tampered(
                    "PACKAGE_IDENT_KEY_UNTRUSTED",
                    format!("the package identKey is malformed: {err}"),
                );
            }
        };
    if header_ident != pinned_ident {
        return PackageClassification::tampered(
            "PACKAGE_IDENT_KEY_UNTRUSTED",
            "the package identKey does not match the identKey pinned in project.json".to_string(),
        );
    }
    // §3.5 step 2 — the attestation verifies under the pinned registry key
    // and pins this exact package.
    let repo_url = mfb_repository::client::repo_url_from_env();
    let paths = match super::super::local_paths_for_repo(&repo_url) {
        Ok(paths) => paths,
        Err(err) => return PackageClassification::tampered("PACKAGE_ATTESTATION_INVALID", err),
    };
    let server_key = match mfb_repository::local::read_pinned_server_key(&paths) {
        Ok(server_key) => server_key,
        Err(_) => {
            return PackageClassification::tampered(
                "PACKAGE_ATTESTATION_INVALID",
                "no pinned registry key; run `mfb repo auth <owner>` against the registry to pin server.pub".to_string(),
            );
        }
    };
    let repo_fingerprint = mfb_repository::crypto::fingerprint(&server_key);
    if let Err(err) =
        mfb_repository::package::verify_attestation(&package, &server_key, &repo_fingerprint)
    {
        return PackageClassification::tampered("PACKAGE_ATTESTATION_INVALID", err);
    }
    // §3.5 step 3 — the proof verifies under the (pinned) ident key.
    if let Err(err) = mfb_repository::package::verify_proof(&package, &pinned_ident) {
        return PackageClassification::tampered("PACKAGE_PROOF_INVALID", err);
    }
    // §3.5 steps 4–5 — the package signature verifies under the one-off
    // signing key over the signed prefix, and the payload hash weld holds.
    if let Err(err) = mfb_repository::package::verify_package_signature(&package) {
        return PackageClassification::tampered("PACKAGE_SIGNATURE_INVALID", err);
    }
    if let Err(err) = mfb_repository::package::verify_payload_hash(&package) {
        return PackageClassification::tampered("PACKAGE_PAYLOAD_HASH_MISMATCH", err);
    }
    PackageClassification::ok(PackageVerification::Verified)
}

/// Decode a pinned trust-anchor public key. Accepts the header key format
/// (`ed25519:<base64url>`) as well as a bare base64url key.
pub(super) fn decode_trust_anchor(value: &str) -> Result<Vec<u8>, String> {
    mfb_repository::package::decode_metadata_key(value, "identKey")
}
