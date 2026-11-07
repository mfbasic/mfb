//! bug-972: a close request never ends a running `--app` program; it is delivered to
//! the program as `app::shouldClose()` (owner decision 2026-10-05).
//!
//! Each backend's close path — macOS `applicationShouldTerminate:` (Cmd-Q, Quit) and
//! `windowShouldClose:` (the close button), Windows `WM_CLOSE` (the close button,
//! Alt-F4, the taskbar), GTK `close-request` — stores 1 into the one process-global
//! `requested` word and refuses the close; `app::shouldClose` loads that word. Once
//! the program has finished (its worker reached the finish helper, which sets the
//! `finished` word) a close takes its old path, so a `--debug` window kept open on
//! the last output still closes.
//!
//! These run the emitted handlers in the `-ncode` interpreter with a platform model
//! that answers nothing but what the case allows: a handler that called
//! `DefWindowProcW`, `g_application_quit` or `_exit` where the close must be refused
//! fails the run naming the call. The real windows were closed on each platform too
//! (bug-972's doc lists the runs).

#[path = "../common/mod.rs"]
mod common;

use common::ncode_emu::{data_cstr, find_calls, Abi, Externals, Machine, Sym};
use common::{build_ncode_app, temp_project};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// A Console-start program that asks (`shouldClose` emitted) and a `None`-start one
/// whose window the reconcile builds later.
const CONSOLE_PROGRAM: &str = r#"IMPORT app
IMPORT io

FUNC main() AS Nothing
  WHILE NOT app::shouldClose()
    io::print("tick")
  END WHILE
END FUNC
"#;
const NONE_PROGRAM: &str = r#"IMPORT app
IMPORT io

FUNC main() AS Nothing
  app::setMode(app::Mode.Console)
  WHILE NOT app::shouldClose()
    io::print("tick")
  END WHILE
END FUNC
"#;

const CLOSE: &str = "_mfb_rt_app_close";
const REQUESTED: u64 = 0;
const FINISHED: u64 = 8;
const SHOULD_CLOSE: &str = "_mfb_rt_app_app_shouldClose";

fn ncode_of(target: &'static str, program: &'static str) -> &'static Value {
    type Cache = Mutex<HashMap<(&'static str, &'static str), &'static Value>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.entry((target, program)).or_insert_with(|| {
        let project = temp_project("app_close_request", program);
        let ncode = build_ncode_app(&project, target, "app_close_request");
        let _ = std::fs::remove_dir_all(&project);
        Box::leak(Box::new(ncode))
    })
}

/// The platform as a close handler may see it: the calls a case allows, each
/// recorded; any other call fails the run.
struct Platform {
    allowed: &'static [&'static str],
    calls: Vec<String>,
}

impl Platform {
    fn allowing(allowed: &'static [&'static str]) -> Platform {
        Platform {
            allowed,
            calls: Vec::new(),
        }
    }
}

impl Externals for Platform {
    fn call(&mut self, m: &mut Machine, name: &str) -> Option<u64> {
        if !self.allowed.contains(&name) {
            return None;
        }
        self.calls.push(name.to_string());
        match name {
            "_exit" | "__exit" | "ExitThread" => {
                m.halt();
                Some(0)
            }
            "PostMessageW" => Some(1),
            _ => Some(0),
        }
    }
}

fn words(machine: &mut Machine) -> (u64, u64) {
    let close = machine.address_of(CLOSE);
    (
        machine.read_u64(close + REQUESTED),
        machine.read_u64(close + FINISHED),
    )
}

fn set_finished(machine: &mut Machine) {
    let close = machine.address_of(CLOSE);
    machine.write_uint(close + FINISHED, 8, 1);
}

/// Where an MFBASIC runtime member leaves its `Boolean` answer.
fn answer(machine: &Machine) -> u64 {
    machine.reg(match machine.abi {
        Abi::Aarch64 => "x1",
        Abi::SysV => "rsi",
        Abi::Win64 => "rdx",
        Abi::Riscv => unreachable!("no app mode on RISC-V"),
    })
}

/// `app::shouldClose` answers the `requested` word on every app target.
#[test]
fn should_close_answers_the_requested_word() {
    for target in [
        "macos-aarch64",
        "windows-x86_64",
        "linux-aarch64",
        "linux-x86_64",
    ] {
        let ncode = ncode_of(target, CONSOLE_PROGRAM);
        for requested in [0, 1] {
            let mut machine = Machine::new(ncode);
            let close = machine.address_of(CLOSE);
            machine.write_uint(close + REQUESTED, 8, requested);
            machine.call(SHOULD_CLOSE, &[], &mut Platform::allowing(&[]));
            assert_eq!(answer(&machine), requested, "{target}");
        }
    }
}

/// The IMPs a macOS class registers for `selector`, from its `class_addMethod` calls.
fn mac_imps(ncode: &Value, selector: &str) -> Vec<String> {
    let mut imps: Vec<String> = find_calls(ncode, "_class_addMethod")
        .into_iter()
        .filter(|site| match &site.args[1] {
            Sym::Call(callee, args) if callee == "_sel_registerName" => {
                matches!(&args[0], Sym::Addr(s) if data_cstr(ncode, s).as_deref() == Some(selector))
            }
            _ => false,
        })
        .filter_map(|site| match &site.args[2] {
            Sym::Addr(imp) => Some(imp.clone()),
            _ => None,
        })
        .collect();
    imps.sort();
    imps.dedup();
    imps
}

/// How many `setDelegate:` sends `function` makes.
fn set_delegate_sends(ncode: &Value, function: &str) -> usize {
    find_calls(ncode, "_objc_msgSend")
        .into_iter()
        .filter(|site| site.function == function)
        .filter(|site| match &site.args[1] {
            Sym::Call(callee, args) if callee == "_sel_registerName" => {
                matches!(&args[0], Sym::Addr(s) if data_cstr(ncode, s).as_deref() == Some("setDelegate:"))
            }
            _ => false,
        })
        .count()
}

/// macOS: Cmd-Q / Quit (`applicationShouldTerminate:`) and the close button
/// (`windowShouldClose:`, asked of the window's delegate) record the request and
/// answer NSTerminateCancel / NO (0) while the program runs, and NSTerminateNow /
/// YES (1) once it has finished. Every window the program can show has the app
/// delegate as its delegate: the startup one (`_main` sets NSApp's and the window's)
/// and one the reconcile builds for a `None`-start program.
#[test]
fn macos_refuses_a_close_while_the_program_runs() {
    for program in [CONSOLE_PROGRAM, NONE_PROGRAM] {
        let ncode = ncode_of("macos-aarch64", program);
        for selector in ["applicationShouldTerminate:", "windowShouldClose:"] {
            let imps = mac_imps(ncode, selector);
            assert_eq!(imps.len(), 1, "one IMP for {selector}: {imps:?}");
            let mut machine = Machine::new(ncode);
            for attempt in 1..=2 {
                let reply =
                    machine.call(&imps[0], &[0x10, 0x20, 0x30], &mut Platform::allowing(&[]));
                assert_eq!(reply, 0, "{selector}, attempt {attempt}: refused");
                assert_eq!(words(&mut machine), (1, 0), "{selector}: recorded");
            }
            set_finished(&mut machine);
            let reply = machine.call(&imps[0], &[0x10, 0x20, 0x30], &mut Platform::allowing(&[]));
            assert_eq!(
                reply, 1,
                "{selector}: allowed once the program has finished"
            );
        }
    }
    assert_eq!(
        set_delegate_sends(ncode_of("macos-aarch64", CONSOLE_PROGRAM), "_main"),
        2,
        "NSApp's delegate and the startup window's"
    );
    assert_eq!(
        set_delegate_sends(
            ncode_of("macos-aarch64", NONE_PROGRAM),
            "_mfb_macapp_reconcile_build"
        ),
        1,
        "a window the reconcile builds gets the app delegate"
    );
}

/// Windows: `WM_CLOSE` (the close button, Alt-F4's `SC_CLOSE`, the taskbar) is
/// answered 0 with no `DefWindowProcW` (whose `DestroyWindow` would quit) while the
/// program runs, and takes `DefWindowProcW` once it has finished.
#[test]
fn windows_refuses_a_close_while_the_program_runs() {
    const WM_CLOSE: u64 = 0x10;
    let ncode = ncode_of("windows-x86_64", CONSOLE_PROGRAM);
    let mut machine = Machine::new(ncode);
    for attempt in 1..=2 {
        let mut platform = Platform::allowing(&[]);
        let reply = machine.call(
            "_mfb_winapp_wndproc",
            &[0x4242, WM_CLOSE, 0, 0],
            &mut platform,
        );
        assert_eq!(reply, 0, "attempt {attempt}");
        assert_eq!(words(&mut machine), (1, 0), "attempt {attempt}: recorded");
    }
    set_finished(&mut machine);
    let mut platform = Platform::allowing(&["DefWindowProcW"]);
    machine.call(
        "_mfb_winapp_wndproc",
        &[0x4242, WM_CLOSE, 0, 0],
        &mut platform,
    );
    assert_eq!(platform.calls, ["DefWindowProcW"], "the default close");
}

/// GTK: `close-request` returns TRUE (the close is stopped) with no
/// `g_application_quit` while the program runs, and quits and returns FALSE once it
/// has finished.
#[test]
fn gtk_refuses_a_close_while_the_program_runs() {
    for target in ["linux-aarch64", "linux-x86_64"] {
        let ncode = ncode_of(target, CONSOLE_PROGRAM);
        let mut handlers: Vec<String> = find_calls(ncode, "g_signal_connect_data")
            .into_iter()
            .filter(|site| matches!(&site.args[1], Sym::Addr(s) if data_cstr(ncode, s).as_deref() == Some("close-request")))
            .filter_map(|site| match &site.args[2] {
                Sym::Addr(handler) => Some(handler.clone()),
                _ => None,
            })
            .collect();
        handlers.sort();
        handlers.dedup();
        assert_eq!(handlers.len(), 1, "{target}: one close-request handler");
        let mut machine = Machine::new(ncode);
        for attempt in 1..=2 {
            let reply = machine.call(&handlers[0], &[0x10, 0], &mut Platform::allowing(&[]));
            assert_eq!(
                reply, 1,
                "{target}, attempt {attempt}: the close is stopped"
            );
            assert_eq!(words(&mut machine), (1, 0), "{target}: recorded");
        }
        set_finished(&mut machine);
        let mut platform = Platform::allowing(&["g_application_quit"]);
        let reply = machine.call(&handlers[0], &[0x10, 0], &mut platform);
        assert_eq!(reply, 0, "{target}: the default close");
        assert_eq!(platform.calls, ["g_application_quit"], "{target}");
    }
}

/// The finish helper marks the program finished before it exits (a release build
/// here), on every backend.
#[test]
fn the_finish_helper_marks_the_program_finished() {
    for (target, finish) in [
        ("macos-aarch64", "_mfb_macapp_program_finish"),
        ("windows-x86_64", "_mfb_winapp_program_finish"),
        ("linux-aarch64", "_mfb_gtkapp_finish"),
        ("linux-x86_64", "_mfb_gtkapp_finish"),
    ] {
        let ncode = ncode_of(target, CONSOLE_PROGRAM);
        let mut machine = Machine::new(ncode);
        // Windows posts its quit to the main window, which the bootstrap stored.
        if machine.has_function("_mfb_winapp_wndproc") {
            let hwnd = machine.address_of("_mfb_winapp_main_hwnd");
            machine.write_uint(hwnd, 8, 0x4242);
        }
        let mut platform = Platform::allowing(&["_exit", "__exit", "PostMessageW", "ExitThread"]);
        machine.call(finish, &[7], &mut platform);
        assert_eq!(words(&mut machine).1, 1, "{target}: {:?}", platform.calls);
    }
}
