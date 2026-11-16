//! bug-1568: the ONE `INCLUDES` expansion (`mfb spec language types` §4.3).
//!
//! A union's members are the members of each union it `INCLUDES`, expanded
//! depth-first in declaration order, followed by its own. The included union may
//! be the project's own or an imported package's; an imported union is a leaf,
//! because a `.mfp` row already carries its expanded member list (the writer
//! flattens `INCLUDES` before serializing).
//!
//! Every consumer that needs a union's members walks them through
//! [`expand_union`], each over its own table of local AND imported unions:
//! lowering's variant table (`ir::lower::TypeIndex::new`), the verifier
//! (`ir::verify::TypeEnv::union_variants` / `expanded_union_variant_names`), and
//! the resolver's included-member aliases (`resolver::included_members`). Before
//! this, lowering expanded over the project's own unions only, so an imported
//! union's members never joined the including union's variant table.

use std::collections::HashSet;
use std::hash::Hash;

/// What one union row says: the unions it includes, then its own members.
pub(crate) struct UnionRow<K, M> {
    pub(crate) includes: Vec<K>,
    pub(crate) members: Vec<M>,
}

/// The expanded members of a union, and whether every union the walk reached
/// was known (`complete`). An unknown include contributes nothing.
pub(crate) struct UnionExpansion<K, M> {
    pub(crate) members: Vec<M>,
    pub(crate) complete: bool,
    /// bug-1982: the `INCLUDES` path from the root back to itself (`[X, Y, X]`)
    /// when the root is on an include cycle, which has no member set (§4.3).
    pub(crate) cycle: Option<Vec<K>>,
}

/// Expand `root`'s `INCLUDES`, asking `row` for each union's row (`None` for a
/// name that is not a known union). Cycle-guarded on the current DFS path, so a
/// self- or mutually-including union terminates (bug-194) while a diamond still
/// expands each edge; a path that returns to the root is recorded as its
/// `cycle` (bug-1982).
pub(crate) fn expand_union<K, M>(
    root: &K,
    row: &mut impl FnMut(&K) -> Option<UnionRow<K, M>>,
) -> UnionExpansion<K, M>
where
    K: Clone + Eq + Hash,
{
    let mut expansion = UnionExpansion {
        members: Vec::new(),
        complete: true,
        cycle: None,
    };
    expand_into(
        root,
        row,
        &mut Vec::new(),
        &mut HashSet::new(),
        &mut expansion,
    );
    expansion
}

fn expand_into<K, M>(
    union: &K,
    row: &mut impl FnMut(&K) -> Option<UnionRow<K, M>>,
    path: &mut Vec<K>,
    visiting: &mut HashSet<K>,
    out: &mut UnionExpansion<K, M>,
) where
    K: Clone + Eq + Hash,
{
    if !visiting.insert(union.clone()) {
        if out.cycle.is_none() && path.first() == Some(union) {
            let mut cycle = path.clone();
            cycle.push(union.clone());
            out.cycle = Some(cycle);
        }
        return;
    }
    path.push(union.clone());
    match row(union) {
        Some(UnionRow { includes, members }) => {
            for include in &includes {
                expand_into(include, row, path, visiting, out);
            }
            out.members.extend(members);
        }
        None => out.complete = false,
    }
    path.pop();
    visiting.remove(union);
}
