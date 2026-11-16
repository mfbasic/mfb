//! bug-2141: a `LINK` call frees every `CString` copy it made, on every path out.
//!
//! `mfb spec language native-libraries` §17: a `CString` is "a NUL-terminated copy of
//! this `String` for the duration of the call". The thunk built the copy (an arena block
//! of `len + 1` bytes) and nothing freed it, so every call leaked it (16 B for a short
//! string). Each program runs as a `--debug` build at `N` = 10 and 20 and must print its
//! value and end with as many frees as allocations, no live bytes and no skipped double
//! free: a `CString` argument, two of them, a `CString` field of a `BIND IN` struct, and
//! the two failure exits after a copy was made (`SUCCESS_ON` rejecting the status, and a
//! later argument's `CInt32` range check).
#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use common::debug_report::{arena_lines, build_debug_project, counter};
use std::fs;
use std::path::{Path, PathBuf};

const PROBE_C: &str = r#"#include <stdint.h>
#include <string.h>
typedef struct { int64_t n; const char *s; } Pair;
int64_t c_len(const char *s) { return (int64_t)strlen(s); }
int64_t c_len2(const char *a, const char *b) { return (int64_t)(strlen(a) + strlen(b)); }
int64_t c_fail(const char *s) { return s[0] == 'x' ? 0 : 7; }
int64_t c_lenn(const char *s, int32_t n) { return (int64_t)strlen(s) + n; }
int64_t c_pair(Pair *p) { return p->n + (int64_t)strlen(p->s); }
"#;

const PRELUDE: &str = r#"IMPORT io
IMPORT os

TYPE PairRec
  n AS Integer
  s AS String
END TYPE

LINK "probe" AS p
  CSTRUCT CPair AS PairRec
    n CInt64
    s CString
  END CSTRUCT
  FUNC len1(s AS String) AS Integer
    SYMBOL "c_len"
    ABI (s CString) AS r CInt64
    RETURN r
  END FUNC
  FUNC len2(a AS String, b AS String) AS Integer
    SYMBOL "c_len2"
    ABI (a CString, b CString) AS r CInt64
    RETURN r
  END FUNC
  FUNC check(s AS String) AS Nothing
    SYMBOL "c_fail"
    ABI (s CString) AS status CInt64
    SUCCESS_ON status = 0
  END FUNC
  FUNC lenN(s AS String, n AS Integer) AS Integer
    SYMBOL "c_lenn"
    ABI (s CString, n CInt32) AS r CInt64
    RETURN r
  END FUNC
  FUNC pair(n AS Integer, s AS String) AS Integer
    SYMBOL "c_pair"
    ABI (p IN CPair) AS r CInt64
    BIND IN p
      n = n
      s = s
    END BIND
    RETURN r
  END FUNC
END LINK

FUNC count() AS Integer
  RETURN toInteger(os::getEnv("N"))
END FUNC
"#;

fn project(name: &str, body: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("mfb_{name}_{}", common::unique_nonce()));
    fs::create_dir_all(root.join("src")).expect("create project");
    let locator = common::link_probe::build_vendor_library(&root, "probe", PROBE_C);
    fs::write(
        root.join("project.json"),
        format!(
            r#"{{"name":"{name}","version":"0.1.0","mfb":"1.0","kind":"executable","entry":"main","sources":[{{"root":"src","role":"main","include":["**/*.mfb"]}}],"targets":["native"],"libraries":{{"probe":[{locator}]}}}}"#
        ),
    )
    .expect("write project.json");
    fs::write(root.join("src/main.mfb"), format!("{PRELUDE}\n{body}")).expect("write main.mfb");
    root
}

/// Run `exe` at `n`; return stdout and the main arena's
/// `(alloc_calls, free_calls, live_bytes, double_free_skips)`.
fn run(name: &str, exe: &Path, n: u32) -> (String, [u64; 4]) {
    let (status, stdout, stderr) = common::run_capture_with_env(exe, &[("N", n.to_string())]);
    assert_eq!(status, 0, "{name} N={n} failed:\n{stdout}\n{stderr}");
    let lines = arena_lines(name, &stderr);
    let counts = [
        "alloc_calls",
        "free_calls",
        "live_bytes",
        "double_free_skips",
    ]
    .map(|key| counter(name, &lines, 0, key));
    (stdout, counts)
}

/// `(name, program body, expected stdout at N)`.
type Case = (&'static str, &'static str, fn(u32) -> String);

#[test]
fn every_cstring_copy_a_link_call_makes_is_freed_on_every_path() {
    let cases: [Case; 5] = [
        (
            "argument",
            r#"FUNC main() AS Nothing
  MUT t = 0
  FOR i = 1 TO count()
    t = t + p::len1("select 1;")
  NEXT
  io::print(toString(t))
END FUNC
"#,
            |n| format!("{}\n", 9 * n),
        ),
        (
            "two_arguments",
            r#"FUNC main() AS Nothing
  MUT t = 0
  FOR i = 1 TO count()
    t = t + p::len2("ab", "cde" & toString(i MOD 10))
  NEXT
  io::print(toString(t))
END FUNC
"#,
            |n| format!("{}\n", 6 * n),
        ),
        (
            "struct_field",
            r#"FUNC main() AS Nothing
  MUT t = 0
  FOR i = 1 TO count()
    t = t + p::pair(1, "abcd")
  NEXT
  io::print(toString(t))
END FUNC
"#,
            |n| format!("{}\n", 5 * n),
        ),
        (
            "success_on_failure",
            r#"FUNC main() AS Nothing
  MUT fails = 0
  MUT code = 0
  FOR i = 1 TO count()
    p::check("nope") TRAP(e)
      fails = fails + 1
      code = e.code
      RECOVER
    END TRAP
  NEXT
  io::print(toString(fails) & " " & toString(code))
END FUNC
"#,
            |n| format!("{n} 77030008\n"),
        ),
        (
            "range_failure_after_the_copy",
            r#"FUNC main() AS Nothing
  MUT fails = 0
  MUT code = 0
  FOR i = 1 TO count()
    LET r = p::lenN("abc", 9999999999) TRAP(e)
      fails = fails + 1
      code = e.code
      CONTINUE FOR
    END TRAP
  NEXT
  io::print(toString(fails) & " " & toString(code))
END FUNC
"#,
            |n| format!("{n} 77050010\n"),
        ),
    ];
    let mut failures = Vec::new();
    for (case, body, expected) in cases {
        let name = format!("b2141_{case}");
        let root = project(&name, body);
        let exe = build_debug_project(&name, &root);
        for n in [10, 20] {
            let (stdout, [allocs, frees, live, skips]) = run(&name, &exe, n);
            if stdout != expected(n) {
                failures.push(format!(
                    "{case} N={n}: printed {stdout:?}, want {:?}",
                    expected(n)
                ));
            } else if skips != 0 || allocs != frees || live != 0 {
                failures.push(format!(
                    "{case} N={n}: alloc_calls {allocs} free_calls {frees} live_bytes {live} \
                     double_free_skips {skips}"
                ));
            }
        }
        let _ = fs::remove_dir_all(&root);
    }
    assert!(
        failures.is_empty(),
        "bug-2141: a LINK call frees its CString copies on every path:\n  {}",
        failures.join("\n  ")
    );
}
