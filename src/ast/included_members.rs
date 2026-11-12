//! bug-1568: the bare names of a union's included members (`mfb spec language
//! types` §4.3).
//!
//! "Included members are reintroduced as members of the new union for
//! construction and matching. In the declaring package they are addressed like
//! local types." A member a project union includes from an IMPORTED package's
//! union (`UNION Extra INCLUDES shapes::Shape`) is therefore addressable bare in
//! the project (`Circle[radius := 10.0]`, `CASE Circle(c)`), as well as by its
//! package-qualified name (`shapes::Circle`).
//!
//! The parser canonicalizes a type-position `pkg::Leaf` to `pkg.Leaf`; this pass
//! finishes that canonicalization for the bare spelling, right after the
//! project's files are parsed: each bare included-member name is rewritten to the
//! member's one identity, `<package>.<Name>`, so the resolver, the
//! monomorphizer, lowering and the verifier all see a single type. The members
//! come from the one `INCLUDES` expansion (`ir::union_includes`) over the
//! project's unions and the imported ones.
//!
//! The bare name stays the project's own where the project has a say: a project
//! type of the same name keeps it (the qualified spelling still reaches the
//! member), and two included members sharing a leaf from different packages make
//! the bare leaf ambiguous, so neither is aliased.

use crate::ast::{AstFile, Item, TypeDeclKind};
use crate::ir::union_includes::{expand_union, UnionRow};
use crate::ir::{ImportedTypeDef, ImportedTypeKind};
use std::collections::{HashMap, HashSet};

/// Rewrite the bare names of included imported-union members in `files` to their
/// package-qualified identity. `imported` is every imported package's type table.
pub(crate) fn alias_included_members(files: &mut [AstFile], imported: &[ImportedTypeDef]) {
    let aliases = included_member_aliases(files, imported);
    if aliases.is_empty() {
        return;
    }
    for file in files.iter_mut().filter(|file| is_project_source(file)) {
        // A file reaches a package's types only through its own IMPORT of that
        // package (spec modules-and-packages §13), so a bare alias applies where
        // the qualified spelling would resolve.
        let visible: HashMap<String, String> = aliases
            .iter()
            .filter(|(_, member)| {
                let package = member.split('.').next().unwrap_or_default();
                file.imports
                    .iter()
                    .any(|import| import.package_name() == package)
            })
            .map(|(leaf, member)| (leaf.clone(), member.clone()))
            .collect();
        if !visible.is_empty() {
            super::scope_privates::rewrite_file_type_names(file, &visible);
        }
    }
}

/// Toolchain-provided source (injected built-in packages, the `<builtin …>`
/// prelude) is neither aliased nor read for project declarations, as in
/// `scope_privates`.
fn is_project_source(file: &AstFile) -> bool {
    !file.internal && !file.path.starts_with('<')
}

/// `bare leaf -> <package>.<Name>` for every imported member a project union
/// includes, minus the leaves the project declares itself and the ambiguous ones.
fn included_member_aliases(
    files: &[AstFile],
    imported: &[ImportedTypeDef],
) -> HashMap<String, String> {
    let project_files = || files.iter().filter(|file| is_project_source(file));
    let mut local_unions: HashMap<&str, (&[String], Vec<String>)> = HashMap::new();
    let mut declared: HashSet<&str> = HashSet::new();
    for file in project_files() {
        for item in &file.items {
            match item {
                Item::Type(decl) => {
                    declared.insert(&decl.name);
                    if matches!(decl.kind, TypeDeclKind::Union) {
                        let members = decl.variants.iter().map(|v| v.name.clone()).collect();
                        local_unions.insert(&decl.name, (&decl.includes, members));
                    }
                }
                Item::Resource(resource) => {
                    declared.insert(&resource.name);
                }
                _ => {}
            }
        }
    }
    let imported_unions: HashMap<&str, &ImportedTypeDef> = imported
        .iter()
        .filter(|def| def.kind == ImportedTypeKind::Union)
        .map(|def| (def.name.as_str(), def))
        .collect();
    let imported_members: HashSet<&str> = imported_unions
        .values()
        .flat_map(|def| def.variants.iter().map(|variant| variant.name.as_str()))
        .collect();

    let mut by_leaf: HashMap<String, HashSet<String>> = HashMap::new();
    for union in local_unions.keys() {
        let expansion = expand_union(&union.to_string(), &mut |name: &String| {
            if let Some((includes, members)) = local_unions.get(name.as_str()) {
                return Some(UnionRow {
                    includes: includes.to_vec(),
                    members: members.clone(),
                });
            }
            imported_unions.get(name.as_str()).map(|def| UnionRow {
                includes: Vec::new(),
                members: def.variants.iter().map(|v| v.name.clone()).collect(),
            })
        });
        for member in expansion.members {
            if !imported_members.contains(member.as_str()) {
                continue;
            }
            if let Some((_, leaf)) = member.rsplit_once('.') {
                by_leaf.entry(leaf.to_string()).or_default().insert(member);
            }
        }
    }
    by_leaf
        .into_iter()
        .filter(|(leaf, _)| !declared.contains(leaf.as_str()))
        .filter(|(leaf, _)| !crate::ir::is_builtin_type_name(leaf))
        .filter_map(|(leaf, members)| {
            (members.len() == 1).then(|| (leaf, members.into_iter().next().unwrap_or_default()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::ImportedTypeVariant;

    fn shapes() -> ImportedTypeDef {
        ImportedTypeDef {
            name: "shapes.Shape".to_string(),
            kind: ImportedTypeKind::Union,
            fields: Vec::new(),
            variants: ["shapes.Circle", "shapes.Rect"]
                .iter()
                .map(|name| ImportedTypeVariant {
                    name: name.to_string(),
                    fields: Vec::new(),
                })
                .collect(),
            members: Vec::new(),
        }
    }

    fn parse(source: &str) -> Vec<AstFile> {
        crate::testutil::project_from_src(source).files
    }

    #[test]
    fn an_included_imported_member_is_aliased_bare_unless_the_project_owns_the_name() {
        let files = parse(
            "IMPORT shapes\nTYPE Rect\n  w AS Float\nEND TYPE\nUNION Extra INCLUDES shapes::Shape\n  Tri\nEND UNION\nTYPE Tri\n  a AS Float\nEND TYPE\n",
        );
        let aliases = included_member_aliases(&files, &[shapes()]);
        assert_eq!(
            aliases.get("Circle").map(String::as_str),
            Some("shapes.Circle")
        );
        assert_eq!(
            aliases.get("Rect"),
            None,
            "the project's own Rect keeps the name"
        );
        assert_eq!(aliases.get("Tri"), None, "a local member is not an alias");
    }
}
