//! bug-1801: `term::sync` presents only the cells that changed, pooled clusters included.
//!
//! A cell holding a multi-scalar cluster (`e` + U+0301, a flag, a ZWJ emoji) keeps its
//! bytes in a per-cell pool slot outside the 16-byte cell the presenter diffs, so the
//! presenter used to write every such cell on every sync. A pooled cell is now written
//! exactly when its cell or its cluster bytes changed since the last present: a cell
//! the program repaints with the same cluster is not written again, one whose cluster
//! changed under an unchanged tag is, and so is one a scroll moved another cluster into.
//!
//! Each program draws, syncs and leaves; the test counts how many times each cluster's
//! UTF-8 bytes reach the terminal over the whole run (`term::off`'s last present
//! included).

#[path = "../common/mod.rs"]
mod common;
use common::*;

/// `e` + U+0301.
const ACUTE: &[u8] = b"e\xcc\x81";
/// `e` + U+0300: the same length, tag and attributes as `ACUTE`, different bytes.
const GRAVE: &[u8] = b"e\xcc\x80";
/// U+1F1EF U+1F1F5, a flag.
const FLAG: &[u8] = "\u{1F1EF}\u{1F1F5}".as_bytes();

fn count(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|window| *window == needle)
        .count()
}

fn run(name: &str, body: &str) -> Vec<u8> {
    let program = format!("IMPORT io\nIMPORT term\n\nFUNC main AS Integer\n  term::on()\n{body}  term::off()\n  RETURN 0\nEND FUNC\n");
    run_under_pty_bytes(&build_project(&temp_project(name, &program)))
}

#[test]
fn a_sync_with_no_change_writes_no_pooled_cell() {
    let out = run(
        "bug1801_idle_sync",
        "  term::drawText(0, 0, \"e\\u{301}x\\u{1F1EF}\\u{1F1F5}ab\")\n  term::sync()\n  term::sync()\n  term::sync()\n",
    );
    assert_eq!(
        count(&out, ACUTE),
        1,
        "`e` + U+0301 over four presents: {out:?}"
    );
    assert_eq!(count(&out, FLAG), 1, "the flag over four presents: {out:?}");
}

#[test]
fn a_cell_repainted_with_the_same_cluster_is_not_written_again() {
    let out = run(
        "bug1801_repaint",
        "  MUT frame AS Integer = 0\n  WHILE frame < 3\n    term::clear()\n    term::drawText(0, 0, \"e\\u{301}\\u{1F1EF}\\u{1F1F5}\")\n    term::sync()\n    frame = frame + 1\n  END WHILE\n",
    );
    assert_eq!(
        count(&out, ACUTE),
        1,
        "three repaints of one cluster: {out:?}"
    );
    assert_eq!(count(&out, FLAG), 1, "three repaints of one flag: {out:?}");
}

#[test]
fn a_cluster_replaced_by_one_of_the_same_shape_is_written() {
    // Same tag, same length, same attributes: only the pool slot's bytes differ.
    let out = run(
        "bug1801_replace",
        "  term::drawText(0, 0, \"e\\u{301}\")\n  term::sync()\n  term::drawText(0, 0, \"e\\u{300}\")\n  term::sync()\n  term::sync()\n",
    );
    assert_eq!(count(&out, ACUTE), 1, "the first cluster: {out:?}");
    assert_eq!(
        count(&out, GRAVE),
        1,
        "the replacing cluster is written once: {out:?}"
    );
}

#[test]
fn a_scroll_that_moves_a_cluster_over_another_is_written() {
    // Row 1's cluster scrolls into row 0, where the presented cluster has the same
    // tag, length and attributes; only the bytes in the pool slot tell them apart.
    let out = run(
        "bug1801_scroll",
        "  term::drawText(0, 0, \"e\\u{301}\")\n  term::drawText(1, 0, \"e\\u{300}\")\n  term::sync()\n  term::moveTo(39, 0)\n  io::print(\"x\")\n  term::sync()\n",
    );
    assert_eq!(
        count(&out, ACUTE),
        1,
        "the cluster that scrolled off: {out:?}"
    );
    assert_eq!(
        count(&out, GRAVE),
        2,
        "the cluster is written at row 1, then again at row 0 after the scroll: {out:?}"
    );
}

#[test]
fn a_cluster_replaced_then_cleared_and_redrawn_is_written() {
    // The presented cluster is `ACUTE`. The back buffer takes `GRAVE`, is cleared, and
    // takes `GRAVE` again: the slot's bytes are unchanged by that last write, and the
    // cell is the presented one's tag, length and attributes again, so only a
    // comparison with what was presented tells the screen is stale.
    let out = run(
        "bug1801_clear",
        "  term::drawText(0, 0, \"e\\u{301}\")\n  term::sync()\n  term::drawText(0, 0, \"e\\u{300}\")\n  term::clear()\n  term::drawText(0, 0, \"e\\u{300}\")\n  term::sync()\n",
    );
    assert_eq!(count(&out, ACUTE), 1, "the first cluster: {out:?}");
    assert_eq!(
        count(&out, GRAVE),
        1,
        "the cluster that replaced it: {out:?}"
    );
}
