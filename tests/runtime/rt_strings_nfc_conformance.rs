//! `strings::normalizeNfc` against the Unicode 16.0.0 normalization conformance file
//! (bug-1648).
//!
//! `third_party/unicode/NormalizationTest-16.0.0.txt` is the UAX #15 oracle: each case lists
//! five scalar sequences `c1..c5`, and NFC must give `c2 = NFC(c1) = NFC(c2) = NFC(c3)` and
//! `c4 = NFC(c4) = NFC(c5)`. One program reads every case from a file — one build, not one
//! per case — and prints `1` for a case whose five checks hold and `0` otherwise. The
//! sequences are decoded at run time, so each call is the runtime algorithm (decompose,
//! canonical ordering, recompose), never the compile-time fold. It pins the canonical-ordering
//! stage's sort across a replacement of the algorithm, and the composition and blocking
//! rules around it.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::process::Command;

/// The `c1..c5` columns of each case line, as space-separated decimal scalars.
fn cases() -> Vec<(usize, String)> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/third_party/unicode/NormalizationTest-16.0.0.txt"
    );
    let text = std::fs::read_to_string(path).expect("the vendored conformance file");
    let mut out = Vec::new();
    for (number, raw) in text.lines().enumerate() {
        let data = raw.split('#').next().unwrap_or("").trim();
        if data.is_empty() || data.starts_with('@') {
            continue;
        }
        let columns: Vec<String> = data
            .split(';')
            .take(5)
            .map(|column| {
                column
                    .split_whitespace()
                    .map(|hex| {
                        u32::from_str_radix(hex, 16)
                            .expect("a hex scalar")
                            .to_string()
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        assert_eq!(columns.len(), 5, "line {}: five columns", number + 1);
        out.push((number + 1, columns.join(";")));
    }
    out
}

const PROGRAM: &str = r#"IMPORT collections
IMPORT io
IMPORT fs
IMPORT strings
IMPORT encoding

FUNC decode(field AS String) AS String
  MUT cps AS List OF Integer = []
  FOR EACH word IN strings::split(strings::trim(field), " ")
    cps = collections::append(cps, toInteger(word))
  NEXT
  RETURN encoding::utf32Decode(cps)
END FUNC

FUNC main() AS Integer
  LET text AS String = fs::readText("cases.txt")
  FOR EACH line IN strings::split(text, "\n")
    IF len(line) > 0 THEN
      LET f AS List OF String = strings::split(line, ";")
      LET c1 AS String = decode(collections::get(f, 0))
      LET c2 AS String = decode(collections::get(f, 1))
      LET c3 AS String = decode(collections::get(f, 2))
      LET c4 AS String = decode(collections::get(f, 3))
      LET c5 AS String = decode(collections::get(f, 4))
      IF strings::normalizeNfc(c1) = c2 AND strings::normalizeNfc(c2) = c2 AND strings::normalizeNfc(c3) = c2 AND strings::normalizeNfc(c4) = c4 AND strings::normalizeNfc(c5) = c4 THEN
        io::print("1")
      ELSE
        io::print("0")
      END IF
    END IF
  NEXT
  RETURN 0
END FUNC
"#;

#[test]
fn normalize_nfc_conformance() {
    let cases = cases();
    assert_eq!(cases.len(), 19_965, "the 16.0.0 file's case count");
    let project = common::temp_project("rt_strings_nfc_conformance", PROGRAM);
    let data: Vec<&str> = cases.iter().map(|(_, columns)| columns.as_str()).collect();
    std::fs::write(project.join("cases.txt"), data.join("\n") + "\n").expect("write the cases");
    let binary = common::build_project(&project);
    let run = Command::new(&binary)
        .current_dir(&project)
        .output()
        .expect("run the conformance program");
    let stdout = String::from_utf8_lossy(&run.stdout).into_owned();
    assert!(
        run.status.success(),
        "{}\n{}",
        common::exit_description(&run.status),
        String::from_utf8_lossy(&run.stderr)
    );
    let got: Vec<&str> = stdout.lines().collect();
    assert_eq!(got.len(), cases.len(), "one result line per case");
    let failures: Vec<String> = cases
        .iter()
        .zip(&got)
        .filter(|(_, line)| **line != "1")
        .map(|((number, columns), _)| format!("line {number}: {columns}"))
        .collect();
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        failures.is_empty(),
        "{} of {} conformance cases disagree; first 20:\n{}",
        failures.len(),
        cases.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
