//! bug-1086: a Vulkan frame counts as drawn only when every submit and wait it
//! depends on succeeded.
//!
//! `vkQueueSubmit` and `vkQueueWaitIdle` answer a `VkResult`; `VK_ERROR_DEVICE_LOST`
//! and the like mean the target was written in part or not at all. Metal's twin of
//! this rule is bug-1024: a frame the GPU did not finish is declined, and the caller
//! draws it in software, as a scene the predicate refuses.
//!
//! ## Why this reads the emitted code rather than running a frame
//!
//! The development host has no Vulkan backend, and no driver can be made to lose its
//! device on demand. The frame emitter is thousands of instructions of float work the
//! `-ncode` interpreter does not model, so the contract is read off the `-ncode` dump
//! of every target with a Vulkan backend: each submit's and each wait's answer is
//! tested, and a failure leaves for the one decline exit the frame already takes when
//! an entry point is missing — the exit that answers FALSE.

#[path = "../common/mod.rs"]
mod common;

use common::ncode_emu::{data_cstr, Abi};
use common::{build_ncode_app, temp_project};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

const SOURCE: &str = r#"IMPORT app
IMPORT canvas
IMPORT vector
IMPORT color

FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  LET dot AS canvas::DrawItem = canvas::Circle[id := "", position := vector::Float2[x := 600.0, y := 400.0], radius := 60.0, paint := canvas::fill(color::rgb(40, 200, 120)), transform := canvas::Transform[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]]
  canvas::present([dot])
END FUNC
"#;

/// Every target with a Vulkan backend.
const TARGETS: [&str; 3] = ["linux-aarch64", "linux-x86_64", "windows-x86_64"];

/// The readback seam (`canvas::vulkanDrawScene`), on every Vulkan target.
const READBACK: &str = "_mfb_rt_canvas_canvas_vulkanDrawScene";
/// The direct present (`canvas::vulkanPresentScene`), which has a swapchain path on
/// Windows only.
const PRESENT: &str = "_mfb_rt_canvas_canvas_vulkanPresentScene";

/// The calls whose failure means the frame was not drawn.
const CHECKED: [&str; 2] = ["vkQueueSubmit", "vkQueueWaitIdle"];

fn ncode_for(target: &'static str) -> &'static Value {
    static CACHE: OnceLock<Mutex<HashMap<&'static str, &'static Value>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.entry(target).or_insert_with(|| {
        let project = temp_project("canvas_vulkan_frame_result", SOURCE);
        let ncode = build_ncode_app(&project, target, "canvas_vulkan_frame_result");
        let _ = std::fs::remove_dir_all(&project);
        Box::leak(Box::new(ncode))
    })
}

fn instructions<'a>(ncode: &'a Value, symbol: &str) -> &'a [Value] {
    ncode["functions"]
        .as_array()
        .expect("functions")
        .iter()
        .find(|f| f["symbol"].as_str() == Some(symbol))
        .unwrap_or_else(|| panic!("no `{symbol}` in the dump"))["instructions"]
        .as_array()
        .expect("instructions")
}

fn op(i: &Value) -> &str {
    i["op"].as_str().unwrap_or("")
}

fn get<'a>(i: &'a Value, key: &str) -> &'a str {
    i[key].as_str().unwrap_or("")
}

/// Where an MFBASIC runtime member leaves its `Boolean` answer.
fn answer_register(abi: Abi) -> &'static str {
    match abi {
        Abi::Aarch64 => "x1",
        Abi::SysV => "rsi",
        Abi::Win64 => "rdx",
        Abi::Riscv => unreachable!("canvas has no RISC-V target"),
    }
}

/// The C result register.
fn c_return(abi: Abi) -> &'static str {
    match abi {
        Abi::Aarch64 => "x0",
        Abi::SysV | Abi::Win64 => "rax",
        Abi::Riscv => unreachable!("canvas has no RISC-V target"),
    }
}

/// The frame's decline exit: where the frame goes when the submit's entry point is
/// missing (the null test after its loader lookup). Every lookup of a submit or a
/// wait leaves for that one exit.
fn decline_label(ncode: &Value, ins: &[Value], symbol: &str) -> String {
    let mut targets: Vec<&str> = Vec::new();
    for (at, i) in ins.iter().enumerate() {
        if op(i) == "adrp"
            && data_cstr(ncode, get(i, "symbol"))
                .is_some_and(|name| CHECKED.contains(&name.as_str()))
        {
            // `cmp_imm 0` + `b.eq` on x86-64, `cbz` on AArch64.
            let branch = ins[at..]
                .iter()
                .find(|j| matches!(op(j), "b.eq" | "cbz"))
                .expect("a lookup is tested for NULL");
            targets.push(get(branch, "target"));
        }
    }
    targets.sort_unstable();
    targets.dedup();
    assert_eq!(
        targets.len(),
        1,
        "{symbol}: every missing submit or wait leaves for one exit, got {targets:?}"
    );
    targets[0].to_string()
}

/// Each call through a pointer the loader resolved for `name`: the index of its `blr`.
fn calls_to(ncode: &Value, ins: &[Value], name: &str) -> Vec<usize> {
    let mut calls = Vec::new();
    for (at, i) in ins.iter().enumerate() {
        if op(i) == "adrp" && data_cstr(ncode, get(i, "symbol")).as_deref() == Some(name) {
            let call = (at..ins.len())
                .find(|k| op(&ins[*k]) == "blr")
                .expect("a resolved entry point is called");
            calls.push(call);
        }
    }
    calls
}

/// Every submit and every wait is followed by a test of its `VkResult` that leaves for
/// the decline exit when it is not `VK_SUCCESS` (0).
fn assert_results_tested(ncode: &Value, target: &str, symbol: &str) {
    let abi = Abi::for_target(target);
    let ins = instructions(ncode, symbol);
    let decline = decline_label(ncode, ins, symbol);
    for name in CHECKED {
        let calls = calls_to(ncode, ins, name);
        assert!(!calls.is_empty(), "{target} {symbol}: no call to {name}");
        for call in calls {
            // A `VkResult` is a C `int`: the word is sign-extended first.
            let extend = &ins[call + 1];
            assert!(
                op(extend) == "sxtw"
                    && get(extend, "dst") == c_return(abi)
                    && get(extend, "src") == c_return(abi),
                "{target} {symbol}: the {name} at instruction {call} does not narrow its \
                 result to the C int it is; got {extend}"
            );
            let call = call + 1;
            let next = &ins[call + 1];
            // `cbnz` on AArch64; `cmp_imm 0` + `b.ne` on x86-64.
            let declines = if op(next) == "cbnz" {
                get(next, "register") == c_return(abi) && get(next, "target") == decline
            } else {
                let branch = &ins[call + 2];
                op(next) == "cmp_imm"
                    && get(next, "lhs") == c_return(abi)
                    && get(next, "rhs") == "0"
                    && op(branch) == "b.ne"
                    && get(branch, "target") == decline
            };
            assert!(
                declines,
                "{target} {symbol}: the {name} at instruction {call} is not followed by a \
                 test of its result that declines the frame ({decline}); got {next} {}",
                ins[call + 2]
            );
        }
    }
}

/// The value the answer register holds when the function returns from `label`, read
/// along the straight line (following unconditional branches) to `ret`.
fn answer_from(ins: &[Value], label: &str, abi: Abi) -> Option<String> {
    let register = answer_register(abi);
    let mut at = ins
        .iter()
        .position(|i| op(i) == "label" && get(i, "name") == label)
        .unwrap_or_else(|| panic!("no label {label}"));
    let mut value = None;
    for _ in 0..ins.len() {
        let i = &ins[at];
        match op(i) {
            "ret" => return value,
            "b" => {
                let target = get(i, "target");
                at = ins
                    .iter()
                    .position(|j| op(j) == "label" && get(j, "name") == target)
                    .unwrap_or_else(|| panic!("no label {target}"));
                continue;
            }
            _ => {
                if get(i, "dst") == register {
                    value = (op(i) == "mov_imm").then(|| get(i, "value").to_string());
                }
            }
        }
        at += 1;
    }
    panic!("no return from {label}")
}

#[test]
fn every_vulkan_submit_and_wait_result_is_tested_before_the_frame_counts() {
    for target in TARGETS {
        let ncode = ncode_for(target);
        assert_results_tested(ncode, target, READBACK);
        if target.starts_with("windows") {
            assert_results_tested(ncode, target, PRESENT);
        }
    }
}

/// The readback's decline exit answers FALSE, so `__canvas_renderVulkan` declines the
/// frame and the software renderer draws it.
#[test]
fn a_declined_vulkan_readback_answers_false() {
    for target in TARGETS {
        let ncode = ncode_for(target);
        let abi = Abi::for_target(target);
        let ins = instructions(ncode, READBACK);
        let decline = decline_label(ncode, ins, READBACK);
        assert_eq!(
            answer_from(ins, &decline, abi).as_deref(),
            Some("0"),
            "{target}: the readback's decline exit must answer FALSE"
        );
    }
}
