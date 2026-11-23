//! `codegen::engine::tests` module wiring.

// Both are test-only: `test_support` is the shared `#[cfg(test)]` platform stub
// (consumed by other packages' `#[cfg(test)]` suites via
// `crate::codegen::engine::tests::*`), and `tests` holds this tier's unit tests.
// Gating them keeps their helpers out of the non-test build.
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
pub(crate) use test_support::*;
#[cfg(test)]
mod arena_symbols;
#[cfg(test)]
mod arithmetic_forms;
#[cfg(test)]
mod bind_fallbacks;
#[cfg(test)]
mod borrowed_resources;
#[cfg(test)]
mod closure_creation_refusals;
#[cfg(test)]
mod closure_value_forms;
#[cfg(test)]
mod cold_block_placement;
#[cfg(test)]
mod concat_spine;
#[cfg(test)]
mod condition_branch_fusion;
#[cfg(test)]
mod conversion_refusals;
#[cfg(test)]
mod data_layout;
#[cfg(test)]
mod default_res_fields;
#[cfg(test)]
mod element_offset_forms;
#[cfg(test)]
mod element_replace_refusals;
#[cfg(test)]
mod entry_refusals;
#[cfg(test)]
mod error_exit_refusals;
#[cfg(test)]
mod error_return_pad_scaling;
#[cfg(test)]
mod field_owner_refusals;
#[cfg(test)]
mod field_with_declines;
#[cfg(test)]
mod for_each_refusals;
#[cfg(test)]
mod inline_call_refusals;
#[cfg(test)]
mod inplace_dest_guards;
#[cfg(test)]
mod into_dest_sites;
#[cfg(test)]
mod link_library_resolution;
#[cfg(test)]
mod link_locator_edges;
#[cfg(test)]
mod lower_module_refusals;
#[cfg(test)]
mod lower_module_variant_refusals;
#[cfg(test)]
mod model_lookup_refusals;
#[cfg(test)]
mod module_assembly_refusals;
#[cfg(test)]
mod nir_context;
#[cfg(test)]
mod operator_refusals;
#[cfg(test)]
mod ownership_refusals;
#[cfg(test)]
mod platform_family;
#[cfg(test)]
mod provable_index_loops;
#[cfg(test)]
mod regalloc_outcome;
#[cfg(test)]
mod register_allocation_entry;
#[cfg(test)]
mod resource_alias_forms;
#[cfg(test)]
mod return_move_declines;
#[cfg(test)]
mod small_units;
#[cfg(test)]
mod snapshot_capture_operand;
#[cfg(test)]
mod snapshot_forms;
#[cfg(test)]
mod statement_temp_edges;
#[cfg(test)]
mod statement_temps;
#[cfg(test)]
mod store_reach_walk;
#[cfg(test)]
mod string_shadow_captures;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod transfer_temps;
#[cfg(test)]
mod trapped_result_forms;
#[cfg(test)]
mod type_model_kinds;
#[cfg(test)]
mod type_oracle;
#[cfg(test)]
mod unboxed_trap_forms;
#[cfg(test)]
mod unboxed_trap_refusals;
#[cfg(test)]
mod unicode_tables;
#[cfg(test)]
mod union_tags;
#[cfg(test)]
mod value_effect_predicates;
#[cfg(test)]
mod value_lowering_edges;
#[cfg(test)]
mod write_scans;

// The per-package builtin codegen suites, declared from HERE rather than from
// `codegen::builtins::mod` on purpose. A `#[cfg(test)] mod` line makes the file
// that carries it report far worse than it is: a `cargo llvm-cov` profile merges
// the executed test binary with the instrumented-but-never-executed plain `mfb`
// binary, and the two inline differently once such a module appears, so lines
// that demonstrably run are reported uncovered. Measured, on the same suites:
// putting the line in `builtins/mod.rs` took that file from 99.51% (610/613) to
// 68.93% (610/885). This file's own path contains `/tests/`, so
// `coverage-common.sh` excludes it and the damage lands nowhere.
#[cfg(test)]
#[path = "../../builtins/tests/mod.rs"]
mod builtins_codegen;
