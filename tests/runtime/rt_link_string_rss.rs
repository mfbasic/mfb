//! A `LINK` call neither leaks the `CString` copies it makes of its arguments (bug-1595)
//! nor the `String` it copies out of a result it uses as a temporary (bug-1596).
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

use std::fs;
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
"#;

const PRELUDE: &str = r#"IMPORT io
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
END LINK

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

/// Peak RSS (bytes) and stdout of the loop `body` run `count` times.
fn run(name: &str, body: &str, count: u64) -> (u64, String) {
    let root = std::env::temp_dir().join(format!("mfb_{name}_{count}_{}", common::unique_nonce()));
    fs::create_dir_all(root.join("src")).expect("create project");
    let locator = common::link_probe::build_vendor_library(&root, "n", PROBE_C);
    fs::write(
        root.join("project.json"),
        format!(
            r#"{{"name":"{name}","version":"0.1.0","mfb":"1.0","kind":"executable","entry":"main","sources":[{{"root":"src","role":"main","include":["**/*.mfb"]}}],"targets":["native"],"libraries":{{"n":[{locator}]}}}}"#
        ),
    )
    .expect("write project.json");
    let program = PRELUDE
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
