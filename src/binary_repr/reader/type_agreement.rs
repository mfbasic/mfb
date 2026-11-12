//! bug-907: an `.mfp` carries each exported type twice — in `TYPE_TABLE`, which
//! the importer's front end reads, and as a declaration in the `IR` payload,
//! which lowering reads. Nothing derived one from the other on the way in, so a
//! package whose two views disagree was accepted and `toString(<enum>)` printed
//! another member's name. The reader refuses such a package: the two views of
//! every exported declaration must be the same shape.

use super::*;
use crate::types::ParameterType;

/// Refuse a package whose `TYPE_TABLE` exports (`exports`, as
/// `package_type_exports` decodes them) and IR declarations disagree:
/// every exported type defined here (a re-exported foreign type's declaration
/// lives in its owner) is declared in the IR with the same kind and the same
/// shape, every type spelled as the table spells it ([`table_spelling`]) — a
/// record's fields, a union's concrete variants (included unions
/// expanded, as the writer flattens them) and their fields, an enum's members in
/// ordinal order. A native `LINK` resource exported as an opaque type has no IR
/// declaration (the IR payload does not carry native resources): its other view
/// is its `RESOURCE_TABLE` entry.
pub(in crate::binary_repr) fn validate_type_table_agrees_with_ir(
    package: &PackageBinaryRepr,
    exports: &[BinaryReprTypeExport],
    ir: &IrProject,
) -> Result<(), String> {
    let native_resources = native_resource_type_names(package);
    let declared: HashMap<&str, &IrType> = ir
        .types
        .iter()
        .map(|type_| (type_.name.as_str(), type_))
        .collect();
    let spelling = table_spelling(package);
    for export in exports {
        if export.foreign_owner.is_some() {
            continue;
        }
        let disagree = |what: String| {
            Err(format!(
                "exported type `{}` disagrees between the type table and the IR: {what}",
                export.name
            ))
        };
        let Some(ir_type) = declared.get(export.name.as_str()) else {
            if export.kind == BinaryReprExportKind::Type
                && export.fields.is_empty()
                && native_resources.contains(export.name.as_str())
            {
                continue;
            }
            return disagree("the IR does not declare it".to_string());
        };
        let table_shape = table_shape(export);
        let ir_shape = ir_shape(&declared, ir_type, &spelling)?;
        if table_shape != ir_shape {
            return disagree(format!("type table {table_shape:?}, IR {ir_shape:?}"));
        }
    }
    Ok(())
}

/// One declaration's shape, as both views can state it: its kind and, in order,
/// each part's name with its fields (`name AS type`). A record is one part per
/// field (no fields of its own), a union one per concrete variant, an enum one
/// per member (whose position is its ordinal).
#[derive(Debug, PartialEq)]
enum Shape {
    Record(Vec<(String, String)>),
    Union(Vec<(String, Vec<(String, String)>)>),
    Enum(Vec<String>),
}

fn table_shape(export: &BinaryReprTypeExport) -> Shape {
    let fields = |fields: &[BinaryReprTypeField]| {
        fields
            .iter()
            .map(|field| (field.name.clone(), field.type_.clone()))
            .collect::<Vec<_>>()
    };
    match export.kind {
        BinaryReprExportKind::Union => Shape::Union(
            export
                .variants
                .iter()
                .map(|variant| (variant.name.clone(), fields(&variant.fields)))
                .collect(),
        ),
        BinaryReprExportKind::Enum => Shape::Enum(export.members.clone()),
        // `Type` (`package_type_exports` yields no `Func`).
        _ => Shape::Record(fields(&export.fields)),
    }
}

fn ir_shape(
    declared: &HashMap<&str, &IrType>,
    ir_type: &IrType,
    spelling: &impl Fn(&ParameterType) -> String,
) -> Result<Shape, String> {
    let fields = |fields: &[crate::ir::IrField]| {
        fields
            .iter()
            .map(|field| (field.name.clone(), spelling(&field.type_)))
            .collect::<Vec<_>>()
    };
    Ok(match ir_type.kind.as_str() {
        "union" => Shape::Union(
            concrete_union_variants(declared, ir_type)?
                .into_iter()
                .map(|variant| (variant.name.clone(), fields(&variant.fields)))
                .collect(),
        ),
        "enum" => Shape::Enum(
            ir_type
                .members
                .iter()
                .map(|member| member.name.clone())
                .collect(),
        ),
        _ => Shape::Record(fields(&ir_type.fields)),
    })
}

/// An IR type as the package's `TYPE_TABLE` spells it, so the two views are compared
/// in one form: each nominal the table has no entry for is mapped to the foreign
/// (dependency-owned) entry the writer encoded it as ([`foreign_type_key`]) — the IR
/// keeps the qualified `dom391.Node` the table keys bare, as `Node`. A table that does
/// not decode names nothing here (its own reader refuses it).
fn table_spelling(package: &PackageBinaryRepr) -> impl Fn(&ParameterType) -> String {
    let strings = &package.project.strings.values;
    let mut entries = HashSet::new();
    let mut foreign = HashSet::new();
    for entry in &package.project.types.entries {
        let Ok(name) = string_at(strings, entry.name) else {
            continue;
        };
        if entry.kind == FOREIGN_TYPE_KIND {
            foreign.insert(name.to_string());
        }
        entries.insert(name.to_string());
    }
    move |type_: &ParameterType| {
        type_
            .map_nominals(&|name| {
                if entries.contains(name) {
                    return None;
                }
                foreign_type_key(name, |key| foreign.contains(key)).map(str::to_string)
            })
            .name()
            .into_owned()
    }
}

/// The type names of the package's native `LINK` resources: its `RESOURCE_TABLE`
/// entries flagged `NATIVE` without `STANDARD` (`ResourceTable::add_native`). An
/// entry whose type id names no type declares nothing nameable here (that table's
/// own reader refuses it).
fn native_resource_type_names(package: &PackageBinaryRepr) -> HashSet<String> {
    let Ok(type_names) = type_entry_names(&package.project.types, &package.project.strings.values)
    else {
        return HashSet::new();
    };
    package
        .project
        .resources
        .entries
        .iter()
        .filter(|entry| {
            entry.flags & RESOURCE_FLAG_NATIVE != 0 && entry.flags & RESOURCE_FLAG_STANDARD == 0
        })
        .filter_map(|entry| type_name(&type_names, entry.type_id).ok())
        .map(str::to_string)
        .collect()
}
