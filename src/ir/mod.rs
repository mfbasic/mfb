//! The IR data model and its module root.
//!
//! Type declarations are split by node role, not scattered across `mod.rs`:
//!
//! - `types.rs` — structural/nominal types: the project and function containers
//!   (`IrProject`, `IrFunction`, `EntryPoint`) and the declared entities
//!   (`IrType`, `IrBinding`, `IrField`, `IrVariant`, `IrEnumMember`, `IrParam`,
//!   `IrSourceLoc`, `IrRecordUpdate`, `ExternalFunctionParam`, `ExternalSignature`).
//! - `op.rs` — `IrOp`, the statement/operation nodes.
//! - `value.rs` — `IrValue`, `IrMatchCase`, `IrMatchPattern`: value and pattern
//!   nodes.
//! - `docs.rs` — the documentation surface (`ProjectDocs`, `IrPackageDoc`,
//!   `IrDocKind`, `IrDocDecl`) alongside its collector.
//! - `link.rs` — the native-`LINK` model (`IrLinkFunction`, `IrCStruct`, …).
//!
//! `mod.rs` itself declares no IR types; it is the module root and the re-export
//! hub through which the rest of the crate reaches the model.

use crate::ast::{EnumMember, Expression, LoopKind, TypeDeclKind, Visibility};
use crate::codegen::builtins;
use crate::json::json_string;
use crate::numeric;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

// Single source of truth for the package-format invariants that are enforced at
// two points (bug-342 A3): the binary decoder / `verify_package`'s structural
// re-check in `binary.rs`, and `ir::verify`'s semantic walk. Both forward to
// these so the depth cap and the rule id/message are each spelled once and can
// never drift apart.

/// Maximum statement/expression nesting depth accepted anywhere in the IR.
pub(crate) const MAX_IR_NESTING_DEPTH: usize = 256;
/// Rule-id prefix for a structural package-format violation.
pub(crate) const VERIFY_TYPE: &str = "PACKAGE_BINARY_REPRESENTATION_VERIFY_TYPE";
/// Rule-id prefix for a non-exhaustive (empty) MATCH in a decoded package.
pub(crate) const VERIFY_MATCH: &str = "PACKAGE_BINARY_REPRESENTATION_VERIFY_MATCH";
/// Message body paired with [`VERIFY_MATCH`], shared by the pre-merge structural
/// check and the post-merge semantic walk so the two enforcement points read
/// identically.
pub(crate) const VERIFY_MATCH_EMPTY_MSG: &str = "MATCH has no cases (not exhaustive)";

mod binary;
mod docs;
// bug-457: the lowering-side fallibility oracle the inline-`TRAP` desugar and
// the shape pass both consult.
pub(crate) mod fallible;
mod json;
mod link;
// bug-1094: which of a package's builtin entries share a definition already linked.
mod link_once;
mod lower;
mod lower_link;
// bug-847: the one definition of a constant map key and of a map literal whose
// keys can collide at run time (verifier, fallibility census, TRAP desugar, codegen).
pub(crate) mod map_keys;
pub(crate) use lower_link::{
    link_const_bits, link_spans, CStructSpans, LinkFunctionSpans, LinkSpans,
};
mod op;
mod package;
#[cfg(test)]
#[path = "tests/variant_corpus/mod.rs"]
mod variant_corpus_tests;
// bug-343 A3: resource-escape analysis (was the misleadingly-named crate-root
// `escape.rs`); pub(crate) so its `src/target/` consumers can reach it.
pub(crate) mod resource_escape;
mod resource_hoist;
pub(crate) mod shape;
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
pub(crate) mod tests;
mod types;
pub(crate) mod union_includes;
mod value;
pub(crate) mod verify;

pub use binary::{decode_binary_repr, encode_binary_repr, verify_package};
// The verifier's hand-built test fixtures spell `RES` as the package format
// does (owner-table membership) and read through the decoder's own restoration.
#[cfg(test)]
pub(crate) use binary::restore_bind_markers;
pub(crate) use docs::{collect_project_docs, IrDocKind, ProjectDocs};
// `IrDocDecl`/`IrPackageDoc` are constructed in `docs.rs` and, outside it, only
// by the binary-repr round-trip tests; re-export them for that test path only.
#[cfg(test)]
pub(crate) use docs::{IrDocDecl, IrPackageDoc};
pub(crate) use json::visibility_name;
pub(crate) use link::{
    abi_ctype_valid_as_argument, abi_ctype_valid_as_return, c_abi_pairing, check_buffer_slots,
    check_cstruct, check_struct_slot, compute_c_layout, is_byte_list, link_compare_op_valid,
    link_expr_var_names, AbiDirection, BufferSlotsView, CLayout, CPairing, CValueSide, IrAbiSlot,
    IrBindIn, IrBindInField, IrBuffer, IrCStruct, IrCStructField, IrFree, IrLinkExpr,
    IrLinkFunction, IrNativeResource, StructSlotView,
};
// The byte-list spelling's last non-test reader (the former source checker's buffer-rule
// view) moved into `ir::verify`, which reads `link::BYTE_LIST_TYPE` directly;
// the codegen and IR corpus tests still spell it through this path.
#[cfg(test)]
pub(crate) use link::BYTE_LIST_TYPE;
pub use link_once::{link_once, DeclaredNames, LinkOnce, LinkOnceIndex};
#[cfg(test)]
pub use lower::lower_monomorphized_project;
#[cfg(test)]
pub use lower::lower_project_with_external_functions;
pub use lower::{
    lower_augmented_project, write_ir, ImportedFieldVisibility, ImportedGlobal, ImportedTypeDef,
    ImportedTypeField, ImportedTypeKind, ImportedTypeVariant,
};
pub(crate) use op::IrOp;
pub(crate) use package::is_builtin_type_name;
pub use package::{
    apply_package_identity, merge_package, order_bindings_dependencies_first,
    order_builtin_bindings_first, package_qualified_reference_names, package_referenced_names,
    prefix_package_symbols, PackageInitialization,
};
pub(crate) use types::{
    ArenaMemoryCheck, ArenaMemoryLimits, EntryPoint, IrBinding, IrEnumMember, IrField, IrFunction,
    IrParam, IrRecordUpdate, IrSourceLoc, IrType, IrVariant,
};
pub use types::{ExternalDefault, ExternalFunctionParam, ExternalSignature, IrProject};
pub(crate) use value::{visit_value_mut, IrMatchCase, IrMatchPattern, IrValue};
pub use verify::check as verify_semantics;
pub use verify::collect_source_diagnostics as verify_source_diagnostics;
pub use verify::ImportedResource;
