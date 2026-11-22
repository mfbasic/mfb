//! The compiler front end every command that claims to check a project runs:
//! parse, the TESTING lowering, resolve, monomorphize, re-resolve, entry
//! validation, the shape pass, lowering, and `ir::verify` — one sequence, so
//! `mfb build` and `mfb audit` accept and reject exactly the same programs
//! (bug-850, bug-919: audit kept its own copy, which drifted).
//!
//! What runs BEFORE it is each caller's: manifest validation
//! ([`validate_project_manifest_text`]) is shared; the build's config
//! selection, source-dependency build ([`build_source_dependencies`]), package
//! verification report and app-mode/icon gates stay in [`build_project`].
//! `mfb audit` compiles the source dependencies through the same
//! `build_source_dependencies`, silently ([`build_source_dependency_interfaces`],
//! bug-1310).

use super::*;

/// Which copy of the AST [`front_end`] keeps for its caller, besides the final
/// one. Only one is ever wanted, and cloning a project is not free.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AstSnapshot {
    None,
    /// The AST exactly as parsed — `mfb audit` collects its report from it, so
    /// file-local PRIVATE names keep their source spelling.
    Parsed,
    /// After `scope_privates`, before the TESTING blocks are lowered away —
    /// what `mfb build -ast` dumps.
    Scoped,
}

/// The inputs [`front_end`] reads.
pub(crate) struct FrontEndRequest<'a> {
    pub(crate) location: &'a Path,
    pub(crate) manifest: &'a HashMap<String, JsonValue>,
    pub(crate) project_name: &'a str,
    /// Whether `IMPORT app`/`IMPORT canvas` are legal (plan-62-A §3.3).
    pub(crate) app_mode: bool,
    /// The `--debug` switch the builtin package sources are augmented for.
    pub(crate) debug: bool,
    pub(crate) mode: crate::testing::CompileMode,
    pub(crate) snapshot: AstSnapshot,
    pub(crate) reporter: &'a Reporter,
}

/// A project that passed the front end.
pub(crate) struct FrontEnd {
    /// After `scope_privates` and the TESTING lowering.
    pub(crate) ast: ast::AstProject,
    /// The copy [`FrontEndRequest::snapshot`] asked for.
    pub(crate) snapshot: Option<ast::AstProject>,
    pub(crate) concrete_hir: crate::hir::HirProject,
    pub(crate) entry: Option<ir::EntryPoint>,
    /// The canonical project directory (the coverage sidecars' home).
    pub(crate) project_abs: PathBuf,
    /// The `TCASE` descriptions in driver order (`mfb test` only; empty for a build).
    pub(crate) test_cases: Vec<String>,
}

/// Runs the front end over a validated manifest whose source dependencies are
/// already built. Every diagnostic is rendered; `Err` when any stage failed or
/// any rendered diagnostic is an error.
pub(crate) fn front_end(request: &FrontEndRequest) -> Result<FrontEnd, ()> {
    let FrontEndRequest {
        location,
        manifest,
        project_name,
        app_mode,
        debug,
        mode,
        snapshot,
        reporter,
    } = *request;
    let parse_start = std::time::Instant::now();
    // The `-vv` span tree mirrors the `-v` phase lines at the top level, then
    // keeps going: every `reporter.phase(name, …)` below has a `trace::span`
    // with the same name wrapped around it, so a reader can descend from a slow
    // `phase` line straight into the sub-steps that account for it. The spans
    // are inert unless `-vv` armed the tracer (`crate::trace`).
    let parse_span = crate::trace::span("parse");
    let mut ast = {
        let _span = crate::trace::span("parse_project");
        ast::parse_project(project_name, location, manifest)?
    };
    let parsed = (snapshot == AstSnapshot::Parsed).then(|| ast.clone());
    // plan-62-A §3.3 / plan-98-B: the `app::` and `canvas::` packages are importable
    // ONLY in `--app` builds. `is_builtin_import` makes `IMPORT app` legal at the
    // name gate (so the resolver does not reject it as an unknown package); the CLI
    // is the sole place that sees the full `app_mode` decision (the additive `-app`
    // flag over the manifest `"mode":"app"`), so the app-mode requirement is
    // enforced here, before any lowering — the same shape as the
    // `target_supports_app_mode` reject in `build_project`. A console build that
    // imports either is a compile error: `app` controls a window's presentation
    // surface and `canvas` draws on one, and a console binary has neither.
    if !app_mode {
        let app_only = ast.files.iter().find_map(|file| {
            file.imports
                .iter()
                .map(|import| import.package_name())
                .find(|name| *name == "app" || *name == "canvas")
        });
        if let Some(package) = app_only {
            err_println!(
                "error: the `{package}` package requires app mode (build with -app or set \"mode\": \"app\" in project.json)"
            );
            return Err(());
        }
    }
    // plan-18: the assertion builtins are valid only inside a TCASE body; reject
    // any that appear elsewhere before lowering the TESTING blocks away.
    if crate::testing::validate_expect_placement(&ast) {
        return Err(());
    }
    // plan-24-C: rename file-local PRIVATE top-level declarations to unique
    // `#<hash>$name` internal names (and rewrite their in-file references) BEFORE
    // resolving, so same-named privates in different files never collide and every
    // later stage sees globally-unique names. Runs before the TESTING lowering so
    // case bodies (which may reference privates) are rewritten consistently.
    // Returns shadow warnings (rendered with the other diagnostics below) and a
    // should-never-fire hash-collision.
    let scope_diagnostics = {
        let _span = crate::trace::span("scope_privates");
        crate::ast::scope_privates::scope_privates(&mut ast, location)
    };
    // The `-ast` dump shows the parsed TESTING syntax (post-rename), so snapshot
    // after `scope_privates` but before the blocks are lowered away — only when
    // the dump is actually requested.
    let snapshot = match snapshot {
        AstSnapshot::None => None,
        AstSnapshot::Parsed => parsed,
        AstSnapshot::Scoped => Some(ast.clone()),
    };
    // Lower every TESTING block: `mfb build` drops them (byte-identical to a
    // program without them); `mfb test` desugars them into a runnable driver and
    // (with --coverage) instruments the user statements. The absolute project dir
    // fixes where the instrumented binary writes its coverage sidecars.
    let project_abs = std::fs::canonicalize(location).unwrap_or_else(|_| location.to_path_buf());
    let test_lowering = {
        let _span = crate::trace::span("lower_testing_blocks");
        crate::testing::lower_testing_blocks(&mut ast, mode, &project_abs)
    };
    if mode.coverage() {
        let covmap = project_abs.join(crate::testing::COVMAP_FILE);
        if let Err(err) = crate::testing::coverage::write_covmap(&covmap, &test_lowering.cov_slots)
        {
            err_println!("warning: failed to write coverage map: {err}");
        }
    }
    drop(parse_span);
    reporter.phase("parse", parse_start.elapsed());
    crate::trace::count("source files", ast.files.len() as u64);
    let resolve_start = std::time::Instant::now();
    let resolve_span = crate::trace::span("resolve");
    {
        let _span = crate::trace::span("resolve_project");
        resolver::resolve_project(location, manifest, &ast)?;
    }
    // Inject the builtin package sources BEFORE monomorphization so the
    // monomorphizer sees them (in particular so a builtin's native overload set is
    // mangled to private symbols like a user overload, not collided at codegen).
    let augmented = {
        let _span = crate::trace::span("augment_project");
        resolver::augment_project(&ast, debug)?
    };
    // plan-102-D3: elaborate ABOVE monomorph, then monomorphize the generic HIR
    // into concrete HIR, which `ir::lower_augmented_project` consumes directly.
    let generic_hir = {
        let _span = crate::trace::span("elaborate");
        crate::hir::elaborate(&augmented)
    };
    crate::trace::count("HIR functions (generic)", hir_function_count(&generic_hir));
    // A refused call is rendered by monomorphization itself. One refused over an
    // argument only the checks below can judge leaves the partial project, and
    // those checks still run over it so the error behind the refusal is reported
    // too; `mono_failed` fails the build at the end (bug-1544, bug-1769).
    let (mut concrete_hir, mono_failed) = {
        let _span = crate::trace::span("monomorphize");
        match monomorph::monomorphize_project_checked(location, &generic_hir) {
            monomorph::MonomorphOutcome::Concrete(project) => (project, false),
            monomorph::MonomorphOutcome::Refused => return Err(()),
            monomorph::MonomorphOutcome::RefusedOverUncheckedArgument(project) => (project, true),
        }
    };
    // bug-377: the imported packages' resources and types. Read here
    // because bug-976 needs them before anything consumes the concrete HIR.
    let imported_resources = imported_resource_closers(location, manifest);
    let imported_types = imported_type_defs(location, manifest);
    // bug-976: a parameter is a resource because its type is one. `elaborate`
    // derived the flag from what the sources declare; derive it again on the
    // concrete HIR, so an instantiated generic parameter is answered from its
    // concrete type and an imported package's resource counts as one.
    {
        let types = crate::hir::resource_params::ResourceTypes::from_project(&concrete_hir)
            .with_imported(&imported_resources, &imported_types);
        crate::hir::resource_params::derive_resource_params(&mut concrete_hir, &types);
    }
    let concrete_hir = concrete_hir;
    // The pair of counters straddling monomorphization is the one that explains
    // a slow *back* end: everything below here is per-function work, so a 10x
    // jump across this line means codegen was handed 10x the input, which is a
    // different problem from codegen being slow per function.
    crate::trace::count(
        "HIR functions (concrete)",
        hir_function_count(&concrete_hir),
    );
    // plan-106-D: every pass from here down consumes `&concrete_hir` directly.
    // This is where the compile path used to turn around — `deelaborate` rendered
    // the concrete HIR back to an AST for `resolve_augmented`, entry validation
    // and the former source checker, and that render was the last backward edge in the
    // compiler (and the last thing depending on `parse`↔`name` byte-exactness).
    //
    // Skip DOC validation on the post-monomorph pass: monomorphization renames
    // overloaded/generic declarations, so their doc headers would falsely appear
    // unresolved. The original-AST pass above already validated them. The AST is
    // already augmented, so resolve without re-injecting the package sources.
    // A refused call (`mono_failed`) is still in the HIR as written, so this
    // resolver would call a refused template "not a top-level function" — a
    // cascade of the refusal it already rendered (bug-1544, bug-1769). The
    // checks below still run: they own the errors the refusal hides.
    if !mono_failed {
        let _span = crate::trace::span("resolve_augmented");
        resolver::resolve_augmented(location, manifest, &concrete_hir, false)?;
    }
    drop(resolve_span);
    reporter.phase("resolve", resolve_start.elapsed());
    let verify_start = std::time::Instant::now();
    let verify_span = crate::trace::span("verify");
    // In test mode the synthesized driver is the entry point (it replaces the
    // manifest `main`), so bypass entry validation and point at the driver.
    let entry = match &test_lowering.entry {
        Some(name) => Some(ir::EntryPoint {
            name: name.clone(),
            returns: crate::types::ParameterType::Integer,
            accepts_args: false,
        }),
        None => validate_entry_point(location, manifest, &concrete_hir)?,
    };
    // The semantic rules are split across two passes that both run to
    // completion (neither short-circuits the other) so a program with errors of
    // both kinds reports all of them (plan-107):
    //   - `ir::shape` walks the concrete HIR for the rules whose evidence
    //     lowering ERASES — named arguments, EXIT flavors, inline-trap
    //     boundaries, literal spellings, the TESTING assertions, native CONST
    //     pins and FREE signatures — each with a justification line naming
    //     the erased fact; its stream renders first;
    //   - `ir::verify` runs on the source-lowered IR and is the sole rejecter
    //     for every other rule — the same implementation that guards decoded
    //     package IR, so source and package are checked once.
    // Lowering is total (plan-20-D), so it is safe to run even when the shape
    // pass found errors.
    //
    // External signatures only where verify also holds every type the signature
    // returns (bug-377, bug-1701). An inferred binding takes its type from the
    // initializer, so `LET music = libsnd::openSound(...)` lowers to a bind of
    // unknown type when the imported signature is missing, and the `RES` ownership
    // axis — which keys on the bound type — can never fire; `LET t =
    // shapes::mkTagged(...)` likewise leaves every field read off `t` unchecked.
    //
    // Handing over *every* imported signature was the wrong cure while verify
    // lacked the definitions: it told verify an imported name's type without also
    // giving it that type's definition, and a half-informed checker is worse than
    // an uninformed one. `LET result = thread::waitFor(t)` then resolved to the
    // imported union `ReturnChoice` whose variants were still absent, so
    // `check_match_exhaustive` read it as an *open* type and demanded a `CASE ELSE`
    // from an exhaustive match (`rt-behavior/threads/thread-return-union`). Same
    // trap bug-258 documents a few hundred lines into `verify`: only a POSITIVELY
    // known type may reject.
    //
    // So the map holds the functions whose return type names only types verify is
    // handed the definition of: the imported records, unions and enums
    // (`imported_types`, seeded into verify's tables) and the imported resources
    // (`imported_resources`, the `RESOURCE_TABLE` rows below), or no user type at
    // all. Signature and definition arrive together, and no other inference shifts.
    //
    // Both passes collect (rather than print) so their diagnostics can be
    // merged and rendered in a single line-ordered pass, in the stream order
    // the goldens record (plan-20-Z).
    // bug-377: the source IR names an imported resource's type but carries no
    // record that it *is* a resource, so verify's resource rules need the
    // imported packages' `RESOURCE_TABLE` rows handed to them explicitly.
    let imported_resource_types: std::collections::HashSet<&str> = imported_resources
        .iter()
        .map(|resource| resource.type_name.as_str())
        .collect();
    let all_external_signatures = external_package_function_types(location, manifest);
    // plan-105-A: the signature arrives TYPED, so the return type is a field —
    // not the tail after the last ` AS ` of a string the driver formatted itself.
    // A stateful resource return (`SoundFile STATE FileInfo`) carries its STATE
    // clause inside the nominal leaf; plan-111-G strips it structurally, so the
    // driver no longer reaches into codegen's `&str` name helpers at all. Both
    // sets are NAME sets, so the base renders for that lookup only.
    let imported_type_names: std::collections::HashSet<&str> = imported_types
        .iter()
        .map(|imported| imported.name.as_str())
        .collect();
    let return_is_defined_for_verify = |signature: &ir::ExternalSignature| {
        let undefined = std::cell::Cell::new(false);
        signature
            .returns
            .without_state()
            .map_nominals(&|name: &str| {
                if !imported_type_names.contains(name) && !imported_resource_types.contains(name) {
                    undefined.set(true);
                }
                None
            });
        !undefined.get()
    };
    let source_external_signatures: HashMap<String, ir::ExternalSignature> =
        all_external_signatures
            .iter()
            .filter(|(_, signature)| return_is_defined_for_verify(signature))
            .map(|(name, signature)| (name.clone(), signature.clone()))
            .collect();
    // bug-551: the imported packages' exported `EXPORT LET`/`EXPORT MUT`, typed.
    // The shape pass, lowering and verify each need them for the same reason
    // they need `imported_types` — the source-path project tables hold only the
    // importer's own declarations.
    let imported_globals = imported_global_defs(location, manifest);
    // plan-107-E: the pre-lowering shape pass — the source rules whose evidence
    // lowering erases — runs over the same HIR, with the same signature and
    // type inputs, that lowering is about to consume. Its stream comes first.
    let imported_resource_type_names: Vec<String> = imported_resource_types
        .iter()
        .map(|name| name.to_string())
        .collect();
    let shape_diagnostics = {
        let _span = crate::trace::span("shape");
        ir::shape::collect_diagnostics(
            location,
            &concrete_hir,
            &imported_types,
            &imported_globals,
            &all_external_signatures,
            &imported_resource_type_names,
        )
    };
    let source_ir = {
        let _span = crate::trace::span("lower to IR");
        ir::lower_augmented_project(
            &concrete_hir,
            entry.clone(),
            &source_external_signatures,
            &imported_types,
            &imported_globals,
        )
    };
    crate::trace::count("IR functions", source_ir.functions.len() as u64);
    // plan-107-C: the LINK declarations' source spans, so verify's native-ABI
    // rules report at the slot/parameter/field lines the former source checker did.
    let link_spans = ir::link_spans(&concrete_hir);
    let verify_diagnostics = {
        let _span = crate::trace::span("verify rules");
        ir::verify_source_diagnostics(
            &source_ir,
            location,
            &imported_resources,
            &imported_types,
            &imported_globals,
            &link_spans,
        )
    };
    let mut diagnostics = shape_diagnostics;
    diagnostics.extend(verify_diagnostics);
    // EXPORT is only valid in a package project (it is the `.mfp` export flag);
    // in an executable a top-level EXPORT is an error. Checked here because the
    // manifest `kind` is known at the build boundary (see
    // `ir::shape::export_in_executable_diagnostics`).
    let is_package = crate::manifest::project_kind(manifest) == "package";
    diagnostics.extend(ir::shape::export_in_executable_diagnostics(
        is_package, location, &ast,
    ));
    // bug-624 B: a package's EXPORT surface may not name a type it does not
    // export — the `.mfp` type table would not carry it, and every importer
    // would reject the package.
    diagnostics.extend(ir::shape::export_names_non_exported_type_diagnostics(
        is_package, &source_ir, location,
    ));
    diagnostics.extend(scope_diagnostics);
    drop(verify_span);
    reporter.phase("verify", verify_start.elapsed());
    let had_error = diagnostics.iter().any(|d| crate::rules::is_error(&d.rule));
    crate::rules::render_pending(diagnostics);
    if had_error || mono_failed {
        return Err(());
    }
    Ok(FrontEnd {
        ast,
        snapshot,
        concrete_hir,
        entry,
        project_abs,
        test_cases: test_lowering.case_descriptions,
    })
}
