//! bug-1726: a function's liveness is walked once and keeps only what its consumers ask.

use super::*;
use crate::testutil::code_for_nir;

/// `count` `Integer` locals, each bound and then read once into one accumulator: every
/// local is live from its bind to its read, so about `count` locals are live at once.
fn many_locals(count: usize) -> String {
    let mut source = String::from("FUNC main() AS Integer\n");
    for index in 0..count {
        source.push_str(&format!("  LET v{index} AS Integer = {index}\n"));
    }
    source.push_str("  MUT x AS Integer = 0\n");
    for index in 0..count {
        source.push_str(&format!("  x = x + v{index}\n"));
    }
    source.push_str("  RETURN x\nEND FUNC\n");
    source
}

/// How many places the hand-over liveness of `main` keeps, over all its statements.
fn kept_places(count: usize) -> usize {
    let module = lower_unoptimized(&many_locals(count));
    let model = TypeModel::from_module(&module).expect("the probe's type model builds");
    let liveness = FunctionLiveness::of(function(&module, "main"), &model);
    let table = liveness.live_out();
    table.after.values().map(|(_, out)| out.len()).sum()
}

#[test]
fn liveness_keeps_a_table_linear_in_the_live_locals() {
    // Each statement keeps the live places of the roots a consumer can ask about there
    // (the ones it reads): about one per statement, so doubling the locals doubles the
    // table. A full live set per statement held about `count` places each, so 4x.
    let (small, large) = (kept_places(100), kept_places(200));
    assert!(
        large * 2 <= small * 5,
        "the table went from {small} places at 100 locals to {large} at 200"
    );
}

#[test]
fn a_module_lowering_walks_each_functions_liveness_once() {
    // A function that hands an argument over (so the hand-over analysis, its callee
    // question and an owned variant all run) and a callee with no MATCH view: every
    // consumer of either function reads one canon, so one walk each serves them all.
    let source = "IMPORT collections
FUNC consume(xs AS List OF Integer, v AS Integer) AS List OF Integer
  RETURN collections::append(xs, v)
END FUNC

FUNC main() AS Integer
  MUT xs AS List OF Integer = [1, 2]
  xs = consume(xs, 3)
  RETURN len(xs)
END FUNC
";
    let module = lower_unoptimized(source);
    LIVENESS_WALKS.with(|walks| walks.borrow_mut().clear());
    code_for_nir(&module, CodeTarget::MacosAarch64).expect("the probe lowers to code");
    let walks = LIVENESS_WALKS.with(|walks| walks.borrow().clone());
    for name in ["main", "consume"] {
        let (_, count) = walks
            .iter()
            .find(|(function, _)| function.rsplit(['.', ':']).next() == Some(name))
            .unwrap_or_else(|| panic!("no liveness walk of `{name}` in {walks:?}"));
        assert_eq!(
            *count, 1,
            "`{name}`'s liveness was walked {count} times: {walks:?}"
        );
    }
}
