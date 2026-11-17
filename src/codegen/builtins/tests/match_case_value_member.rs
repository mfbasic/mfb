//! bug-1513: a `CASE` value whose outermost node is a member access is an enum arm only when
//! its qualifier names an enum TYPE. `CASE r.x` and `CASE 1, mkBox(5).v` read a value and are
//! compared with `=`; before, every member access was taken for an enum member and the build
//! stopped with "enum member 'r.x' does not resolve" or "enum match pattern must name enum type".

use crate::target::NativeBuildMode::Console;
use crate::testutil::{try_code_for_src, CodeTarget};

const SRC: &str = "\
IMPORT io

TYPE R
  x AS Integer
END TYPE

TYPE Box OF T
  v AS T
END TYPE

ENUM Color
  Red, Green
END ENUM

FUNC mkBox OF T(x AS T) AS Box OF T
  RETURN Box[x]
END FUNC

FUNC shade(c AS Color) AS String
  MATCH c
    CASE Color.Red : RETURN \"red\"
    CASE Color.Green : RETURN \"green\"
  END MATCH
END FUNC

FUNC main AS Integer
  LET r = R[3]
  LET n = 3
  MATCH n
    CASE r.x : io::print(\"field\")
    CASE ELSE : io::print(\"else\")
  END MATCH
  MATCH n
    CASE 1, r.x : io::print(\"one-of field\")
    CASE ELSE : io::print(\"else\")
  END MATCH
  MATCH n
    CASE -100, mkBox(3).v : io::print(\"call field\")
    CASE ELSE : io::print(\"else\")
  END MATCH
  io::print(shade(Color.Green))
  RETURN 0
END FUNC
";

#[test]
fn a_case_value_that_reads_a_field_builds_on_every_target() {
    for target in CodeTarget::ALL {
        if let Err(err) = try_code_for_src(SRC, target, Console) {
            panic!(
                "{} refused a field-reading CASE value: {err}",
                target.name()
            );
        }
    }
}
