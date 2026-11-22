// ---------------------------------------------------------------------------
// audit/collect/source.rs — the walk's less common shapes: compiler-injected
// files, a resource acquired by reassignment, bare LET/RECOVER, STATE
// assignment, constructor and set literals, loop-nested trap classification,
// the audio/crypto capability split and an ungated LINK function.
// ---------------------------------------------------------------------------

use super::*;

fn callees(flow: &[FlowFunction], function: &str) -> Vec<(String, usize)> {
    flow.iter()
        .find(|entry| entry.function == function)
        .unwrap_or_else(|| panic!("no function `{function}`"))
        .calls
        .iter()
        .map(|call| (call.callee.clone(), call.line))
        .collect()
}

/// A compiler-injected file is not reported, yet its functions still decide the
/// fallibility of the user's calls into them.
#[test]
fn an_internal_file_is_not_reported_but_still_decides_fallibility() {
    let mut ast = project("FUNC main()\n  LET n = helper()\nEND FUNC\n");
    let mut internal = crate::ast::parse_source(
        std::path::Path::new("builtins/pkg.mfb"),
        "builtins/pkg.mfb",
        "FUNC helper() AS String\n  RETURN fs::readText(\"p\")\nEND FUNC\n",
    )
    .expect("parse");
    internal.internal = true;
    ast.files.push(internal);
    let (flow, permissions, ..) = collect_source(&ast);
    let reported: Vec<&str> = flow.iter().map(|entry| entry.function.as_str()).collect();
    assert_eq!(reported, vec!["main"]);
    assert!(permissions.is_empty(), "{:?}", permissions.len());
    assert_eq!(callees(&flow, "main"), vec![("helper".to_string(), 2)]);
    assert!(flow[0].fallible);
}

/// Two calls to the same capability-bearing builtin on one line are one
/// permission row.
#[test]
fn the_same_builtin_twice_on_one_line_is_one_permission() {
    let (_, permissions, ..) = collect_source(&project(
        "FUNC f()\n  LET s = os::getEnv(\"A\") & os::getEnv(\"B\")\nEND FUNC\n",
    ));
    let rows: Vec<(&str, usize)> = permissions
        .iter()
        .map(|permission| (permission.function.as_str(), permission.line))
        .collect();
    assert_eq!(rows, vec![("os.getEnv", 2)]);
}

/// `h = fs::open(p)` acquires a resource just as `LET h = fs::open(p)` does.
#[test]
fn a_resource_acquired_by_reassignment_is_listed() {
    let (_, _, resources, _) = collect_source(&project(
        "FUNC f()\n  MUT h = fs::open(\"a\")\n  h = fs::open(\"b\")\nEND FUNC\n",
    ));
    let rows: Vec<(&str, usize, &str, &str)> = resources
        .iter()
        .map(|resource| {
            (
                resource.name.as_str(),
                resource.line,
                resource.resource_type.as_str(),
                resource.close_op.as_str(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            ("h", 2, "fs.File", "fs.close"),
            ("h", 3, "fs.File", "fs.close")
        ]
    );
}

/// A LET without an initializer and a bare RECOVER carry no call, and the walk
/// goes on past them; a STATE assignment's value, a constructor's positional
/// argument and a set literal's elements are walked.
#[test]
fn calls_inside_state_assignment_constructor_and_set_literal_are_found() {
    let source = concat!(
        "TYPE Point\n  x AS String\n  y AS Integer\nEND TYPE\n",
        "FUNC f(h AS Integer)\n",
        "  MUT later AS Integer\n",
        "  h.state = fs::readText(\"a\")\n",
        "  LET p = Point[fs::readText(\"b\"), y := 2]\n",
        "  LET s = Set OF String { fs::readText(\"c\") }\n",
        "  TRAP(e)\n",
        "    io::print(\"x\")\n",
        "    RECOVER\n",
        "  END TRAP\n",
        "END FUNC\n",
    );
    let (flow, ..) = collect_source(&project(source));
    assert_eq!(
        callees(&flow, "f"),
        vec![
            ("fs.readText".to_string(), 7),
            ("fs.readText".to_string(), 8),
            ("fs.readText".to_string(), 9),
            ("io.print".to_string(), 11),
        ]
    );
}

/// A PROPAGATE, FAIL or valued RETURN nested in a FOR EACH (or a WHILE) in the
/// trap handler classifies the trap.
#[test]
fn a_trap_classifies_through_for_each_and_while_loops() {
    let trap = |handler: &str| {
        trap_classification(&format!(
            "FUNC f(xs AS List OF Integer) AS Integer\n  RETURN leaf()\n  TRAP(e)\n{handler}  \
             END TRAP\nEND FUNC\n"
        ))
    };
    assert_eq!(
        trap("    FOR EACH x IN xs\n      PROPAGATE\n    NEXT\n"),
        "propagates"
    );
    assert_eq!(
        trap("    FOR EACH x IN xs\n      FAIL error(1, \"x\")\n    NEXT\n"),
        "fails"
    );
    assert_eq!(
        trap("    WHILE TRUE\n      FAIL error(1, \"x\")\n    END WHILE\n"),
        "fails"
    );
    assert_eq!(
        trap("    FOR EACH x IN xs\n      RETURN x\n    NEXT\n"),
        "returns value"
    );
    assert_eq!(
        trap("    WHILE TRUE\n      RETURN 1\n    END WHILE\n"),
        "returns value"
    );
}

/// Reading the microphone is its own capability apart from playback; only the
/// entropy-drawing crypto builtins disclose randomness.
#[test]
fn audio_capture_and_crypto_randomness_are_disclosed_apart() {
    let source = concat!(
        "FUNC f()\n",
        "  RES m = audio::openInput()\n",
        "  RES o = audio::openOutput()\n",
        "  LET u = crypto::uuid4()\n",
        "  LET d = crypto::sha256(b)\n",
        "END FUNC\n",
    );
    let (_, permissions, ..) = collect_source(&project(source));
    let disclosed: Vec<(&str, &str)> = permissions
        .iter()
        .map(|permission| (permission.capability.as_str(), permission.function.as_str()))
        .collect();
    assert_eq!(
        disclosed,
        vec![
            ("audio", "audio.openOutput"),
            ("microphone", "audio.openInput"),
            ("randomness", "crypto.uuid4"),
        ]
    );
}

/// A LINK function without a SUCCESS_ON gate raises nothing, so a call to it
/// is not fallible; `toInteger` over anything this walk cannot prove an enum (a
/// nested field read, an arithmetic result) stays fallible.
#[test]
fn an_ungated_link_call_is_total_and_unproven_to_int_stays_fallible() {
    let source = concat!(
        "LINK \"libm\" AS m\n",
        "  FUNC cosine(x AS Float) AS Float\n",
        "    SYMBOL \"cos\"\n",
        "    ABI (x CDouble) AS r CDouble\n",
        "    RETURN r\n",
        "  END FUNC\n",
        "END LINK\n",
        "FUNC f(p AS Integer) AS Integer\n",
        "  LET c = m::cosine(1.0)\n",
        "  LET a = toInteger(p.x.y)\n",
        "  LET b = toInteger(1 + 2)\n",
        "  RETURN 0\n",
        "END FUNC\n",
    );
    let (flow, ..) = collect_source(&project(source));
    assert_eq!(
        callees(&flow, "f"),
        vec![("toInteger".to_string(), 10), ("toInteger".to_string(), 11)]
    );
}

fn flow_of<'a>(flow: &'a [FlowFunction], function: &str) -> &'a FlowFunction {
    flow.iter()
        .find(|entry| entry.function == function)
        .unwrap_or_else(|| panic!("no function `{function}`"))
}

fn call_rows(flow: &[FlowFunction], function: &str) -> Vec<(String, usize, String)> {
    flow_of(flow, function)
        .calls
        .iter()
        .map(|call| (call.callee.clone(), call.line, call.propagation.clone()))
        .collect()
}

/// bug-1512: a `CASE` value is evaluated when the arm is tried, so a call in one
/// (`CASE 1, toInteger("x")`, or a single-value arm such as `CASE 1 + toInteger("y")`) is a call site of the
/// function, exactly like the call in a `WHEN` guard.
#[test]
fn a_call_in_a_case_value_is_a_call_site_of_the_function() {
    let source = concat!(
        "FUNC viaPattern(n AS Integer) AS Integer\n",
        "  MATCH n\n",
        "    CASE 1, toInteger(\"x\")\n",
        "      RETURN 1\n",
        "    CASE 1 + toInteger(\"y\")\n",
        "      RETURN 2\n",
        "    CASE ELSE\n",
        "      RETURN 0\n",
        "  END MATCH\n",
        "END FUNC\n",
        "FUNC main() AS Nothing\n",
        "  LET r = viaPattern(3)\n",
        "END FUNC\n",
    );
    let (flow, ..) = collect_source(&project(source));
    assert!(flow_of(&flow, "viaPattern").fallible);
    assert_eq!(
        call_rows(&flow, "viaPattern"),
        vec![
            ("toInteger".to_string(), 3, "return".to_string()),
            ("toInteger".to_string(), 5, "return".to_string()),
        ]
    );
    assert!(flow_of(&flow, "main").fallible);
    assert_eq!(
        call_rows(&flow, "main"),
        vec![("viaPattern".to_string(), 12, "return".to_string())]
    );
}

/// bug-1512: a parameter default runs at each call that omits the argument, so
/// the omitting call is the fallible one: the caller that omits it is fallible
/// and lists the call; the declaring function (whose body fails nowhere) and a
/// caller that supplies the argument are not.
#[test]
fn a_call_omitting_a_parameter_with_a_fallible_default_is_fallible() {
    let source = concat!(
        "FUNC viaDefault(n AS Integer = toInteger(\"x\")) AS Integer\n",
        "  RETURN n\n",
        "END FUNC\n",
        "FUNC callsDefault() AS Integer\n",
        "  RETURN viaDefault()\n",
        "END FUNC\n",
        "FUNC supplies() AS Integer\n",
        "  RETURN viaDefault(1)\n",
        "END FUNC\n",
        "FUNC suppliesNamed() AS Integer\n",
        "  RETURN viaDefault(n := 1)\n",
        "END FUNC\n",
        "FUNC outer() AS Integer\n",
        "  RETURN callsDefault()\n",
        "END FUNC\n",
    );
    let (flow, ..) = collect_source(&project(source));
    assert!(!flow_of(&flow, "viaDefault").fallible);
    assert!(flow_of(&flow, "callsDefault").fallible);
    assert_eq!(
        call_rows(&flow, "callsDefault"),
        vec![("viaDefault".to_string(), 5, "return".to_string())]
    );
    assert!(!flow_of(&flow, "supplies").fallible);
    assert!(!flow_of(&flow, "suppliesNamed").fallible);
    assert!(flow_of(&flow, "outer").fallible);
}

/// bug-1512: a function-level `TRAP` handler does not cover its own body, so an
/// error raised there goes to the caller: its calls are `-> return`, while the
/// calls the handler does cover (the function body's) stay `-> trap`.
#[test]
fn a_call_in_a_function_trap_body_is_labelled_return() {
    let source = concat!(
        "FUNC trapBodyCall() AS Integer\n",
        "  RETURN toInteger(\"q\")\n",
        "TRAP(e)\n",
        "  RETURN toInteger(\"r\")\n",
        "END TRAP\n",
        "END FUNC\n",
    );
    let (flow, ..) = collect_source(&project(source));
    assert_eq!(
        call_rows(&flow, "trapBodyCall"),
        vec![
            ("toInteger".to_string(), 2, "trap".to_string()),
            ("toInteger".to_string(), 4, "return".to_string()),
        ]
    );
}

/// bug-1742: a call through a function value (a `FUNC` parameter) names no
/// built-in and no function of the project, so it can run anything, including a
/// function that raises: it is a fallible call, and so is every caller up the
/// chain. A direct call to a total function stays total.
#[test]
fn a_call_through_a_function_value_is_fallible() {
    let source = concat!(
        "FUNC callsParam(f AS FUNC(String) AS Integer) AS Integer\n",
        "  RETURN f(\"x\")\n",
        "END FUNC\n",
        "FUNC parse(s AS String) AS Integer\n",
        "  RETURN toInteger(s)\n",
        "END FUNC\n",
        "FUNC caller() AS Integer\n",
        "  RETURN callsParam(parse)\n",
        "END FUNC\n",
        "FUNC total(n AS Integer) AS Integer\n",
        "  RETURN n\n",
        "END FUNC\n",
        "FUNC callsTotal() AS Integer\n",
        "  RETURN total(1)\n",
        "END FUNC\n",
    );
    let (flow, ..) = collect_source(&project(source));
    assert!(flow_of(&flow, "callsParam").fallible);
    assert_eq!(
        call_rows(&flow, "callsParam"),
        vec![("f".to_string(), 2, "return".to_string())]
    );
    assert!(flow_of(&flow, "caller").fallible);
    assert_eq!(
        call_rows(&flow, "caller"),
        vec![("callsParam".to_string(), 8, "return".to_string())]
    );
    assert!(!flow_of(&flow, "callsTotal").fallible);
}

/// bug-1742: a binding is a function value whatever it is called: a parameter or
/// local named like a total function of the project does not make a call through
/// it that function.
#[test]
fn a_binding_named_like_a_total_function_is_still_a_function_value() {
    let source = concat!(
        "FUNC total(n AS Integer) AS Integer\n",
        "  RETURN n\n",
        "END FUNC\n",
        "FUNC viaParam(total AS FUNC(Integer) AS Integer) AS Integer\n",
        "  RETURN total(1)\n",
        "END FUNC\n",
        "FUNC viaLocal() AS Integer\n",
        "  LET total = LAMBDA(n AS Integer) -> n\n",
        "  RETURN total(1)\n",
        "END FUNC\n",
        "FUNC viaLambdaParam() AS Integer\n",
        "  LET apply = LAMBDA(total AS FUNC(Integer) AS Integer) -> total(1)\n",
        "  RETURN 0\n",
        "END FUNC\n",
        "FUNC direct() AS Integer\n",
        "  RETURN total(1)\n",
        "END FUNC\n",
    );
    let (flow, ..) = collect_source(&project(source));
    assert!(flow_of(&flow, "viaParam").fallible);
    assert!(flow_of(&flow, "viaLocal").fallible);
    assert!(flow_of(&flow, "viaLambdaParam").fallible);
    assert!(!flow_of(&flow, "direct").fallible);
}

/// bug-1742: a call to an imported package's function has no body for the audit
/// to inspect (it does not reconstruct imported bodies), and the interface
/// carries no error information, so the call is fallible rather than total.
#[test]
fn a_call_to_an_imported_package_function_is_fallible() {
    let source = concat!(
        "IMPORT ap\n",
        "FUNC main() AS Integer\n",
        "  RETURN ap::hello(\"x\")\n",
        "END FUNC\n",
    );
    let (flow, ..) = collect_source(&project(source));
    assert!(flow_of(&flow, "main").fallible);
    assert_eq!(
        call_rows(&flow, "main"),
        vec![("ap.hello".to_string(), 3, "return".to_string())]
    );
}
