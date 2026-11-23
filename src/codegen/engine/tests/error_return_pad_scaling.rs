//! bug-2131: the cost of an error exit must not grow with the cleanups live under it.
//!
//! Every fallible statement's exit branches to the shared error-return pad for the whole
//! active cleanup stack. That exit used to clone the stack and hash a key per prefix, so
//! a function of `n` owned binds, each followed by a fallible statement, cost `n^2`
//! lookups of compile time for `O(n)` code. Each exit now resolves only the cleanups
//! pushed since the one before it.

use crate::codegen::engine::builder::{ActiveCleanup, CodeBuilder, OwnedValueCleanup};
use crate::codegen::engine::tests::test_support::{BuilderHarness, TestPlatform};
use crate::types::ParameterType;
use std::time::{Duration, Instant};

/// Bind `owned` `String`s one after another, taking an error exit after each (the
/// statement that follows a bind), and return the time that took and the pad count.
fn time_exits_after_owned_binds(owned: usize) -> (Duration, usize) {
    let harness = BuilderHarness::default();
    let mut builder = harness.builder("error_return_pad_scaling", &TestPlatform);
    let start = Instant::now();
    for index in 0..owned {
        bind_owned_string(&mut builder, index);
        builder
            .emit_call_error_exit()
            .expect("an error exit under owned cleanups");
    }
    (start.elapsed(), builder.error_return_pads.len())
}

fn bind_owned_string(builder: &mut CodeBuilder<'_>, index: usize) {
    let stack_offset = builder.allocate_stack_object(&format!("s{index}"), 8);
    builder
        .active_cleanups
        .push(ActiveCleanup::OwnedValue(OwnedValueCleanup {
            type_: ParameterType::String,
            stack_offset,
            capacity_slot: None,
            loop_alias_slot: None,
            result_wrapper: None,
        }));
}

#[test]
fn an_error_exit_costs_the_same_under_many_owned_cleanups() {
    let best = |owned| {
        (0..3)
            .map(|_| time_exits_after_owned_binds(owned))
            .min()
            .unwrap()
    };
    let (small, small_pads) = best(500);
    let (large, large_pads) = best(2000);
    // One pad per distinct prefix, and the empty prefix's: the pads are linear whatever
    // the time is.
    assert_eq!(small_pads, 500 + 1);
    assert_eq!(large_pads, 2000 + 1);
    let ratio = large.as_secs_f64() / small.as_secs_f64();
    eprintln!("500 binds: {small:?}; 2000 binds: {large:?}; x{ratio:.1}");
    assert!(
        ratio < 8.0,
        "500 owned binds took {small:?}, 2000 took {large:?}: x{ratio:.1} for x4 the binds. \
         Linear is x4; x16 is quadratic."
    );
}
