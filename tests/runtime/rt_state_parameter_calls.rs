//! bug-1060 / bug-1061: a call meets a parameter declared `R STATE S` (or a bare
//! resource `R`) by the same relation whether the callee is a plain FUNC, a member
//! of an overload set, or a template whose OTHER parameter is generic. The
//! argument's resource base must be the parameter's; whether its `STATE` clause
//! agrees is one rule, the verifier's, applied after the callee is chosen
//! (`check_argument_state_agreement`).
//!
//! Before the fix, overload selection (`monomorph::helpers::params_match`) and
//! template inference (`Generic::Template` leaves in `registry::unify`) compared
//! the declared bare type with the argument's `R STATE S` by identity: the
//! overloaded call matched no member and kept a name the post-monomorph resolver
//! no longer knew (`SYMBOL_UNKNOWN_IDENTIFIER`), and the template call failed
//! `cannot infer template arguments from fs.File STATE Cur`.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::process::Command;

fn run(name: &str, source: &str) -> String {
    let project = common::temp_project(name, source);
    let exe = common::build_project(&project);
    let out = Command::new(&exe).output().expect("run the program");
    let _ = std::fs::remove_dir_all(&project);
    assert!(out.status.success(), "program failed");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn build_fails(name: &str, source: &str) -> String {
    let project = common::temp_project(name, source);
    let out = Command::new(common::mfb_exe())
        .arg("build")
        .arg(&project)
        .output()
        .expect("run mfb build");
    let _ = std::fs::remove_dir_all(&project);
    assert!(!out.status.success(), "build must fail");
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

const CUR: &str = "IMPORT io\nIMPORT fs\nTYPE Cur\n  n AS Integer\nEND TYPE\nTYPE Other\n  s AS String\nEND TYPE\n";

/// bug-1060: `p` is one overload set; the direct call `p(f)` sees every member and
/// picks the `STATE Cur` one, which updates the caller's state.
#[test]
fn overloaded_state_parameter_direct_call_selects_its_member() {
    let source = format!(
        "{CUR}FUNC p(x AS fs::File STATE Cur) AS Integer
  x.state.n = x.state.n + 1
  RETURN x.state.n
END FUNC
FUNC p(x AS Integer) AS Integer
  RETURN x
END FUNC
FUNC apply(fn AS FUNC(Integer) AS Integer) AS Integer
  RETURN fn(7)
END FUNC
FUNC main AS Integer
  RES f AS fs::File STATE Cur = fs::createTempFile()
  io::print(toString(apply(p)))
  io::print(toString(p(f)))
  io::print(toString(p(f)))
  RETURN 0
END FUNC
"
    );
    assert_eq!(run("ovl_state_param", &source), "7\n1\n2\n");
}

/// bug-1061: inference binds only `T`; the concrete `STATE Cur` parameter is
/// matched like a non-generic call's, and the body mutates the caller's state.
#[test]
fn template_with_concrete_state_parameter_infers_from_its_generic_argument() {
    let source = format!(
        "{CUR}FUNC bump OF T(x AS fs::File STATE Cur, v AS T) AS T
  x.state.n = x.state.n + 1
  RETURN v
END FUNC
FUNC main AS Integer
  RES f AS fs::File STATE Cur = fs::createTempFile()
  io::print(toString(bump(f, 5)))
  io::print(bump(f, \"s\"))
  io::print(toString(f.state.n))
  RETURN 0
END FUNC
"
    );
    assert_eq!(run("tmpl_state_param", &source), "5\ns\n2\n");
}

/// A bare resource parameter is the STATE opt-out for a template exactly as for a
/// plain FUNC: both accept an argument carrying `STATE Cur`.
#[test]
fn bare_resource_parameter_accepts_a_stateful_argument_generic_or_not() {
    let source = format!(
        "{CUR}FUNC bare(x AS fs::File, v AS Integer) AS Integer
  RETURN v
END FUNC
FUNC gbare OF T(x AS fs::File, v AS T) AS T
  RETURN v
END FUNC
FUNC main AS Integer
  RES f AS fs::File STATE Cur = fs::createTempFile()
  io::print(toString(bare(f, 1)))
  io::print(toString(gbare(f, 2)))
  RETURN 0
END FUNC
"
    );
    assert_eq!(run("bare_state_param", &source), "1\n2\n");
}

/// The clause still has to agree: an argument carrying a different `STATE` is the
/// verifier's `TYPE_STATE_MISMATCH` for an overloaded and a template callee, the
/// same diagnostic a plain FUNC's call gets, never an unresolved name or a failed
/// inference.
#[test]
fn a_disagreeing_state_is_a_state_mismatch_for_every_callee_kind() {
    for (name, decl, call) in [
        (
            "plain_state_mismatch",
            "FUNC p(x AS fs::File STATE Cur) AS Integer\n  RETURN x.state.n\nEND FUNC\n",
            "p(g)",
        ),
        (
            "ovl_state_mismatch",
            "FUNC p(x AS fs::File STATE Cur) AS Integer\n  RETURN x.state.n\nEND FUNC\nFUNC p(x AS Integer) AS Integer\n  RETURN x\nEND FUNC\n",
            "p(g)",
        ),
        (
            "tmpl_state_mismatch",
            "FUNC p OF T(x AS fs::File STATE Cur, v AS T) AS Integer\n  RETURN x.state.n\nEND FUNC\n",
            "p(g, 1)",
        ),
    ] {
        let source = format!(
            "{CUR}{decl}FUNC main AS Integer\n  RES g AS fs::File STATE Other = fs::createTempFile()\n  io::print(toString({call}))\n  RETURN 0\nEND FUNC\n"
        );
        let log = build_fails(name, &source);
        assert!(
            log.contains("TYPE_STATE_MISMATCH") && log.contains("carries STATE `Other`"),
            "{name}: expected the verifier's STATE agreement diagnostic, got:\n{log}"
        );
        assert!(
            !log.contains("SYMBOL_UNKNOWN_IDENTIFIER") && !log.contains("cannot infer"),
            "{name}: the callee must be chosen before the clause is judged:\n{log}"
        );
    }
}
