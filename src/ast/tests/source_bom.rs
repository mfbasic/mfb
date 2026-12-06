//! bug-1898: a UTF-8 byte-order mark at the very start of a `.mfb` file is skipped by
//! the one source reader; a U+FEFF anywhere else stays an error.

use super::*;

const HELLO: &str = "IMPORT io\n\nFUNC main() AS Nothing\n  io::print(\"Hello World\")\nEND FUNC\n";

fn project_with(name: &str, bytes: &[u8]) -> (PathBuf, PathBuf) {
    let root = test_temp_dir(name);
    let project_dir = root.join("project");
    fs::create_dir_all(project_dir.join("src")).expect("src dir");
    fs::write(project_dir.join("src/main.mfb"), bytes).expect("write main");
    (root, project_dir)
}

fn parse(project_dir: &Path) -> Result<AstProject, ()> {
    let manifest = manifest_with_sources(vec![source_entry("src", None, None)]);
    parse_project("demo", project_dir, &manifest)
}

fn with_bom(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(text.as_bytes());
    bytes
}

#[test]
fn a_leading_bom_is_skipped_and_the_ast_is_the_one_without_it() {
    let (root, with) = project_with("bom_leading", &with_bom(HELLO));
    let (root2, without) = project_with("bom_leading_plain", HELLO.as_bytes());
    let a = parse(&with).expect("a BOM-prefixed file parses");
    let b = parse(&without).expect("plain parses");
    assert_eq!(a.to_json(), b.to_json());
    fs::remove_dir_all(root).expect("remove");
    fs::remove_dir_all(root2).expect("remove");
}

#[test]
fn a_bom_after_the_first_byte_is_still_an_unexpected_character() {
    let mut text = String::from("IMPORT io\n");
    text.push('\u{feff}');
    text.push_str("\nFUNC main() AS Nothing\nEND FUNC\n");
    let (root, dir) = project_with("bom_mid_file", text.as_bytes());
    assert!(parse(&dir).is_err());
    fs::remove_dir_all(root).expect("remove");
}

#[test]
fn only_one_leading_bom_is_skipped() {
    let (root, dir) = project_with("bom_twice", &with_bom(&format!("\u{feff}{HELLO}")));
    assert!(parse(&dir).is_err());
    fs::remove_dir_all(root).expect("remove");
}

#[test]
fn strip_leading_bom_drops_one_mark_only() {
    assert_eq!(source_text::strip_leading_bom("\u{feff}abc"), "abc");
    assert_eq!(source_text::strip_leading_bom("abc"), "abc");
    assert_eq!(
        source_text::strip_leading_bom("\u{feff}\u{feff}abc"),
        "\u{feff}abc"
    );
    assert_eq!(source_text::strip_leading_bom("a\u{feff}"), "a\u{feff}");
    assert_eq!(source_text::strip_leading_bom(""), "");
}

#[test]
fn read_source_file_strips_the_mark() {
    let (root, dir) = project_with("bom_reader", &with_bom(HELLO));
    assert_eq!(
        read_source_file(&dir.join("src/main.mfb")).expect("read"),
        HELLO
    );
    fs::remove_dir_all(root).expect("remove");
}
