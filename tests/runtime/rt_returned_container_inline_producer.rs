//! bug-1582: a function that binds a record or list whose initializer produces a
//! resource in an element position, then `RETURN`s that binding, builds and hands
//! the resource to the caller, closed once by the caller's scope.
//!
//! The element is named by bug-695's hoist (`resource_hoist`, a synthesized
//! `RES $res_tmpN` placed before the statement). The bug-291 ordering gate read that
//! placement as "the resource is declared before its container" and rejected the
//! program with `TYPE_RESOURCE_RETURN_ORDER` naming `$res_tmp0`, a remedy the author
//! cannot write. The temporary is declared AT the statement that consumes it
//! (`resource_escape::place_hoisted_temporaries`), so a container that statement
//! declares is no ordering hazard, exactly as the direct `RETURN Holder[…, fs::open(…)]`.
//!
//! Each program asserts what only a correct hand-over produces, at every level:
//! the `fs::File` case writes through the returned handles after the callee
//! returned and reads the bytes back after the caller's scope closed them (with
//! `arena.0.live_bytes 0` under `--debug`); the user `RESOURCE` case links a probe
//! whose `use` and `close` print, so the output shows the handle alive in the
//! caller and closed exactly once, when the caller's scope ends.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::fs;

const LEVELS: [&str; 4] = ["0", "1", "2", "3"];

const FILE_MFB: &str = r#"IMPORT io
IMPORT fs
IMPORT os
IMPORT collections

TYPE Holder
  name AS String
  h AS RES fs::File
END TYPE

FUNC mkHolder(path AS String) AS Holder
  LET hd = Holder["holder", fs::open(path, "write")]
  RETURN hd
END FUNC

FUNC mkList(path AS String) AS List OF RES fs::File
  LET xs AS List OF RES fs::File = [fs::open(path, "write")]
  RETURN xs
END FUNC

FUNC main() AS Nothing
  LET one = os::getEnv("PROBE_DIR") & "/holder.txt"
  LET two = os::getEnv("PROBE_DIR") & "/list.txt"
  IF TRUE THEN
    LET hd = mkHolder(one)
    fs::setBuffered(hd.h, TRUE)
    fs::writeAll(hd.h, "ok")
    LET xs = mkList(two)
    fs::setBuffered(collections::get(xs, 0), TRUE)
    fs::writeAll(collections::get(xs, 0), "ok2")
  END IF
  io::print(fs::readText(one) & " " & fs::readText(two))
END FUNC
"#;

#[test]
fn a_returned_container_built_around_a_file_producer_hands_it_to_the_caller() {
    let project = common::temp_project("b1582_fs", FILE_MFB);
    let probe = project.join("probe");
    fs::create_dir_all(&probe).expect("probe dir");
    let env = [("PROBE_DIR", probe.to_str().unwrap())];
    for level in LEVELS {
        let executable = common::build_project_opt(&project, level);
        let output = common::run_with_env(&executable, &env);
        assert_eq!(output.lines().collect::<Vec<_>>(), ["ok ok2"], "-O{level}");
    }
    let executable = common::debug_report::build_debug_project("b1582_fs", &project);
    let output = std::process::Command::new(&executable)
        .env("PROBE_DIR", &probe)
        .output()
        .expect("run the --debug build");
    assert!(output.status.success(), "the --debug build failed");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines = common::debug_report::arena_lines("b1582_fs", &stderr);
    assert_eq!(
        common::debug_report::counter("b1582_fs", &lines, 0, "live_bytes"),
        0,
        "every record, list and holder is freed: {lines:?}"
    );
    let _ = fs::remove_dir_all(&project);
}

const PROBE_C: &str = r#"#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
static void say(const char *what, int64_t id) {
  char line[32];
  int n = snprintf(line, sizeof line, "%s %lld\n", what, (long long)id);
  write(1, line, n);
}
int64_t h_open(int64_t id, int64_t **out) {
  int64_t *p = malloc(sizeof *p);
  *p = id;
  *out = p;
  return 0;
}
int64_t h_use(int64_t *p) {
  say("use", *p);
  return 0;
}
int64_t h_close(int64_t *p) {
  say("close", *p);
  free(p);
  return 0;
}
"#;

const LINK_MFB: &str = r#"IMPORT io
IMPORT collections

RESOURCE H CLOSE BY p::close

LINK "probe" AS p
  FUNC open(id AS Integer) AS RES H
    SYMBOL "h_open"
    ABI (id CInt64, h OUT CPtr) AS status CInt64
    RETURN h
    SUCCESS_ON status = 0
  END FUNC
  FUNC use(h AS H) AS Nothing
    SYMBOL "h_use"
    ABI (h CPtr) AS status CInt64
    SUCCESS_ON status = 0
  END FUNC
  FUNC close(h AS H) AS Nothing
    SYMBOL "h_close"
    ABI (h CPtr) AS status CInt64
    SUCCESS_ON status = 0
  END FUNC
END LINK

TYPE Holder
  name AS String
  h AS RES H
END TYPE

FUNC mkHolder() AS Holder
  LET hd = Holder["holder", p::open(1)]
  RETURN hd
END FUNC

FUNC mkList() AS List OF RES H
  LET xs AS List OF RES H = [p::open(2)]
  RETURN xs
END FUNC

FUNC main() AS Nothing
  IF TRUE THEN
    LET hd = mkHolder()
    p::use(hd.h)
    io::print("got " & hd.name)
  END IF
  io::print("holder scope done")
  IF TRUE THEN
    LET xs = mkList()
    p::use(collections::get(xs, 0))
    io::print("got " & toString(len(xs)))
  END IF
  io::print("list scope done")
END FUNC
"#;

#[test]
fn a_returned_container_built_around_a_user_resource_is_closed_once_by_the_caller() {
    let root = std::env::temp_dir().join(format!("mfb_bug1582_{}", common::unique_nonce()));
    fs::create_dir_all(root.join("src")).expect("create project");
    let locator = common::link_probe::build_vendor_library(&root, "probe", PROBE_C);
    fs::write(
        root.join("project.json"),
        format!(
            r#"{{"name":"b1582link","version":"0.1.0","mfb":"1.0","kind":"executable","entry":"main","sources":[{{"root":"src","role":"main","include":["**/*.mfb"]}}],"targets":["native"],"libraries":{{"probe":[{locator}]}}}}"#
        ),
    )
    .expect("write project.json");
    fs::write(root.join("src/main.mfb"), LINK_MFB).expect("write main.mfb");
    for level in LEVELS {
        let executable = common::build_project_opt(&root, level);
        let output = common::run_with_env(&executable, &[]);
        assert_eq!(
            output.lines().collect::<Vec<_>>(),
            [
                "use 1",
                "got holder",
                "close 1",
                "holder scope done",
                "use 2",
                "got 1",
                "close 2",
                "list scope done",
            ],
            "-O{level}"
        );
    }
    let _ = fs::remove_dir_all(&root);
}
