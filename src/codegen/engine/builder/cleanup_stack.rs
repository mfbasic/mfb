//! The function being lowered's active scope drops, with the error-return pad each of
//! its prefixes already resolved to (bug-2131).
//!
//! An error exit that leaves the function branches to the pad for the WHOLE active
//! stack (`CodeBuilder::error_return_pad_label`), and the pad for a stack is
//! determined by the pad for the stack without its last cleanup plus that cleanup. The
//! exit used to rebuild that chain from the empty prefix every time (a hash of every
//! cleanup, each carrying its types), so a function with `n` owned binds paid `n`
//! lookups at each of its `n` fallible statements: quadratic compile time for linear
//! code.
//!
//! The stack therefore carries the label of every prefix it has resolved. A prefix's
//! label stays true until an entry at or below it changes, so every mutator here drops
//! the labels from the first entry it touched; a push, the common case, drops none, and
//! the next exit resolves only the cleanups added since the last one. Reads go through
//! `Deref<Target = [ActiveCleanup]>`, so no read can change the stack.

use super::ActiveCleanup;
use std::ops::Deref;

#[derive(Clone, Default)]
pub(crate) struct CleanupStack {
    items: Vec<ActiveCleanup>,
    /// `pad_labels[d]` is the error-return pad label of the prefix `items[..d]`. Only
    /// prefixes `d <= items.len()` are ever held, and the vector is a prefix of the
    /// chain: label `d` is present only if every shorter prefix's is.
    pad_labels: Vec<String>,
}

impl CleanupStack {
    /// Forget the labels of every prefix that contains `items[index]`.
    fn forget_from(&mut self, index: usize) {
        self.pad_labels.truncate(index + 1);
    }

    pub(crate) fn push(&mut self, cleanup: ActiveCleanup) {
        self.items.push(cleanup);
    }

    pub(crate) fn pop(&mut self) -> Option<ActiveCleanup> {
        let popped = self.items.pop();
        self.forget_from(self.items.len());
        popped
    }

    pub(crate) fn remove(&mut self, index: usize) -> ActiveCleanup {
        self.forget_from(index);
        self.items.remove(index)
    }

    /// Keep the cleanups `keep` accepts. The labels from the first one dropped on are
    /// forgotten.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&ActiveCleanup) -> bool) {
        let mut first_dropped = None;
        let mut index = 0;
        self.items.retain(|cleanup| {
            let kept = keep(cleanup);
            if !kept && first_dropped.is_none() {
                first_dropped = Some(index);
            }
            index += 1;
            kept
        });
        if let Some(first) = first_dropped {
            self.forget_from(first);
        }
    }

    /// The cleanup at `index`, for an edit in place (a cleanup is part of its pad's key,
    /// so the labels from `index` up are forgotten).
    pub(crate) fn get_mut(&mut self, index: usize) -> Option<&mut ActiveCleanup> {
        if index >= self.items.len() {
            return None;
        }
        self.forget_from(index);
        self.items.get_mut(index)
    }

    /// How many prefixes (the empty one included) have a resolved pad label.
    pub(crate) fn resolved_pad_prefixes(&self) -> usize {
        self.pad_labels.len()
    }

    /// The pad label of the prefix `items[..prefix]`; it must be resolved.
    pub(crate) fn pad_label(&self, prefix: usize) -> &str {
        &self.pad_labels[prefix]
    }

    /// Record the pad label of the next unresolved prefix (the one
    /// [`Self::resolved_pad_prefixes`] counts).
    pub(crate) fn push_pad_label(&mut self, label: String) {
        debug_assert!(self.pad_labels.len() <= self.items.len());
        self.pad_labels.push(label);
    }
}

impl Deref for CleanupStack {
    type Target = [ActiveCleanup];

    fn deref(&self) -> &[ActiveCleanup] {
        &self.items
    }
}
