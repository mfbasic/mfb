//! bug-1560: a top-level initializer reads only bindings initialized before it.
//!
//! Top-level bindings initialize in source-file order, then declaration order
//! (`mfb spec language modules-and-packages`, "Top-level bindings initialize
//! before `main`"): the global initializer stores `project.bindings` in vector
//! order (`target::shared::nir::lower::lower_global_initializer`), after the
//! merge has moved every builtin package's own bindings to the front
//! (`ir::package::order_builtin_bindings_first`). Until its store runs a slot holds
//! the startup clear's zero, so an initializer that reads a binding stored after
//! it sees a null `String`/`List` (a fault in the first helper that touches it) or
//! a silent `0`.
//!
//! The position judged here is the one the initializer will store at. A merged
//! project is already in that order; a source project has not had the builtin
//! reorder yet, and asks [`initializes_with_the_builtins`] exactly as the reorder
//! does. Package dependency order (bug-613) never moves a source project's own
//! bindings, and on the merged project it has already run.

use std::collections::HashMap;

use crate::ir::package::initializes_with_the_builtins;
use crate::ir::IrBinding;

/// Every top-level binding's position in the order the global initializer stores
/// them.
pub(super) struct InitOrder<'a> {
    positions: HashMap<&'a str, (usize, &'a IrBinding)>,
}

impl<'a> InitOrder<'a> {
    pub(super) fn of(bindings: &'a [IrBinding]) -> Self {
        let first = bindings.iter().filter(|b| initializes_with_the_builtins(b));
        let rest = bindings
            .iter()
            .filter(|b| !initializes_with_the_builtins(b));
        let positions = first
            .chain(rest)
            .enumerate()
            .map(|(position, binding)| (binding.name.as_str(), (position, binding)))
            .collect();
        Self { positions }
    }

    /// The bindings among `reads` (an initializer's, from
    /// `InitializerReach::initializer_reads`) that `reader` would read before they
    /// are stored: itself, or any binding stored after it. A read of something that
    /// is no top-level binding of this project (an imported package's global on the
    /// source path) is not judged here.
    pub(super) fn forward_reads(
        &self,
        reader: &IrBinding,
        reads: Vec<(String, Option<String>)>,
    ) -> Vec<(&'a IrBinding, Option<String>)> {
        let Some(&(reader_at, _)) = self.positions.get(reader.name.as_str()) else {
            return Vec::new();
        };
        let mut forward: Vec<(usize, &'a IrBinding, Option<String>)> = reads
            .into_iter()
            .filter_map(|(read, via)| {
                let &(at, binding) = self.positions.get(read.as_str())?;
                (at >= reader_at).then_some((at, binding, via))
            })
            .collect();
        forward.sort_by_key(|(at, _, _)| *at);
        forward
            .into_iter()
            .map(|(_, binding, via)| (binding, via))
            .collect()
    }
}
