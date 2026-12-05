use crate::ast::TypeDeclKind;
use crate::hir::{
    HirCallArg, HirConstructorArg, HirExpression, HirFile, HirFunction, HirItem, HirMatchCase,
    HirMatchPattern, HirParam, HirProject, HirRecordUpdate, HirStatement, HirTopLevelBinding,
    HirTypeDecl, HirTypeField,
};
use crate::numeric;
use crate::rules;
use crate::types::ParameterType;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// What [`monomorphize_project_checked`] hands the front end.
pub enum MonomorphOutcome {
    /// Every call resolved: the concrete project.
    Concrete(HirProject),
    /// Monomorphization refused a call (a template that does not bind, an
    /// ambiguous overload, an instantiation limit) and rendered the diagnostic.
    /// The front end stops here.
    Refused,
    /// Monomorphization refused a template call over an argument whose type it
    /// inferred from an expression only the later checks judge (see
    /// `Monomorphizer::refusal_over_unchecked_argument`), so the refusal may be
    /// the cascade of an error `ir::verify` alone reports. The project is partial:
    /// every refused call is still in it as written. The front end checks it
    /// further for those errors but never builds from it (bug-1544, bug-1769).
    RefusedOverUncheckedArgument(HirProject),
}

/// The tests' view of [`monomorphize_project_checked`]: a refusal is an `Err`.
#[cfg(test)]
pub fn monomorphize_project(project_dir: &Path, hir: &HirProject) -> Result<HirProject, ()> {
    match monomorphize_project_checked(project_dir, hir) {
        MonomorphOutcome::Concrete(project) => Ok(project),
        MonomorphOutcome::Refused | MonomorphOutcome::RefusedOverUncheckedArgument(_) => Err(()),
    }
}

pub fn monomorphize_project_checked(project_dir: &Path, hir: &HirProject) -> MonomorphOutcome {
    // NOTE: `hir` is the elaborated mirror of the already-augmented AST (the
    // builtin package sources injected by `resolver::augment_project`, run before
    // this in the build), so the overload machinery below can mangle a builtin's
    // native overload set. Monomorphization walks and produces HIR (plan-102-D3);
    // every type field carries a `ParameterType` read back with `.name()`, which
    // round-trips byte-exact, so the concrete HIR is byte-identical to elaborating
    // the pre-D3 concrete AST.
    let mut mono = Monomorphizer::new(project_dir, hir);
    mono.run();
    if mono.had_error && !mono.refusal_over_unchecked_argument {
        return MonomorphOutcome::Refused;
    }
    // bug-697: every diagnostic raised by a pass downstream of
    // monomorphization (`ir::shape`, `ir::verify`, `resolve_augmented`,
    // `validate_entry_point`) sees only the concrete HIR, whose instantiated
    // user generics carry mangled nominals (`Box$Integer`). Hand the render
    // boundary (`rules::show_diagnostic`) the inverse spelling table while
    // `type_instantiations` is still alive, so it can rewrite a mangled
    // token back to what the user wrote (`Box OF Integer`) — the only
    // faithful source, since the mangling is lossy and cannot be parsed
    // back. Built before `into_project` consumes `mono`.
    rules::set_template_spellings(mono.template_spellings());
    let refused = mono.had_error;
    let project = mono.into_project();
    if refused {
        MonomorphOutcome::RefusedOverUncheckedArgument(project)
    } else {
        MonomorphOutcome::Concrete(project)
    }
}

struct Monomorphizer<'a> {
    project_dir: &'a Path,
    source: &'a HirProject,
    /// plan-111-B: keyed by the template TYPE (a nominal).
    type_templates: HashMap<crate::types::ParameterType, HirTypeDecl>,
    /// bug-913: every template FUNC of a name, each with its declaring file — a
    /// template overloads by signature like a plain FUNC, so a name may carry
    /// several, and none replaces another.
    function_templates: HashMap<String, Vec<(HirFunction, String)>>,
    /// plan-111-B: keyed by the concrete TYPE — for an instantiation, the
    /// mangled nominal `instantiate_type` hands back.
    concrete_types: HashMap<crate::types::ParameterType, HirTypeDecl>,
    /// The field layouts of the RECORD types exported by imported packages,
    /// keyed by the bare declared nominal (bug-631). Kept apart from
    /// `concrete_types` because those are emitted as this project's own
    /// declarations; `record_fields` consults this only after them, so a local
    /// type of the same bare name wins — the same rule IR lowering's `TypeIndex`
    /// applies to the identical `.mfp` layouts (`aa3a77745`).
    imported_records: HashMap<crate::types::ParameterType, Vec<HirTypeField>>,
    /// The ENUM types exported by imported packages, keyed like
    /// `imported_records` (plan-140-A): the dispatch oracle's answer for an enum
    /// that has no declaration in `concrete_types`.
    imported_enums: HashSet<crate::types::ParameterType>,
    concrete_functions: HashMap<String, HirFunction>,
    /// The overload set each function name denotes. A file-scoped PRIVATE name
    /// (`#<hash>$f`) also holds the same file's PUBLIC/EXPORT `f` declarations,
    /// which are one overload set with it inside that file (bug-912); each member
    /// keeps the name it was declared under.
    function_overloads: HashMap<String, Vec<HirFunction>>,
    /// A file-scoped PRIVATE name with no template of its own -> the same file's
    /// PUBLIC/EXPORT template of that name, which a call inside the file reaches
    /// through the file-scoped spelling (bug-912).
    template_views: HashMap<String, String>,
    overload_names: HashMap<String, String>,
    /// The functions exported by imported packages, grouped by base name and
    /// keyed by `package.base`. A group of ≥2 is an overload set: a call to it is
    /// rewritten to the package's mangled `base$Types` export, which the package
    /// merge then identity-prefixes (plan-linker.md §12, overloads). Every export
    /// also types a call to it (`expression_type`, bug-1039). Reached through the
    /// calling file's binding ([`Self::file_imports`], bug-914).
    imported_functions: HashMap<String, Vec<ImportedFunction>>,
    /// Each source file's import bindings (`binding -> package`), keyed by the
    /// file's path. Bindings are per file, so an imported overload set is looked
    /// up through the binding of the file being lowered (bug-914).
    file_imports: HashMap<String, HashMap<String, String>>,
    /// All known import-binding/package qualifier prefixes (e.g. `sqlite.`), used
    /// to normalize an argument's qualified user/resource type to the bare name
    /// the package stored in its mangled overload names.
    package_qualifiers: Vec<String>,
    /// The mangled concrete nominal -> (template name, its type arguments).
    /// plan-111-B: keyed by the TYPE and holding types. It is looked up with a
    /// `ParameterType` in `template_view`, which is what makes it type-keyed;
    /// the mangled name itself stays a `String` inside the value, because there
    /// it is a symbol.
    type_instantiations:
        HashMap<crate::types::ParameterType, (String, Vec<crate::types::ParameterType>)>,
    emitted_type_keys: HashSet<String>,
    emitted_function_keys: HashSet<String>,
    /// Claimed concrete symbol -> the unambiguous `name<args>` key that owns it.
    /// `mangle_name` is lossy, so this detects a symbol collision between two
    /// distinct type-argument tuples and lets the loser be suffixed (bug-226).
    concrete_symbol_keys: HashMap<String, String>,
    /// The source name each template FUNC instantiation's mangled symbol stands
    /// for (`f$Integer` -> `f`), so a downstream diagnostic about the call names
    /// what the user wrote (bug-697's render table, extended by bug-913).
    function_instantiation_names: HashMap<String, String>,
    /// Import-binding names that refer to the built-in `collections` package
    /// (including aliases). A call `binding.member` with `binding` in this set
    /// and `member` a `collections::` function is rewritten to the internal
    /// generic implementation `__collections_member` before instantiation.
    collections_bindings: HashSet<String>,
    /// Source-file path (project-relative) for each declared function, keyed by
    /// both its original and concrete/mangled name. Lets a monomorph diagnostic
    /// be attributed to the file the offending function actually lives in rather
    /// than always the first project file (bug-107).
    function_files: HashMap<String, String>,
    /// The declaring file of each user/toolchain TYPE template, keyed by the
    /// template's name: where its instantiations are emitted (bug-911). A
    /// function instantiation's file is recorded in `function_files` under its
    /// concrete name.
    type_template_files: HashMap<String, String>,
    /// The paths of the internal (built-in package) files.
    internal_files: HashSet<String>,
    /// The functions those files declare, so a function lowered from one — a
    /// generic's instantiation above all — is marked `HirFunction::internal_origin`.
    internal_functions: HashSet<String>,
    /// The file whose function body is currently being lowered, if known;
    /// diagnostics are attributed here. Saved/restored across nested
    /// instantiation so the attribution follows the frame being lowered.
    current_file: Option<String>,
    /// bug-642: while lowering an instantiation of a built-in package's generic
    /// body, the user call that caused it — inherited by every instantiation made
    /// from inside that body, so a nested helper is attributed to the same call.
    current_instantiation_site: Option<crate::hir::InstantiationSite>,
    /// Where the innermost expression being lowered starts: a diagnostic on its
    /// line carets it (bug-1892).
    current_node: crate::rules::SourcePos,
    template_instantiation_depth: usize,
    /// Count of concrete generic instantiations (functions + user types) actually
    /// lowered so far. Bounds *wide* fan-out the per-path `template_instantiation_
    /// depth` cap cannot: a generic that recurses through ≥2 distinct type-widening
    /// self-calls fans into an exponential tree of distinct `name<args>` keys, none
    /// of which the depth cap collapses (bug-399). Checked against
    /// `MAX_TOTAL_INSTANTIATIONS` at each instantiation entry point.
    total_instantiations: usize,
    /// Declared type of each top-level `LET`/`MUT` binding that carries an
    /// explicit `AS` type, keyed by name. Lets `expression_type` resolve an
    /// identifier that names a global so a generic / overloaded call taking that
    /// global infers its type instead of being falsely rejected (bug-103). Built
    /// once in `new` — `source.files` is immutable — rather than re-derived for
    /// every lowered function (plan-117 Phase 2).
    globals: HashMap<String, ParameterType>,
    /// Set once any instantiation limit (the total budget or the depth cap) trips,
    /// so every subsequent instantiation short-circuits without recursing or
    /// re-reporting — halting the enumeration after a single bounded diagnostic
    /// instead of exploring the remaining (exponential) tree (bug-399).
    instantiation_limit_reached: bool,
    had_error: bool,
    /// Set when a template call was refused over an argument whose type this pass
    /// inferred from an expression only the later checks judge: a type with an
    /// `Unknown` part (a binding whose initializer is ill-typed) or a lambda (typed
    /// from a body the verifier checks). Such a refusal may be the cascade of an
    /// error that only `ir::verify` reports (bug-1544, bug-1769).
    refusal_over_unchecked_argument: bool,
}

/// One function an imported package exports: a member of its base name's
/// group, which is an overload set when it has ≥2 members.
struct ImportedFunction {
    /// Declared parameter types in order (bare, as the package stored them).
    /// plan-111-B: typed — the `.mfp` export view they come from is decoded
    /// into types by `binary_repr::builder` (boundary #4).
    param_types: Vec<crate::types::ParameterType>,
    /// The export's mangled name (`base$Types`). A call rewrites to
    /// `<binding>.<export_name>` with the CALLING file's binding: the
    /// post-monomorph resolver maps that file's bindings (binding -> package),
    /// so a `package.name` target is unresolvable under an alias (bug-104).
    export_name: String,
    /// The declared return type and isolation, package-qualified like
    /// `param_types`. A call selects by argument types alone, but a reference
    /// to the overload set as a VALUE selects by the complete callable type the
    /// context expects, which includes both (bug-822).
    return_type: crate::types::ParameterType,
    isolated: bool,
}

/// The type environment monomorph's `expression_type` oracle consults while a
/// body is lowered — purely the SCOPE-local half of it.
///
/// Every value is a [`ParameterType`] (plan-106-A): the *keys* stay `String`
/// because they are NAMES (locals, functions, record types), not types. Before
/// plan-106-A each of these was `HashMap<String, String>` and the engine
/// inferred over rendered spellings — the plan-102 staging residue this letter
/// retires.
///
/// Every scope boundary in body lowering (both `IF` arms, each `MATCH` case,
/// every loop body, lambda and trap handler) clones this, so nothing
/// program-wide may live here. Function signatures, record fields and globals
/// are instead read LIVE off the [`Monomorphizer`] (`concrete_functions`,
/// `concrete_types`, `globals`) at each query, rather than snapshotted into the
/// context once per lowered function (plan-117 Phase 2).
#[derive(Default, Clone)]
struct FunctionContext {
    locals: HashMap<String, ParameterType>,
    /// Declared return type of the function whose body is being lowered. Supplies
    /// the expected (contextual) type for a `RETURN` operand so a return-type
    /// overload set resolves there (plan-01-overload.md §F.2).
    enclosing_return: Option<ParameterType>,
    /// The type of the inline `TRAP` whose handler is being lowered: the type of the
    /// expression it guards, which is the expected type of its `RECOVER` value (bug-870).
    /// `None` outside an inline handler, or when the guarded expression has no expected
    /// type.
    recover_expected: Option<ParameterType>,
    /// Every name a local binding introduces in this scope — parameters, `LET`/
    /// `MUT`, loop variables, `CASE` and `TRAP` bindings, lambda parameters —
    /// whether or not `locals` could type it. A local shadows a top-level
    /// function of the same name, so neither a call through it nor a reference
    /// to it may be rewritten to a member of that function's overload set
    /// (bug-822).
    bound: HashSet<String>,
    /// The parameters of the lambdas `Monomorphizer::expression_type` is typing the body of,
    /// innermost last, so a parameter shadows an enclosing local of its name for exactly that
    /// query (bug-1789). Layered here instead of inserted into a copy of the whole context per
    /// lambda; the query pushes its parameters and pops them before it returns, so it is empty
    /// outside one.
    lambda_params: std::cell::RefCell<Vec<(String, ParameterType)>>,
    /// What the blocks now open declared into `locals`/`bound`, newest last, so closing a block
    /// takes its names out again instead of the block having worked on a copy of the whole
    /// context (bug-2461: N blocks in one function cost O(N * locals) as copies).
    block_journal: Vec<BlockUndo>,
    /// How many blocks are open: a declaration is journaled only inside one.
    open_blocks: usize,
}

/// One declaration to take back when its block closes.
#[derive(Clone)]
enum BlockUndo {
    /// `locals[name]` held `previous` before the block (`None`: it held nothing).
    Local(String, Option<ParameterType>),
    /// `bound` did not hold `name` before the block.
    Bound(String),
}

impl FunctionContext {
    /// Declare local `name` at `type_` in the scope being lowered.
    fn declare_local(&mut self, name: String, type_: ParameterType) {
        let previous = self.locals.insert(name.clone(), type_);
        if self.open_blocks > 0 {
            self.block_journal.push(BlockUndo::Local(name, previous));
        }
    }

    /// Record that `name` is a local binding of the scope being lowered (it shadows a top-level
    /// function of the same name whether or not `locals` could type it).
    fn declare_bound(&mut self, name: String) {
        if self.bound.insert(name.clone()) && self.open_blocks > 0 {
            self.block_journal.push(BlockUndo::Bound(name));
        }
    }

    /// Open a block scope; hand the result to [`Self::leave_block`].
    fn enter_block(&mut self) -> usize {
        self.open_blocks += 1;
        self.block_journal.len()
    }

    /// Close the block `mark` opened: every name it declared goes back as it was, newest first so
    /// a name declared twice ends as it began.
    fn leave_block(&mut self, mark: usize) {
        while self.block_journal.len() > mark {
            match self.block_journal.pop() {
                Some(BlockUndo::Local(name, Some(previous))) => {
                    self.locals.insert(name, previous);
                }
                Some(BlockUndo::Local(name, None)) => {
                    self.locals.remove(&name);
                }
                Some(BlockUndo::Bound(name)) => {
                    self.bound.remove(&name);
                }
                None => break,
            }
        }
        self.open_blocks -= 1;
    }

    /// The recorded type of local `name`: a lambda parameter being typed, else a local.
    fn local_type(&self, name: &str) -> Option<ParameterType> {
        self.lambda_params
            .borrow()
            .iter()
            .rev()
            .find(|(bound, _)| bound == name)
            .map(|(_, type_)| type_.clone())
            .or_else(|| self.locals.get(name).cloned())
    }
}

mod helpers;
mod lower;

use helpers::*;

const MAX_TEMPLATE_INSTANTIATION_DEPTH: usize = 256;

/// Global ceiling on the total number of concrete generic instantiations
/// (functions + user types) monomorphization will lower for one project. The
/// depth cap bounds a single recursion *path*; this bounds the *breadth* of a
/// fan-out — a generic recursing through ≥2 type-widening self-calls produces an
/// exponential tree of distinct `name<args>` keys that the per-leaf depth cap
/// never halts (bug-399). A few thousand is far above any hand-written generic
/// program yet stops the fan-out promptly with a single bounded diagnostic.
const MAX_TOTAL_INSTANTIATIONS: usize = 4096;
