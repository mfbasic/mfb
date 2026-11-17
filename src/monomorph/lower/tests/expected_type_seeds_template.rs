//! bug-1881: the type a call's position carries seeds a template parameter the
//! call's arguments leave `Unknown`; the arguments still decide first.

use super::*;

const FIRST: &str = "\
FUNC first OF T(xs AS List OF T) AS List OF T
  RETURN xs
END FUNC
";

fn instances(src: &str) -> Vec<String> {
    let project = monomorphize(src).expect("monomorphizes");
    function_names(&project)
        .into_iter()
        .filter(|n| n.starts_with("first$"))
        .collect()
}

#[test]
fn an_empty_literal_takes_its_element_type_from_the_declared_type() {
    for position in [
        "LET s AS List OF Integer = first([])",
        "MUT s AS List OF Integer = [3]\n  s = first([])",
    ] {
        let src = format!("{FIRST}FUNC main() AS Nothing\n  {position}\nEND FUNC\n");
        assert_eq!(instances(&src), vec!["first$Integer"], "{position}");
    }
    let returned = format!("{FIRST}FUNC f() AS List OF Integer\n  RETURN first([])\nEND FUNC\n");
    assert_eq!(instances(&returned), vec!["first$Integer"]);
}

#[test]
fn the_arguments_decide_before_the_seed() {
    // `[1]` fixes `T := Integer`; the declared `List OF String` does not re-type it.
    let src = format!(
        "{FIRST}FUNC main() AS Nothing\n  LET s AS List OF String = first([1])\nEND FUNC\n"
    );
    assert_eq!(instances(&src), vec!["first$Integer"]);
}

#[test]
fn a_call_with_no_expected_type_keeps_the_unknown_instance() {
    let src = format!("{FIRST}FUNC main() AS Nothing\n  LET n = len(first([]))\nEND FUNC\n");
    assert_eq!(instances(&src), vec!["first$Unknown"]);
}
