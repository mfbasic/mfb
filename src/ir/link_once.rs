//! bug-1094: link once. A manifest package carries its own compiled copy of every
//! builtin it imports (`prefix_package_symbols` documents why it must), so an
//! executable that reaches one builtin from two units used to link two copies of it,
//! each with its own globals. This pass decides, per package and before the
//! package is renamed, which of its builtin entries are the SAME as the entry
//! already linked under that name, so the merge keeps one definition, one storage
//! slot and one initializer for them.
//!
//! Same means structurally equal after the rename: the package's entry, with every
//! name it reaches resolved the way this merge would resolve it, encodes to the
//! same bytes as the linked entry (`binary::*_encoding`, the `.mfp` wire form, which
//! records every IR node). A reference the package would rename to its own
//! identity can never equal one the linked copy spells otherwise, so an entry that
//! reaches anything the package keeps for itself is not the same; dropping it can
//! make its callers differ in turn, so the decision is iterated to a fixed point.
//! A function is compared up to a bijective renaming of the local names it binds
//! (`canonical`), because each unit numbers its generated locals from its own
//! counter; every other name must match as written.
//! Nothing here reads a builtin's, a package's or a sigil's name: only the
//! [`is_builtin_internal`] candidate rule, which `prefix_package_symbols` and the
//! verifier already share.

use super::*;
use crate::internal_name::is_builtin_internal;

mod canonical;

/// `function`'s wire encoding with the locals it binds renamed canonically, or
/// `None` when it cannot be renamed with a single reading.
fn canonical_encoding(function: &IrFunction) -> Option<Vec<u8>> {
    canonical::canonical_function(function).map(|f| binary::function_encoding(&f))
}

/// The entries one package links to a definition already in the merged project:
/// the package-side name of each, mapped to the name of the definition it shares.
#[derive(Clone, Default)]
pub struct LinkOnce {
    pub(crate) functions: HashMap<String, String>,
    pub(crate) bindings: HashMap<String, String>,
    pub(crate) types: HashMap<String, String>,
}

impl LinkOnce {
    fn len(&self) -> usize {
        self.functions.len() + self.bindings.len() + self.types.len()
    }

    /// The merged names this package's linked bindings resolve to: definitions
    /// another unit owns and initializes.
    pub fn linked_bindings(&self) -> HashSet<String> {
        self.bindings.values().cloned().collect()
    }
}

/// For each builtin entry name, the name its first definition has in the merged
/// project: the executable's own copy keeps its bare name, and the first package
/// to bring an entry the executable lacks gives it that package's identity name.
#[derive(Default)]
pub struct LinkOnceIndex {
    functions: HashMap<String, String>,
    bindings: HashMap<String, String>,
    types: HashMap<String, String>,
}

/// A project's declaration names, in declaration order (`prefix_package_symbols`
/// renames in place and never reorders).
pub struct DeclaredNames {
    functions: Vec<String>,
    bindings: Vec<String>,
    types: Vec<String>,
}

impl DeclaredNames {
    pub fn of(project: &IrProject) -> Self {
        Self {
            functions: project.functions.iter().map(|f| f.name.clone()).collect(),
            bindings: project.bindings.iter().map(|b| b.name.clone()).collect(),
            types: project.types.iter().map(|t| t.name.clone()).collect(),
        }
    }
}

impl LinkOnceIndex {
    /// The executable's own builtin entries, each its own first definition.
    pub fn of_program(program: &IrProject) -> Self {
        let mut index = Self::default();
        let names = DeclaredNames::of(program);
        index.record(&names, &names);
        index
    }

    /// Record a merged package's builtin entries no earlier unit defined, under
    /// the names the merge gave them (`after`, index for index with `before`).
    pub fn record(&mut self, before: &DeclaredNames, after: &DeclaredNames) {
        let record = |table: &mut HashMap<String, String>, before: &[String], after: &[String]| {
            for (name, merged) in before.iter().zip(after) {
                if is_builtin_internal(name) {
                    table.entry(name.clone()).or_insert_with(|| merged.clone());
                }
            }
        };
        record(&mut self.functions, &before.functions, &after.functions);
        record(&mut self.bindings, &before.bindings, &after.bindings);
        record(&mut self.types, &before.types, &after.types);
    }
}

/// Decide which of `package`'s builtin entries are the same as the definition
/// `index` names for them in `merged`. `package` is as decoded (not yet
/// renamed); `id`/`owners` are what [`prefix_package_symbols`] will be called with.
pub fn link_once(
    index: &LinkOnceIndex,
    merged: &IrProject,
    package: &IrProject,
    id: &str,
    owners: &crate::manifest::package::PackageTypeOwners,
) -> LinkOnce {
    let merged_functions: HashMap<&str, &IrFunction> = merged
        .functions
        .iter()
        .map(|f| (f.name.as_str(), f))
        .collect();
    let merged_bindings: HashMap<&str, &IrBinding> = merged
        .bindings
        .iter()
        .map(|b| (b.name.as_str(), b))
        .collect();
    let merged_types: HashMap<&str, &IrType> =
        merged.types.iter().map(|t| (t.name.as_str(), t)).collect();

    let pair = |table: &HashMap<String, String>,
                names: &mut dyn Iterator<Item = &String>,
                present: &dyn Fn(&str) -> bool| {
        names
            .filter(|name| is_builtin_internal(name))
            .filter_map(|name| {
                let target = table.get(name)?;
                present(target).then(|| (name.clone(), target.clone()))
            })
            .collect::<HashMap<String, String>>()
    };
    let mut links = LinkOnce {
        functions: pair(
            &index.functions,
            &mut package.functions.iter().map(|f| &f.name),
            &|name| merged_functions.contains_key(name),
        ),
        bindings: pair(
            &index.bindings,
            &mut package.bindings.iter().map(|b| &b.name),
            &|name| merged_bindings.contains_key(name),
        ),
        types: pair(
            &index.types,
            &mut package.types.iter().map(|t| &t.name),
            &|name| merged_types.contains_key(name),
        ),
    };

    loop {
        if links.len() == 0 {
            return links;
        }
        let mut renamed = package.clone();
        prefix_package_symbols(&mut renamed, id, owners, &links);
        let before = links.len();
        let differs = |table: &HashMap<String, String>,
                       original: &[String],
                       renamed: &[Option<Vec<u8>>],
                       linked: &dyn Fn(&str) -> Option<Vec<u8>>| {
            original
                .iter()
                .zip(renamed)
                .filter_map(|(name, bytes)| {
                    let target = table.get(name)?;
                    let same = bytes.is_some() && linked(target) == *bytes;
                    (!same).then(|| name.clone())
                })
                .collect::<Vec<String>>()
        };
        let original = DeclaredNames::of(package);
        // A function compares with the locals it binds renamed canonically
        // ([`canonical::canonical_function`]): each unit numbers its generated
        // locals itself. `None` (no single reading) never compares equal.
        let function_bytes: Vec<Option<Vec<u8>>> =
            renamed.functions.iter().map(canonical_encoding).collect();
        let binding_bytes: Vec<Option<Vec<u8>>> = renamed
            .bindings
            .iter()
            .map(|b| Some(binary::binding_encoding(b)))
            .collect();
        let type_bytes: Vec<Option<Vec<u8>>> = renamed
            .types
            .iter()
            .map(|t| Some(binary::type_encoding(t)))
            .collect();
        for name in differs(
            &links.functions,
            &original.functions,
            &function_bytes,
            &|t| merged_functions.get(t).and_then(|f| canonical_encoding(f)),
        ) {
            links.functions.remove(&name);
        }
        for name in differs(&links.bindings, &original.bindings, &binding_bytes, &|t| {
            merged_bindings.get(t).map(|b| binary::binding_encoding(b))
        }) {
            links.bindings.remove(&name);
        }
        for name in differs(&links.types, &original.types, &type_bytes, &|t| {
            merged_types.get(t).map(|ty| binary::type_encoding(ty))
        }) {
            links.types.remove(&name);
        }
        if links.len() == before {
            return links;
        }
    }
}
