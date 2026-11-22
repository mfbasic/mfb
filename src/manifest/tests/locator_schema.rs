//! bug-1904: a `libraries` locator is a closed schema. A key outside it (a typo
//! such as `archh`) used to be ignored, so the locator silently lost that axis and
//! became a wildcard; an `os`/`arch` pair no registered target has used to be
//! accepted because each token was only checked against its own axis.

use super::*;

#[test]
fn an_unknown_locator_key_is_named_and_not_ignored() {
    for key in ["archh", "Arch", "lib c", "extra"] {
        let finding = only_finding(&format!(
            r#"{{ "demo": [ {{ "os": "linux", "type": "system", "{key}": "aarch64", "source": "libdemo.so" }} ] }}"#
        ));
        assert_eq!(finding.rule, "PROJECT_JSON_LIBRARY_INVALID", "{key}");
        assert!(
            finding.message.contains(&format!("unknown key `{key}`"))
                && finding
                    .message
                    .contains("`os`, `arch`, `libc`, `type`, `source`"),
            "{key}: {}",
            finding.message
        );
    }
}

#[test]
fn every_unknown_key_is_reported_once_and_in_order() {
    let findings = check_libraries(&libraries_manifest(
        r#"{ "demo": [ { "os": "linux", "type": "system", "zzz": 1, "archh": "x86_64", "source": "libdemo.so" } ] }"#,
    ));
    let messages: Vec<&str> = findings.iter().map(|f| f.message.as_str()).collect();
    assert_eq!(messages.len(), 2, "{messages:#?}");
    assert!(messages[0].contains("`archh`") && messages[1].contains("`zzz`"));
}

#[test]
fn a_misspelled_required_key_is_one_finding_not_a_cascade() {
    // `"Os"` is the only mistake: the missing-`os` finding it would also cause is
    // the same cause, so only the unknown key is reported.
    let finding = only_finding(
        r#"{ "demo": [ { "Os": "linux", "type": "system", "source": "libdemo.so" } ] }"#,
    );
    assert!(
        finding.message.contains("unknown key `Os`"),
        "{}",
        finding.message
    );
}

#[test]
fn an_os_arch_pair_no_registered_target_has_is_dead() {
    // The registry holds macos/aarch64, linux/{aarch64,x86_64,riscv64} and
    // windows/x86_64 (`registered_pairs_are_the_expected_ones` pins that).
    for (os, arch, source) in [
        ("macos", "riscv64", "x.dylib"),
        ("macos", "x86_64", "x.dylib"),
        ("windows", "aarch64", "x.dll"),
        ("windows", "riscv64", "x.dll"),
    ] {
        let finding = only_finding(&format!(
            r#"{{ "demo": [ {{ "os": "{os}", "arch": "{arch}", "type": "system", "source": "{source}" }} ] }}"#
        ));
        assert_eq!(finding.rule, "PROJECT_JSON_LIBRARY_INVALID", "{os}/{arch}");
        assert!(
            finding.message.contains(&format!(
                "no registered target has `os: \"{os}\"` with `arch: \"{arch}\"`"
            )),
            "{os}/{arch}: {}",
            finding.message
        );
    }
}

#[test]
fn registered_pairs_are_the_expected_ones() {
    let mut pairs: Vec<String> = crate::target::registered_targets()
        .iter()
        .map(|target| target.name())
        .collect();
    pairs.sort();
    assert_eq!(
        pairs,
        [
            "linux-aarch64",
            "linux-riscv64",
            "linux-x86_64",
            "macos-aarch64",
            "windows-x86_64"
        ]
    );
}

#[test]
fn every_registered_os_arch_pair_stays_valid() {
    for target in crate::target::registered_targets() {
        assert_valid(&format!(
            r#"{{ "demo": [ {{ "os": "{}", "arch": "{}", "type": "system", "source": "libdemo" }} ] }}"#,
            target.os, target.arch
        ));
    }
}

#[test]
fn an_omitted_arch_is_still_a_wildcard() {
    assert_valid(r#"{ "demo": [ { "os": "windows", "type": "system", "source": "demo.dll" } ] }"#);
}
