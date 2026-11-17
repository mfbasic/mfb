//! bug-1155: a module-level initializer that can start a thread is refused
//! (TYPE_MODULE_INIT_STARTS_THREAD). Each worker re-runs the module-level
//! initializers, so such an initializer would start a chain of workers.

use super::*;

const RULE: &str = "TYPE_MODULE_INIT_STARTS_THREAD";
const THREAD: &str = "Thread OF Integer TO Integer";
const ENTRY: &str = "ISOLATED FUNC(ThreadWorker OF Integer TO Integer, Integer) AS Integer";

fn call(target: &str, args: Vec<IrValue>, ty: &str) -> IrValue {
    IrValue::Call {
        target: target.to_string(),
        args,
        type_: ParameterType::parse(ty),
        loc: IrSourceLoc::default(),
    }
}

fn function_ref(name: &str, ty: &str) -> IrValue {
    IrValue::FunctionRef {
        name: name.to_string(),
        type_: ParameterType::parse(ty),
    }
}

/// `thread::start(work, 7)`.
fn start_work() -> IrValue {
    call(
        "thread.start",
        vec![function_ref("work", ENTRY), int_const("7")],
        THREAD,
    )
}

/// The isolated entry, plus `spawn() AS Thread…`, which starts it.
fn entry_and_spawner() -> Vec<IrFunction> {
    let mut work = func_returns(
        "work",
        "Integer",
        vec![
            param("worker", "ThreadWorker OF Integer TO Integer", None),
            param("n", "Integer", None),
        ],
        vec![ret(IrValue::Local("n".to_string()))],
    );
    work.isolated = true;
    let spawn = func_returns("spawn", THREAD, vec![], vec![ret(start_work())]);
    vec![work, spawn]
}

fn with_binding(functions: Vec<IrFunction>, ty: &str, value: IrValue) -> IrProject {
    let mut p = project(functions, vec![]);
    p.bindings = vec![binding("g", ty, Some(value), false, true)];
    p
}

#[test]
fn a_module_level_thread_start_is_refused() {
    expect_rule(
        &with_binding(entry_and_spawner(), THREAD, start_work()),
        RULE,
    );
}

#[test]
fn a_thread_start_reached_through_a_called_function_is_refused() {
    let p = with_binding(entry_and_spawner(), THREAD, call("spawn", vec![], THREAD));
    let diags = collect_diagnostics(&p);
    let diag = diags
        .iter()
        .find(|d| d.rule == RULE)
        .unwrap_or_else(|| panic!("expected {RULE}, got {:?}", rules(&p)));
    assert!(diag.detail.contains("`spawn`"), "{}", diag.detail);
}

#[test]
fn a_function_that_starts_a_thread_is_not_refused() {
    // The same start inside a function (`main`, or any other) is the remedy.
    expect_no_rule(&project(entry_and_spawner(), vec![]), RULE);
}

#[test]
fn storing_a_function_that_starts_a_thread_is_not_starting_one() {
    let p = with_binding(
        entry_and_spawner(),
        &format!("FUNC() AS {THREAD}"),
        function_ref("spawn", &format!("FUNC() AS {THREAD}")),
    );
    expect_no_rule(&p, RULE);
}

#[test]
fn a_function_handed_to_a_call_may_be_run_by_it() {
    // `invoke(f)` calls its parameter; handed `spawn`, it starts a thread.
    let mut functions = entry_and_spawner();
    let callable = format!("FUNC() AS {THREAD}");
    functions.push(func_returns(
        "invoke",
        THREAD,
        vec![param("f", &callable, None)],
        vec![ret(call("f", vec![], THREAD))],
    ));
    let p = with_binding(
        functions,
        THREAD,
        call("invoke", vec![function_ref("spawn", &callable)], THREAD),
    );
    expect_rule(&p, RULE);
}

#[test]
fn a_call_through_a_parameter_is_not_a_call_to_a_same_named_function() {
    // `relay(spawn)` calls its PARAMETER named `spawn`, not the top-level
    // `spawn`; handed a function that starts nothing, it starts nothing.
    let mut functions = entry_and_spawner();
    let callable = "FUNC() AS Integer";
    functions.push(func_returns(
        "relay",
        "Integer",
        vec![param("spawn", callable, None)],
        vec![ret(call("spawn", vec![], "Integer"))],
    ));
    functions.push(func_returns(
        "quiet",
        "Integer",
        vec![],
        vec![ret(int_const("1"))],
    ));
    let p = with_binding(
        functions,
        "Integer",
        call("relay", vec![function_ref("quiet", callable)], "Integer"),
    );
    expect_no_rule(&p, RULE);
}

#[test]
fn a_package_callee_is_named_as_its_author_spells_it() {
    // On the merged project a package function carries its identity prefix.
    let mut functions = entry_and_spawner();
    functions[1].name = "b786584193dd8888.spawner.spawn".to_string();
    let p = with_binding(
        functions,
        THREAD,
        call("b786584193dd8888.spawner.spawn", vec![], THREAD),
    );
    let detail = check(&p).expect_err("the initializer starts a thread");
    // The merged gate keeps the diagnostic's location (bug-1062); this binding
    // carries a file and no line.
    assert!(
        detail.starts_with(&format!("src/main.mfb: {RULE}: ")),
        "{detail}"
    );
    assert!(detail.contains("(through `spawner::spawn`)"), "{detail}");
}

/// bug-1764: `viaLambda(n)` binds a lambda that calls `spawn` to a local and calls the local.
/// The call names a local, not a project function, so the lambda is reached only because the
/// body that calls through a local holds it.
fn lambda_functions(call_the_local: bool) -> Vec<IrFunction> {
    let callable = format!("FUNC() AS {THREAD}");
    let mut functions = entry_and_spawner();
    functions.push(func_returns(
        "lambda0",
        THREAD,
        vec![],
        vec![ret(call("spawn", vec![], THREAD))],
    ));
    let held = IrValue::Closure {
        name: "lambda0".to_string(),
        type_: ParameterType::parse(&callable),
        captures: vec![],
    };
    let tail = if call_the_local {
        ret(call("f", vec![], THREAD))
    } else {
        ret(call("spawn", vec![], THREAD))
    };
    functions.push(func_returns(
        "viaLambda",
        THREAD,
        vec![],
        vec![bind("f", &callable, Some(held), true, false), tail],
    ));
    functions
}

#[test]
fn a_thread_start_reached_through_a_lambda_held_in_a_local_and_called_is_refused() {
    let p = with_binding(
        lambda_functions(true),
        THREAD,
        call("viaLambda", vec![], THREAD),
    );
    let diags = collect_diagnostics(&p);
    let diag = diags
        .iter()
        .find(|d| d.rule == RULE)
        .unwrap_or_else(|| panic!("expected {RULE}, got {:?}", rules(&p)));
    assert!(diag.detail.contains("`viaLambda`"), "{}", diag.detail);
}

#[test]
fn a_lambda_held_in_a_local_and_never_called_is_not_run() {
    // The same body, but it calls `spawn` directly instead of the local: it still starts a
    // thread, so this is refused for that call. The control is the body that stores the
    // lambda and calls nothing that starts one.
    let mut functions = lambda_functions(false);
    let callable = format!("FUNC() AS {THREAD}");
    functions.push(func_returns(
        "storesOnly",
        "Integer",
        vec![],
        vec![
            bind(
                "f",
                &callable,
                Some(IrValue::Closure {
                    name: "lambda0".to_string(),
                    type_: ParameterType::parse(&callable),
                    captures: vec![],
                }),
                true,
                false,
            ),
            ret(int_const("1")),
        ],
    ));
    let p = with_binding(functions, "Integer", call("storesOnly", vec![], "Integer"));
    expect_no_rule(&p, RULE);
}
