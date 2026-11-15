//! bug-843: a container's DYNAMIC owned-list (what its closures carry) is drained by
//! node kind, never by the per-kind walk (`cleanup/owned/builder_owned_cleanup/drain.rs`),
//! which refuses one by name rather than closing a closure node through a resource close
//! op. bug-1964: its reclaim is its own walk too, so the reclaim never reaches that one.

use crate::codegen::engine::builder::{OwnedListCleanup, OwnedListDrop, TypeModel};
use crate::codegen::engine::tests::test_support::BuilderHarness;
use crate::os::linux::flavor::LinuxFlavor;
use crate::types::ParameterType;

#[test]
fn a_dynamic_owned_list_is_reclaimed_by_its_own_walk() {
    let platform = crate::target::linux_common::code::Platform::for_test(
        crate::target::linux_x86_64::code::X86_64,
        LinuxFlavor::Glibc,
    );
    let harness = BuilderHarness {
        type_model: TypeModel::empty(),
        ..BuilderHarness::default()
    };
    let mut builder = harness.builder("_mfb_owned_list_drain_probe", &platform);
    let head_slot = builder.allocate_stack_object("owned_list_head", 8);
    let reclaim_slot = builder.allocate_stack_object("owned_list_reclaim", 8);
    let cleanup = OwnedListCleanup {
        name: "bag".to_string(),
        head_slot,
        drop: OwnedListDrop::Dynamic,
        owns_elements: false,
        scope_depth: 1,
        leaf: ParameterType::func(vec![], ParameterType::Integer),
        reclaim_slot: Some(reclaim_slot),
    };
    // bug-1964: a dynamic list's reclaim is its own walk by node kind
    // (`emit_dynamic_owned_list_reclaim`), so the per-kind walk's refusal is never reached.
    builder
        .emit_owned_list_reclaim(&cleanup)
        .expect("a dynamic list is reclaimed by its own walk, not the per-kind one");
}
