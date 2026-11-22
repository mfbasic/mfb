//! Regression tests for the program entry's `argc`/`argv` handling.
//!
//! bug-240: every arg-accepting program (`FUNC main(args AS List OF String)`)
//! SIGSEGV'd on linux-x86_64 — glibc and musl, console and `-app` — while
//! aarch64/riscv64/macOS were fine.
//!
//! The entry materializes argc/argv into `ARG[0]`/`ARG[1]`, then zeroes the
//! arena state with a loop whose end pointer is `SCRATCH[1]`. On AArch64
//! `SCRATCH[1]` is `x10`, distinct from `ARG[1]` = `x1`, so the args survived.
//! On x86-64 BOTH neutral tokens realize to **rsi** (`map_scratch_register(10)`
//! → `(10-9) % 11` = 1 → rsi; `CALL_ARGS[1]` → rsi), so the loop destroyed argv
//! two instructions after it was loaded; the entry then walked the arena address
//! as a `char**`. Same token-aliasing family as bug-85.
//!
//! The fix parks argc/argv into the callee-saved `SCRATCH[17]`/`SCRATCH[18]`
//! (x27/x28 → r12/r13) immediately, before anything can clobber them.
//!
//! Why this needed new tests: the only two arg-accepting-`main` fixtures
//! (`tests/rt-error/project/project-entry-{func,sub}-args-*`) run `-ast -ir`
//! only and `FAIL` on their first statement, so nothing exercised an
//! arg-accepting entry's native codegen — moving two instructions in every such
//! entry churned zero goldens.

#[path = "../common/mod.rs"]
mod common;
use common::temp_project;
use std::fs;
#[cfg(unix)]
use std::os::unix::ffi::OsStringExt;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

/// Echoes its argument vector one line at a time.
const ARGS_SOURCE: &str = "IMPORT io\n\n\
     FUNC main(args AS List OF String) AS Integer\n\
    \x20 io::print(\"argc=\" & toString(len(args)))\n\
    \x20 FOR EACH a IN args\n\
    \x20   io::print(\"arg: \" & a)\n\
    \x20 NEXT\n\
    \x20 RETURN 0\n\
     END FUNC\n";

/// Build for `target` with `-ncode` and return the parsed code plan.
fn build_ncode(name: &str, source: &str, target: &str, app: bool) -> serde_json::Value {
    let project = temp_project(name, source);
    let mut command = Command::new(common::mfb_exe());
    command.arg("build").args(["-target", target]).arg("-ncode");
    if app {
        command.arg("-app");
    }
    let output = command
        .arg(&project)
        .output()
        .expect("run mfb build -ncode");
    assert!(
        output.status.success(),
        "build failed for {target}:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let plan = fs::read_to_string(project.join(format!("{name}.ncode"))).expect("read ncode");
    let value = serde_json::from_str(&plan).expect("parse ncode json");
    let _ = fs::remove_dir_all(&project);
    value
}

fn function<'a>(plan: &'a serde_json::Value, symbol: &str) -> &'a Vec<serde_json::Value> {
    plan["functions"]
        .as_array()
        .expect("functions array")
        .iter()
        .find(|f| f["symbol"] == symbol)
        .unwrap_or_else(|| panic!("no {symbol} in code plan"))["instructions"]
        .as_array()
        .expect("instructions array")
}

fn field<'a>(instruction: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    instruction.get(key).and_then(|v| v.as_str())
}

/// The register an instruction writes, if any.
fn destination(instruction: &serde_json::Value) -> Option<&str> {
    field(instruction, "dst")
}

/// argv must still be intact when it is parked into a callee-saved register:
/// nothing may redefine argv's register between the point it becomes live and
/// the park. This is the bug stated as an invariant, and it holds on any ISA —
/// including one where the arg and scratch tokens share a physical register.
///
/// argv becomes live in one of two ways. A raw ELF entry derives it from the
/// initial stack (`add argv, sp, 8`), so it is live just after that instruction.
/// An entry that is CALLED (app mode) receives it as an incoming register
/// argument, so it is live from instruction 0 with no defining instruction —
/// which is why the scan cannot simply look for the first write to the register.
fn assert_argv_survives_to_park(
    instructions: &[serde_json::Value],
    argv_reg: &str,
    stack_pointer: &str,
    what: &str,
) {
    // The raw-ELF materialization, if this entry has one.
    let live_from = instructions
        .iter()
        .position(|i| {
            i["op"] == "add_imm"
                && destination(i) == Some(argv_reg)
                && field(i, "src") == Some(stack_pointer)
                && field(i, "imm") == Some("8")
        })
        .map_or(0, |index| index + 1);
    let park = instructions
        .iter()
        .enumerate()
        .skip(live_from)
        .find(|(_, i)| i["op"] == "mov" && field(i, "src") == Some(argv_reg))
        .map(|(index, _)| index)
        .unwrap_or_else(|| panic!("{what}: argv ({argv_reg}) is never parked into a register"));

    for (index, instruction) in instructions.iter().enumerate().take(park).skip(live_from) {
        assert_ne!(
            destination(instruction),
            Some(argv_reg),
            "{what}: argv ({argv_reg}) is clobbered at instruction {index} \
             ({instruction}) before it is parked at {park} — this is bug-240, \
             where the arena-state zero loop's end pointer aliased argv on x86-64"
        );
    }
}

/// x86-64 is where the aliasing bites: SysV `arg1` and `SCRATCH[1]` are both rsi.
#[test]
fn linux_x86_64_console_entry_parks_argv_before_clobbering_it() {
    let plan = build_ncode("entry_args_x86", ARGS_SOURCE, "linux-x86_64", false);
    assert_argv_survives_to_park(
        function(&plan, "_main"),
        "rsi",
        "rsp",
        "linux-x86_64 console entry",
    );
}

/// App mode runs the same entry body on the worker thread under its own symbol.
#[test]
fn linux_x86_64_app_entry_parks_argv_before_clobbering_it() {
    let plan = build_ncode("entry_args_x86_app", ARGS_SOURCE, "linux-x86_64", true);
    assert_argv_survives_to_park(
        function(&plan, "_mfb_macapp_program"),
        "rsi",
        "rsp",
        "linux-x86_64 app entry",
    );
}

/// The ISA that always worked: the invariant must keep holding there too, so a
/// future re-ordering cannot regress it.
#[test]
fn linux_aarch64_console_entry_parks_argv_before_clobbering_it() {
    let plan = build_ncode("entry_args_arm", ARGS_SOURCE, "linux-aarch64", false);
    assert_argv_survives_to_park(
        function(&plan, "_main"),
        "x1",
        "sp",
        "linux-aarch64 console entry",
    );
}

/// A raw PE entry has no incoming argc/argv registers. It must synthesize them
/// from GetCommandLineW even when the program never calls os::args, then park
/// the synthesized values before later runtime initialization clobbers rcx/rdx.
#[test]
fn windows_console_entry_builds_and_parks_argv_for_main() {
    let plan = build_ncode("entry_args_windows", ARGS_SOURCE, "windows-x86_64", false);
    let instructions = function(&plan, "_main");
    let argv_done = instructions
        .iter()
        .position(|i| {
            i["op"] == "label" && field(i, "name").is_some_and(|name| name.contains("_argv_ld_"))
        })
        .expect("Windows entry builds argv from the command line");
    let after_argv = &instructions[argv_done..];
    assert!(after_argv.iter().any(|i| {
        i["op"] == "mov" && field(i, "src") == Some("rcx") && field(i, "dst") == Some("r12")
    }));
    assert!(after_argv.iter().any(|i| {
        i["op"] == "mov" && field(i, "src") == Some("rdx") && field(i, "dst") == Some("r13")
    }));
}

/// An app-mode entry is CALLED by the worker, so it must take argc/argv from
/// registers rather than reading the raw-ELF `[sp]`/`sp+8` layout, which on a
/// worker stack is unrelated data (bug-240).
#[test]
fn linux_app_entry_reads_args_from_registers_not_the_stack() {
    let plan = build_ncode("entry_args_regs", ARGS_SOURCE, "linux-x86_64", true);
    let instructions = function(&plan, "_mfb_macapp_program");
    // The raw-ELF materialization is `ldr argc, [sp,0]` + `add argv, sp, 8`
    // before the frame is carved. Neither may appear in a called entry.
    let frame = instructions
        .iter()
        .position(|i| i["op"] == "sub_sp")
        .expect("entry carves a frame");
    for instruction in instructions.iter().take(frame) {
        assert!(
            !(instruction["op"] == "ldr_u64"
                && field(instruction, "base") == Some("rsp")
                && field(instruction, "offset") == Some("0")),
            "app-mode entry must not read argc off the worker stack: {instruction}"
        );
        assert!(
            !(instruction["op"] == "add_imm"
                && field(instruction, "src") == Some("rsp")
                && field(instruction, "imm") == Some("8")),
            "app-mode entry must not derive argv from the worker stack: {instruction}"
        );
    }
}

/// End-to-end on the host: an arg-accepting program actually receives its argv.
/// Host-only — the cross-target cases above cover the ISA where the bug lived.
#[test]
fn host_arg_accepting_program_receives_its_arguments() {
    let project = temp_project("entry_args_run", ARGS_SOURCE);
    let build = Command::new(common::mfb_exe())
        .arg("build")
        .arg(&project)
        .output()
        .expect("run mfb build");
    assert!(
        build.status.success(),
        "host build failed:\n{}\n{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    let exe = String::from_utf8_lossy(&build.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("Wrote executable to "))
        .map(PathBuf::from)
        .expect("build printed an executable path");

    let run = Command::new(&exe)
        .args(["alpha", "beta"])
        .output()
        .expect("run the built program");
    let stdout = String::from_utf8_lossy(&run.stdout).into_owned();
    assert!(
        run.status.success(),
        "arg-accepting program crashed: {:?}\n{stdout}",
        run.status
    );
    // argv[0] is the program itself, so the vector is [exe, alpha, beta].
    assert!(stdout.contains("argc=3"), "expected argc=3, got:\n{stdout}");
    assert!(stdout.contains("arg: alpha"), "missing alpha:\n{stdout}");
    assert!(stdout.contains("arg: beta"), "missing beta:\n{stdout}");

    let _ = fs::remove_dir_all(&project);
}

/// `os::args` is the host byte boundary: Unix permits argv entries that are not
/// UTF-8, and the generated program must reject them before an MFBASIC String is
/// materialized. Windows receives UTF-16 command lines, so this raw-byte case is
/// Unix-only; valid non-ASCII argv is covered by the ordinary host invocation.
#[cfg(unix)]
#[test]
fn os_args_rejects_malformed_host_utf8() {
    let project = temp_project(
        "os_args_invalid_utf8",
        "IMPORT os\nIMPORT io\nFUNC main() AS Integer\n  io::print(os::prog())\n  io::print(toString(len(os::args())))\n  RETURN 0\nEND FUNC\n",
    );
    let build = Command::new(common::mfb_exe())
        .arg("build")
        .arg(&project)
        .output()
        .expect("run mfb build");
    assert!(
        build.status.success(),
        "host build failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let exe = String::from_utf8_lossy(&build.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("Wrote executable to "))
        .map(PathBuf::from)
        .expect("build printed an executable path");
    let valid = Command::new(&exe)
        .arg0("chosen-invocation")
        .arg("h\u{e9}llo")
        .output()
        .expect("run the built program with a valid argv");
    let valid_stdout = String::from_utf8_lossy(&valid.stdout);
    assert!(
        valid.status.success(),
        "valid argv failed: {:?}\n{valid_stdout}",
        valid.status
    );
    let mut valid_lines = valid_stdout.lines();
    assert_eq!(valid_lines.next(), Some("chosen-invocation"));
    assert_eq!(valid_lines.next(), Some("1"));
    for invalid in [
        vec![0x80],
        vec![0xc2],
        vec![0xc0, 0x80],
        vec![0xed, 0xa0, 0x80],
        vec![0xf4, 0x90, 0x80, 0x80],
    ] {
        let run = Command::new(&exe)
            .arg(std::ffi::OsString::from_vec(invalid.clone()))
            .output()
            .expect("run the built program with invalid argv bytes");
        assert!(
            !run.status.success(),
            "invalid argv {invalid:?} unexpectedly succeeded: {}",
            String::from_utf8_lossy(&run.stdout)
        );
    }
    let run = Command::new(&exe)
        .arg0(std::ffi::OsString::from_vec(vec![0xc0, 0x80]))
        .output()
        .expect("run the built program with invalid argv[0] bytes");
    assert!(
        !run.status.success(),
        "invalid argv[0] unexpectedly succeeded"
    );
    let _ = fs::remove_dir_all(&project);
}

/// bug-743: `os::args` in an `--app` build. The standard entry runs on a worker
/// thread there, and the worker handed it `argc`/`argv` only when `main` itself
/// took an argument list — so a `FUNC main AS Integer` that called `os::args`
/// captured the argument block's POINTER as argc and a garbage argv: SIGSEGV on
/// macOS, an empty list on Linux GTK. Run headless on the host with two
/// arguments; the program must see exactly those two.
#[test]
fn app_build_os_args_without_a_main_parameter() {
    let name = "app_os_args";
    let project = temp_project(
        name,
        "IMPORT io\nIMPORT os\nIMPORT strings\n\nFUNC main AS Integer\n  io::print(\"ARGS \" & toString(len(os::args())) & \":\" & strings::join(os::args(), \",\"))\n  RETURN 0\nEND FUNC\n",
    );
    let exe = common::build_app(&project, name);
    let run = Command::new(&exe)
        .args(["one", "two"])
        .env("MFB_HEADLESS", "1")
        .output()
        .expect("run the app build");
    let stdout = String::from_utf8_lossy(&run.stdout).into_owned();
    assert!(
        run.status.success(),
        "app build calling os::args {}:\n{stdout}\n{}",
        common::exit_description(&run.status),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(stdout.contains("ARGS 2:one,two"), "{stdout}");
    let _ = fs::remove_dir_all(&project);
}

/// A no-args `main` that reads argv[0] only through `os::prog`.
const PROG_ONLY_SOURCE: &str = "IMPORT os\nIMPORT io\n\n\
     FUNC main() AS Integer\n\
    \x20 io::print(os::prog())\n\
    \x20 RETURN 0\n\
     END FUNC\n";

/// A no-args `main` that reads the argument vector only through `os::args`.
const ARGS_ONLY_SOURCE: &str = "IMPORT os\nIMPORT io\n\n\
     FUNC main() AS Integer\n\
    \x20 io::print(toString(len(os::args())))\n\
    \x20 RETURN 0\n\
     END FUNC\n";

/// Link `source` for windows-x86_64 (a full build, not `-ncode`: the missing
/// import is reported by the native object link) and return the PE bytes.
fn build_windows_exe(name: &str, source: &str, app: bool) -> Vec<u8> {
    let project = temp_project(name, source);
    let mut command = Command::new(common::mfb_exe());
    command.arg("build").args(["-target", "windows-x86_64"]);
    if app {
        command.arg("-app");
    }
    let output = command.arg(&project).output().expect("run mfb build");
    assert!(
        output.status.success(),
        "windows-x86_64 build failed (app={app}):\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let exe = String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("Wrote executable to "))
        .map(PathBuf::from)
        .expect("build printed an executable path");
    let bytes = fs::read(&exe).expect("read the PE");
    let _ = fs::remove_dir_all(&project);
    bytes
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

/// bug-1906: the entry builds argv from `GetCommandLineW` whenever the program
/// reads it (`os::args`, `os::prog`, or an `args` parameter). The import table
/// was keyed on the parameter alone, so an `os::prog`-only program emitted the
/// call and never imported the API: an internal link error on valid source.
/// Console and app entries share the predicate.
#[test]
fn windows_prog_only_program_imports_the_argv_apis() {
    for app in [false, true] {
        let pe = build_windows_exe("entry_prog_windows", PROG_ONLY_SOURCE, app);
        for api in [
            "GetCommandLineW",
            "CommandLineToArgvW",
            "LocalFree",
            "WideCharToMultiByte",
        ] {
            assert!(contains(&pe, api), "app={app}: import table lacks {api}");
        }
    }
}

/// The imports follow the predicate in both directions: a program that never
/// reads its arguments does not import the argv APIs, and `os::args` alone does.
#[test]
fn windows_argv_imports_follow_whether_the_program_reads_argv() {
    let silent = build_windows_exe(
        "entry_noargs_windows",
        "IMPORT io\n\nFUNC main() AS Integer\n  io::print(\"x\")\n  RETURN 0\nEND FUNC\n",
        false,
    );
    assert!(!contains(&silent, "GetCommandLineW"));
    assert!(!contains(&silent, "CommandLineToArgvW"));
    let args_only = build_windows_exe("entry_argsonly_windows", ARGS_ONLY_SOURCE, false);
    assert!(contains(&args_only, "GetCommandLineW"));
    assert!(contains(&args_only, "CommandLineToArgvW"));
}
