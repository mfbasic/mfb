//! bug-1021: a by-field record constructor may name SOME of the fields; each field it
//! leaves out takes its default — the value an uninitialized `MUT x AS T` holds.
//! A positional constructor keeps requiring every field, an unknown field name keeps
//! its diagnostics, and an omitted field with no default is refused, naming it.

#[path = "../common/mod.rs"]
mod common;

use std::process::Command;

use common::{build_project, build_project_opt, mfb_exe, run_with_stdin, temp_project};

const RUN: &str = "IMPORT io
IMPORT color
IMPORT collections

ENUM Mode
  Slow, Fast
END ENUM

TYPE Inner
  n AS Integer
  s AS String
END TYPE

TYPE Ck
  name AS String
  value AS String
  port AS Integer
  secure AS Boolean
  ratio AS Float
  fx AS Fixed
  mo AS Money
  by AS Byte
  mode AS Mode
  inner AS Inner
  xs AS List OF Integer
  m AS Map OF String TO Integer
  st AS Set OF String
  col AS color::Color
  at AS AttributedString
END TYPE

TYPE Duo OF (A, B)
  first AS A
  second AS B
END TYPE

TYPE Sq
  side AS Integer
  tag AS String
END TYPE

TYPE Ci
  r AS Integer
END TYPE

UNION Shape
  Sq
  Ci
END UNION

FUNC show(c AS Ck) AS String
  RETURN c.name & \"|\" & c.value & \"|\" & toString(c.port) & \"|\" & toString(c.secure) & \"|\" & toString(c.ratio) & \"|\" & toString(c.fx) & \"|\" & toString(c.mo) & \"|\" & toString(c.by) & \"|\" & toString(c.mode) & \"|\" & toString(c.inner.n) & c.inner.s & \"|\" & toString(len(c.xs)) & toString(len(c.m)) & toString(len(c.st))
END FUNC

FUNC main AS Integer
  io::print(show(Ck[name := \"a\", value := \"b\"]))
  io::print(show(Ck[value := \"b\", name := \"a\", port := 5, secure := TRUE, ratio := 2.5]))
  MUT d AS Ck
  io::print(show(d))
  LET w = Ck[name := \"w\"]
  io::print(toString(w.col.red) & toString(w.col.alpha))
  LET p AS Duo OF (Integer, String) = Duo[first := 7]
  io::print(toString(p.first) & \"[\" & p.second & \"]\")
  LET c = color::Color[red := toByte(9)]
  io::print(toString(c.red) & toString(c.green) & toString(c.alpha))
  LET s AS Shape = Sq[side := 3]
  MATCH s
    CASE Sq(q)
      io::print(\"sq \" & toString(q.side) & \"[\" & q.tag & \"]\")
    CASE Ci(z)
      io::print(\"ci\")
  END MATCH
  LET l = [Sq[side := 1], Sq[tag := \"t\"]]
  io::print(toString(collections::get(l, 1).side) & collections::get(l, 1).tag)
  MUT i AS Integer = 0
  WHILE i < 3
    LET q = Sq[tag := \"x\"]
    io::print(q.tag & toString(q.side))
    i = i + 1
  END WHILE
  RETURN 0
END FUNC
";

const EXPECTED: [&str; 11] = [
    "a|b|0|FALSE|0.00|0.00|0.00|0|Slow|0|000",
    "a|b|5|TRUE|2.50|0.00|0.00|0|Slow|0|000",
    "||0|FALSE|0.00|0.00|0.00|0|Slow|0|000",
    "00",
    "7[]",
    "900",
    "sq 3[]",
    "0t",
    "x0",
    "x0",
    "x0",
];

#[test]
fn omitted_fields_take_their_defaults_at_o0_and_o3() {
    let project = temp_project("ctor_partial_fields", RUN);
    for level in ["0", "3"] {
        let exe = if level == "0" {
            build_project(&project)
        } else {
            build_project_opt(&project, level)
        };
        let out = run_with_stdin(&exe, b"");
        assert_eq!(out.lines().collect::<Vec<_>>(), EXPECTED, "-O{level}");
    }
}

fn diagnostics(name: &str, source: &str) -> String {
    let project = temp_project(name, source);
    let output = Command::new(mfb_exe())
        .arg("build")
        .arg(&project)
        .output()
        .expect("run mfb build");
    assert!(!output.status.success(), "{name} must be rejected");
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

const REJECT: &str = "IMPORT io
IMPORT fs

TYPE Held
  label AS String
  f AS RES fs::File
END TYPE

TYPE Ck
  name AS String
  port AS Integer
END TYPE

FUNC main AS Integer
  LET a = Held[label := \"x\"]
  LET b = Ck[name := \"a\", bogus := 2]
  LET c = Ck[\"a\"]
  LET e = Ck[]
  RETURN 0
END FUNC
";

#[test]
fn undefaultable_unknown_and_positional_short_lists_are_still_refused() {
    let out = diagnostics("ctor_partial_reject", REJECT);
    // bug-1108: the refusal belongs to the constructor, names the field, and is
    // reported once at the constructor's line, never as a binding the user never wrote.
    assert!(
        out.contains("/src/main.mfb:15 error[2-203-0150 TYPE_CONSTRUCTOR_OMITS_UNDEFAULTABLE_FIELD]")
            && out.contains(
                "constructor `Held[...]` leaves out field `f`, whose type `RES fs.File` has no default; name it"
            ),
        "omitted field with no default must be refused at the constructor, naming it:\n{out}"
    );
    assert!(
        out.contains("Constructor `Ck` has 1 argument(s), expected 2.\n")
            || out
                .matches("Constructor `Ck` has 1 argument(s), expected 2.")
                .count()
                >= 2,
        "unknown field name and positional short list keep the arity error:\n{out}"
    );
    // bug-1126 (owner ruling 2026-11-09): `Ck[]` is the by-field form with no names,
    // so every field takes its default and it is not refused.
    assert!(
        !out.contains("Constructor `Ck` has 0 argument(s)"),
        "`Ck[]` is the all-defaults `Ck`, never an arity error:\n{out}"
    );
}

const REJECT_KINDS: &str = "IMPORT fs

TYPE Sq
  side AS Integer
END TYPE

TYPE Ci
  r AS Integer
END TYPE

UNION Shape
  Sq
  Ci
END UNION

TYPE Box
  f AS RES fs::File
END TYPE

TYPE WithRes
  label AS String
  f AS RES fs::File
END TYPE

TYPE WithUnion
  label AS String
  s AS Shape
END TYPE

TYPE WithFunc
  label AS String
  g AS FUNC(Integer) AS Integer
END TYPE

TYPE WithBox
  label AS String
  b AS Box
END TYPE

FUNC main AS Integer
  LET a = WithRes[label := \"a\"]
  LET b = WithUnion[label := \"b\"]
  LET c = WithFunc[label := \"c\"]
  LET d = WithBox[label := \"d\"]
  RETURN 0
END FUNC
";

/// bug-1108: every kind of field with no default (a resource, a union, a function, a
/// record holding a resource) is refused once, at the constructor, naming the field;
/// the compiler's own default binding never reaches the user-binding rules.
#[test]
fn an_omitted_field_with_no_default_is_refused_once_at_the_constructor() {
    let out = diagnostics("ctor_partial_reject_kinds", REJECT_KINDS);
    let expected = [
        (41, "WithRes", "f", "RES fs.File"),
        (42, "WithUnion", "s", "Shape"),
        (43, "WithFunc", "g", "FUNC(Integer) AS Integer"),
        (44, "WithBox", "b", "Box"),
    ];
    for (line, record, field, type_) in expected {
        let headline = format!(
            "/src/main.mfb:{line} error[2-203-0150 TYPE_CONSTRUCTOR_OMITS_UNDEFAULTABLE_FIELD]"
        );
        let detail = format!(
            "constructor `{record}[...]` leaves out field `{field}`, whose type `{type_}` has no default; name it"
        );
        assert_eq!(out.matches(&headline).count(), 1, "{headline}:\n{out}");
        assert_eq!(out.matches(&detail).count(), 1, "{detail}:\n{out}");
    }
    assert_eq!(
        out.matches(" error[").count(),
        4,
        "exactly one per constructor:\n{out}"
    );
    // Each diagnostic's detail line (the line under its headline) speaks of the
    // constructor and the field. The headline carries the kept rule code, and the
    // source excerpt quotes the user's own `LET`, so neither is checked here.
    let lines = out.lines().collect::<Vec<_>>();
    let details = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains(" error["))
        .filter_map(|(index, _)| lines.get(index + 1).copied())
        .collect::<Vec<_>>();
    assert_eq!(details.len(), 4, "{out}");
    let messages = details.join("\n");
    for word in ["binding `", "LET", "MUT"] {
        assert!(
            !messages.contains(word),
            "no message speaks of `{word}`:\n{messages}"
        );
    }
}

const GENERIC_BY_NAME: &str = "IMPORT io

TYPE Duo OF (A, B)
  first AS A
  second AS B
END TYPE

FUNC main AS Integer
  LET p = Duo[second := \"x\", first := 7]
  io::print(toString(p.first + 1) & p.second)
  LET q = Duo[second := [1, 2], first := \"n\"]
  io::print(q.first & toString(len(q.second)))
  RETURN 0
END FUNC
";

/// bug-1136: a generic record's type arguments come from the fields its by-field
/// constructor NAMES, in whatever order they are written — not from the
/// arguments' positions (`Duo[second := \"x\", first := 7]` is a
/// `Duo OF (Integer, String)`).
#[test]
fn a_generic_by_field_constructor_infers_from_the_named_fields() {
    let project = temp_project("ctor_generic_by_name", GENERIC_BY_NAME);
    let exe = build_project(&project);
    let out = run_with_stdin(&exe, b"");
    let _ = std::fs::remove_dir_all(&project);
    assert_eq!(out.lines().collect::<Vec<_>>(), ["8x", "n2"]);
}
