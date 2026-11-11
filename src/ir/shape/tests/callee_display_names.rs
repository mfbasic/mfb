//! bug-936: a diagnostic names the callee as the source wrote it, never a name
//! a compiler pass rewrote the call to — a wrong-arity `collections::` call is
//! not rewritten to an instance of its source-generic body, and a STATE
//! disagreement at a builtin's source-companion body names the builtin.

use crate::testutil::check_src_details;

fn found(src: &str, rule: &str) -> Vec<String> {
    check_src_details(src)
        .into_iter()
        .filter(|d| d.rule == rule)
        .map(|d| d.detail)
        .collect()
}

#[test]
fn a_wrong_arity_collections_call_keeps_its_public_name() {
    let src = "\
IMPORT collections
FUNC main() AS Integer
  LET m AS Map OF String TO Integer = Map OF String TO Integer { \"a\" := 1 }
  LET xs AS List OF Integer = [1, 2]
  LET r = collections::merge(m, m)
  LET p = collections::partition(xs)
  LET s = collections::sortBy(xs)
  RETURN 0
END FUNC
";
    assert_eq!(
        found(src, "TYPE_CALL_ARITY_MISMATCH"),
        [
            "Call to `collections.merge` has 2 argument(s), expected 3.",
            "Call to `collections.partition` has 1 argument(s), expected 2.",
            "Call to `collections.sortBy` has 1 argument(s), expected 2.",
        ]
    );
}

#[test]
fn a_state_disagreement_at_a_rewritten_builtin_names_the_builtin() {
    let src = "\
IMPORT http
FUNC probe(s AS http::Stream) AS Boolean
  RETURN http::ready(s)
END FUNC
FUNC main() AS Integer
  RETURN 0
END FUNC
";
    let details = found(src, "TYPE_STATE_MISMATCH");
    assert_eq!(details.len(), 1, "{details:?}");
    assert!(
        details[0].starts_with("Argument 1 for `http.ready` is declared `STATE "),
        "{details:?}"
    );
}
