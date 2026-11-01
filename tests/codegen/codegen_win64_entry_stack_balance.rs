//! plan-169-A: when `_main` calls the language `main`, `rsp` is exactly where the
//! entry's prologue left it.
//!
//! The Win64 unwind tables describe `_main`'s frame by its prologue alone, so a
//! stray `sp` change in the entry body moves every frame below it off what the
//! tables say: a debugger walking out of `main` read `_main`'s return address 16
//! bytes from where it was and stopped at `0x0`. The stray change was the Windows
//! start-time capture freeing its 16-byte buffer, which the entry then freed a
//! second time (`emit_arena_start_time`'s contract: the entry frees it).
//!
//! Read off the `-ncode` dump: the net of every `sub_sp`/`add_sp` between the
//! annotated prologue and the `bl` to `main` is zero. The entry's windows are
//! straight-line, so a linear sum is the stack depth at the call.

#[path = "../common/mod.rs"]
mod common;
use common::{build_ncode, temp_project};

use serde_json::Value;

const SOURCE: &str = "\
IMPORT io\n\
\n\
FUNC main() AS Nothing\n\
  io::print(\"hi\")\n\
END FUNC\n";

fn imm(inst: &Value) -> i64 {
    inst["imm"].as_str().unwrap().parse().unwrap()
}

#[test]
fn the_entry_calls_main_at_the_depth_its_prologue_describes() {
    let project = temp_project("win64_entry_balance", SOURCE);
    let ncode = build_ncode(&project, "windows-x86_64", "win64_entry_balance");
    let entry = ncode["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["symbol"].as_str() == Some("_main"))
        .expect("the program entry")["instructions"]
        .as_array()
        .unwrap();
    let prologue_end = entry
        .iter()
        .rposition(|inst| inst["unwind"].as_str() == Some("alloc"))
        .expect("the entry's annotated allocation");
    let call = entry
        .iter()
        .position(|inst| {
            inst["op"].as_str() == Some("bl")
                && inst["target"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("_mfb_fn_main"))
        })
        .expect("the call to main");
    let net: i64 = entry[prologue_end + 1..call]
        .iter()
        .map(|inst| match inst["op"].as_str() {
            Some("sub_sp") => -imm(inst),
            Some("add_sp") => imm(inst),
            _ => 0,
        })
        .sum();
    assert_eq!(
        net, 0,
        "rsp at the call to main is {net} bytes off the prologue's frame"
    );
}
