//! bug-1727: the cycle structure of the type graph, decided once per model.
//!
//! The type graph's edges are [`type_components`] (a record's or variant's field types, a union's
//! variants, a collection's payloads, a `Result`'s payload). Two questions are asked of it for
//! nearly every bind, temporary and store: does a type lie on a cycle
//! ([`type_participates_in_cycle`]), and can a cycle be reached from it
//! ([`type_reaches_cycle`]). They used to be answered by a depth-first search over `ParameterType`
//! VALUES, cloning and hashing whole subtrees at every step, per query. For a chain type of depth
//! D (`List OF List OF ... Integer`) that is O(D) per step, O(D) steps, and again per reachable
//! component and per seed: O(D^4).
//!
//! **The rule that makes it cheap.** A cycle must pass through a *nominal* type (a record, a
//! union variant or a union: the keys [`type_components`] looks up in the model), because a
//! structural type (`List`, `Map`, `Result`) has only strictly smaller types as components. So
//! every node on a cycle is reachable from a nominal, and a type that mentions no nominal on or
//! before a cycle can never be on one or reach one. [`TypeCycles`] therefore runs one
//! strongly-connected-component pass over the graph the model's nominals span, when the model is
//! finished, and the two predicates become a set lookup and a by-reference walk of the queried
//! type that stops at its nominal leaves.

use super::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The cycle facts of one model's type graph. Derived from the model's nominal tables by
/// [`TypeModel::index_type_cycles`]; the empty value (no nominals, no cycles) is what a model
/// holds until it is finished.
#[derive(Default)]
pub(crate) struct TypeCycles {
    /// Every node of the graph that lies on a cycle: some non-empty path of component edges
    /// leads from it back to itself.
    cyclic: HashSet<ParameterType>,
    /// Every node of the graph from which a cyclic node is reachable, itself included.
    reaching: HashSet<ParameterType>,
}

/// A type's components are only ever looked up in the model's nominal tables when it is not one
/// of these: a collection or `Result` is structural, and its components are its own subtrees.
/// (`SetOf` has no components; it is a leaf here exactly as it is in [`type_components`].)
pub(crate) fn is_structural_type(type_: &ParameterType) -> bool {
    matches!(
        type_,
        ParameterType::ListOf(_) | ParameterType::MapOf(..) | ParameterType::ResultOf(_)
    )
}

/// [`type_components`] without the clones: the components of `type_`, borrowed from `type_` (a
/// structural type's own subtrees) or from `model` (a nominal's fields or variants).
pub(crate) fn type_component_refs<'a>(
    model: &'a TypeModel,
    type_: &'a ParameterType,
) -> Vec<&'a ParameterType> {
    if is_structural_type(type_) {
        return structural_component_refs(type_);
    }
    if let Some(fields) = model.record_fields.get(type_) {
        return fields.iter().map(|(_, field_type)| field_type).collect();
    }
    if let Some(fields) = model.union_variant_fields.get(type_) {
        return fields.iter().map(|(_, field_type)| field_type).collect();
    }
    if model.union_names.contains(type_) {
        return model.variants_for_union(type_).collect();
    }
    Vec::new()
}

/// The components of a structural type: a list's element, a map's key and value (the `RES`
/// marker peeled, as the collection accessors do), a `Result`'s success payload.
fn structural_component_refs(type_: &ParameterType) -> Vec<&ParameterType> {
    if let Some(element) = typed_list_element_type(type_) {
        return vec![element];
    }
    if let Some((key, value)) = typed_map_type_parts(type_) {
        return vec![key, value];
    }
    if let ParameterType::ResultOf(payload) = type_ {
        return vec![&**payload];
    }
    Vec::new()
}

impl TypeCycles {
    /// Index the graph the model's nominals span and mark which nodes lie on, or reach, a cycle.
    pub(crate) fn build(model: &TypeModel) -> Self {
        // Nodes: every nominal, and everything reachable from one by a component edge.
        fn intern<'a>(
            type_: &'a ParameterType,
            ids: &mut HashMap<&'a ParameterType, usize>,
            nodes: &mut Vec<&'a ParameterType>,
        ) -> usize {
            *ids.entry(type_).or_insert_with(|| {
                nodes.push(type_);
                nodes.len() - 1
            })
        }
        let mut ids: HashMap<&ParameterType, usize> = HashMap::new();
        let mut nodes: Vec<&ParameterType> = Vec::new();
        let mut edges: Vec<Vec<usize>> = Vec::new();
        for root in model
            .record_fields
            .keys()
            .chain(model.union_variant_fields.keys())
            .chain(model.union_names.iter())
        {
            intern(root, &mut ids, &mut nodes);
        }
        let mut next = 0;
        while next < nodes.len() {
            let node = nodes[next];
            let successors: Vec<usize> = type_component_refs(model, node)
                .into_iter()
                .map(|component| intern(component, &mut ids, &mut nodes))
                .collect();
            edges.push(successors);
            next += 1;
        }
        Self::mark(&nodes, &edges)
    }

    /// Tarjan's strongly-connected components over `edges`; a node is cyclic when its component
    /// has more than one member or it has an edge to itself, and reaching when it is cyclic or
    /// any successor's component is. Components complete successors-first, so one pass suffices.
    fn mark(nodes: &[&ParameterType], edges: &[Vec<usize>]) -> Self {
        let count = nodes.len();
        const UNSEEN: usize = usize::MAX;
        let mut index = vec![UNSEEN; count];
        let mut low = vec![0usize; count];
        let mut on_stack = vec![false; count];
        let mut component = vec![UNSEEN; count];
        let mut component_cyclic: Vec<bool> = Vec::new();
        let mut component_reaching: Vec<bool> = Vec::new();
        let mut stack: Vec<usize> = Vec::new();
        let mut counter = 0usize;
        // (node, next successor to visit): the recursion made explicit, so a long chain of
        // nominals cannot overflow the thread's stack.
        let mut work: Vec<(usize, usize)> = Vec::new();
        for start in 0..count {
            if index[start] != UNSEEN {
                continue;
            }
            work.push((start, 0));
            while let Some(&(node, cursor)) = work.last() {
                if cursor == 0 && index[node] == UNSEEN {
                    index[node] = counter;
                    low[node] = counter;
                    counter += 1;
                    stack.push(node);
                    on_stack[node] = true;
                }
                if let Some(&successor) = edges[node].get(cursor) {
                    work.last_mut().expect("work item").1 += 1;
                    if index[successor] == UNSEEN {
                        work.push((successor, 0));
                    } else if on_stack[successor] {
                        low[node] = low[node].min(index[successor]);
                    }
                    continue;
                }
                work.pop();
                if let Some(&(parent, _)) = work.last() {
                    low[parent] = low[parent].min(low[node]);
                }
                if low[node] != index[node] {
                    continue;
                }
                let id = component_cyclic.len();
                let mut members = Vec::new();
                while let Some(member) = stack.pop() {
                    on_stack[member] = false;
                    component[member] = id;
                    members.push(member);
                    if member == node {
                        break;
                    }
                }
                let cyclic = members.len() > 1 || edges[node].contains(&node);
                let reaching = cyclic
                    || members.iter().any(|&member| {
                        edges[member].iter().any(|&successor| {
                            component[successor] != id && component_reaching[component[successor]]
                        })
                    });
                component_cyclic.push(cyclic);
                component_reaching.push(reaching);
            }
        }
        let mut cycles = Self::default();
        for (node, type_) in nodes.iter().enumerate() {
            if component_cyclic[component[node]] {
                cycles.cyclic.insert((*type_).clone());
            }
            if component_reaching[component[node]] {
                cycles.reaching.insert((*type_).clone());
            }
        }
        cycles
    }

    /// Whether `type_` lies on a cycle.
    pub(crate) fn on_cycle(&self, type_: &ParameterType) -> bool {
        self.cyclic.contains(type_)
    }

    /// Whether `type_` is one of the graph's nodes from which a cycle is reachable (itself
    /// included). A type the graph does not contain is not.
    fn node_reaches_cycle(&self, type_: &ParameterType) -> bool {
        self.reaching.contains(type_)
    }
}

impl TypeModel {
    /// Derive [`Self::type_cycles`] from the nominal tables. Called by `finish`, after the
    /// tables are complete; call it again after editing `record_fields`, `union_variant_fields`,
    /// `union_names` or the union variant order by hand (a test model does).
    pub(crate) fn index_type_cycles(&mut self) {
        self.type_cycles = Arc::new(TypeCycles::build(self));
    }
}

/// True when `type_` lies on a cycle of the type graph.
pub(crate) fn on_type_cycle(model: &TypeModel, type_: &ParameterType) -> bool {
    model.type_cycles.on_cycle(type_)
}

/// True when a cycle is reachable from `type_` (itself included). A structural type is walked by
/// reference down to its nominal leaves, whose answers the model holds; nothing is cloned or
/// hashed but the leaves.
pub(crate) fn reaches_type_cycle(model: &TypeModel, type_: &ParameterType) -> bool {
    let mut stack = vec![type_];
    while let Some(current) = stack.pop() {
        if is_structural_type(current) {
            stack.extend(structural_component_refs(current));
        } else if model.type_cycles.node_reaches_cycle(current) {
            return true;
        }
    }
    false
}

/// True when some type reachable from `root` through component edges (`root` included)
/// satisfies `hit`. `peel` names one extra child of a node that is not a component (a `RES`
/// marker's inner type). Reachability does not depend on visit order, so a node is remembered
/// only if it is not structural: every cycle passes through a nominal, and a structural subtree
/// is finite, so this still terminates and each nominal is expanded once, without hashing the
/// deep structural types between them (bug-1727).
pub(crate) fn reachable_type_any<'a>(
    model: &'a TypeModel,
    root: &'a ParameterType,
    hit: impl Fn(&ParameterType) -> bool,
    peel: impl Fn(&'a ParameterType) -> Option<&'a ParameterType>,
) -> bool {
    let mut seen: HashSet<&'a ParameterType> = HashSet::new();
    let mut stack = vec![root];
    while let Some(current) = stack.pop() {
        if !is_structural_type(current) && !seen.insert(current) {
            continue;
        }
        if hit(current) {
            return true;
        }
        stack.extend(peel(current));
        stack.extend(type_component_refs(model, current));
    }
    false
}
