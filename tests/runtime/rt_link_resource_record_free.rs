//! bug-2100: a user `RESOURCE … CLOSE BY` binding's scope drop frees its record.
//!
//! Its close op is a `LINK` close thunk, which sets the record's closed bit and frees
//! nothing, so the owner's drop is the record's only free (as for an `fs::File`). It
//! used to answer "keep the tombstone" for every non-built-in kind, and a loop that
//! opened and dropped a native handle grew the arena by one record per pass.
//!
//! Each program runs as a `--debug` build at `N` = 10 and 20 and must end with as
//! many frees as allocations, no live bytes and no skipped double free. The probe
//! library's close prints the handle's id, so the output also proves each handle is
//! closed exactly once (an explicit close's drop-time re-close is the closed-flag
//! no-op). The probe's `open` takes an integer, not a `CString`: a `CString`
//! argument's copy is a separate leak (bug-2141).
#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use common::debug_report::{arena_lines, build_debug_project, counter};
use std::fs;
use std::path::{Path, PathBuf};

const PROBE_C: &str = r#"#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
int64_t h_open(int64_t id, int64_t **out) {
  int64_t *p = malloc(sizeof *p);
  *p = id;
  *out = p;
  return 0;
}
int64_t h_close(int64_t *p) {
  char line[32];
  int n = snprintf(line, sizeof line, "close %lld\n", (long long)*p);
  write(1, line, n);
  free(p);
  return 0;
}
"#;

const PRELUDE: &str = r#"IMPORT io
IMPORT os
IMPORT collections

RESOURCE H CLOSE BY p::close

LINK "probe" AS p
  FUNC open(id AS Integer) AS RES H
    SYMBOL "h_open"
    ABI (id CInt64, h OUT CPtr) AS status CInt64
    RETURN h
    SUCCESS_ON status = 0
  END FUNC
  FUNC close(h AS H) AS Nothing
    SYMBOL "h_close"
    ABI (h CPtr) AS status CInt64
    SUCCESS_ON status = 0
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

/// Run `exe` at `n` and require a balanced main arena; return stdout.
fn run_balanced(name: &str, exe: &Path, n: u32) -> String {
    let (status, stdout, stderr) = common::run_capture_with_env(exe, &[("N", n.to_string())]);
    assert_eq!(status, 0, "{name} N={n} failed:\n{stdout}\n{stderr}");
    let lines = arena_lines(name, &stderr);
    let allocs = counter(name, &lines, 0, "alloc_calls");
    let frees = counter(name, &lines, 0, "free_calls");
    let live = counter(name, &lines, 0, "live_bytes");
    let skips = counter(name, &lines, 0, "double_free_skips");
    assert_eq!(skips, 0, "{name} N={n}: the arena skipped a double free");
    assert_eq!(
        (allocs, live),
        (frees, 0),
        "{name} N={n}: alloc_calls {allocs} free_calls {frees} live_bytes {live}"
    );
    stdout
}

/// Build `body` once and check it at 10 and 20 iterations, where `expected(n)` is
/// the program's whole stdout at `n`.
fn assert_balanced(name: &str, body: &str, expected: impl Fn(u32) -> String) {
    let root = project(name, body);
    let exe = build_debug_project(name, &root);
    for n in [10, 20] {
        assert_eq!(run_balanced(name, &exe, n), expected(n), "{name} N={n}");
    }
    let _ = fs::remove_dir_all(&root);
}

/// `close <id>` once per `id` in `ids`, then `tail`.
fn closes(ids: impl Iterator<Item = u32>, tail: &str) -> String {
    let mut out: String = ids.map(|id| format!("close {id}\n")).collect();
    out.push_str(tail);
    out
}

/// The bug report's own shape: a binding per pass, dropped at the body's end.
#[test]
fn a_user_resource_bound_in_a_loop_frees_its_record_at_each_drop() {
    assert_balanced(
        "b2100_loop",
        r#"FUNC main() AS Nothing
  FOR i = 1 TO count()
    RES h AS H = p::open(i)
  NEXT
  io::print("done")
END FUNC
"#,
        |n| closes(1..=n, "done\n"),
    );
}

/// The non-goal: an explicit close still closes once, and the drop still frees
/// the record once.
#[test]
fn an_explicitly_closed_user_resource_is_closed_once_and_freed_once() {
    assert_balanced(
        "b2100_explicit",
        r#"FUNC main() AS Nothing
  FOR i = 1 TO count()
    RES h AS H = p::open(i)
    p::close(h)
  NEXT
  io::print("done")
END FUNC
"#,
        |n| closes(1..=n, "done\n"),
    );
}

/// A record a function returns is freed by the caller's binding, and one listed in
/// a `List OF RES H` by the list's drain.
#[test]
fn a_returned_or_listed_user_resource_frees_its_record() {
    assert_balanced(
        "b2100_returned_listed",
        r#"FUNC mk(i AS Integer) AS RES H
  RETURN p::open(i)
END FUNC

FUNC main() AS Nothing
  FOR i = 1 TO count()
    RES h AS H = mk(i)
    MUT xs AS List OF RES H = []
    RES g AS H = p::open(1000 + i)
    xs = collections::append(xs, g)
  NEXT
  io::print("done")
END FUNC
"#,
        |n| {
            let mut out = String::new();
            for i in 1..=n {
                out.push_str(&format!("close {}\nclose {i}\n", 1000 + i));
            }
            out.push_str("done\n");
            out
        },
    );
}
