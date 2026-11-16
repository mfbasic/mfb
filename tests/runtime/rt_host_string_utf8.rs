//! bug-1623 / bug-1605: every `String` is valid UTF-8 by construction, so a builtin
//! that copies host bytes into a `String` validates them and raises `ErrEncoding`
//! (7-702-0004) for ill-formed bytes, as `os::args` and `os::prog` already did. Before
//! the fix `os::getEnv`, `os::getEnvOr` and `os::environ` (value AND name), and on
//! Linux `fs::listDirectory`, `fs::canonicalPath`, `fs::currentDirectory`,
//! `fs::tempDirectory` and `os::executablePath`, handed back a `String` holding the
//! raw byte `0xFF`.
//!
//! The environment cases run on this host (macOS and Linux both allow any bytes in an
//! environment entry). The file-name cases need a filesystem that stores a non-UTF-8
//! name, so they run only when the program runs on Linux: here, or on the
//! `MFB_TEST_REMOTE` box (`tests/common/remote.rs`).

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::process::Command;

const ENV_PROGRAM: &str = r#"IMPORT io
IMPORT os
IMPORT collections
IMPORT strings

FUNC getEnv(name AS String) AS String
  RETURN "getEnv " & toString(strings::byteLen(os::getEnv(name)))
  TRAP(e)
    RETURN "getEnv ERR " & toString(e.code)
  END TRAP
END FUNC

FUNC getEnvOr(name AS String) AS String
  RETURN "getEnvOr " & toString(strings::byteLen(os::getEnvOr(name, "")))
  TRAP(e)
    RETURN "getEnvOr ERR " & toString(e.code)
  END TRAP
END FUNC

FUNC environ(name AS String) AS String
  LET m AS Map OF String TO String = os::environ()
  RETURN "environ " & toString(strings::byteLen(collections::getOr(m, name, "")))
  TRAP(e)
    RETURN "environ ERR " & toString(e.code)
  END TRAP
END FUNC

FUNC main() AS Integer
  LET name AS String = os::getEnv("PROBE_NAME")
  io::print(getEnv(name))
  io::print(getEnvOr(name))
  io::print(environ(name))
  RETURN 0
END FUNC
"#;

/// Run the env probe with `PROBE_NAME=<probe>` and the extra raw entry `key=value`.
fn run_env(exe: &std::path::Path, probe: &str, key: &[u8], value: &[u8]) -> Vec<String> {
    let output = Command::new(exe)
        .env("PROBE_NAME", probe)
        .env(OsStr::from_bytes(key), OsStr::from_bytes(value))
        .output()
        .expect("run the env probe");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "env probe failed: {stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    stdout.lines().map(str::to_string).collect()
}

#[test]
fn an_ill_formed_environment_value_raises_err_encoding() {
    let exe = common::build_project(&common::temp_project("host_utf8_env_value", ENV_PROGRAM));
    assert_eq!(
        run_env(&exe, "BAD", b"BAD", b"a\xffb"),
        [
            "getEnv ERR 77020004",
            "getEnvOr ERR 77020004",
            "environ ERR 77020004"
        ],
        "a value holding byte 0xFF must not become a String"
    );
}

#[test]
fn an_ill_formed_environment_name_fails_the_whole_environ_snapshot() {
    let exe = common::build_project(&common::temp_project("host_utf8_env_name", ENV_PROGRAM));
    // The probed variable itself is fine; another entry's NAME is not UTF-8.
    let lines = run_env(&exe, "PROBE_NAME", b"BA\xfeK", b"1");
    assert_eq!(
        lines,
        ["getEnv 10", "getEnvOr 10", "environ ERR 77020004"],
        "a bad name anywhere fails the snapshot; the per-name readers are unaffected"
    );
}

#[test]
fn a_well_formed_environment_value_round_trips() {
    let exe = common::build_project(&common::temp_project("host_utf8_env_good", ENV_PROGRAM));
    // `é` (NFC) and `e` + U+0301 (NFD): byte-exact, no normalization.
    assert_eq!(
        run_env(&exe, "GOOD", b"GOOD", "\u{e9}e\u{301}=x".as_bytes()),
        ["getEnv 7", "getEnvOr 7", "environ 7"]
    );
}

const FS_PROGRAM: &str = r#"IMPORT io
IMPORT os
IMPORT fs
IMPORT collections
IMPORT strings

FUNC show(label AS String, s AS String) AS String
  RETURN label & " " & toString(strings::byteLen(s))
END FUNC

FUNC listBad() AS String
  RETURN "listDirectory " & toString(len(fs::listDirectory("target/u")))
  TRAP(e)
    RETURN "listDirectory ERR " & toString(e.code)
  END TRAP
END FUNC

FUNC listGood() AS String
  LET names AS List OF String = fs::listDirectory("target/g")
  RETURN show("listGood", collections::get(names, 0))
  TRAP(e)
    RETURN "listGood ERR " & toString(e.code)
  END TRAP
END FUNC

FUNC canonical() AS String
  RETURN show("canonicalPath", fs::canonicalPath("target"))
  TRAP(e)
    RETURN "canonicalPath ERR " & toString(e.code)
  END TRAP
END FUNC

FUNC canonicalGood() AS String
  RETURN show("canonicalGood", fs::canonicalPath("/"))
  TRAP(e)
    RETURN "canonicalGood ERR " & toString(e.code)
  END TRAP
END FUNC

FUNC current() AS String
  RETURN show("currentDirectory", fs::currentDirectory())
  TRAP(e)
    RETURN "currentDirectory ERR " & toString(e.code)
  END TRAP
END FUNC

FUNC temp() AS String
  RETURN show("tempDirectory", fs::tempDirectory())
  TRAP(e)
    RETURN "tempDirectory ERR " & toString(e.code)
  END TRAP
END FUNC

FUNC exe() AS String
  RETURN show("executablePath", os::executablePath())
  TRAP(e)
    RETURN "executablePath ERR " & toString(e.code)
  END TRAP
END FUNC

FUNC main() AS Integer
  io::print(listBad())
  io::print(listGood())
  io::print(canonical())
  io::print(canonicalGood())
  io::print(current())
  io::print(temp())
  io::print(exe())
  RETURN 0
END FUNC
"#;

/// Build `source` for where the test's programs run (this host, or the
/// `MFB_TEST_REMOTE` box) and return the executable for that machine's libc.
fn build_for_run_target(name: &str, source: &str) -> std::path::PathBuf {
    let output = Command::new(common::mfb_exe())
        .arg("build")
        .args(common::remote::build_args())
        .arg(common::temp_project(name, source))
        .output()
        .expect("run mfb build");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{name} failed to build:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let written: Vec<&str> = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("Wrote executable to "))
        .collect();
    common::remote::pick_executable(&written)
        .unwrap_or_else(|| panic!("{name}: no executable in build output:\n{stdout}"))
}

#[test]
fn a_non_utf8_file_name_raises_err_encoding_on_linux() {
    if !common::remote::run_target().starts_with("linux") {
        eprintln!("skipped: only a Linux filesystem stores a non-UTF-8 file name");
        return;
    }
    let name = "host_utf8_fs_names";
    let exe = build_for_run_target(name, FS_PROGRAM);
    // `R` is a directory whose own name holds byte 0xFF; the probe is copied into it
    // and run from it with `TMPDIR=$R`, so the working directory, the executable path,
    // the temp directory and every resolved path under it are ill-formed. `target/u`
    // holds one file named `a\xffb`; `target/g` holds one file named `é` (2 bytes).
    // `run` takes the probe's path as its last argument (a local run passes `exec`
    // first).
    let nonce = common::unique_nonce();
    let prefix = format!(
        "R=\"/tmp/mfb_rt_$(printf 'r\\377')_{nonce}\"; \
         run() {{ [ \"$1\" = exec ] && shift; \
         rm -rf \"$R\" && mkdir -p \"$R/target/u\" \"$R/target/g\" && \
         printf hi > \"$R/target/u/$(printf 'a\\377b')\" && \
         printf hi > \"$R/target/g/$(printf '\\303\\251')\" && \
         cp \"$1\" \"$R/prog\" && cd \"$R\" && TMPDIR=\"$R\" \"$R/prog\"; \
         s=$?; cd / && rm -rf \"$R\"; return $s; }}; run"
    );
    let output = common::remote::output_in_shell(&exe, &prefix);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{name}: {stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines,
        [
            "listDirectory ERR 77020004",
            "listGood 2",
            "canonicalPath ERR 77020004",
            "canonicalGood 1",
            "currentDirectory ERR 77020004",
            "tempDirectory ERR 77020004",
            "executablePath ERR 77020004",
        ],
        "no String may hold a non-UTF-8 host file-name byte"
    );
}
