//! bug-1115: `AttributedString` is an opaque built-in (plan-89-A, `mfb spec stdlib
//! astrings`): it exposes no field. Every field access on one is the located
//! `TYPE_FIELD_ACCESS_REQUIRES_RECORD` a field access on any non-record value
//! gets, and nothing reaches native lowering.
//!
//! Before the fix only the constructor and `WITH` checks knew the type was
//! opaque; the member-access check found no user-visible field table and left
//! the access unchecked, so `a.text` compiled (and printed the text) and `a.foo`
//! failed in lowering with `native code record 'AttributedString' has no field`.
//! The three checks now ask one predicate (`ir::verify::is_opaque_builtin`).

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::process::Command;

fn build_log(name: &str, source: &str) -> (bool, String) {
    let project = common::temp_project(name, source);
    let out = Command::new(common::mfb_exe())
        .arg("build")
        .arg(&project)
        .output()
        .expect("run mfb build");
    let _ = std::fs::remove_dir_all(&project);
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

fn program(body: &str) -> String {
    format!(
        "IMPORT astrings\nIMPORT io\n\nFUNC main() AS Integer\n  LET a AS AttributedString = astrings::fromString(\"xy\")\n{body}  RETURN 0\nEND FUNC\n"
    )
}

/// A field read on an `AttributedString` — a name the codegen-internal record
/// has (`text`) or one nothing has (`foo`), as a call argument, in a binding and
/// in a comparison — is rejected by the type checker at its line.
#[test]
fn every_field_access_on_an_attributed_string_is_a_located_diagnostic() {
    for (name, body, line) in [
        ("astr_text_arg", "  io::print(a.text)\n", 6),
        ("astr_foo_arg", "  io::print(a.foo)\n", 6),
        (
            "astr_text_let",
            "  LET t AS String = a.text\n  io::print(t)\n",
            6,
        ),
        (
            "astr_text_cmp",
            "  IF a.text = \"xy\" THEN\n    io::print(\"eq\")\n  END IF\n",
            6,
        ),
    ] {
        let (ok, log) = build_log(name, &program(body));
        assert!(!ok, "{name}: the build must fail:\n{log}");
        assert!(
            log.contains(&format!("main.mfb:{line} error["))
                && log.contains("TYPE_FIELD_ACCESS_REQUIRES_RECORD")
                && log.contains("opaque built-in"),
            "{name}: expected the located field-access diagnostic, got:\n{log}"
        );
        assert!(
            !log.contains("while lowering") && !log.contains("native code record"),
            "{name}: nothing may reach lowering:\n{log}"
        );
    }
}

/// The construction and `WITH` refusals ask the same predicate and still hold;
/// the visible text stays reachable through `toString`.
#[test]
fn the_opaque_rules_share_one_predicate_and_to_string_still_reads_the_text() {
    let (ok, log) = build_log(
        "astr_ctor",
        &program(
            "  LET b AS AttributedString = AttributedString[\"hi\"]\n  io::print(toString(b))\n",
        ),
    );
    assert!(
        !ok && log.contains("TYPE_READ_ONLY_RECORD_CONSTRUCTOR"),
        "{log}"
    );
    let (ok, log) = build_log(
        "astr_with",
        &program("  LET c AS AttributedString = WITH a { }\n  io::print(toString(c))\n"),
    );
    assert!(!ok && log.contains("TYPE_READ_ONLY_RECORD_UPDATE"), "{log}");

    let project = common::temp_project("astr_tostring", &program("  io::print(toString(a))\n"));
    let exe = common::build_project(&project);
    let out = Command::new(&exe).output().expect("run the program");
    let _ = std::fs::remove_dir_all(&project);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "xy\n");
}
