//! Where a loop body's moves go (bug-852, bug-1963). A path through a body reaches
//! the code after its `IF`/`MATCH` only when it falls through; an `EXIT` jumps past
//! the loop it targets and a `CONTINUE` to that loop's back edge (and, through its
//! condition, past it too). `check_resource_moves` records each jump's moved state
//! on the loop it targets ([`MoveLoop`]) and unions it in where control lands.

use super::*;

/// What a set of paths leaves moved, with the alias and containment relations they
/// established: the three sets `check_resource_moves` threads through a sequence.
pub(in crate::ir::verify) type MoveState = (
    HashSet<String>,
    HashMap<String, HashSet<String>>,
    HashMap<String, HashSet<String>>,
);

/// A loop enclosing the op the move pass is at, with the union of the states its
/// jumps carry: `continued` reaches its back edge, `exited` only the code after it.
pub(in crate::ir::verify) struct MoveLoop {
    entry: LoopEntry,
    pub(super) continued: MoveState,
    pub(super) exited: MoveState,
}

impl MoveLoop {
    pub(super) fn new(entry: LoopEntry) -> Self {
        MoveLoop {
            entry,
            continued: MoveState::default(),
            exited: MoveState::default(),
        }
    }
}

/// Whether a sequence never reaches the op after it: a top-level `RETURN`, `FAIL`,
/// `os::exit`, `EXIT` or `CONTINUE`. Top level is enough: an op after one is
/// unreachable anyway.
pub(super) fn diverges(ops: &[IrOp]) -> bool {
    ops.iter().any(|op| {
        matches!(
            op,
            IrOp::Return { .. }
                | IrOp::Fail { .. }
                | IrOp::ExitProgram { .. }
                | IrOp::ExitLoop { .. }
                | IrOp::ContinueLoop { .. }
        )
    })
}

/// Union `state` (a branch's or a jump's) into the outer sets, keeping only the
/// bindings the outer scope knows: a branch-local resource dies with its branch.
/// "Moved, aliased or held on *some* path" stays so after the paths meet.
pub(super) fn merge_known(
    state: MoveState,
    locals: &dyn crate::scope::Scope<ParameterType>,
    moved: &mut HashSet<String>,
    aliases: &mut HashMap<String, HashSet<String>>,
    contains: &mut HashMap<String, HashSet<String>>,
) {
    let (state_moved, state_aliases, state_contains) = state;
    moved.extend(
        state_moved
            .into_iter()
            .filter(|name| locals.contains_key(name)),
    );
    for (into, relation) in [(aliases, state_aliases), (contains, state_contains)] {
        for (name, targets) in relation {
            if locals.contains_key(&name) {
                let kept: HashSet<String> = targets
                    .into_iter()
                    .filter(|t| locals.contains_key(t))
                    .collect();
                if !kept.is_empty() {
                    into.entry(name).or_default().extend(kept);
                }
            }
        }
    }
}

fn union_into(
    into: &mut MoveState,
    moved: &HashSet<String>,
    aliases: &HashMap<String, HashSet<String>>,
    contains: &HashMap<String, HashSet<String>>,
) {
    into.0.extend(moved.iter().cloned());
    for (into, relation) in [(&mut into.1, aliases), (&mut into.2, contains)] {
        for (name, targets) in relation {
            into.entry(name.clone())
                .or_default()
                .extend(targets.iter().cloned());
        }
    }
}

impl TypeEnv {
    /// The index on `move_loops` of the loop a jump targets: a named one the
    /// innermost loop carrying that IR name, a bare one the innermost loop of its
    /// kind. `None` when no loop on the stack matches, which during a back-edge scan
    /// is a jump past the scanned loop.
    pub(super) fn jump_target(
        &self,
        kind: crate::ast::LoopKind,
        target: &Option<String>,
    ) -> Option<usize> {
        self.move_loops
            .borrow()
            .iter()
            .rposition(|frame| match target {
                Some(name) => frame.entry.1.as_deref() == Some(name.as_str()),
                None => frame.entry.0 == kind,
            })
    }

    /// Record the state an `EXIT`/`CONTINUE` jumps with on the loop it targets.
    pub(super) fn record_loop_jump(
        &self,
        op: &IrOp,
        moved: &HashSet<String>,
        aliases: &HashMap<String, HashSet<String>>,
        contains: &HashMap<String, HashSet<String>>,
    ) {
        let (kind, target, exits) = match op {
            IrOp::ExitLoop { kind, target, .. } => (*kind, target, true),
            IrOp::ContinueLoop { kind, target, .. } => (*kind, target, false),
            _ => return,
        };
        let Some(index) = self.jump_target(kind, target) else {
            return;
        };
        let mut loops = self.move_loops.borrow_mut();
        let frame = &mut loops[index];
        let into = if exits {
            &mut frame.exited
        } else {
            &mut frame.continued
        };
        union_into(into, moved, aliases, contains);
    }

    /// Run `check` (one pass over a loop's body) with the loop on `move_loops`, and
    /// hand back what its jumps carried.
    pub(super) fn in_move_loop(&self, entry: LoopEntry, check: impl FnOnce()) -> MoveLoop {
        self.move_loops.borrow_mut().push(MoveLoop::new(entry));
        check();
        self.move_loops
            .borrow_mut()
            .pop()
            .expect("in_move_loop pushed this frame")
    }

    /// bug-852: the outer bindings a loop body leaves moved on a path that reaches
    /// its back edge — the moves an earlier iteration hands the next one: those of a
    /// path that falls off the end of the body, and those a `CONTINUE` of this loop
    /// jumps with. Computed by scanning the body once in back-edge mode with every
    /// diagnostic of that scan discarded: the real scan that follows, seeded with
    /// these, reports each problem once. The scan sees the scanned loop alone on
    /// `move_loops`, so a jump past it reaches no back edge it carries. Empty while
    /// an enclosing loop's own back-edge scan is running: the moved set after one
    /// pass is already complete (a pass only adds moves), so nesting does not
    /// multiply the work.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn loop_carried_moves(
        &self,
        entry: LoopEntry,
        body: &[IrOp],
        moved: &HashSet<String>,
        body_locals: &dyn crate::scope::Scope<ParameterType>,
        outer_locals: &dyn crate::scope::Scope<ParameterType>,
        owners: &HashMap<String, crate::ir::resource_escape::ResOwner>,
        non_owning: &HashSet<String>,
        aliases: &HashMap<String, HashSet<String>>,
        contains: &HashMap<String, HashSet<String>>,
    ) -> HashSet<String> {
        if self.back_edge_scan.get() {
            return HashSet::new();
        }
        let diags = self.diags.borrow().len();
        let poisoned = self.poisoned.get();
        let line = self.current_line.get();
        let trap_closed = self.trap_closed.borrow().clone();
        let transfer_flags = self.transfer_failure_flags.borrow().clone();
        self.back_edge_scan.set(true);
        let enclosing = self.move_loops.replace(Vec::new());
        let mut scanned = moved.clone();
        let frame = self.in_move_loop(entry, || {
            self.check_resource_moves(
                body,
                &mut crate::scope::ScopeLayer::over(body_locals),
                &mut scanned,
                owners,
                non_owning,
                &mut aliases.clone(),
                &mut contains.clone(),
            )
        });
        self.move_loops.replace(enclosing);
        self.back_edge_scan.set(false);
        self.diags.borrow_mut().truncate(diags);
        self.poisoned.set(poisoned);
        self.current_line.set(line);
        self.trap_closed.replace(trap_closed);
        self.transfer_failure_flags.replace(transfer_flags);
        let mut reaching = frame.continued.0;
        if !diverges(body) {
            reaching.extend(scanned);
        }
        reaching
            .into_iter()
            .filter(|name| !moved.contains(name) && outer_locals.contains_key(name))
            .collect()
    }
}
