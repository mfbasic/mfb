// --- codegen tier imports (migration) ---
use crate::codegen::engine::builder::*;
use crate::codegen::engine::function::*;
use crate::codegen::engine::types::*;
use crate::codegen::memory::data::*;
use crate::operators::{BinaryOp, UnaryOp};
use crate::target::shared::nir;
use crate::target::shared::nir::*;
use crate::types::ParameterType;
use std::collections::HashMap;
use std::collections::HashSet;

mod float_errors;
mod unicode_tables;
pub(crate) use float_errors::*;
pub(crate) use unicode_tables::*;

pub(crate) fn module_requires_empty_string_constant(module: &NirModule) -> bool {
    // plan-98-B: `canvas::present` deep-copies the scene into the arena, and the
    // shared copy path builds an empty-message error on allocation failure. The
    // sentinel is therefore required by the *helper* rather than by anything in the
    // program's own ops, which is the same reason the recursive-transfer copy
    // functions force it in `lower_module` — that path just cannot key on a call
    // name, and this one can.
    if module_uses_any_call(
        module,
        &[
            "canvas.present",
            "canvas.setGroup",
            "canvas.removeGroup",
            "canvas.setGroup",
            "canvas.groupCount",
            "canvas.groupBytes",
            "canvas.groupResolve",
            "canvas.groupRevision",
            "canvas.groupItems",
            "canvas.groupReclaim",
            "canvas.nextReclaimableGroup",
            "canvas.retiredItems",
            "canvas.groupSlots",
            "canvas.removeGroup",
            "canvas.presentLayers",
            "canvas.publishScene",
            "canvas.publishLayers",
            "canvas.blitSurface",
            "canvas.frameDone",
            "canvas.syncFrame",
            "canvas.setSyncMode",
            "canvas.surfaceWidth",
            "canvas.surfaceHeight",
            "canvas.setGpuMode",
            "canvas.useGpu",
            "canvas.metalAvailable",
            "canvas.vulkanReady",
            "canvas.vulkanDrawScene",
            "canvas.metalReady",
            "canvas.metalDrawScene",
            "canvas.startGraphics",
            "canvas.signalRedraw",
            "canvas.waitForRedraw",
            "canvas.newSurface",
            "canvas.installedItems",
            "canvas.installedLayers",
            "canvas.publishHashes",
            "canvas.installedHashes",
            "canvas.createImage",
            "canvas.imageHandle",
            "canvas.getSize",
            "canvas.getBytes",
            "canvas.setBytes",
            "canvas.setBytesRaw",
        ],
    ) {
        return true;
    }
    let type_model = TypeModel::from_module(module).unwrap_or_else(|_| TypeModel::empty());
    module.functions.iter().any(|function| {
        function
            .body
            .iter()
            .any(|op| op_requires_empty_string_constant(op, &type_model))
    })
}

fn op_requires_empty_string_constant(op: &NirOp, type_model: &TypeModel) -> bool {
    match op {
        // A `RES` binding always supplies a value (the handle), but codegen
        // still default-initializes its `STATE` payload at the bind
        // (`emit_resource_state_init`, `memory/value/builder_value_semantics/default_value.rs`), independently of
        // where the handle came from. So a `STATE` record carrying a `String`
        // demands the sentinel even though `value` is `Some` — checking only
        // `value: None` left the relocation dangling (bug-256, bug-05 class).
        NirOp::Bind { type_, value, .. } => {
            type_.state().is_some_and(|state| {
                type_requires_empty_string_constant(&state, type_model, &mut HashSet::new())
            }) || (value.is_none()
                && type_requires_empty_string_constant(type_, type_model, &mut HashSet::new()))
        }
        NirOp::If {
            then_body,
            else_body,
            ..
        } => {
            then_body
                .iter()
                .any(|op| op_requires_empty_string_constant(op, type_model))
                || else_body
                    .iter()
                    .any(|op| op_requires_empty_string_constant(op, type_model))
        }
        NirOp::Match { cases, .. } => cases.iter().any(|case| {
            case.body
                .iter()
                .any(|op| op_requires_empty_string_constant(op, type_model))
        }),
        NirOp::While { body, .. }
        | NirOp::For { body, .. }
        | NirOp::DoUntil { body, .. }
        | NirOp::ForEach { body, .. }
        | NirOp::Trap { body, .. } => body
            .iter()
            .any(|op| op_requires_empty_string_constant(op, type_model)),
        // The remaining ops carry no loop/branch bodies to descend into.
        // Enumerated exhaustively (no `_ => false`) so a future `NirOp` variant
        // with a body cannot silently regress this analysis — the same gap that
        // produced bug-45 and bug-67.
        NirOp::StoreGlobal { .. }
        | NirOp::Assign { .. }
        | NirOp::StateAssign { .. }
        | NirOp::Return { .. }
        | NirOp::ExitLoop { .. }
        | NirOp::ContinueLoop { .. }
        | NirOp::ExitProgram { .. }
        | NirOp::Fail { .. }
        | NirOp::Eval { .. } => false,
    }
}

fn type_requires_empty_string_constant(
    type_: &ParameterType,
    type_model: &TypeModel,
    seen: &mut HashSet<ParameterType>,
) -> bool {
    if *type_ == ParameterType::String {
        return true;
    }
    let Some(fields) = type_model.record_fields.get(type_) else {
        return false;
    };
    if !seen.insert(type_.clone()) {
        return false;
    }
    let result = fields
        .iter()
        .any(|(_, field_type)| type_requires_empty_string_constant(field_type, type_model, seen));
    seen.remove(type_);
    result
}

pub(crate) fn module_uses_type_name(module: &NirModule) -> bool {
    module
        .functions
        .iter()
        .any(|function| ops_use_type_name(&function.body))
}

pub(crate) fn module_uses_call(module: &NirModule, target: &str) -> bool {
    module
        .functions
        .iter()
        .any(|function| ops_use_call(&function.body, target))
        || module_drops_resource_union_close(module, target)
}

/// Whether the module uses a migrated `collections::`/`strings::` member whose
/// bare native lowering name is `bare` (e.g. `bare = "find"` checks both
/// `collections.find` and `strings.find`). The native ops keep their bare
/// lowering but arrive with the qualified target (plan-01-functions.md §5).
pub(crate) fn module_uses_migrated(module: &NirModule, bare: &str) -> bool {
    module_uses_call(module, &format!("collections.{bare}"))
        || module_uses_call(module, &format!("strings.{bare}"))
}

/// Whether the module binds a resource union whose tag-dispatched drop calls
/// `target` (a variant's close op). These calls are codegen-emitted rather than
/// NIR calls, so they must still pull in the close helper.
fn module_drops_resource_union_close(module: &NirModule, target: &str) -> bool {
    // bug-851: a `RESOURCE`-declared variant counts toward an all-resource union.
    let declared_resources =
        crate::codegen::engine::validation::validation::module_resource_names(module);
    let unions: std::collections::HashSet<&str> = module
        .types
        .iter()
        .filter(|type_| {
            type_.kind == "union"
                && !type_.variants.is_empty()
                && type_.variants.iter().all(|variant| {
                    let variant = crate::types::ParameterType::declared(&variant.name);
                    crate::codegen::builtins::is_resource_type(&variant)
                        || declared_resources.contains(&variant)
                })
                && type_.variants.iter().any(|variant| {
                    crate::codegen::builtins::resource_close_function(
                        &crate::types::ParameterType::declared(&variant.name),
                    ) == Some(target)
                })
        })
        .map(|type_| type_.name.as_str())
        .collect();
    if unions.is_empty() {
        return false;
    }
    module
        .functions
        .iter()
        .any(|function| ops_bind_type_in(&function.body, &unions))
}

fn ops_bind_type_in(ops: &[NirOp], names: &std::collections::HashSet<&str>) -> bool {
    ops.iter().any(|op| match op {
        NirOp::Bind { type_, .. } => names.contains(type_.name().as_ref()),
        NirOp::If {
            then_body,
            else_body,
            ..
        } => ops_bind_type_in(then_body, names) || ops_bind_type_in(else_body, names),
        NirOp::Match { cases, .. } => cases.iter().any(|case| ops_bind_type_in(&case.body, names)),
        NirOp::While { body, .. }
        | NirOp::For { body, .. }
        | NirOp::DoUntil { body, .. }
        | NirOp::ForEach { body, .. }
        | NirOp::Trap { body, .. } => ops_bind_type_in(body, names),
        // Enumerated exhaustively (no `_ => false`) so a future body-bearing
        // `NirOp` variant cannot silently skip this traversal (bug-67 class).
        NirOp::StoreGlobal { .. }
        | NirOp::Assign { .. }
        | NirOp::StateAssign { .. }
        | NirOp::Return { .. }
        | NirOp::ExitLoop { .. }
        | NirOp::ContinueLoop { .. }
        | NirOp::ExitProgram { .. }
        | NirOp::Fail { .. }
        | NirOp::Eval { .. } => false,
    })
}

pub(crate) fn module_may_record_cleanup_failure(module: &NirModule) -> bool {
    module
        .functions
        .iter()
        .any(|function| ops_may_record_cleanup_failure(&function.body))
}

fn ops_may_record_cleanup_failure(ops: &[NirOp]) -> bool {
    ops.iter().any(|op| match op {
        NirOp::Bind { type_, .. } => {
            crate::codegen::builtins::resource_close_function(&type_).is_some()
        }
        NirOp::If {
            then_body,
            else_body,
            ..
        } => ops_may_record_cleanup_failure(then_body) || ops_may_record_cleanup_failure(else_body),
        NirOp::Match { cases, .. } => cases
            .iter()
            .any(|case| ops_may_record_cleanup_failure(&case.body)),
        NirOp::While { body, .. }
        | NirOp::For { body, .. }
        | NirOp::DoUntil { body, .. }
        | NirOp::ForEach { body, .. }
        | NirOp::Trap { body, .. } => ops_may_record_cleanup_failure(body),
        NirOp::StoreGlobal { .. }
        | NirOp::Assign { .. }
        | NirOp::StateAssign { .. }
        | NirOp::Return { .. }
        | NirOp::ExitLoop { .. }
        | NirOp::ContinueLoop { .. }
        | NirOp::ExitProgram { .. }
        | NirOp::Fail { .. }
        | NirOp::Eval { .. } => false,
    })
}

/// Whether the module draws — i.e. whether the canvas scene region must exist.
///
/// Every `canvas::` member that reads or writes the scene is listed, rather than a
/// prefix test on the runtime symbol, because the gate has to be answerable from the
/// NIR module before helper symbols exist. A member added to the package without
/// being added here would compile and then address a scene block that was never
/// emitted, so the list is checked by `canvas_scene_users_are_complete`.
pub(crate) fn module_uses_canvas(module: &NirModule) -> bool {
    module_uses_any_call(module, CANVAS_SCENE_USERS)
}

/// The `canvas::` members that touch the scene region.
pub(crate) const CANVAS_SCENE_USERS: &[&str] = &[
    "canvas.present",
    "canvas.presentLayers",
    "canvas.publishScene",
    "canvas.publishLayers",
    "canvas.publishHashes",
    "canvas.installedItems",
    "canvas.installedLayers",
    "canvas.installedHashes",
];

pub(crate) fn module_uses_any_call(module: &NirModule, targets: &[&str]) -> bool {
    targets
        .iter()
        .any(|target| module_uses_call(module, target))
}

/// Whether the program reads its own argument vector through `os::args` or
/// `os::prog` (the `ProgramEntrySpec::capture_args` trigger).
pub(crate) fn module_captures_args(module: &NirModule) -> bool {
    module_uses_any_call(module, &["os.args", "os.prog"])
}

/// Whether the program entry takes the argument vector from the host: it
/// materializes `main`'s `args` parameter, or captures argv for `os::args` /
/// `os::prog`. This is the one predicate for everything the entry does with
/// argv, on every target: the code that reads it (`worker_passes_args`, the
/// Windows `emit_build_argv_utf8` call) and the imports that code needs
/// (`entry_imports`) must agree, or the program emits a call it never imported
/// (bug-1906).
pub(crate) fn entry_reads_args(module: &NirModule) -> bool {
    module
        .entry
        .as_ref()
        .is_some_and(|entry| entry.accepts_args)
        || module_captures_args(module)
}

/// Declared field types of every record, union variant, and builtin `net` record
/// in `module`, keyed `(owning type name, field name)`.
///
/// This mirrors the `record_fields` + `union_variant_fields` halves of
/// `TypeModel::from_module` — the tables the *builder* consults when it lowers a
/// member read. A module-level predicate that walks values without them cannot
/// type a `NirValue::MemberAccess` at all, so its model of the program is
/// strictly weaker than the builder's and it under-reports (bug-363). Rebuilt
/// here rather than taking a `TypeModel` because the string-symbol pass runs
/// before the builder's type model is constructed.
pub(crate) fn module_field_types(module: &NirModule) -> FieldTypes {
    let mut fields = FieldTypes::new();
    for type_ in &module.types {
        match type_.kind.as_str() {
            "type" | "record" => {
                for field in &type_.fields {
                    fields.insert(
                        (type_.name.clone(), field.name.clone()),
                        field.type_.clone(),
                    );
                }
            }
            "union" => {
                for variant in expanded_nir_union_variants(module, &type_.name) {
                    for field in &variant.fields {
                        fields.insert(
                            (variant.name.clone(), field.name.clone()),
                            field.type_.clone(),
                        );
                    }
                }
            }
            "enum" => {
                fields.insert_enum(
                    ParameterType::named(&type_.name),
                    type_
                        .members
                        .iter()
                        .map(|member| member.name.clone())
                        .collect(),
                );
            }
            _ => {}
        }
    }
    for global in &module.globals {
        fields.insert_global(global.name.clone(), global.type_.clone());
    }
    fields
}

fn ops_use_call(ops: &[NirOp], target: &str) -> bool {
    ops.iter().any(|op| match op {
        NirOp::Bind { value, .. } | NirOp::StoreGlobal { value, .. } | NirOp::Return { value } => {
            value
                .as_ref()
                .is_some_and(|value| value_uses_call(value, target))
        }
        NirOp::ExitLoop { .. } | NirOp::ContinueLoop { .. } => false,
        NirOp::ExitProgram { code } => value_uses_call(code, target),
        NirOp::Fail { error } => value_uses_call(error, target),
        NirOp::Assign { value, .. } | NirOp::StateAssign { value, .. } | NirOp::Eval { value } => {
            value_uses_call(value, target)
        }
        NirOp::If {
            condition,
            then_body,
            else_body,
        } => {
            value_uses_call(condition, target)
                || ops_use_call(then_body, target)
                || ops_use_call(else_body, target)
        }
        NirOp::Match { value, cases } => {
            value_uses_call(value, target)
                || cases.iter().any(|case| {
                    case.values().any(|value| value_uses_call(value, target))
                        || ops_use_call(&case.body, target)
                })
        }
        NirOp::While {
            condition, body, ..
        } => value_uses_call(condition, target) || ops_use_call(body, target),
        NirOp::For {
            start,
            end,
            step,
            body,
            ..
        } => {
            value_uses_call(start, target)
                || value_uses_call(end, target)
                || value_uses_call(step, target)
                || ops_use_call(body, target)
        }
        NirOp::DoUntil { body, condition } => {
            ops_use_call(body, target) || value_uses_call(condition, target)
        }
        NirOp::ForEach { iterable, body, .. } => {
            value_uses_call(iterable, target) || ops_use_call(body, target)
        }
        NirOp::Trap { body, .. } => ops_use_call(body, target),
    })
}

fn value_uses_call(value: &NirValue, target: &str) -> bool {
    match value {
        NirValue::Call {
            target: call, args, ..
        }
        | NirValue::CallResult {
            target: call, args, ..
        }
        | NirValue::RuntimeCall {
            target: call, args, ..
        } => call == target || args.iter().any(|arg| value_uses_call(arg, target)),
        NirValue::Constructor { args, .. } => args.iter().any(|arg| value_uses_call(arg, target)),
        NirValue::UnionWrap { value, .. }
        | NirValue::UnionExtract { value, .. }
        | NirValue::ResultIsOk { value }
        | NirValue::ResultValue { value }
        | NirValue::ResultError { value }
        | NirValue::Checked { value, .. } => value_uses_call(value, target),
        NirValue::WithUpdate {
            target: updated,
            updates,
            ..
        } => {
            value_uses_call(updated, target)
                || updates
                    .iter()
                    .any(|update| value_uses_call(&update.value, target))
        }
        NirValue::ListLiteral { values, .. } | NirValue::SetLiteral { values, .. } => {
            values.iter().any(|value| value_uses_call(value, target))
        }
        NirValue::MapLiteral { entries, .. } => entries
            .iter()
            .any(|(key, value)| value_uses_call(key, target) || value_uses_call(value, target)),
        NirValue::MemberAccess { target: value, .. } => value_uses_call(value, target),
        NirValue::Binary { left, right, .. } => {
            value_uses_call(left, target) || value_uses_call(right, target)
        }
        NirValue::Unary { operand, .. } => value_uses_call(operand, target),
        NirValue::Closure { captures, .. } => {
            captures.iter().any(|value| value_uses_call(value, target))
        }
        NirValue::Capture { .. }
        | NirValue::Const { .. }
        | NirValue::Local(_)
        | NirValue::LocalRef { .. }
        | NirValue::Global { .. }
        | NirValue::FunctionRef { .. } => false,
    }
}

/// Collect the `(name, type_)` of every `FunctionRef` in the module — the
/// no-capture function values. Each gets ONE static closure descriptor
/// (`{code, env=0}`) so a `FunctionRef` loads that descriptor's address instead of
/// arena-allocating a fresh descriptor on every evaluation (bug-78). Exhaustive:
/// a missed ref would reference an undefined descriptor symbol at link time.
pub(crate) fn collect_function_value_refs(module: &NirModule) -> Vec<(String, ParameterType)> {
    use nir::visit::{walk_value, NirVisitor};
    struct Collector<'a> {
        refs: &'a mut Vec<(String, ParameterType)>,
    }
    impl NirVisitor for Collector<'_> {
        fn visit_value(&mut self, value: &NirValue) {
            match value {
                NirValue::FunctionRef { name, type_ } => {
                    self.refs.push((name.clone(), type_.clone()));
                }
                // bug-781: a capture-less closure lowers to the same static descriptor.
                NirValue::Closure {
                    name,
                    type_,
                    captures,
                } if captures.is_empty() => {
                    self.refs.push((name.clone(), type_.clone()));
                }
                _ => {}
            }
            walk_value(self, value);
        }
    }
    let mut refs = Vec::new();
    for function in &module.functions {
        Collector { refs: &mut refs }.visit_ops(&function.body);
    }
    refs
}

fn ops_use_type_name(ops: &[NirOp]) -> bool {
    ops.iter().any(|op| match op {
        NirOp::Bind { value, .. } | NirOp::StoreGlobal { value, .. } | NirOp::Return { value } => {
            value.as_ref().is_some_and(value_uses_type_name)
        }
        NirOp::ExitLoop { .. } | NirOp::ContinueLoop { .. } => false,
        NirOp::ExitProgram { code } => value_uses_type_name(code),
        NirOp::Fail { error } => value_uses_type_name(error),
        NirOp::Assign { value, .. } | NirOp::StateAssign { value, .. } | NirOp::Eval { value } => {
            value_uses_type_name(value)
        }
        NirOp::If {
            condition,
            then_body,
            else_body,
        } => {
            value_uses_type_name(condition)
                || ops_use_type_name(then_body)
                || ops_use_type_name(else_body)
        }
        NirOp::Match { value, cases } => {
            value_uses_type_name(value)
                || cases.iter().any(|case| {
                    case.values().any(value_uses_type_name) || ops_use_type_name(&case.body)
                })
        }
        NirOp::While {
            condition, body, ..
        } => value_uses_type_name(condition) || ops_use_type_name(body),
        NirOp::For {
            start,
            end,
            step,
            body,
            ..
        } => {
            value_uses_type_name(start)
                || value_uses_type_name(end)
                || value_uses_type_name(step)
                || ops_use_type_name(body)
        }
        NirOp::DoUntil { body, condition } => {
            ops_use_type_name(body) || value_uses_type_name(condition)
        }
        NirOp::ForEach { iterable, body, .. } => {
            value_uses_type_name(iterable) || ops_use_type_name(body)
        }
        NirOp::Trap { body, .. } => ops_use_type_name(body),
    })
}

fn value_uses_type_name(value: &NirValue) -> bool {
    let direct = match value {
        NirValue::Call { target, .. }
        | NirValue::CallResult { target, .. }
        | NirValue::RuntimeCall { target, .. } => target == "typeName",
        _ => false,
    };
    direct
        || match value {
            NirValue::Call { args, .. }
            | NirValue::CallResult { args, .. }
            | NirValue::RuntimeCall { args, .. }
            | NirValue::Constructor { args, .. } => args.iter().any(value_uses_type_name),
            NirValue::UnionWrap {
                union_type,
                member_type,
                value,
            } => {
                let _ = (union_type, member_type);
                value_uses_type_name(value)
            }
            NirValue::UnionExtract { type_, value } => {
                let _ = type_;
                value_uses_type_name(value)
            }
            NirValue::ResultIsOk { value }
            | NirValue::ResultValue { value }
            | NirValue::ResultError { value }
            | NirValue::Checked { value, .. } => value_uses_type_name(value),
            NirValue::WithUpdate {
                target, updates, ..
            } => {
                value_uses_type_name(target)
                    || updates
                        .iter()
                        .any(|update| value_uses_type_name(&update.value))
            }
            NirValue::ListLiteral { values, .. } | NirValue::SetLiteral { values, .. } => {
                values.iter().any(value_uses_type_name)
            }
            NirValue::MapLiteral { entries, .. } => entries
                .iter()
                .any(|(key, value)| value_uses_type_name(key) || value_uses_type_name(value)),
            NirValue::MemberAccess { target, .. } => value_uses_type_name(target),
            NirValue::Binary { left, right, .. } => {
                value_uses_type_name(left) || value_uses_type_name(right)
            }
            NirValue::Unary { operand, .. } => value_uses_type_name(operand),
            NirValue::Closure { captures, .. } => captures.iter().any(value_uses_type_name),
            NirValue::Capture { .. }
            | NirValue::Const { .. }
            | NirValue::Local(_)
            | NirValue::LocalRef { .. }
            | NirValue::Global { .. }
            | NirValue::FunctionRef { .. } => false,
        }
}

pub(crate) fn value_may_return_invalid_format(
    value: &NirValue,
    constants: &HashMap<String, NirValue>,
    types: &HashMap<String, ParameterType>,
    fields: &FieldTypes,
) -> bool {
    (match value {
        NirValue::Call { target, args, .. }
        | NirValue::CallResult { target, args, .. }
        | NirValue::RuntimeCall { target, args, .. } => match target.as_str() {
            // `toInteger(Byte)`, `toInteger(Scalar)` and `toInteger(<enum>)` (plan-140-B) are
            // infallible width-preserving moves; every other 1-arg form can fail.
            crate::codegen::builtins::general::TO_INTEGER if args.len() == 1 => {
                let arg_type = static_type_name_with_types(&args[0], types, fields);
                !matches!(arg_type, Some(ParameterType::Byte))
                    && arg_type.as_ref() != Some(&scalar_type())
                    && !arg_type.is_some_and(|type_| {
                        crate::codegen::builtins::TypeKinds::is_enum(fields, &type_)
                    })
            }
            // The 2-arg `toInteger(text, base)` form parses a String in a runtime
            // base; it FAILs `77050003` on an empty string, an out-of-range
            // base, or a digit invalid for the base (plan-02-cleanup §5).
            crate::codegen::builtins::general::TO_INTEGER if args.len() == 2 => true,
            "toFloat" | "toFixed" | "isNumeric" => true,
            // `toMoney(String)` (malformed) and `toMoney(Float)` (NaN/Inf) FAIL
            // with ErrInvalidFormat (plan-29-G §4.2). Register the message for any
            // `toMoney` — the Integer/Byte/Fixed overloads simply never read the
            // (harmlessly interned) data object.
            "toMoney" if args.len() == 1 => true,
            _ => false,
        },
        _ => false,
    }) || match value {
        NirValue::Call { args, .. }
        | NirValue::CallResult { args, .. }
        | NirValue::RuntimeCall { args, .. }
        | NirValue::Constructor { args, .. } => args
            .iter()
            .any(|arg| value_may_return_invalid_format(arg, constants, types, fields)),
        NirValue::UnionWrap { value, .. }
        | NirValue::UnionExtract { value, .. }
        | NirValue::ResultIsOk { value }
        | NirValue::ResultValue { value }
        | NirValue::ResultError { value }
        | NirValue::Checked { value, .. } => {
            value_may_return_invalid_format(value, constants, types, fields)
        }
        NirValue::WithUpdate {
            target, updates, ..
        } => {
            value_may_return_invalid_format(target, constants, types, fields)
                || updates.iter().any(|update| {
                    value_may_return_invalid_format(&update.value, constants, types, fields)
                })
        }
        NirValue::ListLiteral { values, .. } | NirValue::SetLiteral { values, .. } => values
            .iter()
            .any(|value| value_may_return_invalid_format(value, constants, types, fields)),
        NirValue::MapLiteral { entries, .. } => entries.iter().any(|(key, value)| {
            value_may_return_invalid_format(key, constants, types, fields)
                || value_may_return_invalid_format(value, constants, types, fields)
        }),
        NirValue::MemberAccess { target, .. } => {
            value_may_return_invalid_format(target, constants, types, fields)
        }
        NirValue::Binary {
            op, left, right, ..
        } => {
            binary_may_consume_float_into_exact(*op, left, right, types, fields)
                || value_may_return_invalid_format(left, constants, types, fields)
                || value_may_return_invalid_format(right, constants, types, fields)
        }
        NirValue::Unary { operand, .. } => {
            value_may_return_invalid_format(operand, constants, types, fields)
        }
        NirValue::Global { .. } => false,
        NirValue::Closure { captures, .. } => captures
            .iter()
            .any(|value| value_may_return_invalid_format(value, constants, types, fields)),
        NirValue::Capture { .. }
        | NirValue::Const { .. }
        | NirValue::Local(_)
        | NirValue::LocalRef { .. }
        | NirValue::FunctionRef { .. } => false,
    }
}
