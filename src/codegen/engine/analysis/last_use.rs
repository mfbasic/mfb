//! plan-134-C: the owning stores that read a place for the LAST time.
//!
//! `mfb spec language memory-semantics` §14.2: "If the value's type is copyable and the
//! binding is not used again, the compiler may move it." Letters D and E copy a recursive
//! value at every owning store; this analysis is what lets a store whose source is never
//! read again MOVE instead — the decoders' `acc = collections::append(acc, item)` loops
//! would otherwise deep-copy every element they build.
//!
//! **Places, not just locals.** The decoders store fields as often as locals:
//! `regex`'s parser appends `q.node` and then reads `q.nxt`, `q.groups` and `q.names`;
//! `json` binds `LET item = parsed.value` and then reads `parsed.index`. A whole-local
//! analysis sees `q` and `parsed` as live and moves nothing. So a place is a local (`x`)
//! or one field of a local (`x.f`): reading `x` reads every `x.f`, reading `x.f` reads
//! only that field, and binding or assigning `x` kills `x` and all its fields.
//!
//! **Backward liveness over the structured NIR.** Every op's live-out set is computed
//! once per function, before lowering. Loops iterate to a fixed point, `EXIT`/`CONTINUE`
//! flow to the matching loop's exit/condition, and a function-level `TRAP` handler is a
//! successor of every op (an error can reach it from anywhere), so a place its body
//! reads is live everywhere. A `MATCH` whose cases cover every variant of its scrutinee's
//! union (or that has an unguarded `CASE ELSE`) has no fall-through edge.
//!
//! **A site is `(op, place)`** where the op is a simple statement (`Bind`, `Assign`,
//! `StoreGlobal`, `StateAssign`, `Eval`, `Return`, `Fail`, `ExitProgram`), it reads the
//! place exactly once, and the place is not live after the op. Compound statements
//! (`IF`, loops, `MATCH`) produce no sites: a store in a loop condition is copied. The
//! op is identified by its address in the function body the lowering walks, which cannot
//! drift the way a counted index could; a desugar that lowers a synthesized op simply
//! finds no site and copies.
//!
//! **MATCH views.** The `MATCH` desugar binds the scrutinee to a temporary
//! (`Bind $match1 = Local(stack)`) and each case aliases it (`Bind c =
//! UnionExtract(Local $match1)`). A local bound once from `x` or `x.f`, never assigned,
//! and read only as a `MATCH` scrutinee or inside `UnionExtract` is a *view*; a local
//! bound once from `UnionExtract` of a view is its *alias*. A view is either:
//!
//! * **owning** — its bind is a move (the source is not read again) and none of its
//!   aliases is excluded, or it may not borrow (below), when its bind copies. A read
//!   through an alias is then a read of the view (`c.nxt` is the view's `nxt`), so
//!   `stack = c.nxt` can move the rest of a backtracking chain instead of copying it on
//!   every pop; or
//! * **borrowed** — anything else. The bind needs no copy at all: the view is only
//!   inspected, and a read through it is charged to the view's SOURCE, which keeps the
//!   source live for as long as the case still reads it.
//!
//! A view may borrow only while its source still holds the value it borrowed (bug-1440,
//! spec §14.1/§14.2): charging its reads to the source keeps the source's VALUE alive no
//! longer than the source's name, so a rebinding of the source (`cur = c.rest`) drops
//! the old value under the view. A view therefore may not borrow when any local on its
//! source chain is rebound at a point where the view or one of its aliases is still read
//! afterwards *as itself* — the same uncharged liveness bug-855 asks below. An alias
//! excluded from sites takes an owning view with it.
//!
//! A read through an alias is a read of the graph its charged place owns, so a store of
//! it may move that graph's child out when the CHARGED place is not live after the op
//! (bug-855, spec §14.1 with §14.2): in `cur = c.rest` the assignment drops the old
//! `cur`, so nothing can observe the subtree it held. For a borrowed view that is not
//! yet enough, because the view's own reads are charged to the source and a rebinding of
//! the source hides them: no borrowed view or alias of the same source may be live, as
//! itself, after the op. [`MoveSites::charged`] names the local that owns what the move
//! takes; the store gives up that edge (`release_moved_source`).
//!
//! Views start owning and are narrowed until nothing changes (narrowing only adds
//! liveness and exclusions, so it terminates). [`MoveSites::is_borrow`] names the
//! borrowed binds.
//!
//! **Fail closed.** A missed move is a copy; a wrong move is a shared graph that a later
//! free double-frees. So a place whose root local is any of these is never a site: a
//! parameter (the caller owns it), address-taken (`LocalRef`), captured by a closure, a
//! `FOR EACH` element or a `FOR` variable, bound from a `Capture`, bound from a
//! `UnionExtract` that is not an alias of a view, a borrow-`get` local, read inside a `UnionExtract` of anything but a view or inside a
//! borrow-`get` initializer (an alias of it may be live), a `TRAP` error name, a `STATE`
//! resource, a local of a resource-bearing type, or a name this function never binds.
//! The op matches below have no wildcard, so a new `NirOp` is a build error here.

use crate::ast::LoopKind;
use crate::codegen::collection::layout::type_contains_resource;
use crate::codegen::engine::analysis::borrow_get::collect_borrow_gets;
use crate::codegen::engine::builder::TypeModel;
use crate::codegen::engine::function::function_lowering::collect_address_taken_locals;
use crate::target::shared::nir::visit::{walk_op, walk_value, NirVisitor};
use crate::target::shared::nir::{NirFunction, NirMatchCase, NirMatchPattern, NirOp, NirValue};
use crate::types::ParameterType;
use std::collections::{HashMap, HashSet};

/// A place an op reads: a whole local, or one field of a local.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Place {
    Local(String),
    Field(String, String),
}

impl Place {
    pub(crate) fn root(&self) -> &str {
        match self {
            Place::Local(name) | Place::Field(name, _) => name,
        }
    }
}

pub(crate) type Places = HashSet<Place>;

/// The `(op, place)` pairs whose read is the place's last, and the MATCH views that borrow.
#[derive(Clone, Debug, Default)]
pub(crate) struct MoveSites {
    /// Each site, keyed as written, with the place its read is charged to.
    sites: HashMap<(usize, Place), Place>,
    borrows: HashSet<usize>,
}

impl MoveSites {
    /// Whether the op whose [`op_key`] is `op` reads `place` for the last time, so a store
    /// of it may move. Only this analysis's tests ask the yes/no question; the lowering
    /// asks [`Self::charged`], which also names the owner the move takes from (bug-855).
    #[cfg(test)]
    pub(crate) fn is_last_use(&self, op: usize, place: &Place) -> bool {
        self.sites.contains_key(&(op, place.clone()))
    }

    /// For a site, the place its read is charged to: the place itself, or for a read
    /// through a `MATCH` view, the place of the local that owns the graph it reads
    /// (module doc, "MATCH views"). A move takes its graph from that local.
    pub(crate) fn charged(&self, op: usize, place: &Place) -> Option<&Place> {
        self.sites.get(&(op, place.clone()))
    }

    /// Whether the op whose [`op_key`] is `op` binds a borrowed MATCH view (module doc):
    /// the bound local only inspects its source, so the bind needs no copy.
    pub(crate) fn is_borrow(&self, op: usize) -> bool {
        self.borrows.contains(&op)
    }
}

/// The identity of `op` for [`MoveSites`]: its address in the function body the lowering
/// walks. `lower_ops_inner` records it for the op it is lowering.
pub(crate) fn op_key(op: &NirOp) -> usize {
    op as *const NirOp as usize
}

/// How reads are named: each local as itself, except a view or alias, which is charged to
/// the local its reads really observe (module doc, "MATCH views").
#[derive(Clone, Default)]
struct Canon {
    /// View or alias -> the place a read through it observes.
    to: HashMap<String, Place>,
}

impl Canon {
    /// The place a whole read of `name` observes.
    fn whole(&self, name: &str) -> Place {
        self.to
            .get(name)
            .cloned()
            .unwrap_or_else(|| Place::Local(name.to_string()))
    }

    /// The place a read of `name.member` observes. Through a view of a FIELD, every read is
    /// a read of that field.
    fn field(&self, name: &str, member: &str) -> Place {
        match self.to.get(name) {
            None => Place::Field(name.to_string(), member.to_string()),
            Some(Place::Local(root)) => Place::Field(root.clone(), member.to_string()),
            Some(field @ Place::Field(..)) => field.clone(),
        }
    }

    /// Every place `value` reads, one entry per read, in visit order.
    fn reads(&self, value: &NirValue) -> Vec<Place> {
        struct Reads<'a> {
            canon: &'a Canon,
            out: Vec<Place>,
        }
        impl NirVisitor for Reads<'_> {
            fn visit_value(&mut self, value: &NirValue) {
                match value {
                    NirValue::Local(name) | NirValue::LocalRef { name, .. } => {
                        self.out.push(self.canon.whole(name));
                    }
                    NirValue::MemberAccess { target, member } => {
                        if let NirValue::Local(name) = target.as_ref() {
                            self.out.push(self.canon.field(name, member));
                        } else {
                            walk_value(self, value);
                        }
                    }
                    // bug-781: a call THROUGH a function-value local (`g(1.0)`) reads the
                    // local — its target is the binding's name, not a `NirValue`, so the
                    // walk below never sees it. Unread, `LET g2 = g` before the call was
                    // taken for `g`'s last read and moved the closure out from under it
                    // (a null call). A target that names a function rather than a local
                    // reads a place no site can ever name, so it only ever keeps a copy.
                    NirValue::Call { target, .. } | NirValue::CallResult { target, .. } => {
                        self.out.push(self.canon.whole(target));
                        walk_value(self, value);
                    }
                    _ => walk_value(self, value),
                }
            }
        }
        let mut reads = Reads {
            canon: self,
            out: Vec::new(),
        };
        reads.visit_value(value);
        reads.out
    }

    fn add(&self, live: &mut Places, value: &NirValue) {
        live.extend(self.reads(value));
    }
}

/// The places `value` reads, each local named as itself.
pub(crate) fn reads_of(value: &NirValue) -> Vec<Place> {
    Canon::default().reads(value)
}

/// Remove `name` and every field of it.
pub(crate) fn kill(live: &mut Places, name: &str) {
    live.retain(|place| place.root() != name);
}

/// Whether a read of `place` could be observed again through `live`.
pub(crate) fn place_live(live: &Places, place: &Place) -> bool {
    match place {
        Place::Local(name) => live.iter().any(|other| other.root() == name),
        Place::Field(name, _) => live.contains(&Place::Local(name.clone())) || live.contains(place),
    }
}

/// How many of `reads` read `place` (a whole-local read reads every field of it).
pub(crate) fn read_count(reads: &[Place], place: &Place) -> usize {
    match place {
        Place::Local(name) => reads.iter().filter(|read| read.root() == name).count(),
        Place::Field(name, _) => reads
            .iter()
            .filter(|read| *read == place || **read == Place::Local(name.clone()))
            .count(),
    }
}

struct LoopFrame {
    kind: LoopKind,
    /// The IR name of a `FOR`/`FOR EACH` (`None` for `DO`/`WHILE`); a named exit finds it.
    name: Option<String>,
    exit: Places,
    continue_: Places,
}

#[cfg(test)]
thread_local! {
    /// How many ops [`Liveness::op_in`] has visited on this thread. The bug-1723 test
    /// pins the walk's cost in nesting depth as this count: a timing budget cannot tell
    /// polynomial from exponential reliably on a loaded host.
    static OP_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct Liveness<'f> {
    /// What any `TRAP` handler in the function reads: live after every op.
    trap_live: Places,
    /// Every place read anywhere — the fail-closed answer for a jump with no target.
    universe: Places,
    loops: Vec<LoopFrame>,
    /// Each op's live-out, keyed by address, with the op itself.
    after: HashMap<usize, (&'f NirOp, Places)>,
    canon: Canon,
    /// The `MATCH` ops with no fall-through edge.
    exhaustive: HashSet<usize>,
    /// Each loop's header as its last [`Self::fixed_point`] reached it, keyed by the loop
    /// op's [`op_key`] (bug-1723). An enclosing loop re-walks this loop once per
    /// iteration of its own, and each time in a context no smaller than the last (every
    /// transfer is monotone, and an enclosing header only grows), so this loop's least
    /// fixed point only grows: the last header is a sound start that still reaches the
    /// same least fixed point, in one iteration when nothing new reaches it. Starting
    /// from the seed every time instead re-ran each nested loop's own iteration to
    /// convergence, which is exponential in the nesting depth.
    headers: HashMap<usize, Places>,
}

impl<'f> Liveness<'f> {
    fn ops_in(&mut self, ops: &'f [NirOp], out: Places) -> Places {
        let mut live = out;
        for op in ops.iter().rev() {
            let mut op_out = live;
            op_out.extend(self.trap_live.iter().cloned());
            live = self.op_in(op, op_out);
        }
        live
    }

    /// The live set an EXIT (`exit`) or CONTINUE reaches: the frame a named target
    /// names, else the innermost frame of the bare kind.
    fn loop_target(&self, kind: LoopKind, target: &Option<String>, exit: bool) -> Places {
        let frame = self.loops.iter().rev().find(|frame| match target {
            Some(name) => frame.name.as_deref() == Some(name.as_str()),
            None => frame.kind == kind,
        });
        match frame {
            Some(frame) if exit => frame.exit.clone(),
            Some(frame) => frame.continue_.clone(),
            None => self.universe.clone(),
        }
    }

    /// The loop `op`, whose back edge reaches `header`: iterate `step` to its least fixed
    /// point, starting from `seed` and the header this loop last reached ([`Self::headers`]).
    fn fixed_point(
        &mut self,
        op: &NirOp,
        kind: LoopKind,
        name: Option<String>,
        exit: &Places,
        seed: Places,
        mut step: impl FnMut(&mut Self, &Places) -> Places,
    ) -> Places {
        let mut header = seed;
        if let Some(reached) = self.headers.get(&op_key(op)) {
            header.extend(reached.iter().cloned());
        }
        loop {
            self.loops.push(LoopFrame {
                kind,
                name: name.clone(),
                exit: exit.clone(),
                continue_: header.clone(),
            });
            let next = step(self, &header);
            self.loops.pop();
            if next == header {
                self.headers.insert(op_key(op), header.clone());
                return header;
            }
            header = next;
        }
    }

    fn op_in(&mut self, op: &'f NirOp, out: Places) -> Places {
        #[cfg(test)]
        OP_VISITS.with(|visits| visits.set(visits.get() + 1));
        self.after.insert(op_key(op), (op, out.clone()));
        match op {
            NirOp::Bind { name, value, .. } => {
                let mut live = out;
                kill(&mut live, name);
                if let Some(value) = value {
                    self.canon.add(&mut live, value);
                }
                live
            }
            NirOp::StoreGlobal { value, .. } => {
                let mut live = out;
                if let Some(value) = value {
                    self.canon.add(&mut live, value);
                }
                live
            }
            NirOp::Assign { name, value } => {
                let mut live = out;
                kill(&mut live, name);
                self.canon.add(&mut live, value);
                live
            }
            NirOp::StateAssign { resource, value } => {
                let mut live = out;
                live.insert(Place::Local(resource.clone()));
                self.canon.add(&mut live, value);
                live
            }
            NirOp::Return { value } => {
                let mut live = self.trap_live.clone();
                if let Some(value) = value {
                    self.canon.add(&mut live, value);
                }
                live
            }
            NirOp::ExitLoop { kind, target } => self.loop_target(*kind, target, true),
            NirOp::ContinueLoop { kind, target } => self.loop_target(*kind, target, false),
            NirOp::ExitProgram { code } => self.canon.reads(code).into_iter().collect(),
            NirOp::Fail { error } => {
                let mut live = self.trap_live.clone();
                self.canon.add(&mut live, error);
                live
            }
            NirOp::Eval { value } => {
                let mut live = out;
                self.canon.add(&mut live, value);
                live
            }
            NirOp::If {
                condition,
                then_body,
                else_body,
            } => {
                let mut live = self.ops_in(then_body, out.clone());
                live.extend(self.ops_in(else_body, out));
                self.canon.add(&mut live, condition);
                live
            }
            NirOp::Match { value, cases } => {
                // A scrutinee no case matches falls through — unless the cases are
                // exhaustive.
                let mut live = if self.exhaustive.contains(&op_key(op)) {
                    Places::new()
                } else {
                    out.clone()
                };
                for case in cases {
                    live.extend(self.ops_in(&case.body, out.clone()));
                    match &case.pattern {
                        NirMatchPattern::Else => {}
                        NirMatchPattern::Value(pattern) => self.canon.add(&mut live, pattern),
                        NirMatchPattern::OneOf(patterns) => {
                            for pattern in patterns {
                                self.canon.add(&mut live, pattern);
                            }
                        }
                    }
                    if let Some(guard) = &case.guard {
                        self.canon.add(&mut live, guard);
                    }
                }
                self.canon.add(&mut live, value);
                live
            }
            NirOp::While {
                kind,
                condition,
                body,
            } => {
                // Condition first; the body falls back to it.
                let mut seed = out.clone();
                self.canon.add(&mut seed, condition);
                self.fixed_point(op, *kind, None, &out, seed, |this, header| {
                    let mut next = out.clone();
                    this.canon.add(&mut next, condition);
                    next.extend(this.ops_in(body, header.clone()));
                    next
                })
            }
            NirOp::DoUntil { body, condition } => {
                // Body first, then the condition, which loops back to the body. The
                // fixed point is over the condition's live-in; the body's live-in
                // against it is the statement's.
                let mut seed = out.clone();
                self.canon.add(&mut seed, condition);
                let check = self.fixed_point(op, LoopKind::Do, None, &out, seed, |this, check| {
                    let mut next = out.clone();
                    this.canon.add(&mut next, condition);
                    next.extend(this.ops_in(body, check.clone()));
                    next
                });
                self.loops.push(LoopFrame {
                    kind: LoopKind::Do,
                    name: None,
                    exit: out.clone(),
                    continue_: check.clone(),
                });
                let live = self.ops_in(body, check);
                self.loops.pop();
                live
            }
            NirOp::For {
                name,
                start,
                end,
                step,
                body,
                ..
            } => {
                // `end` and `step` are re-read at every test and increment; the
                // variable is read by the increment.
                let mut seed = out.clone();
                self.canon.add(&mut seed, end);
                self.canon.add(&mut seed, step);
                seed.insert(Place::Local(name.clone()));
                let header = self.fixed_point(
                    op,
                    LoopKind::For,
                    Some(name.clone()),
                    &out,
                    seed.clone(),
                    |this, header| {
                        let mut next = seed.clone();
                        next.extend(this.ops_in(body, header.clone()));
                        next
                    },
                );
                let mut live = header;
                kill(&mut live, name);
                self.canon.add(&mut live, start);
                self.canon.add(&mut live, end);
                self.canon.add(&mut live, step);
                live
            }
            NirOp::ForEach {
                name,
                iterable,
                body,
                ..
            } => {
                // The iterable is walked for the whole loop, so what it reads stays live
                // through the body.
                let mut seed = out.clone();
                self.canon.add(&mut seed, iterable);
                let header = self.fixed_point(
                    op,
                    LoopKind::For,
                    Some(name.clone()),
                    &out,
                    seed.clone(),
                    |this, header| {
                        let mut next = seed.clone();
                        next.extend(this.ops_in(body, header.clone()));
                        next
                    },
                );
                let mut live = header;
                kill(&mut live, name);
                self.canon.add(&mut live, iterable);
                live
            }
            // Normal flow never enters a handler; what it reads is in `trap_live`.
            NirOp::Trap { .. } => out,
        }
    }
}

/// Each op's live-out (keyed by [`op_key`]) and what the `TRAP` handlers read, with
/// reads named by `canon`.
fn live_after<'f>(
    function: &'f NirFunction,
    canon: &Canon,
    exhaustive: &HashSet<usize>,
) -> (HashMap<usize, (&'f NirOp, Places)>, Places) {
    // Every place read anywhere: the fail-closed live set for a jump with no target.
    struct AllReads<'c> {
        canon: &'c Canon,
        places: Places,
    }
    impl NirVisitor for AllReads<'_> {
        fn visit_value(&mut self, value: &NirValue) {
            self.places.extend(self.canon.reads(value));
        }
    }
    let mut all = AllReads {
        canon,
        places: Places::new(),
    };
    all.visit_ops(&function.body);

    let mut liveness = Liveness {
        trap_live: Places::new(),
        universe: all.places,
        loops: Vec::new(),
        after: HashMap::new(),
        canon: canon.clone(),
        exhaustive: exhaustive.clone(),
        headers: HashMap::new(),
    };
    // A handler runs to the end of the function; what it reads, it reads after any op.
    let mut handler_live = Places::new();
    collect_trap_handlers(&function.body, &mut |body| {
        handler_live.extend(liveness.ops_in(body, Places::new()));
    });
    liveness.trap_live = handler_live;
    liveness.after.clear();
    liveness.headers.clear();
    liveness.ops_in(&function.body, Places::new());
    (liveness.after, liveness.trap_live)
}

/// The local a simple statement rebinds: what is live after it under that name is a NEW
/// value.
fn rebound(op: &NirOp) -> Option<&str> {
    match op {
        NirOp::Bind { name, .. } | NirOp::Assign { name, .. } => Some(name),
        NirOp::StoreGlobal { .. }
        | NirOp::StateAssign { .. }
        | NirOp::Eval { .. }
        | NirOp::Return { .. }
        | NirOp::Fail { .. }
        | NirOp::ExitProgram { .. }
        | NirOp::ExitLoop { .. }
        | NirOp::ContinueLoop { .. }
        | NirOp::If { .. }
        | NirOp::Match { .. }
        | NirOp::While { .. }
        | NirOp::For { .. }
        | NirOp::DoUntil { .. }
        | NirOp::ForEach { .. }
        | NirOp::Trap { .. } => None,
    }
}

/// What is live after each op with every local named as itself — a view or alias as its
/// own name, not charged to its source — for the bug-855 check in [`analyze`].
struct RawLiveness {
    after: HashMap<usize, Places>,
    trap_live: Places,
    /// Every op that rebinds a local, with that local ([`rebound`]).
    rebinds: Vec<(usize, String)>,
}

impl RawLiveness {
    fn of(function: &NirFunction, exhaustive: &HashSet<usize>) -> Self {
        let (after, trap_live) = live_after(function, &Canon::default(), exhaustive);
        let rebinds = after
            .iter()
            .filter_map(|(key, (op, _))| rebound(op).map(|name| (*key, name.to_string())))
            .collect();
        RawLiveness {
            after: after
                .into_iter()
                .map(|(key, (_, out))| (key, out))
                .collect(),
            trap_live,
            rebinds,
        }
    }

    /// Whether any of `names` is read after the op `key`, which rebinds `killed`.
    fn any_live_after(&self, key: usize, killed: Option<&str>, names: &[String]) -> bool {
        let mut after = self.after.get(&key).cloned().unwrap_or_default();
        if let Some(name) = killed {
            kill(&mut after, name);
        }
        after.extend(self.trap_live.iter().cloned());
        names
            .iter()
            .any(|name| after.iter().any(|place| place.root() == name))
    }
}

/// The sites of `function` for one `owning` set of views, each with its charged place.
fn analyze(
    function: &NirFunction,
    shape: &ViewShape,
    base_excluded: &HashSet<String>,
    exhaustive: &HashSet<usize>,
    raw: &RawLiveness,
    owning: &HashSet<String>,
) -> HashMap<(usize, Place), Place> {
    let canon = shape.canon(owning);
    // An owning view reads its aliases' reads as its own, so an alias no site may name
    // takes the view with it (a view that may not borrow owns whatever its aliases are).
    let mut excluded = base_excluded.clone();
    excluded.extend(
        shape
            .aliases
            .iter()
            .filter(|(alias, view)| owning.contains(*view) && base_excluded.contains(*alias))
            .map(|(_, view)| view.clone()),
    );
    // The borrowed views and their aliases, by the root their reads are charged to: each
    // points into that root's graph without owning it (module doc, "MATCH views").
    let mut borrowed_into: HashMap<String, Vec<String>> = HashMap::new();
    for name in shape.views.keys().chain(shape.aliases.keys()) {
        let view = shape.aliases.get(name).unwrap_or(name);
        if owning.contains(view) {
            continue;
        }
        let root = shape
            .charged_to(name, owning, &mut HashSet::new())
            .root()
            .to_string();
        borrowed_into.entry(root).or_default().push(name.clone());
    }
    let (after_ops, trap_live) = live_after(function, &canon, exhaustive);

    let mut sites = HashMap::new();
    for (key, (op, out)) in &after_ops {
        let killed = rebound(op);
        let values: Vec<&NirValue> = match op {
            NirOp::Bind { value, .. }
            | NirOp::StoreGlobal { value, .. }
            | NirOp::Return { value } => value.iter().collect(),
            NirOp::Assign { value, .. }
            | NirOp::StateAssign { value, .. }
            | NirOp::Eval { value } => vec![value],
            NirOp::Fail { error } => vec![error],
            NirOp::ExitProgram { code } => vec![code],
            NirOp::ExitLoop { .. }
            | NirOp::ContinueLoop { .. }
            | NirOp::If { .. }
            | NirOp::Match { .. }
            | NirOp::While { .. }
            | NirOp::For { .. }
            | NirOp::DoUntil { .. }
            | NirOp::ForEach { .. }
            | NirOp::Trap { .. } => continue,
        };
        // The same reads named two ways: as written (the site's key, what a store asks
        // about) and as charged (what liveness tracks).
        let written: Vec<Place> = values.iter().flat_map(|value| reads_of(value)).collect();
        let charged: Vec<Place> = values.iter().flat_map(|value| canon.reads(value)).collect();
        // What can still observe a place after this op reads it: what is live after the
        // op (minus the op's own rebinding, which names a NEW value), and the handlers.
        let mut after = match op {
            NirOp::Return { .. } | NirOp::Fail { .. } | NirOp::ExitProgram { .. } => Places::new(),
            _ => out.clone(),
        };
        if let Some(name) = killed {
            kill(&mut after, name);
        }
        after.extend(trap_live.iter().cloned());
        for (place, observed) in written.iter().zip(&charged) {
            if excluded.contains(place.root())
                || excluded.contains(observed.root())
                || read_count(&charged, observed) != 1
                || place_live(&after, observed)
            {
                continue;
            }
            // bug-855: a move through a borrowed view takes a child out of its source's
            // graph, which every borrowed view of that source still points into.
            let borrowers = borrowed_into.get(observed.root());
            if borrowers.is_some_and(|names| names.iter().any(|name| name == place.root()))
                && raw.any_live_after(*key, killed, borrowers.map_or(&[][..], Vec::as_slice))
            {
                continue;
            }
            sites.insert((*key, place.clone()), observed.clone());
        }
    }
    sites
}

/// plan-147-C: the liveness `collect_last_use_moves` computes, for an analysis that
/// asks a DIFFERENT question of the same facts — "may this call argument be handed
/// to the callee?" rather than "may this store move?".
///
/// Deliberately conservative in one place: every `MATCH` view is treated as
/// **borrowed**, so a read through a view is charged to the view's source and keeps
/// that source live. `collect_last_use_moves` narrows to a fixed point to find which
/// views may own; hand-over has no need of that extra reach, and borrowing only ever
/// adds liveness, so it can only refuse a hand-over, never license a wrong one.
pub(crate) struct LiveOut<'f> {
    /// Each op's live-out set, keyed by [`op_key`], with the op itself.
    pub(crate) after: HashMap<usize, (&'f NirOp, Places)>,
    /// What any `TRAP` handler reads: live after every op.
    pub(crate) trap_live: Places,
    /// The roots no site may name (module doc, "Fail closed").
    pub(crate) excluded: HashSet<String>,
}

/// [`LiveOut`] for `function`.
pub(crate) fn live_out_of<'f>(function: &'f NirFunction, model: &TypeModel) -> LiveOut<'f> {
    let shape = ViewShape::of(function);
    let excluded = excluded_roots(function, model, &shape);
    let exhaustive = exhaustive_matches(function, model, &shape);
    // No view owns: the conservative choice documented above.
    let canon = shape.canon(&HashSet::new());

    struct AllReads<'c> {
        canon: &'c Canon,
        places: Places,
    }
    impl NirVisitor for AllReads<'_> {
        fn visit_value(&mut self, value: &NirValue) {
            self.places.extend(self.canon.reads(value));
        }
    }
    let mut all = AllReads {
        canon: &canon,
        places: Places::new(),
    };
    all.visit_ops(&function.body);

    let mut liveness = Liveness {
        trap_live: Places::new(),
        universe: all.places,
        loops: Vec::new(),
        after: HashMap::new(),
        canon,
        exhaustive,
        headers: HashMap::new(),
    };
    let mut handler_live = Places::new();
    collect_trap_handlers(&function.body, &mut |body| {
        handler_live.extend(liveness.ops_in(body, Places::new()));
    });
    liveness.trap_live = handler_live;
    liveness.after.clear();
    liveness.headers.clear();
    liveness.ops_in(&function.body, Places::new());

    LiveOut {
        after: liveness.after,
        trap_live: liveness.trap_live,
        excluded,
    }
}

/// The move sites and borrowed views of `function` (module doc).
pub(crate) fn collect_last_use_moves(function: &NirFunction, model: &TypeModel) -> MoveSites {
    let shape = ViewShape::of(function);
    let base_excluded = excluded_roots(function, model, &shape);
    let exhaustive = exhaustive_matches(function, model, &shape);
    let raw = RawLiveness::of(function, &exhaustive);
    // Every view starts owning; one whose bind is not a move, or one of whose aliases is
    // excluded, borrows instead — unless it may not borrow (bug-1440), when its bind
    // copies. Narrowing only adds liveness and exclusions.
    let must_own: HashSet<&String> = shape
        .views
        .keys()
        .filter(|view| !shape.may_borrow(view, &raw))
        .collect();
    let mut owning: HashSet<String> = shape.views.keys().cloned().collect();
    loop {
        let mut sites = analyze(function, &shape, &base_excluded, &exhaustive, &raw, &owning);
        let still_owning: HashSet<String> = owning
            .iter()
            .filter(|view| {
                let bind = &shape.views[*view];
                must_own.contains(view)
                    || (sites.contains_key(&(bind.op, bind.source.clone()))
                        && !shape
                            .aliases
                            .iter()
                            .any(|(alias, of)| of == *view && base_excluded.contains(alias)))
            })
            .cloned()
            .collect();
        if still_owning == owning {
            let mut borrows = HashSet::new();
            for (view, bind) in &shape.views {
                if !owning.contains(view) {
                    sites.remove(&(bind.op, bind.source.clone()));
                    borrows.insert(bind.op);
                }
            }
            return MoveSites { sites, borrows };
        }
        owning = still_owning;
    }
}

/// Call `visit` with the body of every `TRAP` handler in `ops`, at any depth.
fn collect_trap_handlers<'f>(ops: &'f [NirOp], visit: &mut impl FnMut(&'f [NirOp])) {
    for op in ops {
        match op {
            NirOp::Trap { body, .. } => {
                visit(body);
                collect_trap_handlers(body, visit);
            }
            NirOp::If {
                then_body,
                else_body,
                ..
            } => {
                collect_trap_handlers(then_body, visit);
                collect_trap_handlers(else_body, visit);
            }
            NirOp::Match { cases, .. } => {
                for case in cases {
                    collect_trap_handlers(&case.body, visit);
                }
            }
            NirOp::While { body, .. }
            | NirOp::For { body, .. }
            | NirOp::DoUntil { body, .. }
            | NirOp::ForEach { body, .. } => collect_trap_handlers(body, visit),
            NirOp::Bind { .. }
            | NirOp::StoreGlobal { .. }
            | NirOp::Assign { .. }
            | NirOp::StateAssign { .. }
            | NirOp::Return { .. }
            | NirOp::ExitLoop { .. }
            | NirOp::ContinueLoop { .. }
            | NirOp::ExitProgram { .. }
            | NirOp::Fail { .. }
            | NirOp::Eval { .. } => {}
        }
    }
}

mod view_shape;
use view_shape::{excluded_roots, exhaustive_matches, ViewShape};

#[cfg(test)]
mod tests;
