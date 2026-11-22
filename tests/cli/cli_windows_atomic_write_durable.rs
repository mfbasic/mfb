//! bug-1866: `fs::writeTextAtomic` / `fs::writeBytesAtomic` promise that, once they
//! return, the replacement survives a crash. The POSIX targets get that by fsyncing
//! the parent directory after `rename`. On windows-x86_64 the shared tail opened the
//! parent through the file-shaped `CreateFileW` seam with disposition 0 and access 0
//! (always `ERROR_INVALID_PARAMETER`), and the `MoveFileExW` lacked
//! `MOVEFILE_WRITE_THROUGH`, so nothing made the rename durable.
//!
//! The rule: a platform whose rename is write-through (Windows: `MoveFileExW` with
//! `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH` = 9) emits no parent
//! directory open; a platform whose rename is not (Linux, macOS) still does. The
//! test inspects the emitted code plans (a PE cannot run in the acceptance harness).

#[path = "../common/mod.rs"]
mod common;
use common::temp_project;
use std::fs;
use std::process::Command;

const SOURCE: &str = "IMPORT fs\n\n\
     FUNC main AS Integer\n\
    \x20 fs::writeTextAtomic(\"y.txt\", \"z\")\n\
    \x20 fs::writeBytesAtomic(\"y.bin\", [72b, 105b])\n\
    \x20 RETURN 0\n\
     END FUNC\n";

fn field<'a>(instruction: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    instruction.get(key).and_then(|v| v.as_str())
}

fn build_plan(name: &str, target: &str) -> serde_json::Value {
    let project = temp_project(name, SOURCE);
    let output = Command::new(common::mfb_exe())
        .arg("build")
        .args(["-target", target, "-ncode"])
        .arg(&project)
        .output()
        .expect("run mfb build -ncode");
    assert!(
        output.status.success(),
        "build failed for {target}:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let text = fs::read_to_string(project.join(format!("{name}.ncode"))).expect("read ncode");
    let _ = fs::remove_dir_all(&project);
    serde_json::from_str(&text).expect("parse ncode json")
}

/// The two atomic-write helpers' instruction lists.
fn atomic_helpers(plan: &serde_json::Value) -> Vec<(String, Vec<serde_json::Value>)> {
    let found: Vec<_> = plan["functions"]
        .as_array()
        .expect("functions array")
        .iter()
        .filter(|f| {
            f["symbol"].as_str().is_some_and(|s| {
                s.ends_with("_writeTextAtomic") || s.ends_with("_writeBytesAtomic")
            })
        })
        .map(|f| {
            (
                f["symbol"].as_str().unwrap().to_string(),
                f["instructions"].as_array().expect("instructions").clone(),
            )
        })
        .collect();
    assert_eq!(found.len(), 2, "both atomic helpers are in the plan");
    found
}

#[test]
fn windows_atomic_rename_is_write_through_and_opens_no_directory() {
    let plan = build_plan("atomic_durable_windows", "windows-x86_64");
    for (symbol, instructions) in atomic_helpers(&plan) {
        let moves: Vec<usize> = instructions
            .iter()
            .enumerate()
            .filter(|(_, i)| i["op"] == "bl" && field(i, "target") == Some("MoveFileExW"))
            .map(|(at, _)| at)
            .collect();
        assert_eq!(moves.len(), 1, "{symbol}: one MoveFileExW");
        let flags = instructions[..moves[0]]
            .iter()
            .rev()
            .find(|i| i["op"] == "mov_imm" && field(i, "dst") == Some("r8"))
            .and_then(|i| field(i, "value"))
            .expect("MoveFileExW flags are an immediate");
        assert_eq!(
            flags, "9",
            "{symbol}: MoveFileExW must pass MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH"
        );
        let creates = instructions
            .iter()
            .filter(|i| i["op"] == "bl" && field(i, "target") == Some("CreateFileW"))
            .count();
        assert_eq!(
            creates, 1,
            "{symbol}: only the temp file is created; the parent-directory open is gone"
        );
        assert!(
            !instructions
                .iter()
                .any(|i| field(i, "name").is_some_and(|n| n.contains("_dir_open"))),
            "{symbol}: no parent-directory flush is emitted where the rename is write-through"
        );
    }
}

/// Control: where the rename is not write-through the directory flush stays.
#[test]
fn posix_atomic_write_still_flushes_the_parent_directory() {
    let plan = build_plan("atomic_durable_linux", "linux-x86_64");
    for (symbol, instructions) in atomic_helpers(&plan) {
        assert!(
            instructions
                .iter()
                .any(|i| field(i, "name").is_some_and(|n| n.contains("_dir_open"))),
            "{symbol}: the parent-directory flush must remain on linux-x86_64"
        );
    }
}
