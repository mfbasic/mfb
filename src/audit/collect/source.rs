use super::*;

mod walk;
use walk::*;

pub(super) fn collect_source(
    ast: &ast::AstProject,
) -> (
    Vec<FlowFunction>,
    Vec<PermissionEntry>,
    Vec<ResourceEntry>,
    Vec<RelaxedTrustEntry>,
) {
    let fallible = fallible_functions(ast);
    let aliases = link_aliases(ast);
    let enums = declared_enums(ast);

    let mut flow = Vec::new();
    let mut permissions = Vec::new();
    let mut resources = Vec::new();
    let mut relaxed_trust = Vec::new();

    for file in &ast.files {
        // Skip compiler-injected package source (bug-279). `parse_project`
        // appends the `.mfb` implementing an imported source package (json,
        // regex, collections) to `ast.files` because compilation needs it, but
        // reporting it attributes `#collections_*` functions to a sentinel path
        // like `builtins/collections.mfb` that does not exist in the project —
        // presenting compiler internals as the user's own attack surface.
        //
        // Only the *reporting* loops filter. `fallible_functions`,
        // `link_aliases` and `link_fallible_calls` below deliberately still scan
        // every file: they are lookup tables, and dropping internal entries would
        // strip the fallibility and alias labels off the user's own calls into
        // those packages.
        if file.internal {
            continue;
        }
        for item in &file.items {
            let Item::Function(function) = item else {
                continue;
            };

            let has_trap = function.trap.is_some();
            // bug-679: this function's enum tables, so the per-call-site rows agree
            // with the per-declaration verdict above. A `toInteger(<enum>)` row listed
            // under a function the fixpoint just called total would contradict it.
            let bindings = function_bindings(function, &enums);

            let mut calls = Vec::new();
            {
                // `under_function_trap`: whether the function-level `TRAP` handler
                // covers the call, which it does for the function body and never for
                // its own body (bug-1512). `listed`: whether the call is a call site
                // OF THIS function; a parameter default's calls are not (the call
                // that omits the argument runs them, bug-1512) but their capability
                // and trust disclosures still are this function's.
                let mut record = |callee: &str,
                                  line: usize,
                                  in_trap: bool,
                                  arguments: &[CallArg],
                                  under_function_trap: bool,
                                  listed: bool| {
                    // Where this call's error actually goes (bug-280). The label
                    // used to be chosen from the *function's* trap alone, so a
                    // call fully recovered by an inline `TRAP … RECOVER` was
                    // reported as `return` — auto-propagates to the caller — which
                    // is the opposite of what happens.
                    let propagation = if in_trap || under_function_trap {
                        "trap"
                    } else {
                        "return"
                    };
                    let capability = builtin_capability(callee, &aliases);
                    if let Some(capability) = capability {
                        permissions.push(PermissionEntry {
                            capability: capability.to_string(),
                            package: package_of(callee).to_string(),
                            function: callee.to_string(),
                            path: file.path.clone(),
                            line,
                            kind: if capability == "native" {
                                "native".to_string()
                            } else {
                                "standard".to_string()
                            },
                        });
                    }
                    if relaxes_certificate_trust(callee, arguments) {
                        relaxed_trust.push(RelaxedTrustEntry {
                            function: callee.to_string(),
                            path: file.path.clone(),
                            line,
                        });
                    }
                    if listed
                        && is_fallible_call(callee, &fallible.callees, arguments, &enums, &bindings)
                    {
                        calls.push(CallSite {
                            callee: callee.to_string(),
                            line,
                            propagation: propagation.to_string(),
                            capability: capability.map(str::to_string),
                        });
                    }
                };
                for param in &function.params {
                    walk_param_default(param, &mut |callee, line, in_trap, arguments| {
                        record(callee, line, in_trap, arguments, false, false)
                    });
                }
                walk_statements(
                    &function.body,
                    false,
                    &mut |callee, line, in_trap, arguments| {
                        record(callee, line, in_trap, arguments, has_trap, true)
                    },
                );
                if let Some(trap) = &function.trap {
                    walk_statements(
                        &trap.body,
                        false,
                        &mut |callee, line, in_trap, arguments| {
                            record(callee, line, in_trap, arguments, false, true)
                        },
                    );
                }
            }

            collect_resources(&function.name, &file.path, &function.body, &mut resources);
            if let Some(trap) = &function.trap {
                collect_resources(&function.name, &file.path, &trap.body, &mut resources);
            }

            calls.sort_by(|a, b| a.line.cmp(&b.line).then(a.callee.cmp(&b.callee)));

            let trap_info = function.trap.as_ref().map(|trap| TrapInfo {
                name: trap.name.clone(),
                line: trap.line,
                classification: classify_trap(&trap.body),
            });

            flow.push(FlowFunction {
                function: function.name.clone(),
                path: file.path.clone(),
                line: function.line,
                fallible: fallible
                    .declarations
                    .contains(&(file.path.clone(), function.line)),
                trap: trap_info,
                calls,
            });
        }
    }

    flow.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then(a.line.cmp(&b.line))
            .then(a.function.cmp(&b.function))
    });
    permissions.sort_by(|a, b| {
        a.capability
            .cmp(&b.capability)
            .then(a.path.cmp(&b.path))
            .then(a.line.cmp(&b.line))
            .then(a.function.cmp(&b.function))
    });
    permissions.dedup_by(|a, b| {
        a.capability == b.capability
            && a.path == b.path
            && a.line == b.line
            && a.function == b.function
    });
    resources.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then(a.line.cmp(&b.line))
            .then(a.name.cmp(&b.name))
    });

    (flow, permissions, resources, relaxed_trust)
}

/// The callee of a resource-acquiring value: a bare call, or the call wrapped in an
/// inline `TRAP` (`LET h = fs::open(p) TRAP(e) … END TRAP`). Matching only the bare
/// `Expression::Call` under-reported the Resources section (bug-211).
fn acquisition_callee(value: &Expression) -> Option<&str> {
    match value {
        Expression::Call { callee, .. } => Some(callee),
        Expression::Trapped { expression, .. } => acquisition_callee(expression),
        _ => None,
    }
}

/// Which user functions let errors escape to their callers.
///
/// Overloads share a name, so a verdict must be kept per *declaration*. A call
/// site carries no types before monomorphization, though, so it cannot be
/// resolved to one overload: `callees.fallible` therefore unions the verdicts of
/// every overload of a name, and a call to any of them counts as fallible. That
/// over-approximates a caller of a pure overload whose sibling is fallible, and
/// never under-reports.
struct Fallibility {
    callees: Callees,
    /// Declarations that are themselves fallible, keyed by `(path, line)`.
    declarations: HashSet<(String, usize)>,
}

/// What the census knows about the functions a call can name.
#[derive(Default)]
struct Callees {
    /// Names with at least one fallible overload; the call-site test.
    fallible: HashSet<String>,
    /// Every callee whose declaration the project holds: its functions, by name,
    /// and every `LINK` function, as `<alias>.<name>`. A call to a name outside
    /// this set (and not a built-in) has no body to inspect (bug-1742).
    declared: HashSet<String>,
    /// Each overload's parameter names in order, by function name: the call-site
    /// test for which parameters a call leaves to their defaults.
    signatures: HashMap<String, Vec<Vec<String>>>,
    /// `(function, parameter)` pairs whose default expression can fail. A default
    /// runs at each call that omits the argument, so it is the OMITTING call that
    /// is fallible, not the declaring function (bug-1512).
    failing_defaults: HashSet<(String, String)>,
}

impl Callees {
    /// Whether a call to `callee` with `arguments` leaves a parameter to a default
    /// that can fail, on any overload of the name (the over-approximation
    /// [`Fallibility`] describes).
    fn omits_failing_default(&self, callee: &str, arguments: &[CallArg]) -> bool {
        let Some(overloads) = self.signatures.get(callee) else {
            return false;
        };
        let positional = arguments
            .iter()
            .filter(|argument| matches!(argument, CallArg::Positional(_)))
            .count();
        let supplied = |index: usize, name: &str| {
            index < positional
                || arguments.iter().any(|argument| {
                    matches!(argument, CallArg::Named { name: given, .. } if given == name)
                })
        };
        overloads.iter().any(|params| {
            params.iter().enumerate().any(|(index, name)| {
                self.failing_defaults
                    .contains(&(callee.to_string(), name.clone()))
                    && !supplied(index, name)
            })
        })
    }
}

/// The block whose escapes decide a function's fallibility: errors raised in the
/// body are routed to the trap when one exists, so only what escapes the trap
/// handler reaches the caller.
fn relevant_block(function: &Function) -> &[Statement] {
    match &function.trap {
        Some(trap) => &trap.body,
        None => &function.body,
    }
}

/// The names of every `ENUM` declared anywhere in the project (bug-679).
///
/// Keyed on the declaration's KIND, never on "is a declared type": a record or a
/// union that answered here would make `toInteger` of one look total, deleting the
/// report of a call that really can fail. Every file is scanned, including the
/// injected package sources, for the same reason `fallible_functions` does — this
/// is a lookup table, and a missing entry silently costs a verdict.
fn declared_enums(ast: &ast::AstProject) -> HashSet<String> {
    let mut enums = HashSet::new();
    for file in &ast.files {
        for item in &file.items {
            if let Item::Type(decl) = item {
                if decl.kind == ast::TypeDeclKind::Enum {
                    enums.insert(decl.name.clone());
                }
            }
        }
    }
    enums
}

/// The names bound in one function, and which of them provably hold an enum value.
#[derive(Default)]
struct Bindings {
    /// Every name the function binds (parameters, `LET`/`MUT`, loop variables,
    /// lambda parameters), whatever it holds. A call named by one of these is a
    /// call through a function value, not to the project function of that name
    /// (bug-1742).
    names: HashSet<String>,
    /// The bindings that provably hold an enum value (bug-679): enum-typed
    /// parameters, plus every `LET`/`MUT` with an explicit enum annotation.
    ///
    /// Fails closed on shadowing. A name bound ANYWHERE in the function to
    /// something that is not an annotated enum is removed from the set, because
    /// this walk has no block scoping and would otherwise let a `LET n AS String`
    /// in one branch be read as the enum parameter of the same name in another —
    /// turning a real `toInteger(<String>)` into an unreported failure. Losing the
    /// verdict for a shadowed name only costs an over-report, which is the side this
    /// census already takes.
    enums: HashSet<String>,
}

fn function_bindings(function: &Function, enums: &HashSet<String>) -> Bindings {
    let mut held = HashSet::new();
    let mut shadowed = HashSet::new();
    for param in &function.params {
        match param.type_name.as_deref() {
            Some(type_name) if enums.contains(type_name) => {
                held.insert(param.name.clone());
            }
            _ => {
                shadowed.insert(param.name.clone());
            }
        }
    }
    collect_enum_lets(&function.body, enums, &mut held, &mut shadowed);
    if let Some(trap) = &function.trap {
        collect_enum_lets(&trap.body, enums, &mut held, &mut shadowed);
    }
    let names = held.union(&shadowed).cloned().collect();
    held.retain(|name| !shadowed.contains(name));
    Bindings { names, enums: held }
}

/// Whether `expression` provably evaluates to an enum value (bug-679).
///
/// Two shapes answer yes and nothing else does: a binding this function declared
/// with an enum type, and an enum member path `Color.Blue` (including the
/// qualified `pkg::Enum.Member`, which parses to the same `MemberAccess` over a
/// dotted name). Everything else — a call result, a field read, an element of a
/// list — needs the type oracle an AST walk does not have, and answers `false`,
/// which is this census's existing over-reporting side.
fn expression_is_enum_valued(
    expression: &Expression,
    enums: &HashSet<String>,
    bindings: &Bindings,
) -> bool {
    match expression {
        Expression::Identifier(name, _) => bindings.enums.contains(name),
        Expression::MemberAccess { target, .. } => match target.as_ref() {
            Expression::Identifier(type_name, _) => enums.contains(type_name),
            _ => false,
        },
        _ => false,
    }
}

/// Computes which user functions let errors escape to callers, per declaration.
fn fallible_functions(ast: &ast::AstProject) -> Fallibility {
    // Every declaration, in source order — a name-keyed map would drop all but
    // one overload, analyzing a single body and broadcasting its verdict.
    let mut functions: Vec<(&str, &Function)> = Vec::new();
    for file in &ast.files {
        for item in &file.items {
            if let Item::Function(function) = item {
                functions.push((file.path.as_str(), function));
            }
        }
    }

    // Seed with the `LINK` functions carrying a `SUCCESS_ON` gate: a call to one
    // raises a trappable native error, so a user function whose only error source
    // is such a call is fallible. The fixpoint below then propagates that to its
    // callers (bug-211).
    let mut callees = Callees {
        fallible: link_fallible_calls(ast),
        ..Callees::default()
    };
    callees.declared = link_functions(ast);
    for (_, function) in &functions {
        callees.declared.insert(function.name.clone());
        callees
            .signatures
            .entry(function.name.clone())
            .or_default()
            .push(function.params.iter().map(|p| p.name.clone()).collect());
    }
    // bug-679: the enum tables. Computed once per declaration rather than per
    // fixpoint pass — the declarations do not change as the verdicts converge.
    let enums = declared_enums(ast);
    let bindings: Vec<Bindings> = functions
        .iter()
        .map(|(_, function)| function_bindings(function, &enums))
        .collect();
    let no_locals = Bindings::default();
    loop {
        let mut changed = false;
        for (index, (_, function)) in functions.iter().enumerate() {
            if !callees.fallible.contains(&function.name)
                && block_escapes(relevant_block(function), &callees, &enums, &bindings[index])
            {
                callees.fallible.insert(function.name.clone());
                changed = true;
            }
            // A parameter's default can call a fallible function too (bug-1512).
            for param in &function.params {
                let key = (function.name.clone(), param.name.clone());
                if param.default.is_none() || callees.failing_defaults.contains(&key) {
                    continue;
                }
                let mut fails = false;
                walk_param_default(param, &mut |callee, _, in_trap, arguments| {
                    fails |= !in_trap
                        && is_fallible_call(callee, &callees, arguments, &enums, &no_locals);
                });
                if fails {
                    callees.failing_defaults.insert(key);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }

    // The sets have converged, so a final pass decides each declaration on its own
    // body — including the overloads the loop above skipped once their name was
    // already marked by a sibling.
    let declarations = functions
        .iter()
        .enumerate()
        .filter(|(index, (_, function))| {
            block_escapes(
                relevant_block(function),
                &callees,
                &enums,
                &bindings[*index],
            )
        })
        .map(|(_, (path, function))| ((*path).to_string(), function.line))
        .collect();

    Fallibility {
        callees,
        declarations,
    }
}

/// Returns true if the block can let an error escape: a `FAIL`, a `PROPAGATE`,
/// or a call to a fallible builtin or fallible user function. `callees` carries the
/// name-union set, so a call resolves conservatively across overloads.
///
/// `enums` names the project's declared `ENUM`s, and `bindings` the names bound
/// in *this* function, those that provably hold an enum among them, so `toInteger(<enum>)` — the one
/// conversion overload that cannot fail (bug-679) — is not counted.
fn block_escapes(
    body: &[Statement],
    callees: &Callees,
    enums: &HashSet<String>,
    bindings: &Bindings,
) -> bool {
    let mut escapes = false;
    // A call whose error an inline `TRAP … RECOVER` fully handles does not escape
    // the function, so it must not make the function fallible (bug-280).
    // Previously every fallible call counted regardless, so a fully-recovered
    // call marked its function — and transitively every caller — fallible.
    let mut check = |callee: &str, _line: usize, in_trap: bool, arguments: &[CallArg]| {
        if !in_trap && is_fallible_call(callee, callees, arguments, enums, bindings) {
            escapes = true;
        }
    };
    if Exits::of(body).fails_or_propagates() {
        return true;
    }
    walk_statements(body, false, &mut check);
    escapes
}

fn classify_trap(body: &[Statement]) -> String {
    Exits::of(body).classification().to_string()
}

fn package_of(callee: &str) -> &str {
    callee.split('.').next().unwrap_or(callee)
}

/// bug-477: does this `tls::connect` call relax certificate trust?
///
/// `mfb audit` exists so a reviewer can see a program's security-relevant
/// behaviour without reading it, and `allowSelfSigned := TRUE` is exactly that
/// kind of behaviour — it is the one argument in the language that reduces
/// transport trust. Reported per call site.
///
/// Only a *literal* `TRUE` is reported. A value computed at runtime cannot be
/// resolved here, and guessing would either under-report (silent, the bad
/// direction) or invent findings; a reviewer chasing a relaxed connection is
/// better served by an honest "these are the call sites that hard-code it".
/// Both overloads are covered because the argument is matched by NAME, which is
/// how it binds in each (the two forms do not share a positional layout).
fn relaxes_certificate_trust(callee: &str, arguments: &[CallArg]) -> bool {
    if package_of(callee) != "tls" || !callee.ends_with(".connect") {
        return false;
    }
    arguments.iter().any(|argument| match argument {
        CallArg::Named { name, value, .. } => {
            name == "allowSelfSigned" && matches!(value, Expression::Boolean(true))
        }
        // The 5th positional of the host/port form, 4th of the `Address` form.
        CallArg::Positional(_) => false,
    })
}

/// The host capability a call discloses, or `None` for a pure call.
///
/// Packages whose every operation touches the same host surface map by package;
/// `os`, `math`, and `datetime` mix pure and host-touching builtins, so those map
/// by the specific builtin. A call through a `LINK` alias discloses `native`.
fn builtin_capability(callee: &str, link_aliases: &HashSet<String>) -> Option<&'static str> {
    let package = package_of(callee);
    if link_aliases.contains(package) {
        return Some("native");
    }
    match package {
        "fs" => Some("filesystem"),
        // `term` drives the same host surface as `io` — it was simply never
        // added, so a term-only TUI disclosed nothing at all (bug-278).
        "io" | "term" => Some("terminal"),
        "thread" => Some("threads"),
        // Capture is separated from playback deliberately (bug-278): reading the
        // microphone is a materially different disclosure from making noise, and
        // collapsing both into one capability would hide it.
        "audio" => match callee {
            "audio.openInput" | "audio.openInputDevice" | "audio.read" | "audio.readTimeout" => {
                Some("microphone")
            }
            _ => Some("audio"),
        },
        // Networking also flows through `tls::*` and `http::*` (audit runs on the
        // pre-monomorph AST, before the http→net source rewrite, so these must be
        // listed directly or a TLS/HTTP-only program discloses no network use —
        // bug-96).
        // plan-110-B/C split net's transport into `tcp` and `udp`; both are as
        // much network use as `net` ever was, and omitting them would let a
        // tcp-only program disclose no network capability at all.
        "net" | "tcp" | "udp" | "tls" | "http" => Some("network"),
        // Secure-randomness surface: the entropy-drawing crypto builtins (the
        // rest of `crypto` is pure computation over caller-supplied bytes).
        "crypto" => match callee {
            "crypto.randomBytes" | "crypto.randomInt" | "crypto.uuid4" | "crypto.uuid7"
            | "crypto.ulid" | "crypto.generate" => Some("randomness"),
            _ => None,
        },
        "os" => match callee {
            "os.getEnv" | "os.getEnvOr" | "os.hasEnv" | "os.setEnv" | "os.unsetEnv"
            | "os.environ" => Some("environment"),
            // plan-157-B: the per-user app directories are read from `HOME` /
            // `XDG_*` (and the account record) on POSIX.
            "os.appDataPath" | "os.appCachePath" | "os.userHomePath" => Some("environment"),
            // plan-157-C: on Linux the Documents folder comes from reading
            // `~/.config/user-dirs.dirs`, a file the program never named.
            "os.userDocumentsPath" => Some("filesystem"),
            // `os.appResourcePath` reads `/proc/self/exe` exactly as
            // `os.executablePath` does; it was added later and never mapped
            // (bug-278).
            "os.args" | "os.pid" | "os.name" | "os.arch" | "os.hostName" | "os.userName"
            | "os.cpuCount" | "os.executablePath" | "os.appResourcePath" => Some("process"),
            _ => None,
        },
        "math" => match callee {
            "math.rand" | "math.seed" => Some("randomness"),
            _ => None,
        },
        // Only the builtins that read the host clock or timezone; the rest of
        // `datetime` is arithmetic over values the caller supplies.
        "datetime" => match callee {
            "datetime.now"
            | "datetime.nowNanos"
            | "datetime.monotonic"
            | "datetime.monotonicNanos"
            | "datetime.localOffset"
            | "datetime.local"
            | "datetime.toLocal" => Some("clock"),
            _ => None,
        },
        _ => None,
    }
}

/// The `LINK` aliases a project declares. A call qualified by one of these is a
/// native call, whatever the alias happens to be named.
fn link_aliases(ast: &ast::AstProject) -> HashSet<String> {
    let mut aliases = HashSet::new();
    for file in &ast.files {
        for item in &file.items {
            if let Item::Link(link) = item {
                aliases.insert(link.alias.clone());
            }
        }
    }
    aliases
}

/// `<alias>.<func>` for every `LINK` function carrying a `SUCCESS_ON` gate. Such a
/// call raises a trappable error when the gate fails, so a user function whose only
/// error source is one of these is fallible — previously it was reported pure and
/// its call omitted from the Control-flow section (bug-211).
fn link_fallible_calls(ast: &ast::AstProject) -> HashSet<String> {
    let mut names = HashSet::new();
    for file in &ast.files {
        for item in &file.items {
            if let Item::Link(link) = item {
                for function in &link.functions {
                    if function.success_on.is_some() {
                        names.insert(format!("{}.{}", link.alias, function.name));
                    }
                }
            }
        }
    }
    names
}

/// `<alias>.<func>` for every `LINK` function: a call to one is a call to a
/// function the project declares (gated or not).
fn link_functions(ast: &ast::AstProject) -> HashSet<String> {
    let mut names = HashSet::new();
    for file in &ast.files {
        for item in &file.items {
            if let Item::Link(link) = item {
                for function in &link.functions {
                    names.insert(format!("{}.{}", link.alias, function.name));
                }
            }
        }
    }
    names
}

fn is_fallible_call(
    callee: &str,
    callees: &Callees,
    arguments: &[CallArg],
    enums: &HashSet<String>,
    bindings: &Bindings,
) -> bool {
    // bug-1742: a call named by a binding of this function is a call through a
    // function value, whatever a built-in or project function of that name is.
    if bindings.names.contains(callee) {
        return true;
    }
    // bug-679: `toInteger(<enum>)` is the ordinal the enum value already holds — a
    // register move that declares no error (plan-140-B) — so it is total, exactly
    // as `toString(<enum>)` is. It is the ONE `toInteger` overload that cannot fail;
    // every other one (bad parse, overflow) declares its errors and is answered by
    // the registry below, and an argument this cannot prove to be an enum falls
    // through to it. This is the mirror of the inline-`TRAP` census's rule, kept
    // here because `mfb audit` answers over the AST (see `ir::fallible`'s module
    // doc on why the two are deliberately separate).
    if callee == crate::codegen::builtins::general::TO_INTEGER && arguments.len() == 1 {
        let (CallArg::Positional(value) | CallArg::Named { value, .. }) = &arguments[0];
        if expression_is_enum_valued(value, enums, bindings) {
            return false;
        }
    }
    // A built-in is fallible exactly when it declares an error — the fact the
    // inline-`TRAP` census reads (spec 8 rule 11), so the two cannot disagree
    // (bug-811). Every member's declaration is checked against what it raises:
    // native lowerings by `declared_errors_all.rs`, `Body::Mfb` and `Body::Rewrite`
    // bodies by `mfb_body_declared_errors/` (bug-814), the `general` members by
    // `general_declared_errors.rs`. That is what retired the hand-written package
    // and member lists that used to follow here.
    if let Some(declares) = builtin_declares_error(callee) {
        return declares;
    }
    // bug-1742: a callee that is neither a built-in nor a function whose
    // declaration the project holds is a function the audit has no body for: a
    // function value, or an imported package's function (the audit does not
    // reconstruct imported bodies and the interface carries no error information).
    // It can raise, and the analysis never under-reports, so it is fallible.
    callees.fallible.contains(callee)
        || callees.omits_failing_default(callee, arguments)
        || !callees.declared.contains(callee)
}

/// Whether `callee` is a built-in the inline-`TRAP` fallibility census
/// (`builtins::inline_builtin_is_infallible`) answers for: a bare `general` name
/// (`toString`, `len`, `toInteger`, ...) or an inline-lowered member
/// (`collections::get`, `strings::upper`, `bits::sl`, ...).
// Test-only: `is_fallible_call` answers every built-in from the registry, so only
// `census_builtins_are_fallible_exactly_when_they_declare_an_error` still needs
// the census domain, to pin audit and the census to the same verdict on it.
#[cfg(test)]
fn in_inline_census(callee: &str) -> bool {
    crate::codegen::builtins::general::is_general_call(callee)
        || crate::codegen::builtins::native_builtin_target(callee).is_some()
}

/// Whether the built-in `callee` (`toString`, `collections.append`, ...) declares
/// any error on any overload, or `None` when `callee` names no built-in.
fn builtin_declares_error(callee: &str) -> Option<bool> {
    let registry = crate::codegen::registry::registry();
    let function = match registry.resolve_func(callee) {
        Some(resolved) => resolved.function,
        None if !callee.contains('.') => registry
            .packages()
            .iter()
            .find(|package| package.import_name() == "general")?
            .function(callee)?,
        None => return None,
    };
    Some(
        function
            .implementations
            .iter()
            .any(|implementation| !implementation.errors.is_empty()),
    )
}

/// The `(resource type, close op)` a producing call yields, or `None` for a call
/// that produces no resource.
///
/// plan-110 gave `tcp`, `udp` and `tls` resources with the same bare names
/// (`Socket`, `Listener`), so the transport rows spell the type qualified the way
/// `fs.File` always has -- a bare `Socket` in an audit report would no longer say
/// which package's handle it is.
fn resource_producer(callee: &str) -> Option<(&'static str, &'static str)> {
    match callee {
        "fs.open" | "fs.openFile" | "fs.openFileNoFollow" | "fs.createTempFile" => {
            Some(("fs.File", "fs.close"))
        }
        "thread.start" => Some(("Thread", "thread.waitFor")),
        // plan-110-B/C moved every transport producer out of `net`: the stream
        // half to `tcp` and the datagram half to `udp`. Each package closes with
        // its own op, so the rows are per-package rather than one shared net row.
        "tcp.connect" | "tcp.accept" => Some(("tcp.Socket", "tcp.close")),
        "tcp.listen" => Some(("tcp.Listener", "tcp.close")),
        // bug-96: the tls/http/udp resource producers were missing, so those
        // handles never appeared in the Resources section or the
        // close-may-fail findings.
        "udp.bind" => Some(("udp.Socket", "udp.close")),
        "tls.connect" | "tls.accept" => Some(("tls.Socket", "tls.close")),
        "tls.listen" | "http.serverSSL" => Some(("tls.Listener", "tls.close")),
        // bug-278: three more producers that were never added, so their handles
        // got no Resources row and no AUDIT-RESOURCE-CLOSE-MAY-FAIL finding.
        // `fs.openWithin` returns a `File` (added by bug-259); `http.server`
        // returns a plain `tcp::Listener` — only its TLS sibling above was
        // mapped; and the audio streams are closed by type-specific ops
        // (`audio.closeInput` / `audio.closeOutput`, per `resource_close_function`),
        // not the generic `audio.close`.
        "fs.openWithin" => Some(("fs.File", "fs.close")),
        "http.server" => Some(("tcp.Listener", "tcp.close")),
        "audio.openInput" | "audio.openInputDevice" => Some(("AudioInput", "audio.closeInput")),
        "audio.openOutput" | "audio.openOutputDevice" => Some(("AudioOutput", "audio.closeOutput")),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
