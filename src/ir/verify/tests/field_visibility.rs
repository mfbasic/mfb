//! bugs 848 + 849: one field-visibility question, asked by every access path.
//!
//! A field that is not `EXPORT` is seen only from its type's package (`PUBLIC`) or
//! from its type's file in that package (`PRIVATE`). A `.` read, a constructor and
//! a `WITH` update all ask it, and every refusal is `TYPE_MEMBER_NOT_VISIBLE`.

use super::*;

const PKG: &str = "abc123.shapes";

/// `shapes.Secret { visible, PUBLIC hidden, PRIVATE closed }`, declared in the
/// package `PKG` at `src/main.mfb` — the same path the importer's functions carry.
fn secret() -> IrType {
    let mut ty = record_typed(
        "shapes.Secret",
        &[
            ("visible", "Integer"),
            ("hidden", "Integer"),
            ("closed", "Integer"),
        ],
    );
    ty.package = PKG.to_string();
    ty.file = "src/main.mfb".to_string();
    ty.fields[1].visibility = Some("public".to_string());
    ty.fields[2].visibility = Some("private".to_string());
    ty
}

fn read(field: &str) -> Vec<IrOp> {
    vec![ret(IrValue::MemberAccess {
        target: Box::new(IrValue::Local("s".to_string())),
        member: field.to_string(),
        type_: ParameterType::parse("Integer"),
    })]
}

fn with(field: &str) -> Vec<IrOp> {
    vec![ret(IrValue::WithUpdate {
        type_: ParameterType::parse("shapes.Secret"),
        target: Box::new(IrValue::Local("s".to_string())),
        updates: vec![crate::ir::IrRecordUpdate {
            field: field.to_string(),
            value: int_const("7"),
        }],
    })]
}

fn construct() -> Vec<IrOp> {
    vec![ret(IrValue::Constructor {
        omitted: Vec::new(),
        type_: ParameterType::parse("shapes.Secret"),
        args: vec![int_const("1"), int_const("2"), int_const("3")],
    })]
}

/// A function taking `s AS shapes.Secret`, homed in `package` at `file`.
fn at(package: &str, file: &str, returns: &str, body: Vec<IrOp>) -> IrFunction {
    let mut f = func_returns(
        "run",
        returns,
        vec![param("s", "shapes.Secret", None)],
        body,
    );
    f.package = package.to_string();
    f.file = file.to_string();
    f
}

fn verdict(package: &str, file: &str, returns: &str, body: Vec<IrOp>) -> bool {
    let p = project(vec![at(package, file, returns, body)], vec![secret()]);
    rules(&p).iter().any(|r| r == "TYPE_MEMBER_NOT_VISIBLE")
}

#[test]
fn an_importer_is_refused_every_access_to_a_public_field() {
    assert!(verdict("", "src/main.mfb", "Integer", read("hidden")));
    assert!(verdict("", "src/main.mfb", "shapes.Secret", with("hidden")));
    assert!(verdict("", "src/main.mfb", "shapes.Secret", construct()));
}

#[test]
fn an_importer_is_refused_a_private_field_even_from_a_same_named_file() {
    assert!(verdict("", "src/main.mfb", "Integer", read("closed")));
    assert!(verdict("", "src/main.mfb", "shapes.Secret", with("closed")));
}

#[test]
fn another_file_of_the_package_sees_public_but_not_private() {
    assert!(!verdict(PKG, "src/other.mfb", "Integer", read("hidden")));
    assert!(!verdict(
        PKG,
        "src/other.mfb",
        "shapes.Secret",
        with("hidden")
    ));
    assert!(verdict(PKG, "src/other.mfb", "Integer", read("closed")));
    assert!(verdict(
        PKG,
        "src/other.mfb",
        "shapes.Secret",
        with("closed")
    ));
    assert!(verdict(PKG, "src/other.mfb", "shapes.Secret", construct()));
}

#[test]
fn the_declaring_file_keeps_every_access() {
    assert!(!verdict(PKG, "src/main.mfb", "Integer", read("closed")));
    assert!(!verdict(
        PKG,
        "src/main.mfb",
        "shapes.Secret",
        with("closed")
    ));
    assert!(!verdict(PKG, "src/main.mfb", "shapes.Secret", construct()));
}

#[test]
fn an_export_field_is_visible_to_everyone() {
    assert!(!verdict("", "src/main.mfb", "Integer", read("visible")));
    assert!(!verdict(
        "",
        "src/main.mfb",
        "shapes.Secret",
        with("visible")
    ));
}

/// An omitted field visibility is the type's (§13, bug-1201): `EXPORT` in an
/// `EXPORT TYPE`, `PUBLIC` in an unmarked type, `PRIVATE` in a `PRIVATE TYPE`.
fn read_unmarked(type_visibility: &str, package: &str, file: &str) -> bool {
    let mut ty = secret();
    ty.visibility = type_visibility.to_string();
    ty.fields[0].visibility = None;
    let p = project(
        vec![at(package, file, "Integer", read("visible"))],
        vec![ty],
    );
    rules(&p).iter().any(|r| r == "TYPE_MEMBER_NOT_VISIBLE")
}

#[test]
fn an_unmarked_field_takes_its_types_default() {
    assert!(read_unmarked("public", "", "src/x.mfb"));
    assert!(!read_unmarked("public", PKG, "src/x.mfb"));
    assert!(!read_unmarked("export", "", "src/x.mfb"));
}

/// bug-1201 (owner ruling): an unmarked field of a `PRIVATE TYPE` is `PRIVATE`,
/// so another file of the same package cannot read it; the declaring file can.
#[test]
fn an_unmarked_field_of_a_private_type_is_private() {
    assert!(read_unmarked("private", PKG, "src/x.mfb"));
    assert!(read_unmarked("private", "", "src/x.mfb"));
    assert!(!read_unmarked("private", PKG, "src/main.mfb"));
}
