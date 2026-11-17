//! bug-1506: `ProjectView` is read off the AST and the HIR by two scans, and both must see
//! EVERY expression position a function or a `MATCH` carries — a function-level `TRAP`
//! body, a parameter default, a `WHEN` guard and a `CASE` value (a literal arm and a
//! `CASE a, b` arm). A gated builtin whose only call sits in one of them is otherwise never
//! injected, and the build stops with an unlocated "NIR call target does not resolve".

use super::*;

/// One probe per position. Each callee, constructed record and annotated type below is
/// spelled in exactly one position, so a position the scan skips shows up by name.
const POSITIONS: &str = "\
IMPORT io

FUNC withDefaults(
  x AS Integer = inDefault(DefaultMade[1]),
  f AS FUNC(DefaultLamTy) AS Integer = LAMBDA(q AS DefaultLamTy) -> 1
) AS Integer
  RETURN x
END FUNC

FUNC matched(n AS Integer) AS Integer
  MATCH n
    CASE 0 + inCaseLiteral(CaseLiteralMade[1]) : RETURN 1
    CASE 1, inCaseOneOf(CaseOneOfMade[1]), apply(LAMBDA(q AS CaseLamTy) -> 1, 2) : RETURN 2
    CASE 3 WHEN inGuard(GuardMade[1]) > 0 AND apply(LAMBDA(q AS GuardLamTy) -> 1, 2) > 0 : RETURN 3
    CASE ELSE : RETURN 4
  END MATCH
END FUNC

FUNC main() AS Integer
  RETURN 0
TRAP(e)
  LET t AS TrapTy = TrapMade[1]
  io::print(inTrap(t))
  RETURN 1
END TRAP
END FUNC
";

const CALLEES: [&str; 5] = [
    "inDefault",
    "inCaseLiteral",
    "inCaseOneOf",
    "inGuard",
    "inTrap",
];

const MADE: [&str; 5] = [
    "DefaultMade",
    "CaseLiteralMade",
    "CaseOneOfMade",
    "GuardMade",
    "TrapMade",
];

const ANNOTATED: [&str; 4] = ["DefaultLamTy", "CaseLamTy", "GuardLamTy", "TrapTy"];

fn assert_sees_every_position(view: &ProjectView, domain: &str) {
    for callee in CALLEES {
        assert!(
            view.references_any(&[callee]),
            "{domain}: the call to `{callee}` is never seen"
        );
    }
    for made in MADE {
        assert!(
            view.constructs_any(&[made]),
            "{domain}: the construction of `{made}` is never seen"
        );
    }
    for annotated in ANNOTATED {
        assert!(
            view.names_any(&[annotated]),
            "{domain}: the annotation `{annotated}` is never seen"
        );
    }
}

#[test]
fn the_ast_scan_sees_every_expression_position() {
    let ast = crate::testutil::project_from_src(POSITIONS);
    assert_sees_every_position(&ProjectView::of_ast(&ast), "AST");
}

#[test]
fn the_hir_scan_sees_every_expression_position() {
    let ast = crate::testutil::project_from_src(POSITIONS);
    assert_sees_every_position(&ProjectView::of_hir(&crate::hir::elaborate(&ast)), "HIR");
}
