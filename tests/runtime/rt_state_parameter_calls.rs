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
/// verifier's `TYPE_STATE_MISMATCH` for a template callee, the same diagnostic a
/// plain FUNC's call gets, never a failed inference. (An overloaded callee
/// selects by the full signature, `STATE` included, so a disagreeing state
/// matches no member: bug-1200's
/// `an_argument_state_matching_no_member_is_the_ordinary_no_match`.)
#[test]
fn a_disagreeing_state_is_a_state_mismatch_for_every_callee_kind() {
    for (name, decl, call) in [
        (
            "plain_state_mismatch",
            "FUNC p(x AS fs::File STATE Cur) AS Integer\n  RETURN x.state.n\nEND FUNC\n",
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

/// bug-1200 (owner ruling 2026-11-01: "the full signature should be used"): an
/// overload's identity is its full signature, each parameter's `STATE` clause
/// included, so two members that differ only by `STATE` coexist, and a call picks
/// the member whose `STATE` is the argument's.
const AB: &str = "IMPORT io\nIMPORT fs\nTYPE A\n  n AS Integer\nEND TYPE\nTYPE B\n  s AS String\nEND TYPE\nTYPE C\n  f AS Boolean\nEND TYPE\nFUNC p(x AS fs::File STATE A) AS String\n  RETURN \"A\"\nEND FUNC\nFUNC p(x AS fs::File STATE B) AS String\n  RETURN \"B\"\nEND FUNC\n";

#[test]
fn overloads_differing_only_by_state_coexist_and_select_by_the_arguments_state() {
    let source = format!(
        "{AB}FUNC main AS Integer
  RES fa AS fs::File STATE A = fs::createTempFile()
  RES fb AS fs::File STATE B = fs::createTempFile()
  io::print(p(fa) & p(fb) & p(fb) & p(fa))
  RETURN 0
END FUNC
"
    );
    assert_eq!(run("ovl_by_state", &source), "ABBA\n");
}

/// A bare resource member beside a stateful one is a distinct signature too.
/// Selection does not rank: an argument of the stateful member's `STATE` matches
/// both (`TYPE_OVERLOAD_AMBIGUOUS`), any other state only the bare one.
#[test]
fn a_bare_member_beside_a_stateful_one_accepts_every_other_state() {
    let decl = "IMPORT io\nIMPORT fs\nTYPE A\n  n AS Integer\nEND TYPE\nTYPE B\n  s AS String\nEND TYPE\nFUNC p(x AS fs::File STATE A) AS String\n  RETURN \"A\"\nEND FUNC\nFUNC p(x AS fs::File) AS String\n  RETURN \"bare\"\nEND FUNC\n";
    let source = format!(
        "{decl}FUNC main AS Integer\n  RES fb AS fs::File STATE B = fs::createTempFile()\n  io::print(p(fb))\n  RETURN 0\nEND FUNC\n"
    );
    assert_eq!(run("ovl_bare_beside_state", &source), "bare\n");
    let log = build_fails(
        "ovl_bare_beside_state_ambiguous",
        &format!(
            "{decl}FUNC main AS Integer\n  RES fa AS fs::File STATE A = fs::createTempFile()\n  io::print(p(fa))\n  RETURN 0\nEND FUNC\n"
        ),
    );
    assert!(log.contains("TYPE_OVERLOAD_AMBIGUOUS"), "{log}");
}

/// The same STATE twice is still one signature declared twice.
#[test]
fn overloads_with_the_same_state_are_still_duplicates() {
    let source = format!(
        "{AB}FUNC p(x AS fs::File STATE A) AS String\n  RETURN \"A2\"\nEND FUNC\nFUNC main AS Integer\n  RETURN 0\nEND FUNC\n"
    );
    let log = build_fails("ovl_same_state_dup", &source);
    assert!(
        log.contains("SYMBOL_DUPLICATE_TOP_LEVEL"),
        "a repeated full signature is a duplicate:\n{log}"
    );
}

/// A call whose argument STATE matches no member is the ordinary no-match
/// diagnostic, the one a call matching no member by type gets.
#[test]
fn an_argument_state_matching_no_member_is_the_ordinary_no_match() {
    let ordinary = build_fails(
        "ovl_type_no_match",
        &format!("{AB}FUNC main AS Integer\n  io::print(p(1.5))\n  RETURN 0\nEND FUNC\n"),
    );
    let by_state = build_fails(
        "ovl_state_no_match",
        &format!(
            "{AB}FUNC main AS Integer\n  RES fc AS fs::File STATE C = fs::createTempFile()\n  io::print(p(fc))\n  RETURN 0\nEND FUNC\n"
        ),
    );
    let rule = |log: &str| {
        log.lines()
            .find(|line| line.contains(" error["))
            .and_then(|line| line.split(" error[").nth(1))
            .map(str::to_string)
    };
    assert!(
        rule(&ordinary).is_some() && !ordinary.contains("SYMBOL_DUPLICATE_TOP_LEVEL"),
        "the type no-match must be diagnosed, the STATE pair declared once each:\n{ordinary}"
    );
    assert_eq!(
        rule(&by_state),
        rule(&ordinary),
        "a STATE no-match must be the ordinary no-match diagnostic:\n{by_state}"
    );
}

/// bug-1200 across a package boundary: an `EXPORT`ed pair that differs only by
/// `STATE` exports two symbols, and an importer's call selects by its argument's
/// `STATE` by the same rule as a same-project call.
#[test]
fn an_exported_pair_differing_only_by_state_selects_by_state_in_the_importer() {
    let root = common::temp_project(
        "ovl_by_state_import",
        "IMPORT io\nIMPORT fs\nIMPORT sp\nFUNC main AS Integer\n  RES fa AS fs::File STATE sp::A = fs::createTempFile()\n  RES fb AS fs::File STATE sp::B = fs::createTempFile()\n  io::print(sp::p(fb) & sp::p(fa))\n  RETURN 0\nEND FUNC\n",
    );
    let package = root.join("packages").join("sp");
    std::fs::create_dir_all(package.join("src")).expect("package src dir");
    std::fs::write(
        package.join("project.json"),
        "{\"name\":\"sp\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"package\",\
         \"description\":\"bug-1200 fixture package\",\
         \"sources\":[{\"root\":\"src\",\"role\":\"lib\",\"include\":[\"**/*.mfb\"]}],\
         \"targets\":[\"native\"]}\n",
    )
    .expect("write package manifest");
    std::fs::write(
        package.join("src").join("lib.mfb"),
        "IMPORT fs\nEXPORT TYPE A\n  n AS Integer\nEND TYPE\nEXPORT TYPE B\n  s AS String\nEND TYPE\nEXPORT FUNC p(x AS fs::File STATE A) AS String\n  RETURN \"A\"\nEND FUNC\nEXPORT FUNC p(x AS fs::File STATE B) AS String\n  RETURN \"B\"\nEND FUNC\n",
    )
    .expect("write package source");
    let manifest = root.join("project.json");
    let text = std::fs::read_to_string(&manifest).expect("read project.json");
    let text = text.replacen(
        "\"targets\":[\"native\"]",
        "\"targets\":[\"native\"],\"packages\":[{\"name\":\"sp\",\"version\":\"=0.1.0\",\
         \"source\":\"file:packages/sp\",\"direct\":true,\"requiredBy\":[]}]",
        1,
    );
    std::fs::write(&manifest, text).expect("write project.json");
    let exe = common::build_project(&root);
    let out = Command::new(&exe).output().expect("run the program");
    let _ = std::fs::remove_dir_all(&root);
    assert!(out.status.success(), "program failed");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "BA\n");
}
