//! A scope of named bindings that a nested scope can layer over instead of copying.
//!
//! The compiler's walkers (the resolver, the type queries, the shape walker, the monomorphizer)
//! each carry "the locals visible here" as a map. Entering a lambda used to COPY that whole map to
//! add the lambda's parameters, so a function holding N lambdas cost O(N * locals) in every walker
//! (bug-1789); entering a block (`IF`/loop/`CASE` body) did the same, so N blocks cost the same
//! (bug-2461). A walker reads its scope through [`Scope`] instead, and a lambda's parameters or a
//! block's own declarations sit in a [`ScopeLayer`] over the enclosing scope: the layer holds only
//! its own names and defers every other lookup to its parent. A walker that also declares names
//! (a statement walk) takes a [`ScopeMut`]: the function's top-level map is one, a block's layer is
//! one, and a name declared in a block vanishes with its layer.

use std::collections::HashMap;

/// The bindings visible at a point: a name's value, innermost binding first.
pub(crate) trait Scope<V> {
    /// The value `name` is bound to, if it is bound.
    fn get(&self, name: &str) -> Option<&V>;

    /// Whether `name` is bound at all.
    fn contains_key(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// Every visible binding as one owned map, for a walker whose nested scope declares names of
    /// its own (an inline `TRAP` handler's statements). O(bindings): not for per-lambda use.
    fn to_map(&self) -> HashMap<String, V>;
}

impl<V: Clone> Scope<V> for HashMap<String, V> {
    fn get(&self, name: &str) -> Option<&V> {
        HashMap::get(self, name)
    }

    fn contains_key(&self, name: &str) -> bool {
        HashMap::contains_key(self, name)
    }

    fn to_map(&self) -> HashMap<String, V> {
        self.clone()
    }
}

/// A scope that can also declare names: what a statement walk takes, since a `LET` binds into the
/// scope it is walked in.
pub(crate) trait ScopeMut<V>: Scope<V> {
    /// Bind `name` to `value` here, replacing an earlier binding of the same name in this scope.
    fn bind(&mut self, name: String, value: V);
}

impl<V: Clone> ScopeMut<V> for HashMap<String, V> {
    fn bind(&mut self, name: String, value: V) {
        self.insert(name, value);
    }
}

/// Names bound over an enclosing scope. Lookups try the layer first, so a layered name
/// shadows the enclosing one exactly as an `insert` into a copy of the enclosing map did, and
/// nothing of the enclosing scope is copied.
pub(crate) struct ScopeLayer<'a, V> {
    parent: &'a dyn Scope<V>,
    own: HashMap<String, V>,
}

impl<'a, V> ScopeLayer<'a, V> {
    /// An empty layer over `parent`.
    pub(crate) fn over(parent: &'a dyn Scope<V>) -> Self {
        Self {
            parent,
            own: HashMap::new(),
        }
    }

    /// Bind `name` to `value` in this layer (a later binding of the same name replaces it).
    pub(crate) fn insert(&mut self, name: String, value: V) {
        self.own.insert(name, value);
    }
}

impl<V: Clone> ScopeMut<V> for ScopeLayer<'_, V> {
    fn bind(&mut self, name: String, value: V) {
        self.insert(name, value);
    }
}

impl<V: Clone> Scope<V> for ScopeLayer<'_, V> {
    fn get(&self, name: &str) -> Option<&V> {
        self.own.get(name).or_else(|| self.parent.get(name))
    }

    fn to_map(&self) -> HashMap<String, V> {
        let mut map = self.parent.to_map();
        map.extend(
            self.own
                .iter()
                .map(|(name, value)| (name.clone(), value.clone())),
        );
        map
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> HashMap<String, i32> {
        HashMap::from([("a".to_string(), 1), ("b".to_string(), 2)])
    }

    #[test]
    fn a_layer_adds_its_names_and_defers_the_rest() {
        let base = base();
        let mut layer = ScopeLayer::over(&base);
        layer.insert("c".to_string(), 3);
        assert_eq!(layer.get("c"), Some(&3));
        assert_eq!(layer.get("a"), Some(&1));
        assert!(layer.contains_key("b") && !layer.contains_key("d"));
        // The enclosing scope is untouched.
        assert!(!base.contains_key("c"));
    }

    #[test]
    fn a_layered_name_shadows_and_a_rebind_replaces() {
        let base = base();
        let mut layer = ScopeLayer::over(&base);
        layer.insert("a".to_string(), 10);
        layer.insert("a".to_string(), 11);
        assert_eq!(layer.get("a"), Some(&11));
        assert_eq!(base.get("a"), Some(&1));
        let mut inner = ScopeLayer::over(&layer);
        inner.insert("b".to_string(), 20);
        assert_eq!((inner.get("a"), inner.get("b")), (Some(&11), Some(&20)));
    }

    #[test]
    fn a_block_layer_binds_into_itself_and_forgets_on_drop() {
        // A statement walk binds through `ScopeMut`: the root map keeps its names, a block's
        // layer holds only its own and they vanish with it (bug-2461).
        fn declare(scope: &mut dyn ScopeMut<i32>, name: &str, value: i32) {
            scope.bind(name.to_string(), value);
        }
        let mut root = base();
        declare(&mut root, "c", 3);
        assert_eq!(root.get("c"), Some(&3));
        {
            let mut block = ScopeLayer::over(&root);
            declare(&mut block, "d", 4);
            declare(&mut block, "a", 10);
            assert_eq!((block.get("d"), block.get("a")), (Some(&4), Some(&10)));
            assert_eq!(block.get("c"), Some(&3));
        }
        assert!(!root.contains_key("d"));
        assert_eq!(root.get("a"), Some(&1));
    }

    #[test]
    fn to_map_flattens_the_chain_innermost_wins() {
        let base = base();
        let mut layer = ScopeLayer::over(&base);
        layer.insert("a".to_string(), 10);
        let mut inner = ScopeLayer::over(&layer);
        inner.insert("c".to_string(), 3);
        let map = inner.to_map();
        assert_eq!(
            map,
            HashMap::from([
                ("a".to_string(), 10),
                ("b".to_string(), 2),
                ("c".to_string(), 3)
            ])
        );
    }
}
