//! A `LINK` call neither leaks the `CString` copies it makes of its arguments (bug-1595)
//! nor the `String` it copies out of a result it uses as a temporary (bug-1596).
//!
//! A wrapper declared `AS String` over a `CPtr` return copies the C string into a fresh
//! arena block, so the caller owns it: bound, returned or stored it is freed by its owner
//! (`mfb spec language memory-semantics`), and used as a statement temporary (`len(n::f())`,
//! `"a" & n::f()`, a discarded call) it is freed at the end of the statement.
//!
//! `mfb spec language native-libraries` §17: a `CString` is "a NUL-terminated copy of this
//! `String` for the duration of the call"; a `CPtr` result paired with a wrapper
//! `AS String` is copied into a fresh owned `String`. Each program runs a loop of `N`
//! calls over a 4,000-byte string, built at a small and a large `N`, and the child's peak
//! RSS must not grow with `N` (the method of `rt_scope_drop_leaks`): a leak is 4,000
//! bytes per call, 24 MB over the spread below, against 8 MB of slack. The loop's value
//! is asserted too, so a fix that skipped the work would fail.
#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use common::debug_report::{arena_lines, build_debug_project, counter};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

const PROBE_C: &str = r#"#include <stdint.h>
#include <stdlib.h>
#include <string.h>
typedef struct { const char *s; } CS;
int64_t slen(const char *s) { return (int64_t)strlen(s); }
int64_t cslen(CS *c) { return (int64_t)strlen(c->s); }
static char big[4001];
const char *bigstr(void) {
  if (!big[0]) { memset(big, 'y', 4000); big[4000] = 0; }
  return big;
}
char *bigdup(void) { return strdup(bigstr()); }
const char *hello(void) { return "hello"; }
char *hellodup(void) { return strdup("hello"); }
const char *nothing(void) { return 0; }
"#;

const PRELUDE: &str = r#"IMPORT io
IMPORT os
IMPORT strings

TYPE R
  s AS String
END TYPE

LINK "n" AS n
  CSTRUCT CS AS R
    s CString
  END CSTRUCT
  FUNC slen(s AS String) AS Integer
    SYMBOL "slen"
    ABI (s CString) AS r CInt64
    RETURN r
  END FUNC
  FUNC cslen(s AS String) AS Integer
    SYMBOL "cslen"
    ABI (c IN CS) AS r CInt64
    BIND IN c
      s = s
    END BIND
    RETURN r
  END FUNC
  FUNC bigstr() AS String
    SYMBOL "bigstr"
    ABI () AS r CPtr
    RETURN r
  END FUNC
  FUNC bigdup() AS String
    SYMBOL "bigdup"
    ABI () AS r CPtr
    RETURN r
    FREE r
      SYMBOL "free"
      ABI (p CPtr) AS CVoid
    END FREE
  END FUNC
  FUNC hello() AS String
    SYMBOL "hello"
    ABI () AS r CPtr
    RETURN r
  END FUNC
  FUNC hellodup() AS String
    SYMBOL "hellodup"
    ABI () AS r CPtr
    RETURN r
    FREE r
      SYMBOL "free"
      ABI (p CPtr) AS CVoid
    END FREE
  END FUNC
  FUNC nothing() AS String
    SYMBOL "nothing"
    ABI () AS r CPtr
    RETURN r
  END FUNC
END LINK

FUNC mk() AS String
  RETURN strings::repeat("y", 4000)
END FUNC
"#;

const RSS_MAIN: &str = r#"
FUNC main() AS Integer
  LET s = strings::repeat("x", 4000)
  MUT tot = 0
  FOR i = 1 TO {N}
{BODY}
  NEXT
  io::print(toString(tot))
  RETURN 0
END FUNC
"#;

/// A project named `name` holding the probe library; the caller writes `src/main.mfb`.
fn project(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("mfb_{name}_{}", common::unique_nonce()));
    fs::create_dir_all(root.join("src")).expect("create project");
    let locator = common::link_probe::build_vendor_library(&root, "n", PROBE_C);
    fs::write(
        root.join("project.json"),
        format!(
            r#"{{"name":"{name}","version":"0.1.0","mfb":"1.0","kind":"executable","entry":"main","sources":[{{"root":"src","role":"main","include":["**/*.mfb"]}}],"targets":["native"],"libraries":{{"n":[{locator}]}}}}"#
        ),
    )
    .expect("write project.json");
    root
}

/// Peak RSS (bytes) and stdout of the loop `body` run `count` times.
fn run(name: &str, body: &str, count: u64) -> (u64, String) {
    let root = project(&format!("{name}_{count}"));
    let program = format!("{PRELUDE}{RSS_MAIN}")
        .replace("{N}", &count.to_string())
        .replace("{BODY}", &format!("    {body}"));
    fs::write(root.join("src/main.mfb"), program).expect("write main.mfb");
    let exe = common::build_project(&root);
    let (status, stdout, rss) = common::run_bounded_with_rss(
        &exe,
        Duration::from_secs(300),
        "the LINK string leak probe did not finish",
    );
    assert!(
        status.success(),
        "{} exited non-zero:\n{stdout}",
        common::exit_description(&status)
    );
    let _ = fs::remove_dir_all(&root);
    (rss.expect("unix reports ru_maxrss"), stdout)
}

/// The loop `body` leaves peak RSS flat between 2,000 and 8,000 iterations and adds
/// `per_call` to `tot` on each.
fn assert_flat(name: &str, body: &str, per_call: u64) {
    let (small_rss, small_out) = run(name, body, 2_000);
    let (large_rss, large_out) = run(name, body, 8_000);
    assert_eq!(small_out.trim(), (2_000 * per_call).to_string(), "{name}");
    assert_eq!(large_out.trim(), (8_000 * per_call).to_string(), "{name}");
    let grew = large_rss.saturating_sub(small_rss);
    assert!(
        grew < 8 * 1024 * 1024,
        "{name}: peak RSS grew {} MB between 2000 and 8000 iterations ({} MB -> {} MB): \
         the loop leaks a block per call",
        grew / (1024 * 1024),
        small_rss / (1024 * 1024),
        large_rss / (1024 * 1024),
    );
}

/// bug-1595: the `CString` copy of an argument.
#[test]
fn a_link_cstring_argument_is_not_leaked_per_call() {
    assert_flat("link_cstring_arg", "tot = tot + n::slen(s)", 4000);
}

/// bug-1595: the `CString` copy of a `BIND IN` struct field.
#[test]
fn a_link_cstring_struct_field_is_not_leaked_per_call() {
    assert_flat("link_cstring_field", "tot = tot + n::cslen(s)", 4000);
}

/// bug-1596: a `String` result used as a temporary: an argument.
#[test]
fn an_unbound_link_string_argument_is_not_leaked_per_call() {
    assert_flat("link_str_arg", "tot = tot + len(n::bigstr())", 4000);
}

/// bug-1596: the same through a `FREE` wrapper (the bytes are copied before the C free).
#[test]
fn an_unbound_link_string_from_a_free_wrapper_is_not_leaked_per_call() {
    assert_flat("link_str_free", "tot = tot + len(n::bigdup())", 4000);
}

/// bug-1596: an operand of a concatenation.
#[test]
fn an_unbound_link_string_operand_is_not_leaked_per_call() {
    assert_flat(
        "link_str_operand",
        r#"tot = tot + len("a" & n::bigstr())"#,
        4001,
    );
}

/// bug-1596: a discarded call.
#[test]
fn a_discarded_link_string_result_is_not_leaked_per_call() {
    assert_flat("link_str_discard", "n::bigstr()\n    tot = tot + 1", 1);
}

/// Contrast, pinned positive: a bound result and a user function's result stay flat.
#[test]
fn a_bound_link_string_and_a_user_function_string_stay_flat() {
    assert_flat(
        "link_str_bound",
        "LET b = n::bigstr()\n    tot = tot + len(b)",
        4000,
    );
    assert_flat("link_str_user", "tot = tot + len(mk())", 4000);
}

/// `(name, main body, expected stdout at N)`.
type Case = (&'static str, &'static str, fn(u32) -> String);

/// Every way a `String` result is consumed leaves the arena balanced (`--debug` at N = 10
/// and 20: as many frees as allocations, no live bytes, no skipped double free): the
/// temporary shapes are freed once, and a bound, returned, stored or nested result is
/// still freed by its owner and never twice.
#[test]
fn every_link_string_result_shape_leaves_the_arena_balanced() {
    let cases: [Case; 12] = [
        ("discarded", "n::hello()\n    t = t + 1", |n| {
            format!("{n}\n")
        }),
        ("argument", "t = t + len(n::hello())", |n| {
            format!("{}\n", 5 * n)
        }),
        ("operand", r#"t = t + len("a" & n::hello())"#, |n| {
            format!("{}\n", 6 * n)
        }),
        (
            "comparison",
            r#"IF n::hello() = "hello" THEN
      t = t + 1
    END IF"#,
            |n| format!("{n}\n"),
        ),
        ("free_wrapper", "t = t + len(n::hellodup())", |n| {
            format!("{}\n", 5 * n)
        }),
        ("null_result", "t = t + len(n::nothing())", |_| {
            "0\n".to_string()
        }),
        (
            "nested_call",
            "t = t + len(strings::upper(n::hello()))",
            |n| format!("{}\n", 5 * n),
        ),
        ("bound", "LET b = n::hello()\n    t = t + len(b)", |n| {
            format!("{}\n", 5 * n)
        }),
        (
            "returned_through_a_helper",
            "t = t + len(viaHelper())",
            |n| format!("{}\n", 5 * n),
        ),
        (
            "stored_in_a_list",
            "LET xs = [n::hello(), n::hellodup()]\n    t = t + len(xs)",
            |n| format!("{}\n", 2 * n),
        ),
        (
            "stored_in_a_record",
            "LET r = Holder[n::hello()]\n    t = t + len(r.text)",
            |n| format!("{}\n", 5 * n),
        ),
        (
            "passed_to_a_user_function",
            "t = t + measure(n::hello())",
            |n| format!("{}\n", 5 * n),
        ),
    ];
    let mut failures = Vec::new();
    for (case, body, expected) in cases {
        let name = format!("b1596_{case}");
        let root = project(&name);
        let source = format!(
            "{PRELUDE}
TYPE Holder
  text AS String
END TYPE

FUNC viaHelper() AS String
  RETURN n::hello()
END FUNC

FUNC measure(s AS String) AS Integer
  RETURN len(s)
END FUNC

FUNC main() AS Nothing
  MUT t = 0
  FOR i = 1 TO toInteger(os::getEnv(\"N\"))
    {body}
  NEXT
  io::print(toString(t))
END FUNC
"
        );
        fs::write(root.join("src/main.mfb"), source).expect("write main.mfb");
        let exe = build_debug_project(&name, &root);
        for n in [10, 20] {
            let (status, stdout, stderr) =
                common::run_capture_with_env(&exe, &[("N", n.to_string())]);
            if status != 0 {
                failures.push(format!("{case} N={n}: exit {status}\n{stdout}\n{stderr}"));
                continue;
            }
            let lines = arena_lines(&name, &stderr);
            let [allocs, frees, live, skips] = [
                "alloc_calls",
                "free_calls",
                "live_bytes",
                "double_free_skips",
            ]
            .map(|key| counter(&name, &lines, 0, key));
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
        "bug-1596: a LINK String result is freed by whoever owns it:\n  {}",
        failures.join("\n  ")
    );
}
