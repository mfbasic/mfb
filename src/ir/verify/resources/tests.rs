//! plan-180-C Phase 2: the move pass resolves an EXIT/CONTINUE to its loop by name,
//! past nested loops, the same way it does by kind. bug-1963 replaced the back-edge
//! scan's `leaves_scanned_loop` with `jump_target` over `move_loops`; each assertion
//! keeps the old one's meaning. During a scan of `FOR i` the stack holds `i` (index
//! 0) and the loops nested in its body: an EXIT "left the scanned loop" exactly when
//! it resolves to `i` itself or to nothing (a loop outside the scan), and a CONTINUE
//! "left" exactly when it resolves to nothing.

use super::*;
use crate::ast::LoopKind;

fn scanning_i_with_nested_j() -> TypeEnv {
    let project = crate::ir::test_support::project_fixture("t", vec![], vec![]);
    let env = TypeEnv::build(&project);
    env.back_edge_scan.set(true);
    for name in ["i", "j"] {
        env.move_loops.borrow_mut().push(loops::MoveLoop::new((
            LoopKind::For,
            Some(name.to_string()),
        )));
    }
    env
}

fn named(target: &str) -> Option<String> {
    Some(target.to_string())
}

#[test]
fn named_exit_leaves_only_when_no_nested_loop_carries_its_name() {
    let env = scanning_i_with_nested_j();
    // `EXIT FOR i` leaves the scanned loop; `EXIT FOR j` stays inside the body.
    assert_eq!(env.jump_target(LoopKind::For, &named("i")), Some(0));
    assert_eq!(env.jump_target(LoopKind::For, &named("j")), Some(1));
    // A loop outside the scanned one is left too.
    assert_eq!(env.jump_target(LoopKind::For, &named("k")), None);
}

#[test]
fn named_continue_reaches_the_back_edge_of_its_own_loop() {
    let env = scanning_i_with_nested_j();
    // `CONTINUE FOR i` reaches the scanned loop's back edge: it does not leave.
    assert_eq!(env.jump_target(LoopKind::For, &named("i")), Some(0));
    // `CONTINUE FOR j` stays inside the nested loop: it does not leave.
    assert_eq!(env.jump_target(LoopKind::For, &named("j")), Some(1));
    // `CONTINUE FOR k` names a loop outside the scanned one: it leaves.
    assert_eq!(env.jump_target(LoopKind::For, &named("k")), None);
}

#[test]
fn a_bare_jump_resolves_to_the_innermost_loop_of_its_kind() {
    let env = scanning_i_with_nested_j();
    assert_eq!(env.jump_target(LoopKind::For, &None), Some(1));
    // No `WHILE` encloses the jump inside the scanned body: it leaves it.
    assert_eq!(env.jump_target(LoopKind::While, &None), None);
}
