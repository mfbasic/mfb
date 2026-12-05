use crate::ast::LoopKind;
use crate::binary_repr;
use crate::ir::{
    EntryPoint, IrBinding, IrEnumMember, IrField, IrFunction, IrMatchCase, IrMatchPattern, IrOp,
    IrParam, IrProject, IrRecordUpdate, IrType, IrValue, IrVariant,
};
use crate::json::json_string;
use crate::types::ParameterType;
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::PathBuf;

use super::runtime;
use super::runtime::RuntimeHelper;
use crate::operators::{BinaryOp, UnaryOp};

pub(crate) struct NirModule {
    pub(crate) target: String,
    /// Native build mode this module was lowered for (`console` or `macos-app`).
    /// Recorded so downstream plan/code stages and goldens reflect app mode.
    pub(crate) build_mode: crate::target::NativeBuildMode,
    /// Stdin broadcast-log backpressure cap in bytes, baked into the executable
    /// (plan-15 D3). Sourced from the `project.json` `"options"` section's
    /// `stdinLogCap` on the executable path; defaults to `STDIN_LOG_CAP_DEFAULT`
    /// (4 MiB) everywhere else. Read by `lower_stdin_next_byte`.
    pub(crate) stdin_log_cap: u64,
    /// `--debug` (plan-130): whether this build carries the stderr debug report
    /// `_mfb_shutdown` writes as its last act. `DebugOptions::OFF` everywhere
    /// but a `mfb build --debug` / `mfb test --debug` executable or dump.
    pub(crate) debug: crate::codegen::debug::DebugOptions,
    pub(crate) project: String,
    pub(crate) entry: Option<NirEntryPoint>,
    pub(crate) globals: Vec<NirGlobal>,
    pub(crate) types: Vec<NirType>,
    pub(crate) imports: Vec<NirImport>,
    pub(crate) runtime_helpers: Vec<RuntimeHelper>,
    pub(crate) functions: Vec<NirFunction>,
    /// Native `LINK` functions whose marshaling thunks the backend emits
    /// (plan-linker.md §12). Carried verbatim from the IR.
    pub(crate) link_functions: Vec<crate::ir::IrLinkFunction>,
    /// `CSTRUCT` declarations backing struct ABI slots (plan-50-E). The thunk
    /// needs each one's field ctypes to recompute its layout.
    pub(crate) link_cstructs: Vec<crate::ir::IrCStruct>,
    /// plan-59-B: native `RESOURCE … CLOSE BY op` declarations, carried verbatim
    /// from the IR so codegen can tell which `LINK` function is a resource's
    /// registered close op — the one that must set `RESOURCE_CLOSED_BIT`.
    ///
    /// The IR verifier resolves this through `close_op_for`, but that table lives
    /// at the IR layer and never reached the backend; without it a thunk cannot
    /// know it is a close op, and the closed flag would be read by the guard and
    /// never written by anything.
    pub(crate) native_resources: Vec<crate::ir::IrNativeResource>,
    /// The project's **own** native library locators (plan-46-C), for a project
    /// that declares its own `LINK` block. An imported binding's locators are read
    /// from that binding's `.mfp` section 10 at codegen instead. Carried verbatim
    /// from the IR.
    pub(crate) native_libraries: crate::binary_repr::NativeLibraryTable,
    /// The `OUT CBuffer` allocation ceiling in bytes (project.json `options.maxBuffer`,
    /// in MiB). See `IrProject::max_buffer_bytes`.
    pub(crate) max_buffer_bytes: u64,
    /// How long a `canvas::AutoPaint` holds its enter and exit paints, in milliseconds,
    /// from the project.json `options.canvasAutoPaintMS` field. Like `max_buffer_bytes`
    /// it is the CONSUMING executable's setting and is not encoded into a `.mfp`.
    pub(crate) canvas_auto_paint_ms: u64,
    /// The arena memory cap settings (plan-179). See `IrProject::arena_memory`.
    pub(crate) arena_memory: crate::ir::ArenaMemoryLimits,
}

/// The internal text symbol of the per-program native `LINK` load-time
/// initializer (plan-linker.md §12.1): runs `dlopen`/`dlsym` before `main`.
pub(crate) const LINK_INIT_SYMBOL: &str = "_mfb_linker_init";

/// The internal text symbol for a native `LINK` function's marshaling thunk
/// (plan-linker.md §12.2): `_mfb_linker_<alias>_<name>`.
pub(crate) fn link_thunk_symbol(alias: &str, name: &str) -> String {
    // Escape each part so no character can be confused with the `_` that joins
    // the two parts: every byte that is not `[A-Za-z0-9]` (including `_` itself)
    // becomes an unambiguous `_XX` two-hex-digit escape. Reusing `_` as both a
    // pass-through character and the separator (the previous `sanitize`) made
    // `(a_b, c)` and `(a, b_c)` collide on `_mfb_linker_a_b_c` (bug-139.6);
    // escaping the interior `_` bytes keeps the two apart.
    let escape = |part: &str| {
        let mut out = String::new();
        for byte in part.bytes() {
            if byte.is_ascii_alphanumeric() {
                out.push(byte as char);
            } else {
                out.push_str(&format!("_{byte:02X}"));
            }
        }
        out
    };
    format!("_mfb_linker_{}_{}", escape(alias), escape(name))
}

pub(crate) struct NirEntryPoint {
    pub(crate) name: String,
    pub(crate) returns: ParameterType,
    pub(crate) accepts_args: bool,
}

pub(crate) struct NirType {
    pub(crate) kind: String,
    pub(crate) visibility: String,
    pub(crate) name: String,
    pub(crate) fields: Vec<NirField>,
    pub(crate) includes: Vec<String>,
    pub(crate) variants: Vec<NirVariant>,
    pub(crate) members: Vec<NirEnumMember>,
}

pub(crate) struct NirField {
    pub(crate) visibility: Option<String>,
    pub(crate) name: String,
    pub(crate) type_: ParameterType,
}

pub(crate) struct NirVariant {
    pub(crate) name: String,
    pub(crate) fields: Vec<NirField>,
}

pub(crate) struct NirEnumMember {
    pub(crate) name: String,
}

pub(crate) struct NirImport {
    pub(crate) package: String,
    pub(crate) name: String,
    pub(crate) symbol: String,
    pub(crate) kind: String,
    pub(crate) isolated: bool,
    pub(crate) params: Vec<NirImportParam>,
    pub(crate) returns: ParameterType,
}

pub(crate) struct NirImportParam {
    pub(crate) type_: ParameterType,
    pub(crate) has_default: bool,
}

pub(crate) struct NirGlobal {
    pub(crate) name: String,
    pub(crate) symbol: String,
    pub(crate) visibility: String,
    pub(crate) mutable: bool,
    pub(crate) type_: ParameterType,
    pub(crate) value: Option<NirValue>,
}

pub(crate) struct NirFunction {
    pub(crate) name: String,
    pub(crate) visibility: String,
    pub(crate) kind: String,
    pub(crate) isolated: bool,
    pub(crate) params: Vec<NirParam>,
    pub(crate) returns: ParameterType,
    pub(crate) body: Vec<NirOp>,
    /// Project-relative source file this function was lowered from. Used to build
    /// `ErrorLoc.filename` for errors that originate inside this function.
    /// bug-1980: the body is a builtin package's injected source
    /// (`IrFunction::builtin_body`): its errors take the caller's location. Not in the
    /// NIR JSON.
    pub(crate) builtin_body: bool,
    pub(crate) file: String,
    /// Resource ownership decisions (escape analysis, §15.6), keyed by `RES`
    /// binding name. Absent names are [`crate::ir::resource_escape::ResOwner::Local`].
    pub(crate) resource_owners: HashMap<String, crate::ir::resource_escape::ResOwner>,
}

pub(crate) struct NirParam {
    pub(crate) name: String,
    pub(crate) type_: ParameterType,
    pub(crate) default: Option<NirValue>,
}

// Clone: the Opt1 loop rows (unswitching, peeling) duplicate statement lists
// wholesale — a structured-tree transform's bread and butter.
#[derive(Clone)]
pub(crate) enum NirOp {
    Bind {
        mutable: bool,
        name: String,
        type_: ParameterType,
        value: Option<NirValue>,
    },
    StoreGlobal {
        name: String,
        type_: ParameterType,
        value: Option<NirValue>,
    },
    Assign {
        name: String,
        value: NirValue,
    },
    /// Replace the `STATE` payload of a `RES` binding (`resource.state = value`).
    StateAssign {
        resource: String,
        value: NirValue,
    },
    Return {
        value: Option<NirValue>,
    },
    ExitLoop {
        kind: LoopKind,
        target: Option<String>,
    },
    ContinueLoop {
        kind: LoopKind,
        target: Option<String>,
    },
    ExitProgram {
        code: NirValue,
    },
    Fail {
        error: NirValue,
    },
    Eval {
        value: NirValue,
    },
    If {
        condition: NirValue,
        then_body: Vec<NirOp>,
        else_body: Vec<NirOp>,
    },
    Match {
        value: NirValue,
        cases: Vec<NirMatchCase>,
    },
    While {
        kind: LoopKind,
        condition: NirValue,
        body: Vec<NirOp>,
    },
    For {
        name: String,
        type_: ParameterType,
        start: NirValue,
        end: NirValue,
        step: NirValue,
        body: Vec<NirOp>,
        // Source location of the loop header; origin for increment overflow.
        loc: NirSourceLoc,
    },
    DoUntil {
        body: Vec<NirOp>,
        condition: NirValue,
    },
    ForEach {
        name: String,
        type_: ParameterType,
        iterable: NirValue,
        body: Vec<NirOp>,
    },
    Trap {
        name: String,
        body: Vec<NirOp>,
    },
}

#[derive(Clone)]
pub(crate) struct NirMatchCase {
    pub(crate) pattern: NirMatchPattern,
    pub(crate) guard: Option<NirValue>,
    pub(crate) body: Vec<NirOp>,
}

#[derive(Clone)]
pub(crate) enum NirMatchPattern {
    Else,
    Value(NirValue),
    OneOf(Vec<NirValue>),
}

impl NirMatchCase {
    /// Every value the case evaluates besides its body, in evaluation order: the
    /// pattern's value (`Value`) or each value of its list (`OneOf`), then the
    /// `WHEN` guard. The one iteration a walker over a `Match` takes of a case's
    /// expressions (bug-1965): a walker that spelled the pattern and guard out by
    /// hand skipped the guard or the `OneOf` list and missed the runtime data a
    /// feature used only there needs. Exhaustive on purpose: a new pattern form
    /// must say here which values it evaluates.
    pub(crate) fn values(&self) -> impl Iterator<Item = &NirValue> {
        let pattern: &[NirValue] = match &self.pattern {
            NirMatchPattern::Else => &[],
            NirMatchPattern::Value(value) => std::slice::from_ref(value),
            NirMatchPattern::OneOf(values) => values,
        };
        pattern.iter().chain(self.guard.iter())
    }

    /// [`NirMatchCase::values`], mutably.
    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut NirValue> {
        let pattern: &mut [NirValue] = match &mut self.pattern {
            NirMatchPattern::Else => &mut [],
            NirMatchPattern::Value(value) => std::slice::from_mut(value),
            NirMatchPattern::OneOf(values) => values,
        };
        pattern.iter_mut().chain(self.guard.iter_mut())
    }
}

#[derive(Clone)]
pub(crate) enum NirValue {
    Const {
        type_: ParameterType,
        value: String,
    },
    Local(String),
    /// The address of a local binding's slot — a reference to the slot itself (not
    /// a read of its value) used to capture a `MUT` binding into a non-escaping
    /// callback's environment.
    LocalRef {
        name: String,
        type_: ParameterType,
    },
    Global {
        name: String,
        type_: ParameterType,
    },
    FunctionRef {
        name: String,
        type_: ParameterType,
    },
    Closure {
        name: String,
        type_: ParameterType,
        captures: Vec<NirValue>,
    },
    Capture {
        index: usize,
        type_: ParameterType,
        /// When set, the env slot holds a pointer to the parent binding's slot:
        /// the capture binds a *reference* local whose reads and writes deref
        /// through the slot pointer.
        by_ref: bool,
    },
    Call {
        target: String,
        args: Vec<NirValue>,
        loc: NirSourceLoc,
    },
    CallResult {
        target: String,
        args: Vec<NirValue>,
        loc: NirSourceLoc,
    },
    RuntimeCall {
        helper: RuntimeHelper,
        target: String,
        args: Vec<NirValue>,
        loc: NirSourceLoc,
    },
    /// Evaluate `value` with its domain-error exits captured, yielding a
    /// `Result OF <type_>` (bug-471) — the operator twin of `CallResult`. See
    /// [`crate::ir::value::IrValue::Checked`]; codegen lowers it by running
    /// `value` under a `raw_result_capture`.
    Checked {
        type_: ParameterType,
        value: Box<NirValue>,
        /// Whether the capture also checks a `Float` result's finiteness: TRUE
        /// where the captured value meets an observation boundary, FALSE for a
        /// `MOD`/`^` lifted from inside an operator tree for its domain error
        /// only (bug-798). Meaningless for a non-`Float` value.
        observe: bool,
    },
    Constructor {
        type_: ParameterType,
        args: Vec<NirValue>,
    },
    UnionWrap {
        union_type: ParameterType,
        member_type: ParameterType,
        value: Box<NirValue>,
    },
    UnionExtract {
        type_: ParameterType,
        value: Box<NirValue>,
    },
    ResultIsOk {
        value: Box<NirValue>,
    },
    ResultValue {
        value: Box<NirValue>,
    },
    ResultError {
        value: Box<NirValue>,
    },
    WithUpdate {
        type_: ParameterType,
        target: Box<NirValue>,
        updates: Vec<NirRecordUpdate>,
    },
    ListLiteral {
        type_: ParameterType,
        values: Vec<NirValue>,
    },
    /// `Set OF T { … }` (plan-63): elements build a deduplicated set at runtime.
    SetLiteral {
        type_: ParameterType,
        values: Vec<NirValue>,
    },
    MapLiteral {
        type_: ParameterType,
        entries: Vec<(NirValue, NirValue)>,
        /// The literal's source location: the origin of its run-time duplicate-key
        /// `ErrInvalidArgument` (bug-847, bug-1135).
        loc: NirSourceLoc,
    },
    MemberAccess {
        target: Box<NirValue>,
        member: String,
    },
    Binary {
        op: BinaryOp,
        left: Box<NirValue>,
        right: Box<NirValue>,
        loc: NirSourceLoc,
    },
    Unary {
        op: UnaryOp,
        operand: Box<NirValue>,
        loc: NirSourceLoc,
    },
}

impl NirValue {
    /// Whether this node yields an inline `TRAP`'s `Result OF T`: the two wrappers
    /// `ir::lower::lower_inline_trap` lifts a trapped expression into — a fallible
    /// call (`CallResult`, bug-457) and a raising operator or literal (`Checked`,
    /// bug-471). Codegen lowers both to the `{tag, size, payload}` block
    /// `CodeBuilder::fresh_trapped_result_value` returns (or bug-778's unboxed
    /// slots), so a binding of one owns that block exactly as any other (bug-1134).
    pub(crate) fn is_trapped_result(&self) -> bool {
        matches!(self, NirValue::CallResult { .. } | NirValue::Checked { .. })
    }

    /// This node as a map-literal key, for `ir::map_keys` (bug-847): the NIR
    /// twin of `IrValue::map_key_form` — a `Const` is a literal, a `Negate` of a
    /// `Const` a negated literal, anything else computed.
    pub(crate) fn map_key_form(&self) -> crate::ir::map_keys::MapKeyForm<'_> {
        use crate::ir::map_keys::MapKeyForm;
        match self {
            NirValue::Const { type_, value } => MapKeyForm::Literal {
                type_,
                text: value.as_str().into(),
            },
            NirValue::Unary {
                op: UnaryOp::Negate,
                operand,
                ..
            } => match operand.as_ref() {
                NirValue::Const { type_, value } => MapKeyForm::NegatedLiteral {
                    type_,
                    text: value.as_str().into(),
                },
                _ => MapKeyForm::Computed,
            },
            _ => MapKeyForm::Computed,
        }
    }
}

/// Source location (line/column) attached to NIR nodes that can originate a
/// runtime error. The file is the owning function's ([`NirFunction::file`])
/// unless `file` names another one.
#[derive(Clone, Copy, Default)]
pub(crate) struct NirSourceLoc {
    pub(crate) line: u32,
    pub(crate) column: u32,
    /// `0`: the owning function's file. Otherwise a [`source_file_id`] — set by
    /// leaf-function inlining (plan-161-C) on a node it moved out of another
    /// file, so an error the node raises still names the file the node was
    /// written in.
    pub(crate) file: u32,
}

impl NirValue {
    /// The source location this node carries, if it is one that can raise an
    /// error (the nodes whose `ErrorLoc` names a file).
    pub(crate) fn source_loc(&self) -> Option<&NirSourceLoc> {
        match self {
            NirValue::Call { loc, .. }
            | NirValue::CallResult { loc, .. }
            | NirValue::RuntimeCall { loc, .. }
            | NirValue::Binary { loc, .. }
            | NirValue::Unary { loc, .. }
            | NirValue::MapLiteral { loc, .. } => Some(loc),
            _ => None,
        }
    }

    /// [`NirValue::source_loc`], mutably.
    pub(crate) fn source_loc_mut(&mut self) -> Option<&mut NirSourceLoc> {
        match self {
            NirValue::Call { loc, .. }
            | NirValue::CallResult { loc, .. }
            | NirValue::RuntimeCall { loc, .. }
            | NirValue::Binary { loc, .. }
            | NirValue::Unary { loc, .. }
            | NirValue::MapLiteral { loc, .. } => Some(loc),
            _ => None,
        }
    }
}

impl NirOp {
    /// The source location this op carries, if it is one that can raise an
    /// error (a `FOR` header's increment overflow).
    pub(crate) fn source_loc(&self) -> Option<&NirSourceLoc> {
        match self {
            NirOp::For { loc, .. } => Some(loc),
            _ => None,
        }
    }

    /// The `counter + step` a numeric `FOR` evaluates after every iteration,
    /// located at its header `loc`: a checked add that raises `ErrOverflow`
    /// when the counter steps past its type's range. The one construction both
    /// the lowering (`lower_numeric_for`, over the counter's read) and the
    /// optimizer's can-raise oracle (`opt1::recovery`, over the counter's
    /// extreme value) use, so the two reason about the same node.
    pub(crate) fn for_increment(counter: NirValue, step: &NirValue, loc: NirSourceLoc) -> NirValue {
        NirValue::Binary {
            op: BinaryOp::Add,
            left: Box::new(counter),
            right: Box::new(step.clone()),
            loc,
        }
    }
}

/// Process-wide interned source paths for [`NirSourceLoc::file`]. Ids start at
/// 1; the ids themselves never reach any output, only the paths they resolve to.
fn source_files() -> &'static std::sync::Mutex<Vec<String>> {
    static FILES: std::sync::OnceLock<std::sync::Mutex<Vec<String>>> = std::sync::OnceLock::new();
    FILES.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

/// The [`NirSourceLoc::file`] id of `path` (never `0`).
pub(crate) fn source_file_id(path: &str) -> u32 {
    let mut files = source_files().lock().expect("source file table");
    let index = match files.iter().position(|known| known == path) {
        Some(index) => index,
        None => {
            files.push(path.to_string());
            files.len() - 1
        }
    };
    u32::try_from(index + 1).expect("source file ids fit u32")
}

/// The path a non-zero [`NirSourceLoc::file`] names.
pub(crate) fn source_file_name(id: u32) -> Option<String> {
    let index = usize::try_from(id.checked_sub(1)?).ok()?;
    source_files()
        .lock()
        .expect("source file table")
        .get(index)
        .cloned()
}

#[derive(Clone)]
pub(crate) struct NirRecordUpdate {
    pub(crate) field: String,
    pub(crate) value: NirValue,
}

pub(crate) mod constfold;
mod json;
mod lower;
mod symbols;
pub(crate) mod visit;

pub(crate) use lower::{lower_module, merge_packages};
pub(crate) use symbols::{
    function_symbol, global_initializer_name, global_symbol, symbol_fragment,
};

#[cfg(test)]
mod link_thunk_symbol_tests {
    use super::link_thunk_symbol;

    #[test]
    fn separator_and_replacement_no_longer_collide() {
        // `(a_b, c)` and `(a, b_c)` used to both render as `_mfb_linker_a_b_c`.
        let left = link_thunk_symbol("a_b", "c");
        let right = link_thunk_symbol("a", "b_c");
        assert_ne!(left, right);
        assert_eq!(left, "_mfb_linker_a_5Fb_c");
        assert_eq!(right, "_mfb_linker_a_b_5Fc");
    }

    #[test]
    fn plain_alnum_parts_are_unescaped_except_separator() {
        assert_eq!(
            link_thunk_symbol("printf", "libc"),
            "_mfb_linker_printf_libc"
        );
    }
}
