//! bug-1970: `typeName` of a user template instantiation is the source spelling —
//! `Box OF Integer`, never the compiler's mangled instance symbol `Box$Integer` — at
//! every `-O` level, and a diagnostic names the same type the same way (one spelling
//! function, `rules::source_spelling`).

#[path = "../common/mod.rs"]
mod common;

use common::{build_project_opt, run_with_stdin, temp_project};

const SOURCE: &str = "IMPORT io
IMPORT collections

TYPE Box OF T
  v AS T
END TYPE

TYPE Duo OF (A, B)
  a AS A
  b AS B
END TYPE

UNION Opt OF T
  Box OF T
  Duo OF (T, T)
END UNION

FUNC label(s AS String) AS String
  RETURN \"<\" & s & \">\"
END FUNC

FUNC main AS Integer
  LET b = Box[3]
  io::print(typeName(b))
  LET p AS Duo OF (Integer, String) = Duo[1, \"x\"]
  io::print(typeName(p))
  LET o AS Opt OF Integer = b
  io::print(typeName(o))
  LET l = [Box[\"s\"]]
  io::print(typeName(l))
  LET bb = Box[Box[1.5]]
  io::print(typeName(bb))
  LET z = collections::zip([\"a\", \"b\"], [[1], [2]])
  io::print(typeName(z))
  io::print(label(typeName(b)))
  io::print(\"is \" & typeName(bb.v))
  RETURN 0
END FUNC
";

#[test]
fn typename_of_a_template_instance_is_its_source_spelling_at_every_level() {
    for level in ["0", "1", "2", "3"] {
        let exe = build_project_opt(&temp_project("typename_template", SOURCE), level);
        let out = run_with_stdin(&exe, b"");
        assert_eq!(
            out.lines().collect::<Vec<_>>(),
            [
                "Box OF Integer",
                "Duo OF (Integer, String)",
                "Opt OF Integer",
                "List OF Box OF String",
                "Box OF Box OF Float",
                "List OF Pair OF (String, List OF Integer)",
                "<Box OF Integer>",
                "is Box OF Float",
            ],
            "-O{level}"
        );
    }
}
