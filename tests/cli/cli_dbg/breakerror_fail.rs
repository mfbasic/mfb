//! bug-1743: `breakerror` stops at a user `FAIL error(code, message)` — a raise of a new
//! error — as it does at an error a built-in raises, whether a `TRAP` catches it or it
//! ends the program. Before the fix a `FAIL` stored its `Error` block and left the
//! function without reaching the runtime park the watch is a breakpoint on, so `be any`
//! and `be <code>` ran straight past every error the program raised itself.

use super::*;

const FAILS: &str = "IMPORT io\n\nFUNC boom(n AS Integer) AS Integer\n  IF n > 5 THEN\n    \
    FAIL error(4242, \"too big\")\n  END IF\n  RETURN n\nEND FUNC\n\n\
    FUNC safe(n AS Integer) AS Integer\n  RETURN boom(n)\nTRAP\n  RETURN -1\nEND TRAP\nEND FUNC\n\n\
    FUNC main() AS Integer\n  io::print(\"a \" & toString(safe(9)))\n  \
    io::print(\"b \" & toString(boom(9)))\n  RETURN 0\nEND FUNC\n";

/// A `--debug -O0` build of [`FAILS`], a session on it with `watch` set.
fn watching(watch: &str) -> Session {
    let project = temp_project("dbg_fail", FAILS);
    let binary = build_debug(&project, "dbg_fail");
    let mut session = Session::start(&signed_mfb(), &[binary.to_str().unwrap()]);
    session.until_prompt();
    session.send(&format!("{watch}\n"));
    session.until_prompt();
    session
}

/// The one `--[BE]` line of a stop, which must be in `boom`.
fn raised_in_boom(stop: &[String]) {
    let line = stop
        .iter()
        .find(|line| line.starts_with("--[BE] "))
        .unwrap_or_else(|| panic!("the raise did not stop: {stop:?}"));
    assert!(
        line.starts_with("--[BE] T: 0 P: 0x")
            && line.contains(" F: (boom) _mfb_fn_boom+0x")
            && line.ends_with(" E: 4242"),
        "{line}"
    );
}

#[test]
fn break_on_any_error_stops_at_a_user_fail_trapped_or_not() {
    for watch in ["be any", "be 4242"] {
        let mut session = watching(watch);
        // The raise a `TRAP` catches, before `a -1` is printed.
        session.send("run\n");
        let first = body(&session.until_prompt());
        raised_in_boom(&first);
        assert!(!first.iter().any(|line| line == "a -1"), "{first:?}");
        session.send("show error\n");
        let error = body(&session.until_prompt());
        assert!(
            error.len() == 4
                && error[0].starts_with("Thread 0's error in flight (the Error at 0x")
                && error[1] == "Code: 4242"
                && error[2] == "Message: \"too big\""
                && error[3] == "Location: src/main.mfb:5:10",
            "{watch}: {error:?}"
        );
        // The raise nothing catches, after `a -1`.
        session.send("run\n");
        let second = body(&session.until_prompt());
        raised_in_boom(&second);
        assert!(second.iter().any(|line| line == "a -1"), "{second:?}");
        session.send("show error\n");
        let error = body(&session.until_prompt());
        assert_eq!(error[3], "Location: src/main.mfb:5:10", "{error:?}");
        session.send("run\n");
        let end = body(&session.until_prompt());
        assert!(
            end.last()
                .is_some_and(|line| line.starts_with("--[EX] Program exit (255)")),
            "{end:?}"
        );
        session.send("q\n");
        session.finish();
    }
}

/// `FAIL e` hands on an error that exists already: it stops where that error was first
/// raised and not again (`mfb man debug breakpoints`, "An error raised again").
#[test]
fn a_fail_of_an_error_already_held_does_not_stop_again() {
    let source =
        "IMPORT io\n\nFUNC inner() AS Integer\n  FAIL error(4243, \"first\")\nEND FUNC\n\n\
        FUNC outer() AS Integer\n  RETURN inner()\nTRAP(e)\n  FAIL e\nEND TRAP\nEND FUNC\n\n\
        FUNC main() AS Integer\n  io::print(toString(outer()))\n  RETURN 0\nEND FUNC\n";
    let project = temp_project("dbg_refail", source);
    let binary = build_debug(&project, "dbg_refail");
    let mut session = Session::start(&signed_mfb(), &[binary.to_str().unwrap()]);
    session.until_prompt();
    session.send("be any\n");
    session.until_prompt();
    session.send("run\n");
    let first = body(&session.until_prompt());
    assert!(
        first
            .iter()
            .any(|line| line.contains(" F: (inner) ") && line.ends_with(" E: 4243")),
        "{first:?}"
    );
    session.send("run\n");
    let end = body(&session.until_prompt());
    assert!(
        !end.iter().any(|line| line.starts_with("--[BE] ")),
        "the re-raise stopped again: {end:?}"
    );
    session.send("q\n");
    session.finish();
}
