//! bug-1623 / bug-1605: every `String` is valid UTF-8 by construction, so a builtin
//! that copies host bytes into a `String` validates them and raises `ErrEncoding`
//! (7-702-0004) for ill-formed bytes, as `os::args` and `os::prog` already did. Before
//! the fix `os::getEnv`, `os::getEnvOr` and `os::environ` (value AND name), and on
//! Linux `fs::listDirectory`, `fs::canonicalPath`, `fs::currentDirectory`,
//! `fs::tempDirectory` and `os::executablePath`, handed back a `String` holding the
//! raw byte `0xFF`.
//!
//! bug-2250: the host-directory readers (`os::userHomePath`, `userDocumentsPath`,
//! `appDataPath`, `appCachePath`, `appResourcePath`) hold the same rule, in their
//! copying form and in the in-place `s = os::userHomePath(s)` form.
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

/// A reader and its in-place form for each environment-based host directory. The
/// in-place line also prints the binding after the error: it must be untouched.
fn host_dir_program() -> String {
    let mut program = String::from("IMPORT io\nIMPORT os\nIMPORT strings\n");
    let mut main = String::from("\nFUNC main() AS Integer\n");
    for member in HOST_DIRS {
        program.push_str(&format!(
            r#"
FUNC {member}Copy() AS String
  RETURN "{member} " & toString(strings::byteLen(os::{member}()))
  TRAP(e)
    RETURN "{member} ERR " & toString(e.code)
  END TRAP
END FUNC

FUNC {member}InPlace() AS String
  MUT s AS String = "k"
  s = os::{member}(s)
  RETURN "{member} in place " & toString(strings::byteLen(s))
  TRAP(e)
    RETURN "{member} in place ERR " & toString(e.code) & " " & s
  END TRAP
END FUNC
"#
        ));
        main.push_str(&format!(
            "  io::print({member}Copy())\n  io::print({member}InPlace())\n"
        ));
    }
    program.push_str(&main);
    program.push_str("  RETURN 0\nEND FUNC\n");
    program
}

const HOST_DIRS: [&str; 4] = [
    "userHomePath",
    "userDocumentsPath",
    "appDataPath",
    "appCachePath",
];

/// Run the host-directory probe with `HOME` and the two XDG bases a Linux app
/// directory prefers set to raw bytes.
fn run_host_dirs(exe: &std::path::Path, home: &[u8], xdg: Option<&[u8]>) -> Vec<String> {
    let mut command = Command::new(exe);
    command.env("HOME", OsStr::from_bytes(home));
    for name in ["XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_CONFIG_HOME"] {
        command.env_remove(name);
    }
    if let Some(xdg) = xdg {
        for name in ["XDG_DATA_HOME", "XDG_CACHE_HOME"] {
            command.env(name, OsStr::from_bytes(xdg));
        }
    }
    let output = command.output().expect("run the host-directory probe");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "host-directory probe failed: {stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    stdout.lines().map(str::to_string).collect()
}

#[test]
fn an_ill_formed_host_directory_base_raises_err_encoding() {
    let exe = common::build_project(&common::temp_project(
        "host_utf8_dirs_bad",
        &host_dir_program(),
    ));
    let expected: Vec<String> = HOST_DIRS
        .iter()
        .flat_map(|member| {
            [
                format!("{member} ERR 77020004"),
                format!("{member} in place ERR 77020004 k"),
            ]
        })
        .collect();
    assert_eq!(
        run_host_dirs(&exe, b"/tmp/h\xff", Some(b"/tmp/x\xff")),
        expected,
        "no String may hold a non-UTF-8 host directory byte"
    );
}

#[test]
fn a_well_formed_host_directory_base_round_trips() {
    let exe = common::build_project(&common::temp_project(
        "host_utf8_dirs_good",
        &host_dir_program(),
    ));
    let lines = run_host_dirs(&exe, "/tmp/\u{e9}".as_bytes(), None);
    let lengths: Vec<usize> = lines
        .iter()
        .map(|line| {
            let last = line.rsplit(' ').next().expect("a line has words");
            last.parse()
                .unwrap_or_else(|_| panic!("a good base is read: {lines:?}"))
        })
        .collect();
    // `/tmp/é` is 7 bytes; each in-place result is the copying one joined with `/k`.
    assert_eq!(lengths[0], 7, "{lines:?}");
    for pair in lengths.chunks(2) {
        assert_eq!(pair[1], pair[0] + 2, "{lines:?}");
    }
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

FUNC resource() AS String
  RETURN show("appResourcePath", os::appResourcePath())
  TRAP(e)
    RETURN "appResourcePath ERR " & toString(e.code)
  END TRAP
END FUNC

FUNC resourceInPlace() AS String
  MUT s AS String = "k"
  s = os::appResourcePath(s)
  RETURN show("appResourcePath in place", s)
  TRAP(e)
    RETURN "appResourcePath in place ERR " & toString(e.code) & " " & s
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
  io::print(resource())
  io::print(resourceInPlace())
  RETURN 0
END FUNC
"#;

/// bug-2500: the executable's own file name is not part of `os::appResourcePath`'s result,
/// so an ill-formed file name in a well-formed directory must not matter, to the copying
/// call or to the in-place `s = os::appResourcePath(s)` (which used to take the whole
/// path through `os::executablePath`'s validation and raise `ErrEncoding`).
const EXE_NAME_PROGRAM: &str = r#"IMPORT io
IMPORT os

FUNC copy() AS String
  RETURN os::appResourcePath("k")
  TRAP(e)
    RETURN "copy ERR " & toString(e.code)
  END TRAP
END FUNC

FUNC inPlace() AS String
  MUT s AS String = "k"
  s = os::appResourcePath(s)
  RETURN s
  TRAP(e)
    RETURN "in place ERR " & toString(e.code) & " " & s
  END TRAP
END FUNC

FUNC main() AS Integer
  LET c AS String = copy()
  LET p AS String = inPlace()
  io::print("copy " & c)
  io::print("in place " & p)
  io::print("same " & toString(c = p))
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
            "appResourcePath ERR 77020004",
            "appResourcePath in place ERR 77020004 k",
        ],
        "no String may hold a non-UTF-8 host file-name byte"
    );
}

#[test]
fn a_non_utf8_executable_file_name_in_a_good_directory_does_not_matter_on_linux() {
    if !common::remote::run_target().starts_with("linux") {
        eprintln!("skipped: only a Linux filesystem stores a non-UTF-8 file name");
        return;
    }
    let name = "host_utf8_exe_name";
    let exe = build_for_run_target(name, EXE_NAME_PROGRAM);
    // `R` is a well-formed directory; the probe is copied into it under a file name that
    // holds byte 0xFF (`a\xffb`) and run from there. The resource base is `$R`, which holds
    // none of the file name's bytes, so both forms answer `$R/k`.
    let nonce = common::unique_nonce();
    let prefix = format!(
        "R=\"/tmp/mfb_rt_ok_{nonce}\"; \
         run() {{ [ \"$1\" = exec ] && shift; \
         rm -rf \"$R\" && mkdir -p \"$R\" && \
         cp \"$1\" \"$R/$(printf 'a\\377b')\" && cd \"$R\" && \"$R/$(printf 'a\\377b')\"; \
         s=$?; cd / && rm -rf \"$R\"; return $s; }}; run"
    );
    let output = common::remote::output_in_shell(&exe, &prefix);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{name}: {stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let base = format!("/tmp/mfb_rt_ok_{nonce}/k");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines,
        [
            format!("copy {base}").as_str(),
            format!("in place {base}").as_str(),
            "same TRUE",
        ],
        "the executable's file name is no part of the resource base"
    );
}
