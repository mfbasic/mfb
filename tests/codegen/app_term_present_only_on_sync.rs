//! bug-1128: `term::sync` is the one operation that presents a frame (`mfb man term`,
//! `mfb man term sync`), on every backend. The Linux GTK `--app` `term::clear`,
//! `term::showCursor` and `term::hideCursor` each scheduled the present
//! (`g_idle_add(_mfb_gtkapp_term_redraw_idle)`) themselves, so a clear or a cursor
//! toggle showed a partly drawn frame; macOS and Windows do not present from them.
//!
//! The present is a main-loop idle callback, so whether a call presents is whether it
//! schedules that callback: these read the emitted plan for the reference. `term::sync`
//! scheduling it is the control that the reference is the one to look for.

#[path = "../common/mod.rs"]
mod common;

use common::{build_ncode_app, temp_project};
use serde_json::Value;

const PROGRAM: &str = "IMPORT term\n\nFUNC main() AS Nothing\n  term::on()\n  \
     term::clear()\n  term::showCursor()\n  term::hideCursor()\n  term::sync()\n  \
     term::off()\nEND FUNC\n";

const PRESENT: &str = "_mfb_gtkapp_term_redraw_idle";

fn references(plan: &Value, symbol: &str, target: &str) -> bool {
    let function = plan["functions"]
        .as_array()
        .expect("functions")
        .iter()
        .find(|f| f["symbol"] == symbol)
        .unwrap_or_else(|| panic!("no function {symbol} in the plan"));
    let in_instructions = function["instructions"]
        .as_array()
        .expect("instructions")
        .iter()
        .any(|i| i["target"] == target || i["symbol"] == target);
    let in_relocations = function["relocations"]
        .as_array()
        .is_some_and(|r| r.iter().any(|rel| rel["to"] == target));
    in_instructions || in_relocations
}

#[test]
fn gtk_clear_and_cursor_calls_present_nothing_until_sync() {
    for target in ["linux-aarch64", "linux-x86_64"] {
        let project = temp_project("bug1128", PROGRAM);
        let plan = build_ncode_app(&project, target, "bug1128");
        let _ = std::fs::remove_dir_all(&project);
        assert!(
            references(&plan, "_mfb_rt_term_term_sync", PRESENT),
            "{target}: premise: term::sync schedules {PRESENT}"
        );
        for call in [
            "_mfb_rt_term_term_clear",
            "_mfb_rt_term_term_showCursor",
            "_mfb_rt_term_term_hideCursor",
        ] {
            assert!(
                !references(&plan, call, PRESENT),
                "{target}: {call} schedules the present ({PRESENT}); only term::sync may"
            );
        }
    }
}
