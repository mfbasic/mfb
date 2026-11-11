//! bug-1058: a `STATE` parameter's agreement rule judges only an argument that
//! is a resource of the parameter's base type. A wrong-type argument is the
//! argument-mismatch rule's alone — directly, through a FUNC value, and at a
//! builtin's rewritten source-companion body — while a resource that really
//! carries no STATE is still refused.

use crate::testutil::check_src_details;

fn found(src: &str) -> Vec<(String, String)> {
    check_src_details(src)
        .into_iter()
        .map(|d| (d.rule, d.detail))
        .collect()
}

const WANTS_CUR: &str = "\
IMPORT fs
TYPE Cur
  n AS Integer
END TYPE
FUNC wantsCur(x AS fs::File STATE Cur) AS Integer
  RETURN x.state.n
END FUNC
";

#[test]
fn a_wrong_type_argument_is_only_an_argument_mismatch() {
    let src = format!(
        "{WANTS_CUR}\
FUNC main AS Integer
  LET f = wantsCur
  RETURN wantsCur(1) + f(2)
END FUNC
"
    );
    let rules: Vec<String> = found(&src).into_iter().map(|(rule, _)| rule).collect();
    assert_eq!(
        rules,
        ["TYPE_CALL_ARGUMENT_MISMATCH", "TYPE_CALL_ARGUMENT_MISMATCH"]
    );
}

#[test]
fn a_wrong_type_argument_to_a_rewritten_builtin_is_only_an_argument_mismatch() {
    let src = "\
IMPORT http
FUNC main AS Integer
  http::pump(42)
  RETURN 0
END FUNC
";
    let rules: Vec<String> = found(src).into_iter().map(|(rule, _)| rule).collect();
    assert_eq!(rules, ["TYPE_CALL_ARGUMENT_MISMATCH"]);
}

#[test]
fn a_resource_with_no_state_is_still_refused() {
    let src = format!(
        "{WANTS_CUR}\
FUNC probe(x AS fs::File) AS Integer
  RETURN wantsCur(x)
END FUNC
FUNC main AS Integer
  RETURN 0
END FUNC
"
    );
    let rules: Vec<String> = found(&src).into_iter().map(|(rule, _)| rule).collect();
    assert_eq!(rules, ["TYPE_STATE_MISMATCH"]);
}
