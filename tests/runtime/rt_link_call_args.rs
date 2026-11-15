//! bug-1599: a direct call to a `LINK` function (`alias::func(...)`) was never
//! normalized like a call to a declared function: named arguments bound by
//! position (`n::sub2(b := 3, a := 10)` called `sub2(3, 10)`) and a defaulted
//! parameter after a named argument was not routed. A LINK function now shares
//! the declared-function table, so the call binds by name and fills defaults
//! through the one normalization path. (The arity, type and name REJECTIONS —
//! including `n::half(3)`, an `Integer` for a `Float`, which an ordinary FUNC
//! rejects too — are the syntax fixture
//! `tests/syntax/native/native-link-call-shape-invalid`.)

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::process::Command;

const PROBE_C: &str = r#"#include <stdint.h>
int64_t sub2(int64_t a, int64_t b) { return a - b; }
double half(double a) { return a / 2; }
"#;

const MAIN_MFB: &str = r#"IMPORT io

LINK "probe" AS n
  FUNC sub2(a AS Integer, b AS Integer) AS Integer
    SYMBOL "sub2"
    ABI (a CInt64, b CInt64) AS r CInt64
    RETURN r
  END FUNC
  FUNC half(a AS Float) AS Float
    SYMBOL "half"
    ABI (a CDouble) AS r CDouble
    RETURN r
  END FUNC
  FUNC dflt(a AS Integer, b AS Integer = 4) AS Integer
    SYMBOL "sub2"
    ABI (a CInt64, b CInt64) AS r CInt64
    RETURN r
  END FUNC
END LINK

FUNC main() AS Nothing
  io::print("named " & toString(n::sub2(b := 3, a := 10)))
  io::print("half " & toString(n::half(3.0)))
  io::print("default " & toString(n::dflt(10)))
  io::print("named default " & toString(n::dflt(b := 1, a := 10)))
END FUNC
"#;

#[test]
fn a_link_call_binds_named_arguments_and_fills_defaults_like_a_declared_call() {
    let root = std::env::temp_dir().join(format!("mfb_bug1599_{}", common::unique_nonce()));
    fs::create_dir_all(root.join("src")).expect("create project");
    fs::create_dir_all(root.join("vendor")).expect("create vendor dir");
    let source = root.join("probe.c");
    fs::write(&source, PROBE_C).expect("write probe.c");
    // As in `rt_link_cfloat`: a Linux build resolves the library for both libc
    // worlds of the host arch, and `vendor/` is flat, so the one library the host
    // `cc` builds is copied under each locator's filename.
    let (libraries, locator): (Vec<String>, String) = if cfg!(target_os = "macos") {
        (
            vec!["libprobe.dylib".to_string()],
            r#"{"os":"macos","type":"vendor","source":"libprobe.dylib"}"#.to_string(),
        )
    } else {
        let flavors = ["glibc", "musl"];
        let locators: Vec<String> = flavors
            .iter()
            .map(|libc| {
                format!(
                    r#"{{"os":"linux","arch":"{}","libc":"{libc}","type":"vendor","source":"libprobe-{libc}.so"}}"#,
                    std::env::consts::ARCH,
                )
            })
            .collect();
        (
            flavors
                .iter()
                .map(|libc| format!("libprobe-{libc}.so"))
                .collect(),
            locators.join(","),
        )
    };
    let mut cc = Command::new("cc");
    if cfg!(target_os = "macos") {
        cc.arg("-dynamiclib");
    } else {
        cc.args(["-shared", "-fPIC"]);
    }
    let built = root.join("vendor").join(&libraries[0]);
    let compiled = cc
        .arg("-o")
        .arg(&built)
        .arg(&source)
        .output()
        .expect("run cc");
    assert!(
        compiled.status.success(),
        "probe library build failed: {}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    for copy in &libraries[1..] {
        fs::copy(&built, root.join("vendor").join(copy)).expect("copy the probe library");
    }
    fs::write(
        root.join("project.json"),
        format!(
            r#"{{"name":"linkcallargs","version":"0.1.0","mfb":"1.0","kind":"executable","entry":"main","sources":[{{"root":"src","role":"main","include":["**/*.mfb"]}}],"targets":["native"],"libraries":{{"probe":[{locator}]}}}}"#
        ),
    )
    .expect("write project.json");
    fs::write(root.join("src/main.mfb"), MAIN_MFB).expect("write main.mfb");

    let executable = common::build_project(&root);
    let output = common::run_with_stdin(&executable, b"");
    assert_eq!(
        output.lines().collect::<Vec<_>>(),
        vec!["named 7", "half 1.50", "default 6", "named default 9"]
    );
}
