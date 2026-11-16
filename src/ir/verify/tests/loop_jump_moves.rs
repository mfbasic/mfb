//! bug-1963: the use-after-move check follows an `EXIT`/`CONTINUE` to where it
//! goes. An arm that ends in one does not fall into the code after its `IF`, so a
//! close there is not a move that code sees; the move reaches the loop's back edge
//! (`CONTINUE`) or the code after the loop (both). The shared builders live in
//! `verify/tests/mod.rs`.

use super::*;

fn for_loop(name: &str, body: Vec<IrOp>) -> IrOp {
    IrOp::For {
        name: name.to_string(),
        type_: ParameterType::Integer,
        start: int_const("1"),
        end: int_const("3"),
        step: int_const("1"),
        body,
        loc: IrSourceLoc::default(),
    }
}

fn exit_for() -> IrOp {
    IrOp::ExitLoop {
        kind: crate::ast::LoopKind::For,
        loc: IrSourceLoc::default(),
        target: None,
    }
}

fn continue_for() -> IrOp {
    IrOp::ContinueLoop {
        kind: crate::ast::LoopKind::For,
        loc: IrSourceLoc::default(),
        target: None,
    }
}

fn exit_named(target: &str) -> IrOp {
    IrOp::ExitLoop {
        kind: crate::ast::LoopKind::For,
        loc: IrSourceLoc::default(),
        target: Some(target.to_string()),
    }
}

fn cond() -> IrValue {
    const_of("Boolean", "true")
}

/// `RES h` declared in the body: closed, then `jump`, in an `IF`; read after it.
fn loop_local_close_then(jump: IrOp) -> IrProject {
    let body = vec![
        bind("h", "fs.File", None, true, false),
        if_op(cond(), vec![close_eval("h"), jump], vec![]),
        read_of("h"),
    ];
    project(
        vec![owner_fn(
            "run",
            "Nothing",
            vec![for_loop("i", body)],
            &["h"],
        )],
        vec![],
    )
}

#[test]
fn a_close_before_continue_is_not_seen_after_the_if() {
    expect_no_rule(
        &loop_local_close_then(continue_for()),
        "TYPE_USE_AFTER_MOVE",
    );
}

#[test]
fn a_close_before_exit_is_not_seen_after_the_if() {
    expect_no_rule(&loop_local_close_then(exit_for()), "TYPE_USE_AFTER_MOVE");
}

#[test]
fn a_close_before_continue_in_a_while_is_not_seen_after_the_if() {
    let body = vec![
        bind("h", "fs.File", None, true, false),
        if_op(
            cond(),
            vec![
                close_eval("h"),
                IrOp::ContinueLoop {
                    kind: crate::ast::LoopKind::While,
                    loc: IrSourceLoc::default(),
                    target: None,
                },
            ],
            vec![],
        ),
        read_of("h"),
    ];
    let w = IrOp::While {
        kind: crate::ast::LoopKind::While,
        condition: cond(),
        body,
        loc: IrSourceLoc::default(),
    };
    let f = owner_fn("run", "Nothing", vec![w], &["h"]);
    expect_no_rule(&project(vec![f], vec![]), "TYPE_USE_AFTER_MOVE");
}

/// An outer `RES h`: the loop body is `body`, and `after` follows the loop.
fn outer_resource(body: Vec<IrOp>, after: Vec<IrOp>) -> Vec<String> {
    let mut ops = vec![bind("h", "fs.File", None, true, false), for_loop("i", body)];
    ops.extend(after);
    rules(&project(
        vec![owner_fn("run", "Nothing", ops, &["h"])],
        vec![],
    ))
}

#[test]
fn an_outer_close_before_exit_reads_fine_in_the_iteration_but_not_after_the_loop() {
    let body = vec![
        if_op(cond(), vec![close_eval("h"), exit_for()], vec![]),
        read_of("h"),
    ];
    // Read only in the iteration: valid.
    let got = outer_resource(body.clone(), vec![]);
    assert_eq!(count_rule(&got, "TYPE_USE_AFTER_MOVE"), 0, "{got:?}");
    // Read after the loop: the EXIT carried the close there.
    let got = outer_resource(body, vec![read_of("h")]);
    assert_eq!(count_rule(&got, "TYPE_USE_AFTER_MOVE"), 1, "{got:?}");
}

#[test]
fn an_outer_close_before_continue_is_seen_on_the_next_pass_and_after_the_loop() {
    // The read precedes the IF, so only the back edge can bring the close to it.
    let body = vec![
        read_of("h"),
        if_op(cond(), vec![close_eval("h"), continue_for()], vec![]),
    ];
    let got = outer_resource(body.clone(), vec![]);
    // The read on the next pass, and the close itself on the next pass.
    assert_eq!(count_rule(&got, "TYPE_USE_AFTER_MOVE"), 2, "{got:?}");
    // A CONTINUE reaches the loop's condition, and from there the code after it.
    let body = vec![if_op(cond(), vec![close_eval("h"), continue_for()], vec![])];
    let got = outer_resource(body, vec![read_of("h")]);
    // The close on the next pass, and the read after the loop.
    assert_eq!(count_rule(&got, "TYPE_USE_AFTER_MOVE"), 2, "{got:?}");
}

#[test]
fn a_named_exit_of_an_outer_loop_carries_its_close_past_that_loop_only() {
    // FOR i / FOR j / IF … close(h) / EXIT FOR i / END IF / NEXT / read(h) / NEXT
    let inner = for_loop(
        "j",
        vec![if_op(
            cond(),
            vec![close_eval("h"), exit_named("i")],
            vec![],
        )],
    );
    let body = vec![inner, read_of("h")];
    // After the inner loop, still inside `i`, the EXIT never arrives: valid.
    let got = outer_resource(body.clone(), vec![]);
    assert_eq!(count_rule(&got, "TYPE_USE_AFTER_MOVE"), 0, "{got:?}");
    // After `i`, it does.
    let got = outer_resource(body, vec![read_of("h")]);
    assert_eq!(count_rule(&got, "TYPE_USE_AFTER_MOVE"), 1, "{got:?}");
}
