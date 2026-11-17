//! What a module-level initializer can reach, and the two rules that ask it.
//!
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
//! its name; but it may run any function value the body holds (a lambda bound to
//! a local, a function in a list), so a body that makes such a call reaches every
//! project function or lambda it holds (bug-1764). An imported function's body is
//! not in the source-path IR; the merged project the native back end verifies (`verify_semantics`) holds every
//! body, so a start reached through a package is refused there.
//!
//! bug-1560: a module-level initializer may read only the top-level bindings
//! initialized before it. The same reach answers it: the globals an initializer
//! can read are the ones it names and the ones every function it can run (by the
//! edges above) reads, solved to the same fixpoint. The order they are judged
//! against is the caller's ([`super::init_order`]).

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::ir::{IrFunction, IrOp, IrValue};

use super::trap_init::for_each_value_in_ops;

/// The one builtin that creates a thread: `thread::start`, keyed by its
/// `(package, member)` canonical target. Every other `thread` member talks to,
/// waits for or cancels a thread that already exists.
fn creates_thread(target: &str) -> bool {
    target == "thread.start" && crate::codegen::builtins::thread::is_thread_call(target)
}

/// What evaluating some code can run: whether it starts a thread itself, the
/// project functions it calls or hands to a call, and the globals it reads.
#[derive(Default)]
struct Reach {
    starts: bool,
    calls: Vec<String>,
    globals: BTreeSet<String>,
    /// Every project function or lambda this code holds as a value, anywhere (bound,
    /// listed, returned), except the entries it hands to `thread::start`.
    held: Vec<String>,
    /// The entries this code hands to `thread::start`; they run on the new thread.
    entries: Vec<String>,
    /// Whether this code calls through one of its own parameters or locals: it may then
    /// run any function value it holds.
    indirect: bool,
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
            IrValue::Global(name) => {
                self.globals.insert(name.clone());
                return;
            }
            IrValue::FunctionRef { name, .. } | IrValue::Closure { name, .. } => {
                if declared.contains(name.as_str()) {
                    self.held.push(name.clone());
                }
                return;
            }
            _ => return,
        };
        let creates = creates_thread(target);
        if creates {
            self.starts = true;
            // The entry handed to `thread::start` runs on the new thread.
            if let Some(IrValue::FunctionRef { name, .. } | IrValue::Closure { name, .. }) =
                args.first()
            {
                self.entries.push(name.clone());
            }
        } else if shadowed.contains(target.as_str()) {
            self.indirect = true;
        } else if declared.contains(target.as_str()) {
            self.calls.push(target.clone());
        }
        let handed = args.iter().skip(usize::from(creates));
        for arg in handed {
            if let IrValue::FunctionRef { name, .. } | IrValue::Closure { name, .. } = arg {
                if declared.contains(name.as_str()) {
                    self.calls.push(name.clone());
                }
            }
        }
    }

    /// Close the reach once every value has been noted: a body that calls through a
    /// parameter or a local may run any function value it holds, so each is an edge. A
    /// value only stored (no such call) is not run by being stored, and an entry given to
    /// `thread::start` is never an edge.
    fn settle(&mut self) {
        if !self.indirect {
            return;
        }
        let mut entries = std::mem::take(&mut self.entries);
        for name in std::mem::take(&mut self.held) {
            match entries.iter().position(|entry| *entry == name) {
                Some(at) => {
                    entries.swap_remove(at);
                }
                None => self.calls.push(name),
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

/// What evaluating each project function can reach, solved to a fixpoint over
/// the call graph: whether it can start a thread, and every global it can read.
pub(super) struct InitializerReach {
    declared: HashSet<String>,
    starters: HashSet<String>,
    reads: HashMap<String, BTreeSet<String>>,
}

impl InitializerReach {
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
                reach.settle();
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
        let mut reads: HashMap<String, BTreeSet<String>> = reaches
            .iter()
            .map(|(name, reach)| (name.to_string(), reach.globals.clone()))
            .collect();
        loop {
            let mut changed = false;
            for (name, reach) in &reaches {
                let reached: BTreeSet<String> = reach
                    .calls
                    .iter()
                    .filter_map(|callee| reads.get(callee))
                    .flatten()
                    .cloned()
                    .collect();
                let own = reads.entry(name.to_string()).or_default();
                for global in reached {
                    changed |= own.insert(global);
                }
            }
            if !changed {
                break;
            }
        }
        Self {
            declared,
            starters,
            reads,
        }
    }

    /// Whether evaluating a module-level initializer can start a thread: `None`
    /// when it cannot; `Some(None)` when it calls `thread::start` itself;
    /// `Some(Some(f))` when it reaches one through the project function `f`.
    pub(super) fn initializer_starts(&self, value: &IrValue) -> Option<Option<String>> {
        let reach = self.reach_of(value);
        if reach.starts {
            return Some(None);
        }
        reach
            .calls
            .into_iter()
            .find(|callee| self.starters.contains(callee))
            .map(|callee| Some(source_spelling(&callee)))
    }

    /// The globals evaluating a module-level initializer can read, each with how:
    /// `None` when the initializer names it, `Some(f)` when it is reached through
    /// the project function `f` the initializer runs (the first such, in call
    /// order). A global both named and reached is named.
    pub(super) fn initializer_reads(&self, value: &IrValue) -> Vec<(String, Option<String>)> {
        let reach = self.reach_of(value);
        let mut reads: Vec<(String, Option<String>)> = reach
            .globals
            .iter()
            .map(|global| (global.clone(), None))
            .collect();
        for callee in &reach.calls {
            for global in self.reads.get(callee).into_iter().flatten() {
                if !reads.iter().any(|(seen, _)| seen == global) {
                    reads.push((global.clone(), Some(source_spelling(callee))));
                }
            }
        }
        reads
    }

    /// What evaluating `value` itself reaches: a module-level initializer binds
    /// no local, so nothing in it is shadowed.
    fn reach_of(&self, value: &IrValue) -> Reach {
        let declared: HashSet<&str> = self.declared.iter().map(String::as_str).collect();
        let mut reach = Reach::default();
        crate::ir::value::visit_value(value, &mut |node| {
            reach.note(node, &declared, &HashSet::new())
        });
        reach.settle();
        reach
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
