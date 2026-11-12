//! The `MATCH` ops of a function with no fall-through edge, for the last-use analysis
//! (`last_use.rs`, split out of it to keep that file within the size budget).

use super::{op_key, ViewShape};
use crate::codegen::engine::builder::TypeModel;
use crate::target::shared::nir::visit::{walk_op, NirVisitor};
use crate::target::shared::nir::{NirFunction, NirMatchCase, NirMatchPattern, NirOp, NirValue};
use crate::types::ParameterType;
use std::collections::{HashMap, HashSet};

/// The `MATCH` ops with no fall-through edge: an unguarded `CASE ELSE`, or unguarded cases
/// naming every variant of the scrutinee's declared union.
pub(super) fn exhaustive_matches(
    function: &NirFunction,
    model: &TypeModel,
    shape: &ViewShape,
) -> HashSet<usize> {
    struct Scan<'a> {
        model: &'a TypeModel,
        types: &'a HashMap<String, ParameterType>,
        out: HashSet<usize>,
    }
    impl Scan<'_> {
        fn covers(&self, value: &NirValue, cases: &[NirMatchCase]) -> bool {
            let mut named = HashSet::new();
            for case in cases.iter().filter(|case| case.guard.is_none()) {
                match &case.pattern {
                    NirMatchPattern::Else => return true,
                    NirMatchPattern::Value(pattern) => {
                        if let NirValue::Local(name) = pattern {
                            named.insert(name.clone());
                        }
                    }
                    NirMatchPattern::OneOf(patterns) => {
                        for pattern in patterns {
                            if let NirValue::Local(name) = pattern {
                                named.insert(name.clone());
                            }
                        }
                    }
                }
            }
            let NirValue::Local(scrutinee) = value else {
                return false;
            };
            let Some(type_) = self.types.get(scrutinee) else {
                return false;
            };
            let variants: Vec<String> = self
                .model
                .variants_for_union(type_)
                .map(|variant| variant.name().into_owned())
                .collect();
            !variants.is_empty() && variants.iter().all(|variant| named.contains(variant))
        }
    }
    impl NirVisitor for Scan<'_> {
        fn visit_op(&mut self, op: &NirOp) {
            if let NirOp::Match { value, cases } = op {
                if self.covers(value, cases) {
                    self.out.insert(op_key(op));
                }
            }
            walk_op(self, op);
        }
    }
    let mut scan = Scan {
        model,
        types: &shape.bind_types,
        out: HashSet::new(),
    };
    scan.visit_ops(&function.body);
    scan.out
}
