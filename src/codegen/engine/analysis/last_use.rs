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
//! **One walk, kept small (bug-1726).** A pass is a function of the function and the
//! [`Canon`] that names its reads, so [`FunctionLiveness`] walks each distinct canon once
//! and every consumer — this analysis, the hand-over analysis for each lowering and the
//! module's variant demand, a caller asking about its callee — reads that walk
//! ([`LivenessCache`] holds one per function of the module). A walk keeps, for each simple
//! statement, only the live places whose root a consumer can ask about there: the roots
//! the statement reads, as written and as charged, and the MATCH views and aliases.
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
use live_set::{LiveSet, PlaceIndex};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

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
#[derive(Clone, Default, PartialEq)]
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
    /// Shared with the loop arm and every iteration's frame, not copied per iteration.
    exit: Rc<LiveSet>,
    continue_: Rc<LiveSet>,
}

#[cfg(test)]
thread_local! {
    /// How many ops [`Liveness::op_in`] has visited on this thread. The bug-1723 test
    /// pins the walk's cost in nesting depth as this count: a timing budget cannot tell
    /// polynomial from exponential reliably on a loaded host.
    static OP_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many liveness passes ([`live_after`]) each function, by name, has had on this
    /// thread: the bug-1726 test pins that a module's lowering walks each one once.
    static LIVENESS_WALKS: RefCell<HashMap<String, usize>> = RefCell::new(HashMap::new());
}

struct Liveness<'f, 'a> {
    /// The places this pass has met, numbered; every set below is over these numbers.
    index: PlaceIndex,
    /// What any `TRAP` handler in the function reads: live after every op.
    trap_live: LiveSet,
    /// Every place read anywhere — the fail-closed answer for a jump with no target.
    universe: LiveSet,
    loops: Vec<LoopFrame>,
    /// Each simple statement's live-out, keyed by address, with the op itself — only
    /// the places whose root a consumer can ask about there ([`Self::record`]).
    after: HashMap<usize, (&'f NirOp, Places)>,
    canon: &'a Canon,
    /// The `MATCH` ops with no fall-through edge.
    exhaustive: &'a HashSet<usize>,
    /// The MATCH views and their aliases: [`ViewShape::may_borrow`] and `analyze`'s
    /// bug-855 check ask whether one of them is live after a statement that need not
    /// read it.
    holders: &'a [String],
    /// Each loop's header as its last [`Self::fixed_point`] reached it, keyed by the loop
    /// op's [`op_key`] (bug-1723). An enclosing loop re-walks this loop once per
    /// iteration of its own, and each time in a context no smaller than the last (every
    /// transfer is monotone, and an enclosing header only grows), so this loop's least
    /// fixed point only grows: the last header is a sound start that still reaches the
    /// same least fixed point, in one iteration when nothing new reaches it. Starting
    /// from the seed every time instead re-ran each nested loop's own iteration to
    /// convergence, which is exponential in the nesting depth.
    headers: HashMap<usize, LiveSet>,
}

impl<'f> Liveness<'f, '_> {
    /// Add every place `value` reads to `live`.
    fn add(&mut self, live: &mut LiveSet, value: &NirValue) {
        for place in self.canon.reads(value) {
            live.insert(self.index.number(place));
        }
    }

    /// Remove `name` and every field of it from `live`.
    fn kill(&self, live: &mut LiveSet, name: &str) {
        for &number in self.index.of_root(name) {
            live.remove(number);
        }
    }

    /// bug-1726: keep what is live after the simple statement `op` — but only the places
    /// a consumer can ask about there. Every question asked of a statement's live-out
    /// (`analyze`, `collect_handover_args`, [`RawLiveness`]) names a place the statement
    /// itself reads, as written or as charged, or a MATCH view or alias ([`Self::holders`]);
    /// and `kill`, `place_live` and the handlers' reads answer per root. So the live-out
    /// restricted to those roots gives every consumer the answer the whole set gave,
    /// without a copy of every live place at every op.
    fn record(&mut self, op: &'f NirOp, out: &LiveSet) {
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
            | NirOp::Trap { .. } => return,
        };
        let mut roots: HashSet<String> = self.holders.iter().cloned().collect();
        for value in values {
            for place in reads_of(value).into_iter().chain(self.canon.reads(value)) {
                roots.insert(place.root().to_string());
            }
        }
        let kept = self.index.places_of(out, roots.iter().map(String::as_str));
        self.after.insert(op_key(op), (op, kept));
    }

    fn ops_in(&mut self, ops: &'f [NirOp], out: LiveSet) -> LiveSet {
        let mut live = out;
        for op in ops.iter().rev() {
            let mut op_out = live;
            op_out.union_with(&self.trap_live);
            live = self.op_in(op, op_out);
        }
        live
    }

    /// The live set an EXIT (`exit`) or CONTINUE reaches: the frame a named target
    /// names, else the innermost frame of the bare kind.
    fn loop_target(&self, kind: LoopKind, target: &Option<String>, exit: bool) -> LiveSet {
        let frame = self.loops.iter().rev().find(|frame| match target {
            Some(name) => frame.name.as_deref() == Some(name.as_str()),
            None => frame.kind == kind,
        });
        match frame {
            Some(frame) if exit => (*frame.exit).clone(),
            Some(frame) => (*frame.continue_).clone(),
            None => self.universe.clone(),
        }
    }

    /// The loop `op`, whose back edge reaches `header`: iterate `step` to its least fixed
    /// point, starting from `seed` and the header this loop last reached ([`Self::headers`]).
    /// `step` answers the header's next value for the one it is handed; every iteration's
    /// frame shares `exit` and the header it is running against instead of copying them.
    fn fixed_point(
        &mut self,
        op: &NirOp,
        kind: LoopKind,
        name: Option<String>,
        exit: &Rc<LiveSet>,
        seed: &LiveSet,
        mut step: impl FnMut(&mut Self, &LiveSet) -> LiveSet,
    ) -> LiveSet {
        let mut start = seed.clone();
        if let Some(reached) = self.headers.get(&op_key(op)) {
            start.union_with(reached);
        }
        let mut header = Rc::new(start);
        loop {
            self.loops.push(LoopFrame {
                kind,
                name: name.clone(),
                exit: Rc::clone(exit),
                continue_: Rc::clone(&header),
            });
            let next = step(self, &header);
            self.loops.pop();
            if next == *header {
                self.headers.insert(op_key(op), next.clone());
                return next;
            }
            header = Rc::new(next);
        }
    }

    fn op_in(&mut self, op: &'f NirOp, out: LiveSet) -> LiveSet {
        #[cfg(test)]
        OP_VISITS.with(|visits| visits.set(visits.get() + 1));
        self.record(op, &out);
        match op {
            NirOp::Bind { name, value, .. } => {
                let mut live = out;
                self.kill(&mut live, name);
                if let Some(value) = value {
                    self.add(&mut live, value);
                }
                live
            }
            NirOp::StoreGlobal { value, .. } => {
                let mut live = out;
                if let Some(value) = value {
                    self.add(&mut live, value);
                }
                live
            }
            NirOp::Assign { name, value } => {
                let mut live = out;
                self.kill(&mut live, name);
                self.add(&mut live, value);
                live
            }
            NirOp::StateAssign { resource, value } => {
                let mut live = out;
                live.insert(self.index.number(Place::Local(resource.clone())));
                self.add(&mut live, value);
                live
            }
            NirOp::Return { value } => {
                let mut live = self.trap_live.clone();
                if let Some(value) = value {
                    self.add(&mut live, value);
                }
                live
            }
            NirOp::ExitLoop { kind, target } => self.loop_target(*kind, target, true),
            NirOp::ContinueLoop { kind, target } => self.loop_target(*kind, target, false),
            NirOp::ExitProgram { code } => {
                let mut live = LiveSet::default();
                self.add(&mut live, code);
                live
            }
            NirOp::Fail { error } => {
                let mut live = self.trap_live.clone();
                self.add(&mut live, error);
                live
            }
            NirOp::Eval { value } => {
                let mut live = out;
                self.add(&mut live, value);
                live
            }
            NirOp::If {
                condition,
                then_body,
                else_body,
            } => {
                let mut live = self.ops_in(then_body, out.clone());
                live.union_with(&self.ops_in(else_body, out));
                self.add(&mut live, condition);
                live
            }
            NirOp::Match { value, cases } => {
                // A scrutinee no case matches falls through — unless the cases are
                // exhaustive.
                let mut live = if self.exhaustive.contains(&op_key(op)) {
                    LiveSet::default()
                } else {
                    out.clone()
                };
                for case in cases {
                    live.union_with(&self.ops_in(&case.body, out.clone()));
                    match &case.pattern {
                        NirMatchPattern::Else => {}
                        NirMatchPattern::Value(pattern) => self.add(&mut live, pattern),
                        NirMatchPattern::OneOf(patterns) => {
                            for pattern in patterns {
                                self.add(&mut live, pattern);
                            }
                        }
                    }
                    if let Some(guard) = &case.guard {
                        self.add(&mut live, guard);
                    }
                }
                self.add(&mut live, value);
                live
            }
            NirOp::While {
                kind,
                condition,
                body,
            } => {
                // Condition first; the body falls back to it.
                let mut seed = out.clone();
                self.add(&mut seed, condition);
                let exit = Rc::new(out);
                self.fixed_point(op, *kind, None, &exit, &seed, |this, header| {
                    let mut next = this.ops_in(body, header.clone());
                    next.union_with(&seed);
                    next
                })
            }
            NirOp::DoUntil { body, condition } => {
                // Body first, then the condition, which loops back to the body. The
                // fixed point is over the condition's live-in; the body's live-in
                // against it is the statement's.
                let mut seed = out.clone();
                self.add(&mut seed, condition);
                let exit = Rc::new(out);
                let check =
                    self.fixed_point(op, LoopKind::Do, None, &exit, &seed, |this, check| {
                        let mut next = this.ops_in(body, check.clone());
                        next.union_with(&seed);
                        next
                    });
                let check = Rc::new(check);
                self.loops.push(LoopFrame {
                    kind: LoopKind::Do,
                    name: None,
                    exit,
                    continue_: Rc::clone(&check),
                });
                let live = self.ops_in(body, (*check).clone());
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
                self.add(&mut seed, end);
                self.add(&mut seed, step);
                seed.insert(self.index.number(Place::Local(name.clone())));
                let exit = Rc::new(out);
                let mut live = self.fixed_point(
                    op,
                    LoopKind::For,
                    Some(name.clone()),
                    &exit,
                    &seed,
                    |this, header| {
                        let mut next = this.ops_in(body, header.clone());
                        next.union_with(&seed);
                        next
                    },
                );
                self.kill(&mut live, name);
                self.add(&mut live, start);
                self.add(&mut live, end);
                self.add(&mut live, step);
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
                self.add(&mut seed, iterable);
                let exit = Rc::new(out);
                let mut live = self.fixed_point(
                    op,
                    LoopKind::For,
                    Some(name.clone()),
                    &exit,
                    &seed,
                    |this, header| {
                        let mut next = this.ops_in(body, header.clone());
                        next.union_with(&seed);
                        next
                    },
                );
                self.kill(&mut live, name);
                self.add(&mut live, iterable);
                live
            }
            // Normal flow never enters a handler; what it reads is in `trap_live`.
            NirOp::Trap { .. } => out,
        }
    }
}

/// One liveness pass over a function, with reads named by one [`Canon`]: what is live
/// after each simple statement (as [`Liveness::record`] keeps it) and what the `TRAP`
/// handlers read.
pub(crate) struct LiveTable<'f> {
    /// Each simple statement's live-out, keyed by [`op_key`], with the op itself,
    /// restricted to the roots a consumer can ask about there ([`Liveness::record`]).
    pub(crate) after: HashMap<usize, (&'f NirOp, Places)>,
    /// What any `TRAP` handler reads: live after every op.
    pub(crate) trap_live: Places,
}

/// The [`LiveTable`] of `function` with reads named by `canon`.
fn live_after<'f>(
    function: &'f NirFunction,
    canon: &Canon,
    exhaustive: &HashSet<usize>,
    holders: &[String],
) -> LiveTable<'f> {
    #[cfg(test)]
    LIVENESS_WALKS.with(|walks| {
        *walks.borrow_mut().entry(function.name.clone()).or_default() += 1;
    });
    // Every place read anywhere: the fail-closed live set for a jump with no target.
    struct AllReads<'c> {
        canon: &'c Canon,
        index: PlaceIndex,
        places: LiveSet,
    }
    impl NirVisitor for AllReads<'_> {
        fn visit_value(&mut self, value: &NirValue) {
            for place in self.canon.reads(value) {
                let number = self.index.number(place);
                self.places.insert(number);
            }
        }
    }
    let mut all = AllReads {
        canon,
        index: PlaceIndex::default(),
        places: LiveSet::default(),
    };
    all.visit_ops(&function.body);

    let mut liveness = Liveness {
        index: all.index,
        trap_live: LiveSet::default(),
        universe: all.places,
        loops: Vec::new(),
        after: HashMap::new(),
        canon,
        exhaustive,
        holders,
        headers: HashMap::new(),
    };
    // A handler runs to the end of the function; what it reads, it reads after any op.
    let mut handler_live = LiveSet::default();
    collect_trap_handlers(&function.body, &mut |body| {
        let live = liveness.ops_in(body, LiveSet::default());
        handler_live.union_with(&live);
    });
    liveness.trap_live = handler_live;
    liveness.after.clear();
    liveness.headers.clear();
    liveness.ops_in(&function.body, LiveSet::default());
    LiveTable {
        trap_live: liveness.index.places(&liveness.trap_live),
        after: liveness.after,
    }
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
struct RawLiveness<'f> {
    table: Rc<LiveTable<'f>>,
    /// Every op that rebinds a local, with that local ([`rebound`]).
    rebinds: Vec<(usize, String)>,
}

impl<'f> RawLiveness<'f> {
    fn of(liveness: &FunctionLiveness<'f>) -> Self {
        let table = liveness.table(&Canon::default());
        let rebinds = table
            .after
            .iter()
            .filter_map(|(key, (op, _))| rebound(op).map(|name| (*key, name.to_string())))
            .collect();
        RawLiveness { table, rebinds }
    }

    /// Whether any of `names` is read after the op `key`, which rebinds `killed`.
    fn any_live_after(&self, key: usize, killed: Option<&str>, names: &[String]) -> bool {
        let mut after = self
            .table
            .after
            .get(&key)
            .map(|(_, out)| out.clone())
            .unwrap_or_default();
        if let Some(name) = killed {
            kill(&mut after, name);
        }
        after.extend(self.table.trap_live.iter().cloned());
        names
            .iter()
            .any(|name| after.iter().any(|place| place.root() == name))
    }
}

/// The sites of `function` for one `owning` set of views, each with its charged place.
fn analyze(
    liveness: &FunctionLiveness<'_>,
    raw: &RawLiveness<'_>,
    owning: &HashSet<String>,
) -> HashMap<(usize, Place), Place> {
    let shape = &liveness.shape;
    let base_excluded = &liveness.excluded;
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
    let table = liveness.table(&canon);

    let mut sites = HashMap::new();
    for (key, (op, out)) in &table.after {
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
        after.extend(table.trap_live.iter().cloned());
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

/// bug-1726: one function's liveness, computed once and shared by every consumer: the
/// move analysis ([`collect_last_use_moves`]), the hand-over analysis
/// (`handover::collect_handover_args`, for the base lowering, every owned variant and
/// `lower_module`'s variant demand) and a caller's question about it as a callee
/// (`handover::consumable_params`). Each pass names reads by one [`Canon`], and a pass
/// is a function of the function and that canon alone, so each distinct canon is walked
/// once ([`Self::table`]): a function with no MATCH view has a single canon, and every
/// consumer reads the same table.
pub(crate) struct FunctionLiveness<'f> {
    function: &'f NirFunction,
    shape: ViewShape,
    /// The roots no site may name (module doc, "Fail closed").
    excluded: HashSet<String>,
    exhaustive: HashSet<usize>,
    /// The MATCH views and their aliases ([`Liveness::holders`]).
    holders: Vec<String>,
    tables: RefCell<Vec<(Canon, Rc<LiveTable<'f>>)>>,
}

impl<'f> FunctionLiveness<'f> {
    pub(crate) fn of(function: &'f NirFunction, model: &TypeModel) -> Self {
        let shape = ViewShape::of(function);
        let excluded = excluded_roots(function, model, &shape);
        let exhaustive = exhaustive_matches(function, model, &shape);
        let holders = shape
            .views
            .keys()
            .chain(shape.aliases.keys())
            .cloned()
            .collect();
        FunctionLiveness {
            function,
            shape,
            excluded,
            exhaustive,
            holders,
            tables: RefCell::new(Vec::new()),
        }
    }

    pub(crate) fn function(&self) -> &'f NirFunction {
        self.function
    }

    /// The roots no site may name (module doc, "Fail closed").
    pub(crate) fn excluded(&self) -> &HashSet<String> {
        &self.excluded
    }

    /// The pass with reads named by `canon`, walked the first time it is asked for.
    fn table(&self, canon: &Canon) -> Rc<LiveTable<'f>> {
        if let Some((_, table)) = self.tables.borrow().iter().find(|(seen, _)| seen == canon) {
            return Rc::clone(table);
        }
        let table = Rc::new(live_after(
            self.function,
            canon,
            &self.exhaustive,
            &self.holders,
        ));
        self.tables
            .borrow_mut()
            .push((canon.clone(), Rc::clone(&table)));
        table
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
    pub(crate) fn live_out(&self) -> Rc<LiveTable<'f>> {
        // No view owns: the conservative choice documented above.
        self.table(&self.shape.canon(&HashSet::new()))
    }
}

/// bug-1726: the [`FunctionLiveness`] of each function of one module, for one type
/// model, computed the first time any consumer asks for it.
#[derive(Default)]
pub(crate) struct LivenessCache<'f> {
    functions: RefCell<HashMap<usize, Rc<FunctionLiveness<'f>>>>,
}

impl<'f> LivenessCache<'f> {
    pub(crate) fn of(
        &self,
        function: &'f NirFunction,
        model: &TypeModel,
    ) -> Rc<FunctionLiveness<'f>> {
        let key = function as *const NirFunction as usize;
        if let Some(liveness) = self.functions.borrow().get(&key) {
            return Rc::clone(liveness);
        }
        let liveness = Rc::new(FunctionLiveness::of(function, model));
        self.functions
            .borrow_mut()
            .insert(key, Rc::clone(&liveness));
        liveness
    }
}

/// The move sites and borrowed views of the function `liveness` describes (module doc).
pub(crate) fn collect_last_use_moves(liveness: &FunctionLiveness<'_>) -> MoveSites {
    let shape = &liveness.shape;
    let base_excluded = &liveness.excluded;
    let raw = RawLiveness::of(liveness);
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
        let mut sites = analyze(liveness, &raw, &owning);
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

mod live_set;
mod view_shape;
use view_shape::{excluded_roots, exhaustive_matches, ViewShape};

#[cfg(test)]
mod tests;
