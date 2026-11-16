//! Regression test for bug-1629: `process::receive` cut a line longer than its
//! 1 MiB cap at exactly byte 1 048 576, so a multi-byte scalar straddling the cap
//! made the chunk invalid UTF-8 and the call raised `ErrEncoding` (and the next
//! chunk, starting with a continuation byte, did too): valid output was lost.
//!
//! The cut now backs off to the start of the trailing incomplete sequence (at
//! most 3 bytes) and those bytes begin the next chunk, so the chunks are valid and
//! concatenate to the child's line. Two-, three- and four-byte scalars are placed
//! to straddle the cap; a line whose cap falls between scalars is unchanged; and
//! genuinely ill-formed output still raises `ErrEncoding`.

#[path = "../common/mod.rs"]
mod common;

#[cfg(unix)]
#[test]
fn a_capped_receive_line_ends_on_a_scalar_boundary() {
    let source = r#"IMPORT io
IMPORT process
IMPORT strings

FUNC chunks(label AS String, cmd AS String) AS Nothing
  RES p = process::shell(cmd)
  MUT more AS Boolean = TRUE
  MUT total AS Integer = 0
  MUT sizes AS String = ""
  WHILE more
    LET l AS String = process::receive(p) TRAP(e)
      IF e.code <> 77030004 THEN
        sizes = sizes & " error" & toString(e.code)
      END IF
      more = FALSE
      RECOVER ""
    END TRAP
    IF more THEN
      sizes = sizes & " " & toString(strings::byteLen(l))
      total = total + strings::byteLen(l)
    END IF
  END WHILE
  io::print(label & sizes & " total " & toString(total))
END FUNC

FUNC main() AS Nothing
  chunks("two-byte", "perl -e 'print \"a\", \"\\xc3\\xa9\" x 600000, \"\\n\"'")
  chunks("three-byte", "perl -e 'print \"\\xe2\\x82\\xac\" x 400000, \"\\n\"'")
  chunks("four-byte", "perl -e 'print \"ab\", \"\\xf0\\x9f\\x98\\x80\" x 300000, \"\\n\"'")
  chunks("aligned", "perl -e 'print \"\\xc3\\xa9\" x 600000, \"\\n\"'")
  chunks("invalid", "perl -e 'print \"a\\xffb\\n\"'")
END FUNC
"#;
    let project = common::temp_project("bug1629_receive_cap_boundary", source);
    let executable = common::build_project(&project);
    let output = std::process::Command::new(&executable)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run the program");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        vec![
            "two-byte 1048575 151427 total 1200002",
            "three-byte 1048575 151426 total 1200001",
            "four-byte 1048574 151429 total 1200003",
            "aligned 1048576 151425 total 1200001",
            "invalid error77020004 total 0",
        ],
        "a line cut at the 1 MiB cap must end on a scalar boundary with the rest in \
         the next chunk; status {:?}",
        output.status
    );
}
