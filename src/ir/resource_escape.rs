//! Resource escape analysis (15_resource-management.md §15.6).
//!
//! A resource is owned by a *scope*. By default that is the scope where the
//! resource is produced. When a pointer to a `RES` binding is added to a
//! collection (a `List` element or `Map` value), ownership **floats up** to the
//! outermost scope that references the resource — the declaring scope of the
//! outermost collection it reaches — and, when such a collection is `RETURN`ed,
//! out to the caller.
//!
//! This module computes, per `RES` binding name in a function, where its close
//! obligation lives:
//!
//! * [`ResOwner::Local`] — owned at its own producing scope (the existing
//!   per-scope static cleanup is already correct).
//! * [`ResOwner::Float`] — ownership floats up to the named collection binding's
//!   scope; the obligation is drained from that scope's runtime owned-list (and
//!   transferred to the caller when that collection is `RETURN`ed).
//!
//! The analysis is purely syntactic over the HIR and depends only on which local
//! names are `RES` bindings, so the type checker and IR lowering compute the
//! same answer independently.
//!
//! **Soundness (re-founded by plan-59-E).** This used to rest on
//! `TYPE_RESOURCE_INVALIDATE_NOT_OWNER`: a non-owning resource pointer could not
//! escape a callee, so a resource only ever entered a collection inside the
//! function that owned it. That rule is retired — a resource is now owned by the
//! outermost scope that touches it, and any holder of the pointer may close,
//! `RETURN`, or transfer it. The syntactic scan is therefore no longer a complete
//! account of where a resource can go.
//!
//! What carries the guarantee instead is a layered argument, and the layers
//! matter individually:
//!
//! 1. **Ownership hand-off is still decided statically where it is syntactically
//!    visible.** `emit_return_exit` deactivates the cleanup for a returned `RES`
//!    binding, resource union, or `List OF RES` (`deactivate_resource_cleanup` /
//!    `deactivate_owned_list`), so the common case emits no close at all in the
//!    escaping scope.
//! 2. **Runtime pointer identity backstops the cases (1) cannot see**
//!    (plan-59-D): at scope exit a cleanup whose record pointer equals the value
//!    escaping the scope skips both close and reclaim.
//! 3. **A second close is a defined no-op, not corruption** (plan-59-B): every
//!    resource record carries a closed/moved flag at offset 16, and both the
//!    built-in helpers and every native `LINK` thunk test it before acting.
//!
//! So this pass no longer needs to prove that a resource cannot escape; it needs
//! only to compute where ownership *floats*, with (2) and (3) ensuring that a
//! resource which escapes by a route the scan does not model is still closed
//! exactly once rather than twice or never.

use crate::hir::{HirCallArg, HirConstructorArg, HirExpression, HirFunction, HirStatement};
use std::collections::{HashMap, HashSet};

/// Where a `RES` binding's close obligation is discharged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResOwner {
    /// Closed at the binding's own producing scope (no float).
    Local,
    /// Ownership floats up to the scope of this collection binding; the
    /// obligation is drained from that scope's runtime owned-list. When that
    /// collection is `RETURN`ed (`List OF RES File`), the `RETURN` transfers the
    /// owned-list to the caller's scope instead of draining it (§15.6).
    Float(String),
    /// The resource flows into a collection that is `RETURN`ed, but the float
    /// cannot be honored: the collection is declared *after* the resource (or in
    /// an inner scope), so its runtime owned-list does not exist yet when the
    /// resource is produced.
    ///
    /// bug-291: this case previously collapsed to [`ResOwner::Local`], which is a
    /// silent miscompile -- the resource was closed at function exit while the
    /// returned collection still carried it, and the caller's adopted owned-list
    /// then closed it a second time. Modelling it separately lets `ir::verify`
    /// reject it with a diagnostic naming both bindings instead. Lowering never
    /// sees it, because verification rejects the program first.
    FloatBlocked(String),
}

/// Per-function resource ownership decisions, keyed by `RES` binding name.
#[derive(Clone, Debug, Default)]
pub struct FunctionEscape {
    owners: HashMap<String, ResOwner>,
}

impl FunctionEscape {
    /// The owner of a `RES` binding; [`ResOwner::Local`] when it does not float.
    #[cfg(test)]
    pub fn owner(&self, res_name: &str) -> ResOwner {
        self.owners
            .get(res_name)
            .cloned()
            .unwrap_or(ResOwner::Local)
    }

    /// Whether the binding's ownership has floated away from its own scope (into
    /// an outer collection, or out via return). Such a binding becomes
    /// non-owning: it may not close, `RETURN`, or `thread::transfer`.
    #[cfg(test)]
    pub fn floats(&self, res_name: &str) -> bool {
        !matches!(self.owner(res_name), ResOwner::Local)
    }

    /// The full map of `RES` binding name to owner decision. Bindings absent
    /// from the map are [`ResOwner::Local`].
    pub fn owners(&self) -> &HashMap<String, ResOwner> {
        &self.owners
    }
}

/// The destination a collection value flows into.
enum Target {
    Var(String),
    Returned,
}

/// One "a collection value carrying resource pointers flows into `target`" fact.
struct Routing {
    target: Target,
    /// `RES`-binding names inserted directly as elements at this site.
    res_elems: Vec<String>,
    /// Collection bindings whose contents also flow into `target` (copy /
    /// `append(C, …)` / nesting).
    src_collections: Vec<String>,
}

struct Analyzer {
    res_names: HashSet<String>,
    /// bug-643: the `RES` bindings initialized from a borrowed pointer
    /// ([`initializer_is_borrowed`]). They stay `RES` names — every ownership rule
    /// still applies to them — but always resolve `Local`: they hold no close
    /// obligation to float.
    borrowed: HashSet<String>,
    /// Declaration depth (block nesting) of every binding, by name. A local's
    /// depth is its block nesting, from 0; a module-level binding assigned in this
    /// function is at [`MODULE_DEPTH`] (bug-806).
    decl_depth: HashMap<String, isize>,
    /// bug-806: the module-level bindings (globals) this function can assign. An
    /// assignment to one is a routing edge into the outermost scope there is.
    module_globals: HashSet<String>,
    /// Declaration order index of every local binding, for deterministic ties.
    decl_order: HashMap<String, usize>,
    /// Declared type of each binding, when it carried one. Used only to tell a
    /// collection that can actually *own* resources (`List OF RES File`) from a
    /// bare one, so the bug-291 rejection does not pile onto a program already
    /// rejected for the missing `RES` marker.
    decl_type: HashMap<String, crate::types::ParameterType>,
    /// Record types that carry a `RES` field, so the bug-291 ordering gate can
    /// tell a container that can actually own a resource from one that cannot.
    /// See [`analyze_function_with`] for why a type name alone cannot answer it.
    res_field_records: HashSet<crate::types::ParameterType>,
    /// `RES` bindings that are PARAMETERS. The caller owns these; this function
    /// never produces them, so the bug-291 ordering rule does not apply — there
    /// is no production point for a container's owned-list to be missing at.
    res_params: HashSet<String>,
    /// bug-843: every parameter name, resource or not — a `LAMBDA` may capture
    /// any of them, and the capture is a routing edge whatever the type.
    params: HashSet<String>,
    res_depth: HashMap<String, usize>,
    routings: Vec<Routing>,
    next_order: usize,
    /// bug-1582: the temporaries `resource_hoist` synthesized (`$res_tmpN`), each
    /// declared at the statement it was lifted out of.
    hoisted: HashSet<String>,
    /// The hoisted temporaries walked but not yet given their statement's
    /// declaration order (they precede it in the block).
    pending_hoisted: Vec<String>,
}

/// Analyze a function body, returning per-`RES`-binding ownership decisions.
///
/// Equivalent to [`analyze_function_with`] with no record-type knowledge, i.e.
/// the collection rules only.
///
/// `#[cfg(test)]`: **production always has the type table** (`ir::lower` passes
/// `TypeIndex::res_field_record_types`), and a caller that silently dropped it
/// would lose the record half of the bug-291 ordering gate — the failure mode
/// being a double close with no diagnostic. Keeping this convenience entry point
/// out of non-test builds means that mistake cannot be made by accident; the
/// tests that predate records use it because for them the empty set is the
/// truth, not a shortcut.
#[cfg(test)]
pub fn analyze_function(function: &HirFunction) -> FunctionEscape {
    analyze_function_with(function, &HashSet::new(), &HashSet::new(), &HashSet::new())
}

/// [`analyze_function`], plus the set of record types that carry a `RES` field.
///
/// plan-114-C: the bug-291 ordering gate skips a returned container that cannot
/// actually own a resource, so that it does not pile a `FloatBlocked` rejection
/// onto a program already refused for a missing `RES` marker. For a collection
/// that test is structural — `is_res_marked_resource_collection` reads
/// `List OF RES T` straight off the type. For a **record** it is not:
/// `Named("Holder")` does not reveal whether `Holder` has a `RES` field, so
/// without this set the gate would fall through to `ResOwner::Local` and
/// silently reproduce the exact bug-291 miscompile (the callee closes the
/// handle, then the caller's adopted list closes it again).
///
/// Empty is the safe default: it means "no record can own a resource", which is
/// what the `#[cfg(test)]` callers and the pre-record world both assume.
///
/// bug-806: `module_globals` names the module-level bindings the function may
/// assign. A module-level binding outlives every scope of every function, so an
/// assignment to one is placed at [`MODULE_DEPTH`], outside every local scope: a
/// resource routed into a global floats to it exactly as it floats into an outer
/// collection, and codegen hands it to the module instance (`ResOwner::Float`
/// naming the global). Empty means "this function assigns no global".
///
/// bug-1582: `hoisted` names the resource temporaries `resource_hoist` synthesized
/// for this function. Each is declared at the statement it was lifted out of, not
/// before it, so a container that statement declares is never "declared after" it.
/// Empty means "nothing was hoisted".
pub fn analyze_function_with(
    function: &HirFunction,
    res_field_records: &HashSet<crate::types::ParameterType>,
    module_globals: &HashSet<String>,
    hoisted: &HashSet<String>,
) -> FunctionEscape {
    let mut analyzer = Analyzer {
        res_names: HashSet::new(),
        borrowed: HashSet::new(),
        decl_depth: HashMap::new(),
        module_globals: module_globals.clone(),
        decl_order: HashMap::new(),
        decl_type: HashMap::new(),
        res_field_records: res_field_records.clone(),
        res_params: HashSet::new(),
        params: function
            .params
            .iter()
            .map(|param| param.name.clone())
            .collect(),
        res_depth: HashMap::new(),
        routings: Vec::new(),
        next_order: 0,
        hoisted: hoisted.clone(),
        pending_hoisted: Vec::new(),
    };

    // Resource parameters are resources owned at function-entry depth. The flag is
    // derived from the parameter's type (bug-976, `hir::resource_params`).
    for param in &function.params {
        if param.resource {
            analyzer.declare(&param.name, 0);
            analyzer.res_names.insert(param.name.clone());
            analyzer.res_params.insert(param.name.clone());
            analyzer.res_depth.insert(param.name.clone(), 0);
        }
    }

    analyzer.walk(&function.body, 0);
    if let Some(trap) = &function.trap {
        analyzer.walk(&trap.body, 1);
    }

    analyzer.solve()
}

/// bug-806: the depth of a module-level binding — outside the function body
/// (depth 0) and so outside every scope a function can open. A global is the
/// outermost scope there is, and per instance it lives until instance teardown.
pub const MODULE_DEPTH: isize = -1;

impl Analyzer {
    fn declare(&mut self, name: &str, depth: usize) {
        self.declare_at(name, depth as isize);
    }

    fn declare_at(&mut self, name: &str, depth: isize) {
        self.decl_depth.entry(name.to_string()).or_insert(depth);
        self.decl_order.entry(name.to_string()).or_insert_with(|| {
            let order = self.next_order;
            self.next_order += 1;
            order
        });
    }

    fn walk(&mut self, body: &[HirStatement], depth: usize) {
        for statement in body {
            self.walk_statement(statement, depth);
        }
    }

    fn walk_statement(&mut self, statement: &HirStatement, depth: usize) {
        // bug-1582: the declaration position of this statement — the order its own
        // first new binding takes (see `place_hoisted_temporaries`).
        let position = self.next_order;
        match statement {
            HirStatement::Let {
                resource,
                name,
                type_,
                explicit_type,
                value,
                ..
            } => {
                if self.hoisted.contains(name) {
                    // bug-1582: a hoisted temporary is declared BY the statement it
                    // was lifted out of; its order is placed with that statement.
                    self.decl_depth
                        .entry(name.clone())
                        .or_insert(depth as isize);
                    self.pending_hoisted.push(name.clone());
                } else {
                    self.declare(name, depth);
                }
                // Mirror the AST rule: only an explicit `AS T` annotation records a
                // declared type (an inferred binding carried `None` there).
                if *explicit_type {
                    self.decl_type
                        .entry(name.clone())
                        .or_insert_with(|| type_.clone());
                } else if let Some(HirExpression::Constructor { type_, .. }) = value {
                    // plan-114-C: a record CONSTRUCTOR names its own type, so an
                    // inferred binding still has a knowable one. Recording it is
                    // load-bearing, not tidiness — the bug-291 ordering gate reads
                    // `decl_type` to decide whether a returned container can own a
                    // resource at all, and with no entry it answers "no" and
                    // degrades to `ResOwner::Local`.
                    //
                    // That degradation is the silent double close bug-291 exists to
                    // prevent. Measured before the fix:
                    //
                    //   FUNC makeHolder(p AS String) AS Holder
                    //     RES f AS fs::File = fs::openFile(p, "w")
                    //     LET h = Holder["made", f]     ' inferred -> no decl_type
                    //     RETURN h
                    //   END FUNC
                    //
                    // compiled, and the caller's first write raised
                    // `7-703-0004 Resource handle is already closed` — the callee
                    // closed the handle it had just handed over.
                    //
                    // A collection literal is deliberately NOT covered here: a
                    // `List`/`Map` literal does not name its element type, so there
                    // is nothing to record, and the explicit-annotation rule is
                    // what those bindings have always relied on.
                    self.decl_type
                        .entry(name.clone())
                        .or_insert_with(|| type_.clone());
                }
                // bug-643: a binding of a BORROWED pointer holds no close obligation,
                // so it has none to float. Routing it made the container's owned-list
                // close a handle another scope owns — the caller's own, when a
                // function copied `collections::get(files, i)` into a local list.
                if *resource {
                    self.res_names.insert(name.clone());
                    self.res_depth.insert(name.clone(), depth);
                    if value.as_ref().is_some_and(initializer_is_borrowed) {
                        self.borrowed.insert(name.clone());
                    }
                }
                if let Some(value) = value {
                    self.record_routing(Target::Var(name.clone()), value);
                }
            }
            HirStatement::Assign { name, value, .. } => {
                // bug-806: an assignment to a name this function never declared is
                // a store into a module-level binding (a local is always declared
                // by its `LET`/`MUT`/`RES` or is a parameter before it can be
                // assigned). It lives at `MODULE_DEPTH`, not at this statement's
                // depth — placing it here made the storing function's own scope
                // its owner, which closed (and reclaimed) the resource while the
                // global still pointed at it.
                if !self.decl_depth.contains_key(name) && self.module_globals.contains(name) {
                    self.declare_at(name, MODULE_DEPTH);
                } else {
                    self.declare(name, depth);
                }
                self.record_routing(Target::Var(name.clone()), value);
            }
            HirStatement::Return {
                value: Some(value), ..
            } => {
                self.record_routing(Target::Returned, value);
            }
            _ => {}
        }
        let is_hoisted = matches!(
            statement,
            HirStatement::Let { name, .. } if self.hoisted.contains(name)
        );
        if !is_hoisted {
            self.place_hoisted_temporaries(position);
        }
        // A handler nested in a hoisted temporary's own initializer is a block of
        // its own: its statements do not consume the temporaries still waiting for
        // their statement.
        let waiting = std::mem::take(&mut self.pending_hoisted);
        // bug-1515 / bug-1580: every nested block — an `IF` arm, a `MATCH` case, a
        // loop body, and the handler of each inline `TRAP` the statement carries —
        // is a scope one level in, so its `RES` bindings are declared and owned
        // there.
        for block in crate::hir::blocks::nested_blocks(statement) {
            self.walk(block, depth + 1);
        }
        self.pending_hoisted = waiting;
    }

    /// bug-1582: give the hoisted temporaries waiting for the statement just walked
    /// that statement's declaration position. `resource_hoist` declares each
    /// `$res_tmpN` immediately before the statement whose element it was, but it is
    /// produced by that statement's own evaluation, so for the ordering rules it is
    /// declared AT the statement: when the statement declares a binding (`LET hd =
    /// Holder[…, fs::open(…)]`), the temporary shares that binding's order; when it
    /// declares none (`pool = append(pool, fs::open(…))`), it takes a fresh order
    /// after every binding declared before the statement — the place it always had
    /// relative to every other name.
    fn place_hoisted_temporaries(&mut self, position: usize) {
        let declared_here = self.next_order > position;
        for name in std::mem::take(&mut self.pending_hoisted) {
            let order = if declared_here {
                position
            } else {
                let order = self.next_order;
                self.next_order += 1;
                order
            };
            self.decl_order.entry(name).or_insert(order);
        }
    }

    fn record_routing(&mut self, target: Target, expr: &HirExpression) {
        let mut res_elems = Vec::new();
        let mut src_collections = Vec::new();
        self.scan_collection_expr(expr, &mut res_elems, &mut src_collections);
        if res_elems.is_empty() && src_collections.is_empty() {
            return;
        }
        self.routings.push(Routing {
            target,
            res_elems,
            src_collections,
        });
    }

    /// Collect the resources directly inserted, and source collections merged,
    /// by a collection-valued expression.
    fn scan_collection_expr(
        &self,
        expr: &HirExpression,
        res_elems: &mut Vec<String>,
        src_collections: &mut Vec<String>,
    ) {
        match expr {
            HirExpression::Identifier(name, _) => {
                // A bare resource identifier in value position is not a
                // collection (e.g. `RETURN f`, `LET g = f`); it only escapes when
                // it appears as a collection *element* (see `scan_element`). A
                // non-resource identifier is a plain collection copy `V = C`.
                if !self.res_names.contains(name) {
                    src_collections.push(name.clone());
                }
            }
            HirExpression::ListLiteral(values) => {
                for value in values {
                    self.scan_element(value, res_elems, src_collections);
                }
            }
            HirExpression::MapLiteral { entries, .. } => {
                for (_, value) in entries {
                    self.scan_element(value, res_elems, src_collections);
                }
            }
            // plan-114-C: a record is a container in exactly the sense this scan
            // means — a value that holds handle pointers and whose binding has a
            // scope. `Holder[handle := f]` routes `f` into the constructed
            // record's binding just as `[f]` routes it into a list's, so a
            // constructor argument is an element position.
            HirExpression::Constructor { arguments, .. } => {
                for argument in arguments {
                    let value = match argument {
                        HirConstructorArg::Positional(value) => value,
                        HirConstructorArg::Named { value, .. } => value,
                    };
                    self.scan_element(value, res_elems, src_collections);
                }
            }
            // `WITH v { field := expr }` produces a NEW record carrying both the
            // updated value and everything `v` already held, so both flow into
            // the result — `target` exactly as insertion argument 0 does, and
            // each update as an element. Records have no field assignment, so
            // this is the only mutation-shaped edge there is (§4.2).
            HirExpression::WithUpdate { target, updates } => {
                self.scan_collection_expr(target, res_elems, src_collections);
                for update in updates {
                    self.scan_element(&update.value, res_elems, src_collections);
                }
            }
            HirExpression::Call {
                callee, arguments, ..
            } if is_insertion_builtin(callee) => {
                for (index, arg) in arguments.iter().enumerate() {
                    let value = call_arg_expr(arg);
                    if index == 0 {
                        // The collection being updated flows into the result.
                        self.scan_collection_expr(value, res_elems, src_collections);
                    } else {
                        self.scan_element(value, res_elems, src_collections);
                    }
                }
            }
            // bug-843: a closure is a container. Each value it captures is copied
            // into its environment, so the capture is an element position exactly
            // as `collections::append`'s item is: a captured `RES` binding is a
            // direct insertion, and a captured record, list or closure carries its
            // own reachable resources in (owner decision: capture = List append).
            HirExpression::Lambda {
                params,
                body,
                assign_target,
            } => {
                // Every local and parameter name in scope, answered from the tables themselves:
                // a set built per lambda made N lambdas in one function cost O(N * locals)
                // (bug-1789).
                struct Visible<'a>(&'a HashMap<String, isize>, &'a HashSet<String>);
                impl super::lower::NameSet for Visible<'_> {
                    fn contains_name(&self, name: &str) -> bool {
                        self.0.contains_key(name) || self.1.contains(name)
                    }

                    fn names(&self) -> Vec<String> {
                        self.0.keys().chain(self.1.iter()).cloned().collect()
                    }
                }
                let visible = Visible(&self.decl_depth, &self.params);
                for name in super::lower::lambda_captured_names(
                    params,
                    body,
                    assign_target.as_deref(),
                    &visible,
                ) {
                    let read = HirExpression::Identifier(name, Default::default());
                    self.scan_element(&read, res_elems, src_collections);
                }
            }
            // bug-933: a `collections` member that re-packages its arguments'
            // elements (`take`, `drop`, `flatten`, `merge`, `distinct`, `zip`, …)
            // hands every handle its collection arguments held on to its result, so
            // each of those arguments flows into the target just as an insertion's
            // argument 0 does. This arm was `_ => {}`, so in `xs = take(append(xs,
            // f), 10)` neither `f` nor `xs` routed into `xs`. `f` stayed `Local` to
            // the inner block, which closed it while `xs` still held it. Every
            // argument is an element position (`scan_element`) because
            // `flatten([xs, [f]])` nests the handle one level down. A member whose
            // result is no container of its arguments' values (`len`, `findIndex`,
            // and `get`, whose bare element only carries inside a container, see
            // `scan_element`) routes nothing here. That keeps a scalar or a borrowed
            // `RES` binding from becoming a float target.
            HirExpression::Call {
                callee, arguments, ..
            } if collections_carry(callee) == CollectionsCarry::Container => {
                for arg in arguments {
                    self.scan_element(call_arg_expr(arg), res_elems, src_collections);
                }
            }
            // bug-290: an inline `TRAP` wraps the expression it guards, and this
            // scan previously fell through to `_ => {}` for it -- so
            // `xs = insert(xs, 0, f) TRAP … END TRAP` routed no ownership at all,
            // `f` stayed `ResOwner::Local`, and it was closed at its own scope
            // while the collection still held it. Both arms of the trap produce
            // the same target, so both flow into it: the guarded expression on
            // success, and whatever the handler `RECOVER`s on failure.
            HirExpression::Trapped {
                expression,
                handler,
                ..
            } => {
                self.scan_collection_expr(expression, res_elems, src_collections);
                for statement in handler {
                    if let HirStatement::Recover {
                        value: Some(value), ..
                    } = statement
                    {
                        self.scan_collection_expr(value, res_elems, src_collections);
                    }
                }
            }
            _ => {}
        }
    }

    /// An element position: a `RES` identifier is a direct insertion; a nested
    /// collection expression contributes its own reachable resources.
    fn scan_element(
        &self,
        expr: &HirExpression,
        res_elems: &mut Vec<String>,
        src_collections: &mut Vec<String>,
    ) {
        if let HirExpression::Identifier(name, _) = expr {
            if self.res_names.contains(name) {
                res_elems.push(name.clone());
                return;
            }
        }
        // bug-933: an element read (`[collections::get(ys, 0)]`) puts one of
        // its arguments' values into this container, so that argument flows in.
        if let HirExpression::Call {
            callee, arguments, ..
        } = expr
        {
            if collections_carry(callee) == CollectionsCarry::Element {
                for arg in arguments {
                    self.scan_element(call_arg_expr(arg), res_elems, src_collections);
                }
                return;
            }
        }
        self.scan_collection_expr(expr, res_elems, src_collections);
    }

    fn solve(&self) -> FunctionEscape {
        // Collections that are `RETURN`ed: a resource flowing into one transfers
        // its scope-ownership to the caller (§15.6).
        let returned_collections: HashSet<String> = self
            .routings
            .iter()
            .filter(|routing| matches!(routing.target, Target::Returned))
            .flat_map(|routing| routing.src_collections.iter().cloned())
            .collect();
        // Propagate resource membership along collection-flow edges to a
        // fixpoint: `membership[c]` is the set of resources reachable from
        // collection binding `c`.
        let mut membership: HashMap<String, HashSet<String>> = HashMap::new();
        loop {
            let mut changed = false;
            for routing in &self.routings {
                // A `Target::Returned` routing contributes nothing to membership —
                // the caller-transfer decision below reads `returned_collections`,
                // computed once above — so only `Target::Var` edges propagate.
                let Target::Var(name) = &routing.target else {
                    continue;
                };
                let mut incoming: HashSet<String> = routing.res_elems.iter().cloned().collect();
                for source in &routing.src_collections {
                    if let Some(members) = membership.get(source) {
                        incoming.extend(members.iter().cloned());
                    }
                }
                let slot = membership.entry(name.clone()).or_default();
                for resource in incoming {
                    if slot.insert(resource) {
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }

        let mut owners = HashMap::new();
        for resource in &self.res_names {
            if self.borrowed.contains(resource) {
                owners.insert(resource.clone(), ResOwner::Local);
                continue;
            }
            // A resource that flows into a returned collection still floats to
            // that collection's scope (so it is closed on error exits); the
            // `RETURN` of the collection transfers its owned-list to the caller
            // (§15.6).
            let res_depth = *self.res_depth.get(resource).unwrap_or(&0) as isize;
            let res_order = *self.decl_order.get(resource).unwrap_or(&0);
            // 1) A returned collection declared before the resource forces a
            //    float to it — even at the same scope depth — so the resource's
            //    close obligation rides the collection's owned-list and transfers
            //    to the caller on `RETURN`, instead of closing here.
            let mut best: Option<(isize, usize, String)> = None;
            for collection in &returned_collections {
                let Some(members) = membership.get(collection) else {
                    continue;
                };
                if !members.contains(resource) {
                    continue;
                }
                let order = *self.decl_order.get(collection).unwrap_or(&usize::MAX);
                if order >= res_order {
                    // The collection must be live before the resource so the
                    // owned-list exists when the resource is produced.
                    continue;
                }
                let depth = *self.decl_depth.get(collection).unwrap_or(&0);
                let candidate = (depth, order, collection.clone());
                best = match best {
                    Some(current) if (current.0, current.1) <= (depth, order) => Some(current),
                    _ => Some(candidate),
                };
            }
            // bug-291: remember whether phase 1 had a *candidate* it had to skip
            // purely because of declaration order -- that is the unsupportable
            // case, and it must not silently degrade to `Local`.
            let mut blocked_by_order: Option<String> = None;
            // plan-114-C: a `RES` PARAMETER is never blocked by ordering. The
            // rule's hazard is that the container's owned-list does not exist yet
            // *when the resource is produced* — and a parameter is not produced in
            // this function at all. The caller owns it and closes it; returning a
            // container that carries it transfers nothing.
            //
            // Without this, `FUNC wrap(f AS fs::File) AS Holder` with
            // `LET h = Holder[…, f]; RETURN h` is rejected, and it is a correct
            // program: measured working (the caller writes through the returned
            // record after `wrap` returns, and the handle is still open).
            if best.is_none() && !self.res_params.contains(resource) {
                for collection in &returned_collections {
                    if !membership
                        .get(collection)
                        .is_some_and(|members| members.contains(resource))
                    {
                        continue;
                    }
                    // Only a container that can actually own a resource counts. A
                    // bare `List OF File` is already rejected for the missing
                    // marker, and telling its author to reorder declarations
                    // would be advice that does not fix their program.
                    //
                    // plan-114-C: a record qualifies the same way, but its type
                    // name does not reveal whether it has a `RES` field, so the
                    // record case is decided by the table threaded in through
                    // `analyze_function_with`. Without it the gate would fall
                    // through to `Local` and silently reproduce bug-291.
                    if !self.decl_type.get(collection).is_some_and(|type_| {
                        is_res_marked_resource_collection(type_)
                            || self.res_field_records.contains(type_)
                            // bug-843: a closure holds the references it captured,
                            // as a `List OF RES` holds its elements.
                            || matches!(type_, crate::types::ParameterType::Func(..))
                    }) {
                        continue;
                    }
                    // bug-1582: a container declared by the very statement that
                    // produces the resource (`LET hd = Holder[…, fs::open(…)]`, the
                    // producer a hoisted temporary) is no ordering hazard: nothing
                    // can be declared between the two. The resource stays `Local`
                    // and the `RETURN` releases it to the caller, exactly as
                    // `RETURN Holder[…, fs::open(…)]` does.
                    if self.decl_order.get(collection) == Some(&res_order) {
                        continue;
                    }
                    blocked_by_order = Some(collection.clone());
                    break;
                }
            }
            // 2) Otherwise, float to the outermost strictly-outer collection.
            if best.is_none() {
                for (collection, members) in &membership {
                    if !members.contains(resource) {
                        continue;
                    }
                    let Some(&depth) = self.decl_depth.get(collection) else {
                        continue;
                    };
                    if depth >= res_depth {
                        // Same-or-inner scope: ownership does not float.
                        continue;
                    }
                    // bug-806: a parameter's owner is in a caller's frame, which
                    // this analysis cannot name; storing it into a global raises it
                    // to the module instance at run time, at the store
                    // (`emit_module_float_stored_operands`).
                    if depth == MODULE_DEPTH && self.res_params.contains(resource) {
                        continue;
                    }
                    let order = *self.decl_order.get(collection).unwrap_or(&usize::MAX);
                    let candidate = (depth, order, collection.clone());
                    best = match best {
                        Some(current) if (current.0, current.1) <= (depth, order) => Some(current),
                        _ => Some(candidate),
                    };
                }
            }
            match best {
                Some((_, _, collection)) => {
                    owners.insert(resource.clone(), ResOwner::Float(collection));
                }
                // bug-291: phase 2 found no outer collection either. If phase 1 had
                // skipped a *returned* collection that genuinely holds this
                // resource, the program is the unsupportable ordering, not an
                // ordinary local: report it so verification can reject it.
                None => match blocked_by_order {
                    Some(collection) => {
                        owners.insert(resource.clone(), ResOwner::FloatBlocked(collection));
                    }
                    None => {
                        owners.insert(resource.clone(), ResOwner::Local);
                    }
                },
            }
        }

        FunctionEscape { owners }
    }
}

/// Does this declared type mark its element with the `RES` ownership axis, i.e.
/// can the collection actually take ownership of resources (§15.6)? Mirrors
/// `builder_codegen_primitives::is_res_marked_resource_collection`, which lives in
/// the target layer and is not reachable from here.
fn is_res_marked_resource_collection(type_: &crate::types::ParameterType) -> bool {
    use crate::types::ParameterType;
    match type_ {
        ParameterType::ListOf(element) => matches!(element.as_ref(), ParameterType::Res(_)),
        ParameterType::MapOf(_, value) => matches!(value.as_ref(), ParameterType::Res(_)),
        _ => false,
    }
}

/// bug-643: whether a `RES` binding's initializer is a pointer to a resource that
/// another binding already owns — a `collections::get`/`getOr` of a `RES` element,
/// a `tcp`/`udp`/`tls::poll` borrow, or a record's `RES` field — the same shapes
/// codegen binds as a non-owning alias (`value_aliases_live_resource`). Such a
/// binding closes nothing at its own scope, so it must not float either.
fn initializer_is_borrowed(value: &HirExpression) -> bool {
    match value {
        HirExpression::Call { callee, .. } => {
            crate::codegen::engine::builder::CodeBuilder::target_returns_borrowed_resource(callee)
        }
        HirExpression::MemberAccess { .. } => true,
        _ => false,
    }
}

/// Collection-update builtins whose first argument is the collection being
/// updated and whose remaining arguments may insert resource elements.
pub(super) fn is_insertion_builtin(callee: &str) -> bool {
    // The collection ops moved to `collections::` arrive qualified
    // (`collections.append`, ...); map back to the bare op so a freed bare name
    // in user code is never treated as a collection insertion
    // (plan-01-functions.md §5).
    // The bare native member name for a `collections.<member>` call (the collections
    // guard excludes the shared `strings.{find,mid,replace}` overloads that
    // `native_builtin_target` also matches).
    let member = callee
        .starts_with("collections.")
        .then(|| crate::codegen::builtins::native_builtin_target(callee))
        .flatten();
    matches!(
        member,
        Some("append" | "prepend" | "insert" | "set" | "mid" | "removeAt" | "filter" | "reduce")
    )
}

/// What a `collections` member's result can carry of the values its arguments
/// held (bug-933).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CollectionsCarry {
    /// Nothing an argument held: a scalar (`len`, `findIndex`, `contains`), or not a
    /// `collections` member at all.
    Nothing,
    /// A container of the arguments' values (`take`'s `List OF T`, `flatten`,
    /// `merge`, `values`, `zip`'s `List OF Pair OF (A, B)`).
    Container,
    /// One of the arguments' values itself (`get`'s `T`).
    Element,
}

/// Classify `callee` by its registry signature, so a new member needs no list
/// update. An implementation carries when its return type mentions a type variable
/// one of its parameters also mentions. That can be a collection's element (`take`),
/// a bare element (`repeat`'s `value AS T`), or a callback's return (`transform`'s
/// `FUNC(T) AS U`, whose callback may hand an argument's handle straight back). A
/// bare-variable return is an [`Element`](CollectionsCarry::Element). It is no
/// container, so a binding of it (`RES g = collections::get(xs, 0)`, a borrow) is
/// never a float target. It carries the handle only where it is itself put into
/// a container (`[collections::get(ys, 0)]`, [`Analyzer::scan_element`]).
pub(super) fn collections_carry(callee: &str) -> CollectionsCarry {
    use crate::codegen::cleanup::owned::builder_owned_cleanup::{
        collections_call_member, type_variables,
    };
    use crate::types::ParameterType;
    // A native member arrives as `collections.take`; a source-generic one is
    // already instantiated by the time this analysis runs
    // (`#collections_take$RES$fs$File`).
    let Some(member) = collections_call_member(callee) else {
        return CollectionsCarry::Nothing;
    };
    let Some(function) = crate::codegen::registry::registry()
        .resolve_package("collections")
        .and_then(|package| package.function(member))
    else {
        return CollectionsCarry::Nothing;
    };
    let mut carry = CollectionsCarry::Nothing;
    for implementation in &function.implementations {
        let return_type = match &implementation.return_type {
            ParameterType::Arg(index) => implementation
                .params
                .get(*index)
                .map_or(&implementation.return_type, |parameter| &parameter.ty),
            other => other,
        };
        let mut returned = Vec::new();
        type_variables(return_type, &mut returned);
        let carries = implementation.params.iter().any(|parameter| {
            let mut held = Vec::new();
            type_variables(&parameter.ty, &mut held);
            held.iter().any(|var| returned.contains(var))
        });
        if !carries {
            continue;
        }
        if !matches!(return_type, ParameterType::Var(_)) {
            return CollectionsCarry::Container;
        }
        carry = CollectionsCarry::Element;
    }
    carry
}

fn call_arg_expr(arg: &HirCallArg) -> &HirExpression {
    match arg {
        HirCallArg::Positional(expr) => expr,
        HirCallArg::Named { value, .. } => value,
    }
}

/// [`call_arg_expr`], mutably — for `resource_hoist`, which rewrites the element.
pub(super) fn call_arg_expr_mut(arg: &mut HirCallArg) -> &mut HirExpression {
    match arg {
        HirCallArg::Positional(expr) => expr,
        HirCallArg::Named { value, .. } => value,
    }
}

#[cfg(test)]
mod tests;
