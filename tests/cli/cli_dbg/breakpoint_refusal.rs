//! bug-1926, bug-2430: a breakpoint goes only on code. `bp <address>` on memory that is not
//! in an executable mapping — a string literal's read-only page, the stack, an arena — is
//! refused before anything is written, and a refused command leaves the program as it was:
//! the bytes, their page's protection, and so the program's output. Before the fixes the
//! debugger wrote the trap into the data (on macOS a failed final `mach_vm_protect` left it
//! there; on Linux `/proc/<pid>/mem` takes the write without complaint).

use super::*;

const PROGRAM: &str = "IMPORT io\n\nFUNC add(a AS Integer, b AS Integer) AS Integer\n  \
    RETURN a + b\nEND FUNC\n\nFUNC main() AS Nothing\n  \
    io::print(\"a \" & toString(add(5, 10)))\n  io::print(\"b \" & toString(add(6, 4)))\nEND FUNC\n";

/// A session stopped at `main`'s first instruction.
fn at_main() -> Session {
    let project = temp_project("dbg_refuse", PROGRAM);
    let binary = build_debug(&project, "dbg_refuse");
    let mut session = Session::start(&signed_mfb(), &[binary.to_str().unwrap()]);
    session.until_prompt();
    session.send("bp main\n");
    session.until_prompt();
    session.send("run\n");
    let stop = body(&session.until_prompt());
    assert!(stop[0].starts_with("--[BP] T: 0 P: 0x"), "{stop:?}");
    session
}

/// Register `name`'s value as `show mem` and `bp` take it.
fn register(session: &mut Session, name: &str) -> String {
    session.send(&format!("list reg {name}\n"));
    let rows = table_rows(&session.until_prompt(), REGISTER_COLUMNS);
    assert_eq!(rows[0][0], name, "{rows:?}");
    rows[0][1].clone()
}

fn memory(session: &mut Session, address: &str) -> Vec<String> {
    session.send(&format!("show mem {address} 8\n"));
    body(&session.until_prompt())
}

/// `bp <address>` is refused for not being code, nothing changes, and the program
/// runs to its end printing what it prints without the debugger.
fn refuses_and_changes_nothing(mut session: Session, address: &str) {
    let before = memory(&mut session, address);
    // The refusal goes to stderr, which is read once the session ends.
    let mut stderr = session.child.stderr.take().unwrap();
    session.send(&format!("bp {address}\n"));
    assert_eq!(body(&session.until_prompt()), Vec::<String>::new());
    assert_eq!(
        memory(&mut session, address),
        before,
        "the refused bp wrote"
    );
    session.send("list breakpoint\n");
    let listed = table_rows(
        &session.until_prompt(),
        &["Address", "Count", "Symbol", "Written name"],
    );
    assert_eq!(listed.len(), 1, "only the breakpoint on main: {listed:?}");
    session.send("bp r main\n");
    session.until_prompt();
    session.send("run\n");
    let end = body(&session.until_prompt());
    assert_eq!(end.len(), 3, "{end:?}");
    assert_eq!(end[..2], ["a 15", "b 10"], "{end:?}");
    assert_eq!(end[2], EXITED, "{end:?}");
    session.send("q\n");
    assert_eq!(session.finish().0, Some(0));
    let mut errors = String::new();
    stderr.read_to_string(&mut errors).unwrap();
    assert_eq!(
        errors,
        format!("error: {address} is not code: a breakpoint goes on an instruction\n")
    );
}

#[test]
fn a_breakpoint_on_the_stack_is_refused_and_the_stack_is_untouched() {
    let mut session = at_main();
    let stack = register(&mut session, "sp");
    refuses_and_changes_nothing(session, &stack);
}

/// A string literal lives on the read-only data page the old patch could write but not
/// re-protect: the refusal came after the bytes were already `brk`.
/// On AArch64, where `dis` marks the `add` that completes a literal's address.
#[cfg(target_arch = "aarch64")]
#[test]
fn a_breakpoint_on_a_string_literal_is_refused_and_the_literal_is_untouched() {
    let mut session = at_main();
    session.send("dis 30\n");
    let listing = body(&session.until_prompt());
    let code = listing
        .iter()
        .filter(|line| line.contains(" <+"))
        .collect::<Vec<_>>();
    let load = code
        .iter()
        .position(|line| line.contains("; _mfb_str_"))
        .unwrap_or_else(|| panic!("no literal load in {listing:?}"));
    // `add xD, xD, #lo ; _mfb_str_N` has the literal's address in `xD` once it ran.
    let target = code[load]
        .split_whitespace()
        .skip_while(|word| !word.ends_with(">:"))
        .nth(2)
        .unwrap()
        .trim_end_matches(',')
        .to_string();
    session.send(&format!("step {}\n", load + 1));
    session.until_prompt();
    let literal = register(&mut session, &target);
    refuses_and_changes_nothing(session, &literal);
}

/// A system library's code is still code. On macOS it is mapped through the shared-cache
/// submap, where a plain region query does not report it executable; on Linux it is a
/// library file's executable mapping.
#[test]
fn a_breakpoint_in_a_system_library_is_still_set() {
    let (symbol, hit) = if cfg!(target_os = "macos") {
        ("_write", " F: (write) _write")
    } else {
        ("write", " write")
    };
    let project = temp_project("dbg_refuse_lib", PROGRAM);
    let binary = build_debug(&project, "dbg_refuse_lib");
    let mut session = Session::start(&signed_mfb(), &[binary.to_str().unwrap()]);
    session.until_prompt();
    session.send(&format!("bp {symbol}\n"));
    session.until_prompt();
    session.send("run\n");
    let stop = body(&session.until_prompt());
    assert!(
        stop.iter()
            .any(|line| line.starts_with("--[BP] T: 0 P: 0x") && line.ends_with(hit)),
        "{stop:?}"
    );
    session.send("q\n");
    assert_eq!(session.finish().0, Some(0));
}
