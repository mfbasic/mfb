//! bug-1547: a collection literal emits a bounded amount of code per element.
//!
//! A `Set` literal, and a `Map` literal whose keys can collide at run time, inlined a
//! complete hash insert (probe, grow, write) once per element: about 690-770
//! instructions each, so a 1000-element `Set` literal made a multi-megabyte executable.
//! A `Set` literal of constants is now laid out packed, as a `Map` literal of distinct
//! constant keys is; every other one evaluates its operands and then runs ONE emitted
//! insert in a loop. The instruction counts are the `-vv` profile's `lower_function`
//! row for the function holding the literal.

#[path = "../common/mod.rs"]
mod common;

use std::path::Path;
use std::process::Command;

/// The instruction count of `big` in the `-vv` "largest lower_function" table.
fn big_instructions(project: &Path) -> f64 {
    let output = Command::new(common::mfb_exe())
        .args(["build", "-vv"])
        .arg(project)
        .output()
        .expect("run mfb build -vv");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "build failed:\n{text}");
    let table = text
        .split("largest lower_function")
        .nth(1)
        .unwrap_or_else(|| panic!("no `largest lower_function` table:\n{text}"));
    table
        .lines()
        .skip(1)
        .find_map(|line| {
            let mut words = line.split_whitespace();
            let count = words.next()?.parse().ok()?;
            (words.next()? == "big").then_some(count)
        })
        .unwrap_or_else(|| panic!("no `big` row in the table:\n{text}"))
}

/// `big(k)` binds one literal of `n` elements: `literal(n)`.
fn source(literal: &str) -> String {
    format!(
        "IMPORT io\n\nFUNC big(k AS Integer) AS Integer\n  LET s = {literal}\n  \
RETURN len(s)\nEND FUNC\n\nFUNC main() AS Nothing\n  io::print(toString(big(3)))\nEND FUNC\n"
    )
}

fn elements(n: u64, element: &dyn Fn(u64) -> String) -> String {
    (0..n).map(element).collect::<Vec<_>>().join(", ")
}

/// The instructions `big` gains per element between 100 and 400 elements is at most
/// `bound`.
fn assert_per_element(name: &str, bound: f64, literal: &dyn Fn(u64) -> String) {
    let count = |n: u64| {
        big_instructions(&common::temp_project(
            &format!("{name}_{n}"),
            &source(&literal(n)),
        ))
    };
    let (small, large) = (count(100), count(400));
    let per_element = (large - small) / 300.0;
    eprintln!("{name}: 100 elements: {small}; 400: {large}; {per_element:.1} per element");
    assert!(
        per_element <= bound,
        "bug-1547: `big` took {small} instructions at 100 elements and {large} at 400: \
         {per_element:.1} per element, over the bound of {bound}. An inlined insert per \
         element is several hundred."
    );
}

#[test]
fn a_constant_set_literal_is_laid_out_like_a_constant_map_literal() {
    assert_per_element("literal_const_set", 80.0, &|n| {
        format!("Set OF Integer {{ {} }}", elements(n, &|i| i.to_string()))
    });
}

#[test]
fn a_constant_set_literal_with_repeats_is_packed_too() {
    assert_per_element("literal_repeat_set", 80.0, &|n| {
        format!(
            "Set OF Integer {{ {} }}",
            elements(n, &|i| (i / 2).to_string())
        )
    });
}

#[test]
fn a_computed_set_literal_shares_one_insert() {
    assert_per_element("literal_computed_set", 40.0, &|n| {
        format!(
            "Set OF Integer {{ {} }}",
            elements(n, &|i| format!("k + {i}"))
        )
    });
}

#[test]
fn a_computed_string_set_literal_shares_one_insert() {
    // The element's own work (`toString` into a temporary that is freed at the end of
    // the statement) is what a `List` literal of the same elements costs too.
    assert_per_element("literal_string_set", 120.0, &|n| {
        format!(
            "Set OF String {{ {} }}",
            elements(n, &|i| format!("toString(k + {i})"))
        )
    });
}

#[test]
fn a_checked_map_literal_shares_one_insert() {
    assert_per_element("literal_checked_map", 60.0, &|n| {
        format!(
            "Map OF Integer TO Integer {{ {} }}",
            elements(n, &|i| format!("k + {i} := k"))
        )
    });
}

/// The values the literals build: source order, first-occurrence duplicate collapse,
/// bitwise `Float` identity, exact blocks, and bug-847's collision raise.
#[test]
fn literals_keep_their_values_order_collapse_and_collision_raise() {
    let source = r#"IMPORT collections
IMPORT io

TYPE P
  a AS Integer
  s AS String
END TYPE

FUNC ints(s AS Set OF Integer) AS String
  MUT out AS String = ""
  FOR EACH x IN s
    out = out & toString(x) & " "
  NEXT
  RETURN out
END FUNC

FUNC strs(s AS Set OF String) AS String
  MUT out AS String = ""
  FOR EACH x IN s
    out = out & x & " "
  NEXT
  RETURN out
END FUNC

FUNC pairs(m AS Map OF String TO String) AS String
  MUT out AS String = ""
  FOR EACH k IN collections::keys(m)
    out = out & k & "=" & collections::get(m, k) & " "
  NEXT
  RETURN out
END FUNC

FUNC note(x AS Integer) AS Integer
  io::print("eval " & toString(x))
  RETURN x
END FUNC

FUNC word(x AS Integer) AS String
  RETURN "w" & toString(x)
END FUNC

FUNC collide(k AS Integer) AS Integer
  LET m = Map OF Integer TO String { k := word(k), 7 := word(7), 3 := word(1) } TRAP(e)
    io::print("trapped " & toString(e.code))
    RETURN -1
  END TRAP
  RETURN len(m)
END FUNC

FUNC main AS Integer
  LET constant = Set OF Integer { 5, -2, 9, 5, 0, -2, 7 }
  io::print(toString(len(constant)) & ": " & ints(constant))
  io::print(toString(collections::contains(constant, -2)) & " " & toString(collections::contains(constant, 3)))
  LET computed = Set OF Integer { note(4), note(1), note(4), 8, note(2), 8 }
  io::print(toString(len(computed)) & ": " & ints(computed))
  io::print(toString(collections::contains(computed, 8)) & " " & toString(collections::contains(computed, 3)))
  LET names = Set OF String { "b", "a", "b", "", "ccc", "a" }
  io::print(toString(len(names)) & ": " & strs(names))
  LET built = Set OF String { word(2), "x", word(10), word(2), "a longer constant element" }
  io::print(toString(len(built)) & ": " & strs(built))
  LET zeros = Set OF Float { 0.0, -0.0, 1.0, 1.00, 1e0, -1.0 }
  io::print(toString(len(zeros)))
  LET records = Set OF P { P[a := 1, s := word(1)], P[a := 2, s := "two"], P[a := 1, s := word(1)] }
  io::print(toString(len(records)) & " " & toString(collections::contains(records, P[a := 2, s := "two"])))
  MUT grown = Set OF Integer { 1, 2, 3 }
  grown = collections::add(grown, 4)
  io::print(toString(len(grown)) & ": " & ints(grown))
  LET table = Map OF String TO String { word(3) := "c", "plain" := word(4), word(1) := word(1) & "!" }
  io::print(toString(len(table)) & ": " & pairs(table))
  io::print(toString(collide(5)))
  io::print(toString(collide(7)))
  RETURN 0
END FUNC
"#;
    let project = common::temp_project("literal_values", source);
    let executable = common::build_project(&project);
    let output = Command::new(&executable).output().expect("run program");
    assert!(
        output.status.success(),
        "program failed: {}\n{}",
        common::exit_description(&output.status),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "5: 5 -2 9 0 7 \n\
         TRUE FALSE\n\
         eval 4\neval 1\neval 4\neval 2\n\
         4: 4 1 8 2 \n\
         TRUE FALSE\n\
         4: b a  ccc \n\
         4: w2 x w10 a longer constant element \n\
         4\n\
         2 TRUE\n\
         4: 1 2 3 4 \n\
         3: w3=c plain=w4 w1=w1! \n\
         3\n\
         trapped 77050002\n-1\n"
    );
}
