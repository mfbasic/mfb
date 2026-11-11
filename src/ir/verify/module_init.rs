//! bug-1155: a module-level initializer must not start a thread.
//!
//! Every worker runs its own fresh copy of the module-level initializers
//! (`mfb spec threading`), so an initializer that starts a thread starts one
//! more in each worker it starts: a chain, bounded only by the thread limit or
//! by teardown. Anything that must happen once per program run belongs in a
//! function, and the rule refuses the initializer whose evaluation can reach a
//! thread start.
//!
//! "Can reach" is a fixpoint over the project's call graph. A function starts a
//! thread when its body calls `thread::start`, calls a project function that
//! starts one, or hands a project function or lambda that starts one to a call
//! (the callee may invoke it). A function value that is only stored is not run
//! by being stored, and the entry `thread::start` is given runs on the new
//! thread, not here, so neither is an edge. A call through a parameter or a
//! local names no project function, so it is not mistaken for one that shares
//! its name. An imported function's body is not in the source-path IR; the
//! merged project the native back end verifies (`verify_semantics`) holds every
//! body, so a start reached through a package is refused there.

use std::collections::HashSet;

use crate::ir::{IrFunction, IrOp, IrValue};

use super::trap_init::for_each_value_in_ops;

/// The one builtin that creates a thread: `thread::start`, keyed by its
/// `(package, member)` canonical target. Every other `thread` member talks to,
/// waits for or cancels a thread that already exists.
fn creates_thread(target: &str) -> bool {
    target == "thread.start" && crate::codegen::builtins::thread::is_thread_call(target)
}

/// What evaluating some code can run: whether it starts a thread itself, and
/// the project functions it calls or hands to a call.
#[derive(Default)]
struct Reach {
    starts: bool,
    calls: Vec<String>,
}

impl Reach {
    /// Note one value node. `shadowed` is the code's own parameters and locals:
    /// a call through one of them is an indirect call, not a call to a project
    /// function of that name.
    fn note(&mut self, value: &IrValue, declared: &HashSet<&str>, shadowed: &HashSet<&str>) {
        let (target, args) = match value {
            IrValue::Call { target, args, .. } | IrValue::CallResult { target, args, .. } => {
                (target, args)
            }
            _ => return,
        };
        let creates = creates_thread(target);
        if creates {
            self.starts = true;
        } else if declared.contains(target.as_str()) && !shadowed.contains(target.as_str()) {
            self.calls.push(target.clone());
        }
        // The entry handed to `thread::start` runs on the new thread.
        let handed = args.iter().skip(usize::from(creates));
        for arg in handed {
            if let IrValue::FunctionRef { name, .. } | IrValue::Closure { name, .. } = arg {
                if declared.contains(name.as_str()) {
                    self.calls.push(name.clone());
                }
            }
        }
    }
}

/// The names a function binds: its parameters and every local, loop variable
/// and `TRAP` error name in its body.
fn bound_names(function: &IrFunction) -> HashSet<&str> {
    fn walk<'a>(ops: &'a [IrOp], names: &mut HashSet<&'a str>) {
        for op in ops {
            match op {
                IrOp::Bind { name, .. } => {
                    names.insert(name);
                }
                IrOp::For { name, body, .. }
                | IrOp::ForEach { name, body, .. }
                | IrOp::Trap { name, body, .. } => {
                    names.insert(name);
                    walk(body, names);
                }
                IrOp::If {
                    then_body,
                    else_body,
                    ..
                } => {
                    walk(then_body, names);
                    walk(else_body, names);
                }
                IrOp::Match { cases, .. } => {
                    for case in cases {
                        walk(&case.body, names);
                    }
                }
                IrOp::While { body, .. } | IrOp::DoUntil { body, .. } => walk(body, names),
                _ => {}
            }
        }
    }
    let mut names: HashSet<&str> = function.params.iter().map(|p| p.name.as_str()).collect();
    walk(&function.body, &mut names);
    names
}

/// The project functions whose evaluation can start a thread, solved to a
/// fixpoint over the call graph.
pub(super) struct ThreadStarters {
    declared: HashSet<String>,
    starters: HashSet<String>,
}

impl ThreadStarters {
    pub(super) fn solve(functions: &[IrFunction]) -> Self {
        let declared: HashSet<String> = functions.iter().map(|f| f.name.clone()).collect();
        let declared_refs: HashSet<&str> = declared.iter().map(String::as_str).collect();
        let reaches: Vec<(&str, Reach)> = functions
            .iter()
            .map(|function| {
                let shadowed = bound_names(function);
                let mut reach = Reach::default();
                for_each_value_in_ops(&function.body, &mut |value| {
                    reach.note(value, &declared_refs, &shadowed)
                });
                (function.name.as_str(), reach)
            })
            .collect();
        let mut starters: HashSet<String> = reaches
            .iter()
            .filter(|(_, reach)| reach.starts)
            .map(|(name, _)| name.to_string())
            .collect();
        loop {
            let before = starters.len();
            for (name, reach) in &reaches {
                if !starters.contains(*name) && reach.calls.iter().any(|c| starters.contains(c)) {
                    starters.insert(name.to_string());
                }
            }
            if starters.len() == before {
                break;
            }
        }
        Self { declared, starters }
    }

    /// Whether evaluating a module-level initializer can start a thread: `None`
    /// when it cannot; `Some(None)` when it calls `thread::start` itself;
    /// `Some(Some(f))` when it reaches one through the project function `f`.
    pub(super) fn initializer_starts(&self, value: &IrValue) -> Option<Option<String>> {
        let declared: HashSet<&str> = self.declared.iter().map(String::as_str).collect();
        let mut reach = Reach::default();
        crate::ir::value::visit_value(value, &mut |node| {
            reach.note(node, &declared, &HashSet::new())
        });
        if reach.starts {
            return Some(None);
        }
        reach
            .calls
            .into_iter()
            .find(|callee| self.starters.contains(callee))
            .map(|callee| Some(source_spelling(&callee)))
    }
}

/// A callee as its author spells it: on the merged project a package function
/// is `<identity>.<package>.<name>` (the 16-hex-digit identity segment
/// `merge_packages` prefixes), which reads as `package::name`.
fn source_spelling(name: &str) -> String {
    let unprefixed = match name.split_once('.') {
        Some((identity, rest))
            if identity.len() == 16 && identity.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            rest
        }
        _ => name,
    };
    unprefixed.replace('.', "::")
}
