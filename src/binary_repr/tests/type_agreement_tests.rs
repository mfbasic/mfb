// ---------------------------------------------------------------------------
// bug-907: an `.mfp`'s TYPE_TABLE and its IR declarations must agree.
// ---------------------------------------------------------------------------

use super::fixtures::*;
use super::*;

/// A package whose TYPE_TABLE (and every other metadata section) is lowered
/// from `rich_project`, but whose IR payload is `rich_project` after `edit`:
/// the two views of one declaration disagree exactly where `edit` changed it.
fn mfp_whose_ir_differs(edit: impl FnOnce(&mut IrProject)) -> std::path::PathBuf {
    let metadata = BinaryReprMetadata::new("richpkg".to_string(), "1.0.0".to_string());
    let mut lowered = lower_project(&rich_project(), &metadata).expect("lower");
    let mut edited = rich_project();
    edit(&mut edited);
    lowered.binary_repr = lower_project(&edited, &metadata)
        .expect("lower the edited IR")
        .binary_repr;
    temp_mfp(&wrap_mfp(&lowered.encode(), "richpkg", "richpkg", "1.0.0"))
}

fn ir_type<'a>(project: &'a mut IrProject, name: &str) -> &'a mut crate::ir::IrType {
    project
        .types
        .iter_mut()
        .find(|type_| type_.name == name)
        .expect("fixture type")
}

fn refusal(path: &std::path::Path) -> String {
    match read_package_ir_with_identity(path) {
        Ok(_) => panic!("a package whose TYPE_TABLE and IR disagree was accepted"),
        Err(err) => err,
    }
}

#[test]
fn an_agreeing_package_reads() {
    let path = mfp_whose_ir_differs(|_| {});
    assert!(read_package_ir_with_identity(&path).is_ok());
}

/// The bug's case: IR `Red, G` against TYPE_TABLE `Red, Green` printed another
/// member's name for `toString`.
#[test]
fn an_enum_member_spelled_differently_in_the_ir_is_refused() {
    let path = mfp_whose_ir_differs(|project| {
        ir_type(project, "Color").members[1].name = "G".to_string();
    });
    let err = refusal(&path);
    assert!(err.contains("Color"), "{err}");
}

/// Same names, other ordinals: each member's ordinal is its position.
#[test]
fn enum_members_reordered_in_the_ir_are_refused() {
    let path = mfp_whose_ir_differs(|project| {
        ir_type(project, "Color").members.reverse();
    });
    let err = refusal(&path);
    assert!(err.contains("Color"), "{err}");
}

#[test]
fn a_record_field_renamed_or_retyped_in_the_ir_is_refused() {
    let renamed = mfp_whose_ir_differs(|project| {
        ir_type(project, "Point").fields[1].name = "z".to_string();
    });
    assert!(refusal(&renamed).contains("Point"));
    let retyped = mfp_whose_ir_differs(|project| {
        ir_type(project, "Point").fields[0].type_ = crate::types::ParameterType::parse("String");
    });
    assert!(refusal(&retyped).contains("Point"));
}

#[test]
fn a_union_variant_that_differs_in_the_ir_is_refused() {
    let path = mfp_whose_ir_differs(|project| {
        ir_type(project, "Shape").variants[0].fields[0].name = "q".to_string();
    });
    assert!(refusal(&path).contains("Shape"));
}

/// The table's own two views of an enum member: its position and its recorded
/// ordinal. (A whole package with only this edit is already refused by its ABI
/// hash, which covers the ordinal; a producer can restamp that hash, so the
/// decoder checks the entry itself.)
#[test]
fn a_type_table_enum_ordinal_that_is_not_its_position_is_refused() {
    let metadata = BinaryReprMetadata::new("richpkg".to_string(), "1.0.0".to_string());
    let mut lowered = lower_project(&rich_project(), &metadata).expect("lower");
    let index = lowered
        .types
        .entries
        .iter()
        .position(|entry| entry.abi_export_kind == Some(BinaryReprExportKind::Enum))
        .expect("the enum entry");
    // count u32, then (name u32, ordinal u32) per member: member 1's ordinal.
    lowered.types.entries[index].payload[16..20].copy_from_slice(&7u32.to_le_bytes());
    let names = type_entry_names(&lowered.types, &lowered.strings.values).expect("names");
    let err = match decode_type_export(
        "Color",
        BinaryReprExportKind::Enum,
        &lowered.types.entries[index],
        &names,
        &lowered.strings.values,
    ) {
        Ok(_) => panic!("an enum ordinal off its position was accepted"),
        Err(err) => err,
    };
    assert!(err.contains("ordinal 7 at position 1"), "{err}");
}
