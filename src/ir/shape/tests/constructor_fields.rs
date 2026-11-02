//! A by-field constructor names only fields the record has (bug-1250): a stray
//! name is `TYPE_UNKNOWN_FIELD` at its own line, the question a `.` read and a
//! `WITH` update ask, whether or not every real field is named as well.

use crate::testutil::check_src_details;

fn found(src: &str) -> Vec<(String, usize)> {
    check_src_details(src)
        .into_iter()
        .map(|d| (d.rule, d.line))
        .collect()
}

#[test]
fn a_stray_name_beside_every_real_field_is_an_unknown_field() {
    let src = "\
TYPE Pt
  x AS Integer
  y AS Integer
END TYPE

FUNC main() AS Integer
  LET a AS Pt = Pt[x := 1, y := 2, z := 3]
  RETURN a.x
END FUNC
";
    assert_eq!(found(src), [("TYPE_UNKNOWN_FIELD".to_string(), 7)]);
}

#[test]
fn a_stray_name_beside_some_fields_is_only_an_unknown_field() {
    // The left-out field takes its default, so no arity error follows.
    let src = "\
TYPE Pt
  x AS Integer
  y AS Integer
END TYPE

FUNC main() AS Integer
  LET a AS Pt = Pt[x := 1, w := 4]
  RETURN a.x
END FUNC
";
    assert_eq!(found(src), [("TYPE_UNKNOWN_FIELD".to_string(), 7)]);
}

#[test]
fn a_by_field_constructor_naming_only_fields_is_accepted() {
    let src = "\
TYPE Pt
  x AS Integer
  y AS Integer
END TYPE

FUNC main() AS Integer
  LET a AS Pt = Pt[y := 2]
  LET b AS Pt = Pt[x := 1, y := 2]
  RETURN a.x + b.y
END FUNC
";
    assert_eq!(found(src), []);
}
