//! bug-1865: on windows-x86_64 the timed stdin wait over a pipe (`io::readKey(t)`)
//! polls `PeekNamedPipe` in a `Sleep(10)` countdown. A pipe whose writer closed
//! makes `PeekNamedPipe` return FALSE and leave the available-byte count at the 0
//! pre-stored before the call, so an emitter that reads only the count takes a dead
//! pipe for an empty live one: it sleeps out the timeout and raises `ErrTimeout`
//! on every call, never `ErrEndOfFile`.
//!
//! The rule: after `PeekNamedPipe`, a zero BOOL (`rax`) reports the poll READY so
//! the shared reader's `ReadFile` observes the broken pipe as end of input, as the
//! POSIX targets' `poll` does. The Windows host is not available to the acceptance
//! harness, so the test inspects the emitted code plan.

#[path = "../common/mod.rs"]
mod common;
use common::temp_project;
use std::fs;
use std::process::Command;

const READ_KEY_TIMED: &str = "IMPORT io\n\n\
     FUNC main AS Integer\n\
    \x20 LET k AS io::Key = io::readKey(100)\n\
    \x20 RETURN 0\n\
     END FUNC\n";

fn field<'a>(instruction: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    instruction.get(key).and_then(|v| v.as_str())
}

#[test]
fn windows_pipe_poll_treats_a_failed_peek_as_ready() {
    let name = "poll_peek_windows";
    let project = temp_project(name, READ_KEY_TIMED);
    let output = Command::new(common::mfb_exe())
        .arg("build")
        .args(["-target", "windows-x86_64", "-ncode"])
        .arg(&project)
        .output()
        .expect("run mfb build -ncode");
    assert!(
        output.status.success(),
        "build failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let text = fs::read_to_string(project.join(format!("{name}.ncode"))).expect("read ncode");
    let plan: serde_json::Value = serde_json::from_str(&text).expect("parse ncode json");
    let _ = fs::remove_dir_all(&project);

    let mut peeks = 0;
    for function in plan["functions"].as_array().expect("functions array") {
        let instructions = function["instructions"].as_array().expect("instructions");
        for (at, instruction) in instructions.iter().enumerate() {
            if instruction["op"] != "bl" || field(instruction, "target") != Some("PeekNamedPipe") {
                continue;
            }
            peeks += 1;
            let symbol = function["symbol"].as_str().unwrap_or("?");
            // The BOOL is the low 32 bits of `rax`: it may be widened first, but the
            // test and the branch to the ready label come before anything reads the
            // available-byte count (a load from the frame) or branches elsewhere.
            let after = &instructions[at + 1..];
            let test = after
                .iter()
                .position(|i| i["op"] == "cmp_imm" && field(i, "lhs") == Some("rax"))
                .filter(|&t| t <= 2 && after[..t].iter().all(|i| i["op"] != "ldr_u64"));
            let tested_ready = test.is_some_and(|t| {
                field(&after[t], "rhs") == Some("0")
                    && after[t + 1]["op"] == "b.eq"
                    && field(&after[t + 1], "target").is_some_and(|l| l.contains("_poll_ready_"))
            });
            assert!(
                tested_ready,
                "{symbol}: the instructions after PeekNamedPipe must test its BOOL (rax == 0) \
                 and branch to the ready label before the available-byte count is read; got \
                 {:?}",
                &after[..after.len().min(4)]
            );
        }
    }
    assert!(peeks > 0, "no PeekNamedPipe call in the windows code plan");
}
