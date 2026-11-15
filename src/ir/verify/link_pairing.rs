//! bug-1590: a `LINK` wrapper's MFBASIC parameter and result types against the
//! ABI ctypes they bind to.
//!
//! The thunk marshals by ctype only (`codegen/link/thunk/link_thunk/`), so a
//! wrapper type its ctype does not pair with moves the raw word across and is
//! reinterpreted on the far side: an `Integer` dereferenced by C as a `CPtr`, a
//! native pointer surfacing as an ordinary `Integer`, an `Integer`'s bits passed
//! as a `double`, a `CInt32` read as a `String` header. Each pairing is one row of
//! [`crate::ir::c_abi_pairing`]; this file only asks it, per parameter and per
//! result. It runs on the IR, so a decoded `.mfp` gets the source path's check.

use super::link::is_c_abi_type;
use super::*;
use crate::ir::{c_abi_pairing, CPairing, CValueSide, IrLinkExpr, IrLinkFunction};
use crate::types::CAbiType;

/// What a `RETURN` expression's value is, as the wrapper result receives it.
enum ResultValue {
    /// A bare reference to a C value, paired by its ctype on `side`.
    Slot {
        name: String,
        ctype: CAbiType,
        side: CValueSide,
    },
    /// A computed value of this MFBASIC type (a comparison or connective is
    /// `Boolean`, arithmetic and an integer literal `Integer`).
    Computed(ParameterType),
    /// Checked by another rule: a struct slot (`check_struct_slots`), a name that
    /// is no slot (`NATIVE_ABI_UNBOUND_SLOT`), an unknown ctype
    /// (`NATIVE_ABI_UNKNOWN_CTYPE`), `NOTHING`.
    Elsewhere,
}

impl TypeEnv {
    /// Every wrapper parameter against the ctype of the slot or `BIND IN` field it
    /// feeds, and the wrapper result against the value `RETURN` produces, by the
    /// one pairing table. `NATIVE_ABI_TYPE_MISMATCH` otherwise.
    pub(super) fn check_link_type_pairing(&self, project: &IrProject, function: &IrLinkFunction) {
        let spans = self.function_spans(function);
        let file = spans.file.as_str();
        let cstruct = |t: &ParameterType| {
            project
                .link_cstructs
                .iter()
                .find(|c| c.alias == function.alias && t.is_named(&c.name))
        };
        // A raw C type or a CSTRUCT name in the signature is already
        // `NATIVE_CPTR_ESCAPE` / `NATIVE_CSTRUCT_ESCAPE`: it is no MFBASIC type to
        // pair at all.
        let escapes = |t: &ParameterType| is_c_abi_type(t) || cstruct(t).is_some();
        let natives = NativeResources::of(project);

        for (index, (pname, ptype)) in function.params.iter().enumerate() {
            if escapes(ptype) {
                continue;
            }
            if let Some(slot) = function.abi_slots.iter().find(|s| s.name == *pname) {
                if let Some(ctype) = slot.ctype.c_abi() {
                    let pairing = c_abi_pairing(ctype, CValueSide::Argument);
                    if !self.pairs(&pairing, ptype, false, &natives) {
                        self.locate(file, spans.params.get(index).copied().unwrap_or(0));
                        self.emit(
                            "NATIVE_ABI_TYPE_MISMATCH",
                            format!(
                                "Native function `{}` parameter `{pname}` is `{}`, but ABI slot `{}` is `{}`, which takes {}.",
                                function.name,
                                ptype.name(),
                                slot.name,
                                ctype.name(),
                                describe(&pairing)
                            ),
                        );
                    }
                }
            }
            for (bind_index, bind) in function.bind_in.iter().enumerate() {
                let Some(decl) = function
                    .abi_slots
                    .iter()
                    .find(|s| s.name == bind.slot)
                    .and_then(|s| cstruct(&s.ctype))
                else {
                    continue;
                };
                for (field_index, field) in bind.fields.iter().enumerate() {
                    if field.param.as_deref() != Some(pname.as_str()) {
                        continue;
                    }
                    let Some(ctype) = decl
                        .fields
                        .iter()
                        .find(|f| f.name == field.name)
                        .and_then(|f| f.ctype.c_abi())
                    else {
                        continue;
                    };
                    let pairing = c_abi_pairing(ctype, CValueSide::Argument);
                    if !self.pairs(&pairing, ptype, false, &natives) {
                        let line = spans
                            .bind_in
                            .get(bind_index)
                            .and_then(|(_, fields)| fields.get(field_index).copied())
                            .unwrap_or(0);
                        self.locate(file, line);
                        self.emit(
                            "NATIVE_ABI_TYPE_MISMATCH",
                            format!(
                                "Native function `{}` parameter `{pname}` is `{}`, but it binds field `{}` of CSTRUCT `{}`, which is `{}` and takes {}.",
                                function.name,
                                ptype.name(),
                                field.name,
                                decl.name,
                                ctype.name(),
                                describe(&pairing)
                            ),
                        );
                    }
                }
            }
        }

        // `List OF Byte` is the CBuffer's own pairing (`check_buffer_slots`
        // rules 7 and 8), in both directions.
        let Some(result) = &function.result else {
            return;
        };
        if escapes(&function.return_type) || crate::ir::is_byte_list(&function.return_type) {
            return;
        }
        let returns = if function.return_resource {
            ParameterType::Res(Box::new(function.return_type.clone())).name()
        } else {
            function.return_type.name()
        };
        let (pairing, produced) = match result_value(project, function, result) {
            ResultValue::Slot { name, ctype, side } => {
                let pairing = c_abi_pairing(ctype, side);
                let what = if pairing == CPairing::Unrepresentable {
                    "which has no MFBASIC value".to_string()
                } else {
                    format!("which surfaces as {}", describe(&pairing))
                };
                let noun = side_noun(side, function, &name);
                (
                    pairing,
                    format!("names `{}` {noun} `{name}`, {what}", ctype.name()),
                )
            }
            ResultValue::Computed(t) => {
                let what = if t == ParameterType::Boolean {
                    "computes a `Boolean` (a comparison or AND/OR/NOT)"
                } else {
                    "computes an `Integer` (arithmetic or an integer literal)"
                };
                (CPairing::Type(t), what.to_string())
            }
            ResultValue::Elsewhere => return,
        };
        if !self.pairs(
            &pairing,
            &function.return_type,
            function.return_resource,
            &natives,
        ) {
            self.locate(file, spans.line);
            self.emit(
                "NATIVE_ABI_TYPE_MISMATCH",
                format!(
                    "Native function `{}` returns `{returns}`, but its `RETURN` {produced}.",
                    function.name
                ),
            );
        }
    }

    /// Whether the wrapper type `t` is what `pairing` accepts. `res` is whether
    /// `t` is a `RES` result. Only the base type is compared: whether a `RES` or
    /// `STATE` marker belongs on it is the resource rules' question.
    fn pairs(
        &self,
        pairing: &CPairing,
        t: &ParameterType,
        res: bool,
        natives: &NativeResources,
    ) -> bool {
        let base = resource_base_type(t);
        match pairing {
            CPairing::Type(want) => base == *want,
            CPairing::NativeResource => natives.contains(self, &base),
            // A produced handle is wrapped in a resource record only for a `RES`
            // result; without one it is a bare pointer, so only the `String`
            // copy-out remains.
            CPairing::NativeResourceOrString => {
                if res {
                    natives.contains(self, &base)
                } else {
                    base == ParameterType::String
                }
            }
            CPairing::Unrepresentable => false,
            CPairing::OwnRules => true,
        }
    }
}

/// The native `RESOURCE` types a `CPtr` handle may stand for: the declared ones
/// this program sees (`RESOURCE T CLOSE BY ...`, its own and its imports'), and
/// every type a `LINK` function produces `AS RES`. The second set is the one the
/// thunk wraps and unwraps (`link_thunk::emit_link_support`'s
/// `record_native_resources`), and it is the only record a decoded package's
/// IR carries, since its `RESOURCE` table is read on import rather than decoded.
struct NativeResources(HashSet<ParameterType>);

impl NativeResources {
    fn of(project: &IrProject) -> Self {
        NativeResources(
            project
                .link_functions
                .iter()
                .filter(|f| f.return_resource)
                .map(|f| resource_base_type(&f.return_type))
                .collect(),
        )
    }

    fn contains(&self, env: &TypeEnv, base: &ParameterType) -> bool {
        self.0.contains(base) || env.resource_closers.contains_key(base)
    }
}

/// Classify the value `RETURN <expr>` hands the wrapper result.
fn result_value(project: &IrProject, function: &IrLinkFunction, expr: &IrLinkExpr) -> ResultValue {
    let name = match expr {
        IrLinkExpr::Var(name) => name,
        IrLinkExpr::Compare { .. }
        | IrLinkExpr::And(..)
        | IrLinkExpr::Or(..)
        | IrLinkExpr::Not(_) => return ResultValue::Computed(ParameterType::Boolean),
        IrLinkExpr::Int(_) | IrLinkExpr::Add(..) | IrLinkExpr::Sub(..) | IrLinkExpr::Mul(..) => {
            return ResultValue::Computed(ParameterType::Integer)
        }
    };
    // The ABI return wins a name collision, as it does in the thunk.
    let (ctype, side) = if *name == function.abi_return_name {
        (&function.abi_return_ctype, CValueSide::Produced)
    } else if let Some(slot) = function.abi_slots.iter().find(|s| s.name == *name) {
        let side = if slot.direction.writes_back() {
            CValueSide::Produced
        } else {
            CValueSide::Read
        };
        (&slot.ctype, side)
    } else {
        return ResultValue::Elsewhere;
    };
    let is_struct = project
        .link_cstructs
        .iter()
        .any(|c| c.alias == function.alias && ctype.is_named(&c.name));
    match ctype.c_abi() {
        Some(ctype) if !is_struct => ResultValue::Slot {
            name: name.clone(),
            ctype,
            side,
        },
        _ => ResultValue::Elsewhere,
    }
}

/// How a diagnostic names the slot a bare `RETURN` reads.
fn side_noun(side: CValueSide, function: &IrLinkFunction, name: &str) -> &'static str {
    match side {
        CValueSide::Produced if name == function.abi_return_name => "ABI return",
        CValueSide::Produced => "OUT slot",
        CValueSide::Read | CValueSide::Argument => "input slot",
    }
}

/// The accepted MFBASIC side of `pairing`, as diagnostic text.
fn describe(pairing: &CPairing) -> String {
    match pairing {
        CPairing::Type(t) => format!("`{}`", t.name()),
        CPairing::NativeResource => "a declared native RESOURCE".to_string(),
        CPairing::NativeResourceOrString => {
            "a declared native RESOURCE (`AS RES T`) or a `String` copied out of it".to_string()
        }
        CPairing::Unrepresentable => "nothing: it has no MFBASIC value".to_string(),
        CPairing::OwnRules => "its own pairing".to_string(),
    }
}
