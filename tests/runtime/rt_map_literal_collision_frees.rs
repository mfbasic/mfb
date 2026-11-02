//! bug-847: a `Map` literal whose non-constant keys collide at run time raises
//! `ErrInvalidArgument` and builds no map — and frees everything it had built.
//!
//! The checked literal evaluates every key and value, then inserts every entry, so
//! the map takes each value exactly as on success (the overwrite at a collision
//! drops the value it replaces); a literal that collided then drops the map and
//! raises. Each program raises a thousand
//! times or more — freshly built `String` keys and values under an inline `TRAP`,
//! and recursive-record values in a helper whose raise its caller traps — and must
//! end with every block it allocated freed.
//!
//! bug-1134: an inline `TRAP` directly over a literal holding recursive values — a
//! `List` literal, a constant-key `Map` literal (both always succeed), and a colliding
//! `Map` literal (which always raises, so the `RECOVER` path) — binds the `Result`
//! wrapper its `Checked` lowering builds; that binding owns the wrapper and the graph
//! inlined in it, exactly as the trapped fallible call's binding does.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

/// `(stdout, alloc_calls, free_calls, live_bytes)` of one `--debug` run.
fn run(name: &str, source: &str) -> (String, u64, u64, u64) {
    let exe = common::debug_report::build_debug(name, source);
    let (stdout, stderr) = common::debug_report::run_ok(name, &exe);
    let lines = common::debug_report::arena_lines(name, &stderr);
    let counter = |key: &str| common::debug_report::counter(name, &lines, 0, key);
    (
        stdout.trim().to_string(),
        counter("alloc_calls"),
        counter("free_calls"),
        counter("live_bytes"),
    )
}

fn assert_balanced(name: &str, source: &str, expected: &str) {
    let (stdout, alloc, free, live) = run(name, source);
    assert_eq!(stdout, expected, "{name}: wrong output");
    assert!(
        alloc == free && live == 0,
        "{name}: {alloc} blocks allocated, {free} freed, {live} bytes live at exit — \
         a path leaked"
    );
}

#[test]
fn a_colliding_string_literal_frees_its_keys_values_and_partial_map() {
    let source = "\
IMPORT io

FUNC main() AS Integer
  MUT raised AS Integer = 0
  MUT built AS Integer = 0
  FOR i = 0 TO 1999
    LET a AS String = toString(i) & \"-key\"
    LET b AS String = toString(i MOD 2) & \"-key\"
    LET m = Map OF String TO String { a := toString(i) & \"-one\", \"0-key\" := \"zero\", b := toString(i) & \"-two\" } TRAP(e)
      IF e.code = 77050002 THEN
        raised = raised + 1
      END IF
      RECOVER Map OF String TO String { }
    END TRAP
    built = built + len(m)
  NEXT
  io::print(toString(raised) & \" \" & toString(built))
  RETURN 0
END FUNC
";
    // Even i: b = \"0-key\" collides with the constant (and at i = 0 so does a).
    // i = 1: a = b = \"1-key\". Every other odd i builds 3 entries.
    assert_balanced("map_lit_collide_strings", source, "1001 2997");
}

#[test]
fn a_colliding_literal_of_graph_values_frees_every_value() {
    let source = "\
IMPORT io
IMPORT collections

TYPE Node
  v AS Integer
  kids AS List OF Node
END TYPE

FUNC leaf(v AS Integer) AS Node
  RETURN Node[v := v, kids := []]
END FUNC

FUNC build(k AS Integer, t AS Node) AS Integer
  LET m = Map OF Integer TO Node { k := t, k := leaf(3), k + 1 := Node[v := 4, kids := [leaf(5)]] }
  RETURN len(m)
END FUNC

FUNC main() AS Integer
  MUT raised AS Integer = 0
  FOR i = 0 TO 999
    LET t = Node[v := i, kids := [leaf(1), leaf(2)]]
    LET n = build(i, t) TRAP(e)
      raised = raised + 1
      RECOVER 0
    END TRAP
    IF n <> 0 THEN
      io::print(\"built a map\")
    END IF
  NEXT
  io::print(toString(raised))
  RETURN 0
END FUNC
";
    assert_balanced("map_lit_collide_graph", source, "1000");
}

/// bug-1134: the trapped `List` literal of a recursive record (success path).
#[test]
fn a_trapped_list_literal_of_graph_values_frees_every_block() {
    let source = "\
IMPORT io

TYPE Node
  v AS Integer
  kids AS List OF Node
END TYPE

FUNC main() AS Integer
  MUT n AS Integer = 0
  FOR i = 0 TO 999
    LET t = Node[v := i, kids := []]
    LET xs = [t] TRAP(e)
      RECOVER []
    END TRAP
    n = n + len(xs)
  NEXT
  io::print(toString(n))
  RETURN 0
END FUNC
";
    assert_balanced("trapped_list_lit_graph", source, "1000");
}

/// bug-1134: the trapped constant-key `Map` literal of a recursive record (success path).
#[test]
fn a_trapped_constant_key_map_literal_of_graph_values_frees_every_block() {
    let source = "\
IMPORT io

TYPE Node
  v AS Integer
  kids AS List OF Node
END TYPE

FUNC leaf(v AS Integer) AS Node
  RETURN Node[v := v, kids := []]
END FUNC

FUNC main() AS Integer
  MUT n AS Integer = 0
  FOR i = 0 TO 999
    LET t = Node[v := i, kids := [leaf(1)]]
    LET m = Map OF Integer TO Node { 1 := t, 2 := leaf(3) } TRAP(e)
      RECOVER Map OF Integer TO Node { }
    END TRAP
    n = n + len(m)
  NEXT
  io::print(toString(n))
  RETURN 0
END FUNC
";
    assert_balanced("trapped_const_map_lit_graph", source, "2000");
}

/// bug-1134: the same trapped literal on its `RECOVER` path — the run-time keys
/// collide on every iteration, so the wrapper carries the trapped `Error`.
#[test]
fn a_trapped_colliding_map_literal_of_graph_values_frees_every_block() {
    let source = "\
IMPORT io

TYPE Node
  v AS Integer
  kids AS List OF Node
END TYPE

FUNC leaf(v AS Integer) AS Node
  RETURN Node[v := v, kids := []]
END FUNC

FUNC main() AS Integer
  MUT raised AS Integer = 0
  MUT n AS Integer = 0
  FOR i = 0 TO 999
    LET t = Node[v := i, kids := [leaf(1)]]
    LET m = Map OF Integer TO Node { i := t, i := leaf(3) } TRAP(e)
      raised = raised + 1
      RECOVER Map OF Integer TO Node { }
    END TRAP
    n = n + len(m)
  NEXT
  io::print(toString(raised) & \" \" & toString(n))
  RETURN 0
END FUNC
";
    assert_balanced("trapped_collide_map_lit_graph", source, "1000 0");
}
