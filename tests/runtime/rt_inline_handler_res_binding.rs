//! bug-1580: a `RES` binding inside an inline `TRAP` handler is an ordinary
//! binding of an ordinary statement block (spec `error-model` §8.4, `resource-
//! management` §15): it compiles, and it is closed exactly once when the handler
//! block exits, by whichever exit leaves it.
//!
//! The binding was rejected as `TYPE_RESOURCE_REQUIRES_RES` ("bind it with `RES`")
//! because `resource_escape::walk_statement` never descended into a `Trapped`
//! handler, so the handler's `RES` names never reached `function.resource_owners`.
//! bug-1515 routed that walk through the shared `src/hir/blocks.rs` traversal,
//! which fixed this too; these tests pin it at every optimization level.
//!
//! Each program asserts what only a close can produce. The `fs::File` case writes
//! through a buffered handle, so the bytes are on disk when the statement after
//! `END TRAP` reads the file only if the handler's exit closed the handle. The
//! user `RESOURCE ... CLOSE BY` case links a probe library whose close op prints
//! the handle's id, so the output shows each close, its count (one per handler
//! run, never a second), and where it happened relative to the program's own
//! lines, for each handler exit: `RECOVER`, a nested handler, `RETURN`, `FAIL`,
//! `PROPAGATE` and `EXIT FOR`.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

const LEVELS: [&str; 4] = ["0", "1", "2", "3"];

fn run_at_levels(project: &Path, env: &[(&str, &str)], expected: &[&str]) {
    for level in LEVELS {
        let executable = common::build_project_opt(project, level);
        let output = common::run_with_env(&executable, env);
        assert_eq!(
            output.lines().collect::<Vec<_>>(),
            expected,
            "-O{level} output"
        );
    }
}

#[test]
fn a_handler_local_res_file_compiles_and_is_closed_when_the_handler_ends() {
    let project = common::temp_project(
        "b1580_fs",
        r#"IMPORT io
IMPORT fs
IMPORT os

FUNC main() AS Nothing
  LET path = os::getEnv("PROBE_DIR") & "/t2.txt"
  LET x = toInteger("zz") TRAP(e)
    RES h = fs::open(path, "write")
    fs::setBuffered(h, TRUE)
    fs::writeAll(h, "hello")
    RECOVER 0
  END TRAP
  io::print("x " & toString(x) & " file " & fs::readText(path))
END FUNC
"#,
    );
    let probe = project.join("probe");
    fs::create_dir_all(&probe).expect("probe dir");
    run_at_levels(
        &project,
        &[("PROBE_DIR", probe.to_str().unwrap())],
        &["x 0 file hello"],
    );
    let _ = fs::remove_dir_all(&project);
}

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

const MAIN_MFB: &str = r#"IMPORT io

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

FUNC mayFail(n AS Integer) AS Integer
  IF n < 0 THEN
    FAIL error(77000001, "negative")
  END IF
  RETURN n
END FUNC

FUNC viaReturn() AS Integer
  LET y = mayFail(-1) TRAP(e)
    RES k = p::open(3)
    io::print("return handler")
    RETURN 5
  END TRAP
  RETURN y
END FUNC

FUNC viaFail() AS Integer
  LET y = mayFail(-1) TRAP(e)
    RES k = p::open(4)
    io::print("fail handler")
    FAIL error(77000002, "out")
  END TRAP
  RETURN y
END FUNC

FUNC viaPropagate() AS Integer
  LET y = mayFail(-1) TRAP(e)
    RES k = p::open(5)
    io::print("propagate handler")
    PROPAGATE
  END TRAP
  RETURN y
END FUNC

FUNC viaExit() AS Integer
  MUT n AS Integer = 0
  FOR i = 1 TO 3
    LET y = mayFail(-1) TRAP(e)
      RES k = p::open(6)
      io::print("exit handler")
      EXIT FOR
    END TRAP
    n = n + y
  NEXT
  RETURN n
END FUNC

FUNC main() AS Nothing
  FOR i = 1 TO 2
    LET y = mayFail(-1) TRAP(e)
      RES k = p::open(1)
      io::print("recover handler " & toString(i))
      RECOVER 0
    END TRAP
    io::print("after recover " & toString(y))
  NEXT
  LET z = mayFail(-1) TRAP(e)
    RES a = p::open(2)
    LET w = mayFail(-2) TRAP(inner)
      RES b = p::open(20)
      io::print("inner handler")
      RECOVER 7
    END TRAP
    io::print("outer handler " & toString(w))
    RECOVER w
  END TRAP
  io::print("after nested " & toString(z))
  io::print("returned " & toString(viaReturn()))
  LET f = viaFail() TRAP(e)
    RECOVER -1
  END TRAP
  io::print("failed " & toString(f))
  LET g = viaPropagate() TRAP(e)
    RECOVER e.code
  END TRAP
  io::print("propagated " & toString(g))
  io::print("exited " & toString(viaExit()))
END FUNC
"#;

/// Build the probe library into `root/vendor` and return the project's library
/// locators. As in `rt_link_call_args`: a Linux build resolves the library for
/// both libc worlds of the host arch, and `vendor/` is flat, so the one library
/// the host `cc` builds is copied under each locator's filename.
fn build_probe_library(root: &Path) -> String {
    fs::create_dir_all(root.join("vendor")).expect("create vendor dir");
    let source = root.join("probe.c");
    fs::write(&source, PROBE_C).expect("write probe.c");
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
    locator
}

#[test]
fn a_handler_local_res_of_a_user_resource_is_closed_once_on_every_handler_exit() {
    let root = std::env::temp_dir().join(format!("mfb_bug1580_{}", common::unique_nonce()));
    fs::create_dir_all(root.join("src")).expect("create project");
    let locator = build_probe_library(&root);
    fs::write(
        root.join("project.json"),
        format!(
            r#"{{"name":"b1580link","version":"0.1.0","mfb":"1.0","kind":"executable","entry":"main","sources":[{{"root":"src","role":"main","include":["**/*.mfb"]}}],"targets":["native"],"libraries":{{"probe":[{locator}]}}}}"#
        ),
    )
    .expect("write project.json");
    fs::write(root.join("src/main.mfb"), MAIN_MFB).expect("write main.mfb");
    run_at_levels(
        &root,
        &[],
        &[
            "recover handler 1",
            "close 1",
            "after recover 0",
            "recover handler 2",
            "close 1",
            "after recover 0",
            "inner handler",
            "close 20",
            "outer handler 7",
            "close 2",
            "after nested 7",
            "return handler",
            "close 3",
            "returned 5",
            "fail handler",
            "close 4",
            "failed -1",
            "propagate handler",
            "close 5",
            "propagated 77000001",
            "exit handler",
            "close 6",
            "exited 0",
        ],
    );
    let _ = fs::remove_dir_all(&root);
}
