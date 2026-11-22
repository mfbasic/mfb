//! Name, version and ident validators, and the registry version order
//! ([`compare_versions`]), shared by the compiler and the registry (plan-126-C,
//! moved from `repository/src/validation.rs` and `src/manifest/package.rs`;
//! the comparator moved from the compiler's resolver by bug-2340).
//!
//! # Two package-name policies, and why there are still two
//!
//! The tree has two package-name validators. Read side by side they are closer
//! than the existence of two functions suggests: **their charsets are
//! identical** — first character `[A-Za-z0-9_]`, the rest
//! `[A-Za-z0-9_.-]` — and the only substantive difference is that the registry's
//! adds a [`PACKAGE_LIMIT`] byte cap.
//!
//! They are named here for *what each one guards*, because that is the only
//! thing that makes keeping two defensible:
//!
//! * [`validate_path_component_name`] guards a **filesystem path**. A `.mfp`
//!   header name and an `mfb.lock` name are both turned into
//!   `packages/<name>.mfp`, so a name of `../../x` escapes the project and a
//!   name beginning with `.` hides the file.
//! * [`validate_registry_package_name`] guards a **log payload and a URL
//!   route** — `{"ident":…}` and `/index/<ident>` (REPO-17). It keeps control
//!   characters, quotes, `#`, `/`, whitespace and the SQL `LIKE` wildcard `%`
//!   out of the transparency log entirely.
//!
//! Unifying them is a *behavior change*, not a code move: the merged function
//! would have to pick one length rule, and `validate_path_component_name` would
//! start rejecting names over 128 bytes. plan-126-C measured whether that
//! matters — the longest header name across all 160 committed `.mfp` fixtures is
//! **34 bytes**, and none exceeds 128 — so the change is de-risked, but it is
//! deliberately left to a separately-tested follow-up rather than smuggled in
//! behind a refactor. `the_two_package_name_policies_differ_only_by_a_length_cap`
//! below is the executable statement of exactly what still differs.

/// Maximum owner-name length in bytes (REPO-17), shared by every client and the
/// registry. 100 bytes (bug-948, owner ruling 2026-11-07): the local key store
/// names files `<owner>.<role>.<ext>`, up to `<owner>.ident.next.prv`, and a
/// path component is capped at 255 bytes, so the old 255-byte limit admitted
/// owners that could not register or rotate. A longer owner is refused
/// everywhere, existing accounts included.
pub const OWNER_LIMIT: usize = 100;
/// Maximum registry package-name length in bytes (REPO-17).
///
/// This cap is the **only** substantive difference between the two
/// package-name policies; see the module doc.
pub const PACKAGE_LIMIT: usize = 128;
/// Maximum version-string length in bytes (REPO-17).
pub const VERSION_LIMIT: usize = 64;

/// Case-fold an owner name for uniqueness comparison.
pub fn fold_owner(owner: &str) -> String {
    owner.to_ascii_lowercase()
}

pub fn validate_owner_name(owner: &str) -> Result<(), String> {
    if owner.is_empty() {
        return Err("missing owner name".to_string());
    }
    if owner.len() > OWNER_LIMIT {
        return Err("invalid owner name: owner name is too long".to_string());
    }
    if !owner.is_ascii() {
        return Err("invalid owner name: owner name must be ASCII".to_string());
    }
    if owner.eq_ignore_ascii_case("std") {
        return Err("reserved owner name: std".to_string());
    }

    let mut chars = owner.chars();
    let Some(first) = chars.next() else {
        return Err("missing owner name".to_string());
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return Err("invalid owner name: must start with a letter or underscore".to_string());
    }
    if !chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
        return Err(
            "invalid owner name: only ASCII letters, digits, and underscores are allowed"
                .to_string(),
        );
    }

    Ok(())
}

/// Reject a package name that cannot be used as a single path component.
///
/// A `.mfp` header name and an `mfb.lock` name are untrusted: both are turned
/// into `packages/<name>.mfp`. Without this guard a name of `../../x` escapes
/// the project, and a name beginning with `.` hides the file. Legitimate names
/// are identifier-like, so the charset is deliberately narrow.
///
/// **No length cap**, unlike [`validate_registry_package_name`] — that is the
/// one substantive difference between the two. An empty name fails here because
/// `chars.next()` is `None`, without a distinct message.
pub fn validate_path_component_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let leading_ok = chars
        .next()
        .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_');
    let rest_ok = chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'));
    if !leading_ok || !rest_ok {
        return Err(format!(
            "package name `{name}` is not a valid path component (expected [A-Za-z0-9_][A-Za-z0-9_.-]*)"
        ));
    }
    Ok(())
}

/// Validate the `package` component of an `owner#package` ident (REPO-17). The
/// package part reaches the log payload (`{"ident":...}`), the `/index/<ident>`
/// route, and the REPO-14 log-lookup pattern, so it is restricted to an explicit
/// safe charset: ASCII letters, digits, `_`, `-`, and `.`. This keeps control
/// characters, quotes, `#`, `/`, whitespace, and the SQL `LIKE` wildcard `%` out
/// of the payload entirely (`_` is a common package char and is safe now that the
/// log lookup escapes `LIKE` metacharacters).
///
/// Differs from [`validate_path_component_name`] only by the [`PACKAGE_LIMIT`]
/// cap and by having a distinct empty-input message.
pub fn validate_registry_package_name(package: &str) -> Result<(), String> {
    if package.is_empty() {
        return Err("invalid package name: missing package name".to_string());
    }
    if package.len() > PACKAGE_LIMIT {
        return Err("invalid package name: package name is too long".to_string());
    }
    let mut chars = package.chars();
    let first = chars.next().expect("non-empty checked above");
    if !(first.is_ascii_alphanumeric() || first == '_') {
        return Err(
            "invalid package name: must start with an ASCII letter, digit, or underscore"
                .to_string(),
        );
    }
    if !package
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.')
    {
        return Err(
            "invalid package name: only ASCII letters, digits, '_', '-', and '.' are allowed"
                .to_string(),
        );
    }
    Ok(())
}

/// Validate a package version string (REPO-17). Same reachability as the package
/// name; restricted to a semver-friendly safe charset (ASCII letters, digits, and
/// `.`, `-`, `+`, `_`) with a [`VERSION_LIMIT`] cap, rejecting control characters,
/// quotes, `#`, `/`, whitespace, and `%`.
pub fn validate_version(version: &str) -> Result<(), String> {
    if version.is_empty() {
        return Err("invalid version: missing version".to_string());
    }
    if version.len() > VERSION_LIMIT {
        return Err("invalid version: version is too long".to_string());
    }
    if !version
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' || ch == '+' || ch == '_')
    {
        return Err(
            "invalid version: only ASCII letters, digits, '.', '-', '+', and '_' are allowed"
                .to_string(),
        );
    }
    Ok(())
}

/// Validate a full `owner#package` ident: both components with their respective
/// charset rules (REPO-17).
///
/// The package half uses [`validate_registry_package_name`] — an ident is a
/// registry concept and reaches the log and the route, not the filesystem.
pub fn validate_ident(ident: &str) -> Result<(), String> {
    let Some((owner, package)) = ident.split_once('#') else {
        return Err("invalid ident: expected 'owner#package'".to_string());
    };
    validate_owner_name(owner)?;
    validate_registry_package_name(package)?;
    Ok(())
}

/// Compare one dotted component of a version.
///
/// A component that is not a `u64` (`"2x"`, or a number too large to fit) must not
/// be coerced to `0` — that silently ranks `"2x.0.0"` as `"0.0.0"`. Numeric
/// components compare as numbers; a numeric component outranks a malformed one;
/// two malformed components compare lexically, so the order is total and stable.
fn compare_version_components(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(left), Ok(right)) => left.cmp(&right),
        (Ok(_), Err(_)) => Ordering::Greater,
        (Err(_), Ok(_)) => Ordering::Less,
        (Err(_), Err(_)) => a.cmp(b),
    }
}

/// Split a registry version into its dotted release components and its optional
/// pre-release tag. `+build` metadata is dropped first: it never takes part in
/// precedence (SemVer 2.0.0 §10), and the first `-` after it starts the tag.
fn split_version(version: &str) -> (Vec<&str>, Option<&str>) {
    let core = version.split_once('+').map_or(version, |(core, _)| core);
    let (release, pre) = match core.split_once('-') {
        Some((release, pre)) => (release, Some(pre)),
        None => (core, None),
    };
    (release.split('.').collect(), pre)
}

/// Whether `version` carries a semantic-version pre-release tag (`1.0.0-beta.2`).
pub fn is_prerelease(version: &str) -> bool {
    split_version(version).1.is_some()
}

/// Compare two dot-separated pre-release tags by SemVer 2.0.0 §11.4: identifiers
/// pairwise, all-digit identifiers numerically (by length then digits, so an
/// arbitrarily long number needs no integer type), a numeric identifier below an
/// alphanumeric one, alphanumerics in byte order, and the shorter tag lower when
/// every shared identifier is equal.
fn compare_prerelease_tags(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let numeric = |id: &str| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit());
    let mut left = a.split('.');
    let mut right = b.split('.');
    loop {
        match (left.next(), right.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(l), Some(r)) => {
                let ordering = match (numeric(l), numeric(r)) {
                    (true, true) => {
                        let (l, r) = (l.trim_start_matches('0'), r.trim_start_matches('0'));
                        l.len().cmp(&r.len()).then_with(|| l.cmp(r))
                    }
                    (true, false) => Ordering::Less,
                    (false, true) => Ordering::Greater,
                    (false, false) => l.cmp(r),
                };
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
        }
    }
}

/// The one total order over registry version strings, used by every selection:
/// the CLI's `select_node`, `pkg update` and `pkg add`, and the registry's
/// headline "latest version" (bug-2340). It lives here, beside
/// [`validate_version`], because both the compiler and the registry depend on this
/// crate and a copy on either side is how the two disagree.
///
/// Precedence is SemVer 2.0.0: dotted release components numerically (a missing
/// trailing component is zero), a pre-release below its release, pre-release
/// tags by `compare_prerelease_tags`, `+build` metadata ignored. Distinct
/// registry releases can tie on precedence (`3.1` and `3.1.0`, `1.0.0+a` and
/// `1.0.0+b`) yet are different content, so the version string breaks the tie:
/// no two distinct versions compare equal and none is unselectable.
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (a_nums, a_pre) = split_version(a);
    let (b_nums, b_pre) = split_version(b);
    let width = a_nums.len().max(b_nums.len());
    for index in 0..width {
        let left = a_nums.get(index).copied().unwrap_or("0");
        let right = b_nums.get(index).copied().unwrap_or("0");
        match compare_version_components(left, right) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    // Equal release: a version WITHOUT a pre-release outranks one with.
    let precedence = match (a_pre, b_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(left), Some(right)) => compare_prerelease_tags(left, right),
    };
    precedence.then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    #[test]
    fn owner_validation_accepts_valid_names() {
        for owner in ["alice", "Alice", "_owner", "owner_1", "A123"] {
            validate_owner_name(owner).expect(owner);
        }
    }

    #[test]
    fn owner_validation_rejects_invalid_names() {
        for owner in [
            "",
            "std",
            "STD",
            "1alice",
            "alice-bob",
            "alice/bob",
            "alice.bob",
            "éclair",
        ] {
            assert!(validate_owner_name(owner).is_err(), "{owner}");
        }
        assert!(validate_owner_name(&"a".repeat(OWNER_LIMIT + 1)).is_err());
    }

    /// bug-948: the limit is 100 bytes (owner ruling 2026-11-07), so the
    /// longest key-store file name (`<owner>.ident.next.prv`) stays far under
    /// a 255-byte path component.
    #[test]
    fn owner_names_are_limited_to_100_bytes() {
        assert_eq!(OWNER_LIMIT, 100);
        let longest = format!("L{}", "a".repeat(99));
        validate_owner_name(&longest).expect("100 bytes");
        assert_eq!(
            validate_owner_name(&format!("{longest}a")).unwrap_err(),
            "invalid owner name: owner name is too long"
        );
    }

    #[test]
    fn package_validation_accepts_valid_names() {
        for package in ["pkg", "tool-box", "a.b.c", "pkg_1", "1package", "_hidden"] {
            validate_registry_package_name(package).expect(package);
        }
    }

    #[test]
    fn package_validation_rejects_unsafe_names() {
        for package in [
            "", "pk g", "pk\"g", "pk%g", "pk/g", "pk#g", "pk\ng", "pk\0g", "éclair", "-lead",
        ] {
            assert!(
                validate_registry_package_name(package).is_err(),
                "{package:?}"
            );
        }
        assert!(validate_registry_package_name(&"p".repeat(PACKAGE_LIMIT + 1)).is_err());
    }

    #[test]
    fn version_validation_accepts_and_rejects() {
        for version in ["1", "1.0.0", "1.2.3-rc.1", "2.0.0+build_7"] {
            validate_version(version).expect(version);
        }
        for version in ["", "1.0 0", "1.0\"0", "1.0%0", "1/0", "1.0\n0", "vé"] {
            assert!(validate_version(version).is_err(), "{version:?}");
        }
        assert!(validate_version(&"1".repeat(VERSION_LIMIT + 1)).is_err());
    }

    #[test]
    fn ident_validation_requires_both_parts() {
        validate_ident("alice#pkg").unwrap();
        assert!(validate_ident("no-hash").is_err());
        assert!(validate_ident("alice#").is_err());
        assert!(validate_ident("#pkg").is_err());
        assert!(validate_ident("bad owner#pkg").is_err());
    }

    /// **plan-126-C: the executable statement of what still differs between the
    /// two package-name policies.**
    ///
    /// This exists so the next reader does not have to diff two functions to
    /// find out. The answer is: one length cap, and one error message. Their
    /// charsets are identical, which the loop below asserts across the
    /// interesting cases rather than leaving to inspection.
    ///
    /// If the two are ever unified, this test is the one that has to change,
    /// and changing it is the deliberate act that a silent merge would skip.
    #[test]
    fn the_two_package_name_policies_differ_only_by_a_length_cap() {
        // A 200-character all-legal-charset name: accepted as a path component,
        // rejected by the registry's `PACKAGE_LIMIT`.
        let long = "a".repeat(200);
        validate_path_component_name(&long)
            .expect("no length cap guards a filesystem path component");
        let err = validate_registry_package_name(&long).unwrap_err();
        assert_eq!(err, "invalid package name: package name is too long");

        // Exactly at the cap: both accept.
        let at_cap = "a".repeat(PACKAGE_LIMIT);
        validate_path_component_name(&at_cap).unwrap();
        validate_registry_package_name(&at_cap).unwrap();

        // The charsets agree — every one of these is accepted or rejected by
        // BOTH, so the cap really is the only substantive divergence.
        for name in [
            "pkg", "tool-box", "a.b.c", "pkg_1", "1package", "_hidden", &at_cap,
        ] {
            assert_eq!(
                validate_path_component_name(name).is_ok(),
                validate_registry_package_name(name).is_ok(),
                "charsets must agree on {name:?}",
            );
        }
        for name in [
            "pk g", "pk\"g", "pk%g", "pk/g", "pk#g", "pk\ng", "pk\0g", "éclair", "-lead",
            "../../x", ".hidden",
        ] {
            assert!(validate_path_component_name(name).is_err(), "{name:?}");
            assert!(validate_registry_package_name(name).is_err(), "{name:?}");
        }

        // The one other difference is cosmetic: an empty name gets a distinct
        // message from the registry validator and the generic one from the path
        // validator (where it falls out of `chars.next()` being `None`).
        assert_eq!(
            validate_registry_package_name("").unwrap_err(),
            "invalid package name: missing package name",
        );
        assert!(validate_path_component_name("")
            .unwrap_err()
            .contains("is not a valid path component"));
    }

    #[test]
    fn version_comparison_orders_releases_and_prereleases() {
        assert_eq!(compare_versions("1.0.1", "1.0.0"), Ordering::Greater);
        assert_eq!(compare_versions("1.2.0", "1.10.0"), Ordering::Less);
        assert_eq!(compare_versions("2.0.0", "2.0.0"), Ordering::Equal);
        // A release outranks the same release with a pre-release suffix.
        assert_eq!(compare_versions("1.0.0", "1.0.0-rc1"), Ordering::Greater);
        assert_eq!(
            compare_versions("1.0.0-rc2", "1.0.0-rc1"),
            Ordering::Greater
        );
        // Missing trailing components are zero for precedence, but `1.2` and `1.2.0`
        // are two registry releases: the version string breaks the tie, so neither is
        // unselectable (bug-1808).
        assert_eq!(compare_versions("1.2", "1.2.0"), Ordering::Less);
        assert_eq!(compare_versions("1.2.0", "1.2"), Ordering::Greater);
        assert_eq!(compare_versions("1.2.1", "1.2"), Ordering::Greater);
    }

    #[test]
    fn compare_versions_follows_semver_precedence() {
        let less = |a: &str, b: &str| {
            assert_eq!(compare_versions(a, b), Ordering::Less, "{a} < {b}");
            assert_eq!(compare_versions(b, a), Ordering::Greater, "{b} > {a}");
        };
        // SemVer 2.0.0 §11.4: numeric identifiers numerically.
        less("1.0.0-beta.2", "1.0.0-beta.10");
        less("1.0.0-2", "1.0.0-10");
        less("2.0.0-beta.2", "2.0.0-beta.10");
        // Numeric below alphanumeric; a shorter tag below its extension.
        less("1.0.0-1", "1.0.0-alpha");
        less("1.0.0-alpha", "1.0.0-alpha.1");
        less("1.0.0-alpha.1", "1.0.0-alpha.beta");
        less("1.0.0-alpha.beta", "1.0.0-beta");
        less("1.0.0-beta", "1.0.0-beta.2");
        less("1.0.0-rc.1", "1.0.0");
        // A pre-release of a higher release outranks a lower stable release.
        less("1.0.0", "2.0.0-beta.1");
        // Build metadata does not take part in precedence ...
        less("1.0.0-beta.2+zzz", "1.0.0-beta.10+aaa");
        less("1.0.0+zzz", "1.0.1+aaa");
        // ... and never makes a release look malformed.
        less("0.9.0", "1.0.0+b");
        // Distinct versions never compare equal; the order is total.
        less("1.0.0+a", "1.0.0+b");
        less("3.1", "3.1.0");
        assert_eq!(compare_versions("3.1.0", "3.1.0"), Ordering::Equal);
        // An arbitrarily long numeric identifier needs no integer type.
        less("1.0.0-9", "1.0.0-18446744073709551616");
    }

    #[test]
    fn is_prerelease_reads_the_tag_not_build_metadata() {
        assert!(is_prerelease("2.0.0-beta.2"));
        assert!(is_prerelease("1.0.0-1"));
        assert!(is_prerelease("1.0.0-rc.1+build"));
        assert!(!is_prerelease("1.0.0"));
        assert!(!is_prerelease("1.0.0+build"));
    }

    #[test]
    fn version_comparison_does_not_coerce_malformed_components_to_zero() {
        // `"2x"` used to parse as 0, ranking `2x.0.0` exactly like `0.0.0` — so
        // a malformed registry version could silently outrank `0.9.0`.
        assert_ne!(compare_versions("2x.0.0", "0.0.0"), Ordering::Equal);
        assert_eq!(compare_versions("2.0.0", "2x.0.0"), Ordering::Greater);
        assert_eq!(compare_versions("2x.0.0", "2.0.0"), Ordering::Less);
        // A component too large for u64 is malformed, not zero.
        assert_eq!(
            compare_versions("18446744073709551616.0.0", "1.0.0"),
            Ordering::Less
        );
        // Two malformed components order lexically, so the comparison is total.
        assert_eq!(compare_versions("2x.0.0", "2y.0.0"), Ordering::Less);
        assert_eq!(compare_versions("2x.0.0", "2x.0.0"), Ordering::Equal);
    }
}
