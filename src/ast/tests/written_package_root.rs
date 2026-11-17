//! bug-1841: the root a package-qualified name is WRITTEN with must be an import
//! binding of the file. `IMPORT zoo AS z` binds `z` only.

use super::*;

fn parses(src: &str) -> bool {
    parse_source(Path::new("main.mfb"), "main.mfb", src).is_ok()
}

/// One use of `root::Name` in each kind of position: a type, a constructor, an
/// enum-member head, a union pattern and a call.
fn positions(root: &str) -> Vec<String> {
    vec![
        format!("IMPORT zoo AS z\nFUNC f(p AS {root}::Point) AS Nothing\nEND FUNC\n"),
        format!("IMPORT zoo AS z\nFUNC f AS Nothing\n  LET p = {root}::Point[1, 2]\nEND FUNC\n"),
        format!("IMPORT zoo AS z\nFUNC f AS Nothing\n  LET s = {root}::Suit.Hearts\nEND FUNC\n"),
        format!(
            "IMPORT zoo AS z\nFUNC f(s AS z::Shape) AS Nothing\n  MATCH s\n    CASE {root}::Point(p)\n      RETURN\n  END MATCH\nEND FUNC\n"
        ),
        format!("IMPORT zoo AS z\nFUNC f AS Integer\n  RETURN {root}::double(2)\nEND FUNC\n"),
    ]
}

#[test]
fn alias_import_refuses_the_original_package_spelling() {
    for src in positions("zoo") {
        assert!(
            !parses(&src),
            "`zoo::` must be refused under `IMPORT zoo AS z`: {src}"
        );
    }
}

#[test]
fn alias_import_accepts_the_alias_spelling() {
    for src in positions("z") {
        assert!(
            parses(&src),
            "`z::` must parse under `IMPORT zoo AS z`: {src}"
        );
    }
}

#[test]
fn a_second_plain_import_keeps_the_original_spelling() {
    let src =
        "IMPORT zoo\nIMPORT zoo AS z\nFUNC f(p AS zoo::Point, q AS z::Point) AS Nothing\nEND FUNC\n";
    assert!(parses(src));
}

#[test]
fn an_unimported_root_is_left_to_name_resolution() {
    // No binding maps to `nope`, so the parser has nothing to say; the resolver
    // reports the package as not imported.
    let src = "IMPORT zoo AS z\nFUNC f(p AS nope::Point) AS Nothing\nEND FUNC\n";
    assert!(parses(src));
}
