//! bug-732: six in-place self-updates cost the size of the collection, not the
//! work they do.
//!
//! bug-652 made the owner's rule explicit: a `MUT` self-update `x = f(x, …)` costs
//! the elements it adds, removes or moves (or, for an operation that must test
//! every element, the elements it tests) — never the size of the part of `x` it
//! leaves alone. Its audit found six forms that did O(1) work per call and still
//! walked all of `x`, so every loop over them was O(n²):
//!
//! 1. `removeAt` on a variable-width list fixed up every entry's offset;
//! 2. `removeKey` / a `Set`'s `remove` scanned for the key, and dropped the hash
//!    index so the next probe rebuilt it;
//! 3. `difference` marked every element of `x`;
//! 4. `symmetricDifference` marked every element of `x`;
//! 5. the `String` window family copied the kept bytes onto themselves, and
//!    `trimEnd` scanned the whole string forward;
//! 6. `take`/`mid` truncating a variable-width list whose payloads are out of
//!    entry order walked every entry to count live bytes.
//!
//! **The measure** is bug-652's (`rt_list_take_drop_in_place.rs`): each shape runs
//! the same total work as `ROUNDS` builds of `n` and as one build of `n * ROUNDS`.
//! Linear work costs the same both ways (×1); a per-call cost proportional to the
//! collection's size costs ×`ROUNDS` more on the one long build. The ×3 bound sits
//! between. Time is the child's own CPU time (`wait4`), never wall time — this box
//! runs at load averages where wall time is meaningless. Every program prints a
//! result derived from the collection, so a fast path that loses or corrupts
//! elements fails too.
//!
//! The value program pins what the fixes must not change: the results (checked by
//! hand, and equal to the pre-fix compiler's), iteration order, the hash index
//! after removals (every surviving key is probed back), and copies/aliases staying
//! untouched. Built with `--debug` it must free every block it allocates. The
//! churn program pins the one memory bound the list fixes rely on: a list that
//! keeps removing payloads out of the data tail while it keeps adding others must
//! not grow without bound.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

#[path = "rt_self_update_cost/value_semantics.rs"]
mod value_semantics;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

const ROUNDS: u64 = 8;
const MAX_RATIO: f64 = 3.0;
const SLACK_SECONDS: f64 = 0.05;

/// One function per shape. Each takes `n` and returns `"<a> <b>"`, which
/// [`expected`] predicts; `main` runs a shape `rounds` times.
const SCALE_PROGRAM: &str = r#"IMPORT io
IMPORT os
IMPORT collections
IMPORT strings

FUNC removeAtLast(n AS Integer) AS String
  MUT x AS List OF String = []
  FOR i = 1 TO n
    x = collections::append(x, toString(i))
    x = collections::append(x, "gone")
    x = collections::removeAt(x, len(x) - 1)
  NEXT
  RETURN toString(len(x)) & " " & collections::get(x, len(x) - 1)
END FUNC

FUNC removeAtSorted(n AS Integer) AS String
  MUT x AS List OF String = []
  FOR i = 1 TO n
    x = collections::append(x, toString(n - i + 1))
  NEXT
  x = collections::sort(x)
  MUT total AS Integer = 0
  WHILE len(x) > 0
    total = total + toInteger(collections::get(x, len(x) - 1))
    x = collections::removeAt(x, len(x) - 1)
  END WHILE
  RETURN toString(total) & " " & toString(n)
END FUNC

FUNC removeKeyLoop(n AS Integer) AS String
  MUT m AS Map OF String TO Integer = Map OF String TO Integer {}
  FOR i = 1 TO n
    m = collections::set(m, toString(i), i)
    m = collections::set(m, "tmp", 0)
    m = collections::removeKey(m, "tmp")
  NEXT
  RETURN toString(len(m)) & " " & toString(collections::get(m, toString(n)))
END FUNC

FUNC setRemoveLoop(n AS Integer) AS String
  MUT s AS Set OF Integer = Set OF Integer {}
  FOR i = 1 TO n
    s = collections::add(s, i)
    s = collections::add(s, -1)
    s = collections::remove(s, -1)
  NEXT
  RETURN toString(len(s)) & " " & toString(n)
END FUNC

FUNC differenceLoop(n AS Integer) AS String
  MUT s AS Set OF Integer = Set OF Integer {}
  LET miss AS Set OF Integer = Set OF Integer { -5 }
  LET hit AS Set OF Integer = Set OF Integer { -1 }
  FOR i = 1 TO n
    s = collections::add(s, i)
    s = collections::add(s, -1)
    s = collections::difference(s, miss)
    s = collections::difference(s, hit)
  NEXT
  RETURN toString(len(s)) & " " & toString(n)
END FUNC

FUNC symDiffLoop(n AS Integer) AS String
  MUT s AS Set OF Integer = Set OF Integer {}
  LET t AS Set OF Integer = Set OF Integer { -5 }
  FOR i = 1 TO n
    s = collections::add(s, i)
    s = collections::symmetricDifference(s, t)
  NEXT
  RETURN toString(len(s)) & " " & toString(n)
END FUNC

FUNC stripLoop(n AS Integer) AS String
  MUT s AS String = ""
  FOR i = 1 TO n
    s = s & "x"
    s = strings::stripSuffix(s, "q")
    s = strings::stripPrefix(s, "q")
  NEXT
  RETURN toString(len(s)) & " " & toString(n)
END FUNC

FUNC trimLoop(n AS Integer) AS String
  MUT s AS String = ""
  FOR i = 1 TO n
    s = s & "x "
    s = strings::trimEnd(s)
    s = strings::trim(s)
  NEXT
  RETURN toString(len(s)) & " " & toString(n)
END FUNC

FUNC popSorted(n AS Integer) AS String
  MUT x AS List OF String = []
  FOR i = 1 TO n
    x = collections::append(x, toString(n - i + 1))
  NEXT
  x = collections::sort(x)
  MUT total AS Integer = 0
  WHILE len(x) > 1
    total = total + toInteger(collections::get(x, len(x) - 1))
    x = collections::take(x, len(x) - 1)
    total = total + toInteger(collections::get(x, len(x) - 1))
    x = collections::mid(x, 0, len(x) - 1)
  END WHILE
  RETURN toString(total) & " " & toString(n)
END FUNC

FUNC popInserted(n AS Integer) AS String
  MUT x AS List OF String = []
  FOR i = 1 TO n
    x = collections::append(x, "a" & toString(i))
    x = collections::insert(x, len(x) - 1, toString(i))
    x = collections::take(x, len(x) - 1)
  NEXT
  RETURN toString(len(x)) & " " & collections::get(x, len(x) - 1)
END FUNC

FUNC appendLoop(n AS Integer) AS String
  MUT x AS List OF String = []
  FOR i = 1 TO n
    x = collections::append(x, toString(i))
  NEXT
  RETURN toString(len(x)) & " " & collections::get(x, len(x) - 1)
END FUNC

FUNC run(shape AS String, n AS Integer) AS String
  IF shape = "removeAtLast" THEN
    RETURN removeAtLast(n)
  ELSEIF shape = "removeAtSorted" THEN
    RETURN removeAtSorted(n)
  ELSEIF shape = "removeKey" THEN
    RETURN removeKeyLoop(n)
  ELSEIF shape = "setRemove" THEN
    RETURN setRemoveLoop(n)
  ELSEIF shape = "difference" THEN
    RETURN differenceLoop(n)
  ELSEIF shape = "symDiff" THEN
    RETURN symDiffLoop(n)
  ELSEIF shape = "strip" THEN
    RETURN stripLoop(n)
  ELSEIF shape = "trim" THEN
    RETURN trimLoop(n)
  ELSEIF shape = "popSorted" THEN
    RETURN popSorted(n)
  ELSEIF shape = "popInserted" THEN
    RETURN popInserted(n)
  ELSEIF shape = "append" THEN
    RETURN appendLoop(n)
  END IF
  RETURN "?"
END FUNC

FUNC main AS Integer
  LET args = os::args()
  LET shape = collections::get(args, 0)
  LET n = toInteger(collections::get(args, 1))
  LET rounds = toInteger(collections::get(args, 2))
  MUT last AS String = ""
  FOR r = 1 TO rounds
    last = run(shape, n)
  NEXT
  io::print(shape & " " & last)
  RETURN 0
END FUNC
"#;

/// A fixed-size list that keeps losing a payload that is not the data tail while
/// gaining a new one: `insert` before the last element then pop it, or `append`
/// then remove the element before it — in a local, in a record field (the grow
/// reallocates the record), in a module-level global, and in a field that is not
/// its record's last inlined field, where `removeAt` runs in place but `append`
/// is a copying rebuild (which must not carry the dead bytes forward).
const CHURN_PROGRAM: &str = r#"IMPORT io
IMPORT os
IMPORT collections

FUNC seed() AS List OF String
  MUT x AS List OF String = []
  FOR i = 1 TO 64
    x = collections::append(x, "seed-" & toString(i))
  NEXT
  RETURN x
END FUNC

FUNC item(i AS Integer) AS String
  RETURN "item-" & toString(100000 + i MOD 90000)
END FUNC

FUNC churnInsertPop(n AS Integer) AS String
  MUT x = seed()
  FOR i = 1 TO n
    x = collections::insert(x, len(x) - 1, item(i))
    x = collections::take(x, len(x) - 1)
  NEXT
  RETURN toString(len(x)) & " " & collections::get(x, len(x) - 1)
END FUNC

FUNC churnRemoveAt(n AS Integer) AS String
  MUT x = seed()
  FOR i = 1 TO n
    x = collections::append(x, item(i))
    x = collections::removeAt(x, len(x) - 2)
  NEXT
  RETURN toString(len(x)) & " " & collections::get(x, len(x) - 1)
END FUNC

TYPE Holder
  tag AS Integer
  xs AS List OF String
END TYPE

TYPE Tagged
  xs AS List OF String
  name AS String
END TYPE

MUT gList AS List OF String = []

FUNC churnField(n AS Integer) AS String
  MUT h AS Holder = Holder[tag := 7, xs := seed()]
  FOR i = 1 TO n
    h = WITH h { xs := collections::insert(h.xs, len(h.xs) - 1, item(i)) }
    h = WITH h { xs := collections::take(h.xs, len(h.xs) - 1) }
    h = WITH h { xs := collections::append(h.xs, [item(i), item(i + 1)]) }
    h = WITH h { xs := collections::removeAt(h.xs, len(h.xs) - 3) }
    h = WITH h { xs := collections::removeAt(h.xs, len(h.xs) - 3) }
  NEXT
  RETURN toString(len(h.xs)) & " " & collections::get(h.xs, len(h.xs) - 1)
END FUNC

FUNC churnCopy(n AS Integer) AS String
  MUT t AS Tagged = Tagged[xs := seed(), name := "t"]
  FOR i = 1 TO n
    t = WITH t { xs := collections::append(t.xs, item(i)) }
    t = WITH t { xs := collections::removeAt(t.xs, len(t.xs) - 2) }
  NEXT
  RETURN toString(len(t.xs)) & " " & collections::get(t.xs, len(t.xs) - 1)
END FUNC

FUNC churnGlobal(n AS Integer) AS String
  gList = seed()
  FOR i = 1 TO n
    gList = collections::append(gList, item(i))
    gList = collections::removeAt(gList, len(gList) - 2)
  NEXT
  RETURN toString(len(gList)) & " " & collections::get(gList, len(gList) - 1)
END FUNC

FUNC main AS Integer
  LET args = os::args()
  LET shape = collections::get(args, 0)
  LET n = toInteger(collections::get(args, 1))
  MUT r AS String = "?"
  IF shape = "insertPop" THEN
    r = churnInsertPop(n)
  ELSEIF shape = "removeAt" THEN
    r = churnRemoveAt(n)
  ELSEIF shape = "field" THEN
    r = churnField(n)
  ELSEIF shape = "global" THEN
    r = churnGlobal(n)
  ELSEIF shape = "copy" THEN
    r = churnCopy(n)
  END IF
  io::print(shape & " " & r)
  RETURN 0
END FUNC
"#;

/// bug-733: a `Map`/`Set` that keeps 64 entries while it keeps adding new keys and
/// removing old ones — through `set`/`removeKey`, `add`/`remove`, `union`/
/// `difference`, values that outgrow their slots (`valueChurn`: each is moved to
/// the data tail, out of entry order), and a record field (last inlined field: in
/// place; not last: rebuilt by copying).
const MAP_CHURN_PROGRAM: &str = r#"IMPORT io
IMPORT os
IMPORT collections
IMPORT strings

TYPE Bag
  m AS Map OF String TO Integer
  name AS String
END TYPE

TYPE Tail
  tag AS Integer
  m AS Map OF String TO String
END TYPE

FUNC key(i AS Integer) AS String
  RETURN "key-" & toString(100000 + i MOD 90000)
END FUNC

FUNC mapChurn(n AS Integer) AS String
  MUT m AS Map OF String TO Integer = Map OF String TO Integer {}
  FOR i = 1 TO n
    m = collections::set(m, key(i), i)
    IF i > 64 THEN
      m = collections::removeKey(m, key(i - 64))
    END IF
  NEXT
  RETURN toString(len(m)) & " " & toString(collections::get(m, key(n)))
END FUNC

FUNC intMapChurn(n AS Integer) AS String
  MUT m AS Map OF Integer TO Integer = Map OF Integer TO Integer {}
  FOR i = 1 TO n
    m = collections::set(m, i, i * 2)
    IF i > 64 THEN
      m = collections::removeKey(m, i - 64)
    END IF
  NEXT
  RETURN toString(len(m)) & " " & toString(collections::get(m, n))
END FUNC

FUNC setChurn(n AS Integer) AS String
  MUT s AS Set OF Integer = Set OF Integer {}
  FOR i = 1 TO n
    s = collections::add(s, i)
    IF i > 64 THEN
      s = collections::remove(s, i - 64)
    END IF
  NEXT
  RETURN toString(len(s)) & " " & toString(collections::contains(s, n))
END FUNC

FUNC valueGrow(n AS Integer) AS String
  MUT m AS Map OF String TO String = Map OF String TO String {}
  FOR k = 1 TO 64
    m = collections::set(m, key(k), "v")
  NEXT
  FOR i = 1 TO n
    LET k = key(1 + i MOD 64)
    IF i MOD 2 = 0 THEN
      m = collections::set(m, k, "a longer value " & toString(i))
    ELSE
      m = collections::set(m, k, "v")
    END IF
  NEXT
  RETURN toString(len(m)) & " " & collections::get(m, key(1 + n MOD 64))
END FUNC

FUNC valueChurn(n AS Integer) AS String
  MUT m AS Map OF String TO String = Map OF String TO String {}
  FOR k = 1 TO 64
    m = collections::set(m, key(k), "v")
  NEXT
  FOR i = 1 TO n
    m = collections::set(m, key(1 + i MOD 64), strings::repeat("v", (i * 7) MOD 97))
  NEXT
  RETURN toString(len(m)) & " " & collections::get(m, key(1 + n MOD 64))
END FUNC

FUNC setAlgebra(n AS Integer) AS String
  MUT s AS Set OF String = Set OF String {}
  FOR i = 1 TO n
    s = collections::union(s, Set OF String {key(i), key(i + 1)})
    IF i > 64 THEN
      s = collections::difference(s, Set OF String {key(i - 64)})
    END IF
  NEXT
  RETURN toString(len(s)) & " " & toString(collections::contains(s, key(n + 1)))
END FUNC

FUNC fieldCopy(n AS Integer) AS String
  MUT b AS Bag = Bag[m := Map OF String TO Integer {}, name := "bag"]
  FOR i = 1 TO n
    b = WITH b { m := collections::set(b.m, key(i), i) }
    IF i > 64 THEN
      b = WITH b { m := collections::removeKey(b.m, key(i - 64)) }
    END IF
  NEXT
  RETURN toString(len(b.m)) & " " & toString(collections::get(b.m, key(n)))
END FUNC

FUNC fieldLast(n AS Integer) AS String
  MUT t AS Tail = Tail[tag := 1, m := Map OF String TO String {}]
  FOR i = 1 TO n
    t = WITH t { m := collections::set(t.m, key(i), "value " & toString(i)) }
    IF i > 64 THEN
      t = WITH t { m := collections::removeKey(t.m, key(i - 64)) }
    END IF
  NEXT
  RETURN toString(len(t.m)) & " " & collections::get(t.m, key(n))
END FUNC

FUNC main AS Integer
  LET args = os::args()
  LET shape = collections::get(args, 0)
  LET n = toInteger(collections::get(args, 1))
  MUT r AS String = "?"
  IF shape = "map" THEN
    r = mapChurn(n)
  ELSEIF shape = "intMap" THEN
    r = intMapChurn(n)
  ELSEIF shape = "set" THEN
    r = setChurn(n)
  ELSEIF shape = "valueGrow" THEN
    r = valueGrow(n)
  ELSEIF shape = "valueChurn" THEN
    r = valueChurn(n)
  ELSEIF shape = "setAlgebra" THEN
    r = setAlgebra(n)
  ELSEIF shape = "fieldCopy" THEN
    r = fieldCopy(n)
  ELSEIF shape = "fieldLast" THEN
    r = fieldLast(n)
  END IF
  io::print(shape & " " & r)
  RETURN 0
END FUNC
"#;

/// A map with 8-byte-aligned `Integer` keys whose `String` values keep outgrowing
/// their slots (the shape of `rt-behavior/collections/list-set-shared-offset-rt`).
const MAP_MOVED_VALUES_PROGRAM: &str = r#"IMPORT io
IMPORT collections

' bug-733 regression: values that outgrow their slots in a map with 8-byte
' aligned keys. The in-place reclaim packs payloads in offset order (moved
' values last), which needs fewer alignment pads than the entry-order total it
' compares against, so dataLength - live underflowed and the reclaim repeated
' forever.
FUNC main AS Integer
  MUT m AS Map OF Integer TO String = Map OF Integer TO String {}
  FOR i = 0 TO 39
    m = collections::set(m, i, "")
  NEXT
  FOR k = 0 TO 1999
    LET row AS Integer = (k * 17 + k / 3) MOD 40
    m = collections::set(m, row, collections::getOr(m, row, "") & "ab")
  NEXT
  MUT total AS Integer = 0
  FOR EACH k IN collections::keys(m)
    total = total + len(collections::get(m, k))
  NEXT
  io::print("map grow " & toString(len(m)) & " " & toString(total))
  RETURN 0
END FUNC
"#;

/// A two-element list whose elements keep changing length (a `set` that moves a
/// longer payload to the data tail, or leaves a hole) while an element is added
/// and one removed every round — `String` and record elements, through `append`,
/// `prepend` and `insert`, and `removeAt` and `take`.
const SMALL_CHURN_PROGRAM: &str = r#"IMPORT io
IMPORT os
IMPORT collections
IMPORT strings

TYPE Rec
  n AS Integer
  s AS String
END TYPE

FUNC lcg(x AS Integer) AS Integer
  RETURN (x * 1103515245 + 12345) MOD 2147483648
END FUNC

FUNC main AS Integer
  LET shape = collections::get(os::args(), 0)
  LET n = toInteger(collections::get(os::args(), 1))
  MUT x AS List OF Rec = [Rec[n := 1, s := ""], Rec[n := 2, s := ""]]
  MUT y AS List OF String = ["", ""]
  MUT r AS Integer = 5
  FOR i = 1 TO n
    r = lcg(r)
    LET k = r MOD 2
    LET text = strings::repeat("z", (r / 101) MOD 23)
    IF shape = "strAppendRemoveFirst" THEN
      y = collections::set(y, k, text)
      y = collections::append(y, "p")
      y = collections::removeAt(y, 0)
    ELSEIF shape = "recAppendRemoveFirst" THEN
      x = collections::set(x, k, Rec[n := i, s := text])
      x = collections::append(x, Rec[n := i, s := "p"])
      x = collections::removeAt(x, 0)
    ELSEIF shape = "recPrependRemoveLast" THEN
      x = collections::set(x, k, Rec[n := i, s := text])
      x = collections::prepend(x, Rec[n := i, s := "p"])
      x = collections::removeAt(x, len(x) - 1)
    ELSEIF shape = "recPrependPop" THEN
      x = collections::set(x, k, Rec[n := i, s := text])
      x = collections::prepend(x, Rec[n := i, s := "p"])
      x = collections::take(x, len(x) - 1)
    ELSEIF shape = "recInsertRemoveLast" THEN
      x = collections::set(x, k, Rec[n := i, s := text])
      x = collections::insert(x, 1, Rec[n := i, s := "p"])
      x = collections::removeAt(x, len(x) - 1)
    END IF
  NEXT
  MUT total AS Integer = 0
  FOR EACH e IN x
    total = total + len(e.s)
  NEXT
  FOR EACH e IN y
    total = total + len(e)
  NEXT
  io::print(shape & " " & toString(len(x) + len(y)) & " " & toString(total))
  RETURN 0
END FUNC
"#;

fn scale_exe() -> &'static PathBuf {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    EXE.get_or_init(|| {
        let project = common::temp_project("b732_scale", SCALE_PROGRAM);
        common::build_project(&project)
    })
}

/// The line each shape prints for a build of `n`.
fn expected(shape: &str, n: u64) -> String {
    let triangle = n * (n + 1) / 2;
    let result = match shape {
        "removeAtLast" | "removeKey" | "popInserted" | "append" => format!("{n} {n}"),
        "removeAtSorted" => format!("{triangle} {n}"),
        // Two pops per round while more than one element is left: an odd `n`
        // keeps the smallest, `1`.
        "popSorted" => format!("{} {n}", triangle - n % 2),
        "setRemove" | "difference" | "strip" => format!("{n} {n}"),
        // `trim` keeps one `x` per round (the space it adds is trimmed).
        "trim" => format!("{n} {n}"),
        // `-5` toggles in and out: present after an odd number of rounds.
        "symDiff" => format!("{} {n}", n + n % 2),
        other => panic!("no expectation for {other}"),
    };
    format!("{shape} {result}")
}

/// Run `exe shape n rounds`, check its line, and return the child's CPU seconds.
fn cpu_run(exe: &Path, shape: &str, n: u64, rounds: u64) -> f64 {
    let mut child = Command::new(exe)
        .args([shape, &n.to_string(), &rounds.to_string()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run the program");
    let mut stdout_pipe = child.stdout.take().expect("child stdout");
    let mut stderr_pipe = child.stderr.take().expect("child stderr");
    let pid = child.id() as libc::pid_t;
    let mut status: libc::c_int = 0;
    // SAFETY: `rusage` is plain old data; `wait4` fills it for the reaped child.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // `wait4` is the only call that reports THIS child's CPU time. The program
    // writes one short line, far below a pipe buffer, so it cannot block on a
    // write while nobody reads; the pipes are drained after it exits.
    let reaped = unsafe { libc::wait4(pid, &mut status, 0, &mut usage) };
    assert_eq!(
        reaped,
        pid,
        "wait4 failed: {}",
        std::io::Error::last_os_error()
    );
    let mut stdout = String::new();
    let mut stderr = String::new();
    stdout_pipe
        .read_to_string(&mut stdout)
        .expect("read stdout");
    stderr_pipe
        .read_to_string(&mut stderr)
        .expect("read stderr");
    assert!(
        libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
        "{shape} n={n} rounds={rounds} failed (status {status}):\n{stdout}\n{stderr}"
    );
    assert_eq!(
        stdout.lines().next(),
        Some(expected(shape, n).as_str()),
        "bug-732: {shape} n={n}: wrong result"
    );
    let seconds = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    seconds(usage.ru_utime) + seconds(usage.ru_stime)
}

/// Assert `shape` costs the same for `ROUNDS` builds of `n` as for one build of
/// `n * ROUNDS`.
fn assert_linear(shape: &str, n: u64) {
    let exe = scale_exe();
    // An untimed first run of each: a freshly written executable's first launch
    // pays a one-off start-up cost that would inflate only one side.
    cpu_run(exe, shape, n, ROUNDS);
    cpu_run(exe, shape, n * ROUNDS, 1);
    let short = (0..3)
        .map(|_| cpu_run(exe, shape, n, ROUNDS))
        .fold(f64::INFINITY, f64::min);
    let bound = short * MAX_RATIO + SLACK_SECONDS;
    let mut long = cpu_run(exe, shape, n * ROUNDS, 1);
    if long > bound {
        for _ in 0..2 {
            long = long.min(cpu_run(exe, shape, n * ROUNDS, 1));
        }
    }
    eprintln!(
        "{shape}: {ROUNDS}×{n} = {short:.3} s CPU; 1×{} = {long:.3} s CPU; ×{:.2}",
        n * ROUNDS,
        long / short.max(1e-9)
    );
    assert!(
        long <= bound,
        "bug-732: {shape}: {ROUNDS} runs of {n} took {short:.3} s CPU, one run of {} took \
         {long:.3} s: ×{:.1} for the same work. Linear is ×1; a self-update that walks the \
         whole collection on every call is ×{ROUNDS}.",
        n * ROUNDS,
        long / short.max(1e-9)
    );
}

/// Finding 1: `x = removeAt(x, len(x) - 1)` on a `List OF String` built by
/// `append` (the removed payload is the data tail), and on one reordered by `sort`
/// (it is not).
#[test]
fn remove_at_near_the_end_of_a_variable_width_list_is_linear() {
    assert_linear("removeAtLast", 6_000);
    assert_linear("removeAtSorted", 6_000);
}

/// Finding 2: `m = removeKey(m, k)` and a `Set`'s `s = remove(s, e)`, between
/// inserts that keep the hash index in use.
#[test]
fn remove_key_and_set_remove_are_linear() {
    assert_linear("removeKey", 2_000);
    assert_linear("setRemove", 2_000);
}

/// Finding 3: `s = difference(s, t)` with a one-element `t`, both a miss and a hit.
#[test]
fn difference_with_a_small_argument_is_linear() {
    assert_linear("difference", 2_000);
}

/// Finding 4: `s = symmetricDifference(s, t)` with a one-element `t`.
#[test]
fn symmetric_difference_with_a_small_argument_is_linear() {
    assert_linear("symDiff", 2_000);
}

/// Finding 5: `stripSuffix` / a no-match `stripPrefix` (the window already starts
/// at the block), and `trimEnd` / `trim` over a growing string.
#[test]
fn string_window_self_updates_that_keep_the_start_are_linear() {
    assert_linear("strip", 25_000);
    assert_linear("trim", 3_000);
}

/// Finding 6: `take`/`mid` truncating a list whose payloads are out of entry order
/// — after `sort`, and after an `insert` before the last element.
#[test]
fn truncating_an_out_of_order_variable_width_list_is_linear() {
    assert_linear("popSorted", 6_000);
    assert_linear("popInserted", 5_000);
}

/// The contrast shape stays linear.
#[test]
fn append_stays_linear() {
    assert_linear("append", 50_000);
}

fn counter(stderr: &str, key: &str) -> u64 {
    stderr
        .lines()
        .find_map(|line| line.strip_prefix(key))
        .and_then(|n| n.trim().parse::<u64>().ok())
        .unwrap_or_else(|| panic!("no `{key}<n>` in the report:\n{stderr}"))
}

/// A list whose count stays at 64 while it keeps losing a payload that is not the
/// data tail must not grow: its peak live bytes are the same after 8× the rounds.
/// (Removing without reclaiming the bytes would leave the next grow to copy them.)
#[test]
fn a_churning_list_does_not_grow_without_bound() {
    let project = common::temp_project("b732_churn", CHURN_PROGRAM);
    let exe = common::debug_report::build_debug_project("b732_churn", &project);
    for shape in ["insertPop", "removeAt", "field", "global", "copy"] {
        let peak = |n: u64| {
            let output = Command::new(&exe)
                .args([shape, &n.to_string()])
                .output()
                .expect("run the program");
            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            assert!(
                output.status.success(),
                "{shape} {n} failed:\n{}\n{stderr}",
                String::from_utf8_lossy(&output.stdout)
            );
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                stdout.starts_with(&format!("{shape} 64 ")),
                "{shape} {n}: wrong element count: {stdout}"
            );
            counter(&stderr, "arena.0.peak_live_bytes ")
        };
        let small = peak(2_000);
        let large = peak(16_000);
        eprintln!("{shape}: peak_live_bytes {small} at 2000, {large} at 16000");
        assert!(
            large <= small + small / 4,
            "bug-732: {shape}: peak live bytes grew from {small} to {large} for 8× the rounds \
             of a list that never holds more than 65 elements"
        );
    }
    let _ = std::fs::remove_dir_all(&project);
}

/// bug-733: a map or set whose size stays at 64 entries under churn must not
/// grow: its peak live bytes are the same after 8× the rounds. In-place removals
/// leave the removed key/value bytes as dead slack, and before bug-733 no map grow
/// reclaimed them — `map` peaked at 421 KB after 2,000 rounds and 3.3 MB after
/// 16,000.
#[test]
fn a_churning_map_or_set_does_not_grow_without_bound() {
    let project = common::temp_project("b733_churn", MAP_CHURN_PROGRAM);
    let exe = common::debug_report::build_debug_project("b733_churn", &project);
    let mut grew = Vec::new();
    for shape in [
        "map",
        "intMap",
        "set",
        "valueGrow",
        "valueChurn",
        "setAlgebra",
        "fieldCopy",
        "fieldLast",
    ] {
        let peak = |n: u64| {
            let output = Command::new(&exe)
                .args([shape, &n.to_string()])
                .output()
                .expect("run the program");
            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
            assert!(
                output.status.success(),
                "{shape} {n} failed:\n{stdout}\n{stderr}"
            );
            let size = if shape == "setAlgebra" { 65 } else { 64 };
            assert!(
                stdout.starts_with(&format!("{shape} {size} ")),
                "{shape} {n}: wrong entry count: {stdout}"
            );
            counter(&stderr, "arena.0.peak_live_bytes ")
        };
        let small = peak(2_000);
        let large = peak(16_000);
        eprintln!("{shape}: peak_live_bytes {small} at 2000, {large} at 16000");
        if large > small + small / 4 {
            grew.push(format!("{shape}: {small} -> {large}"));
        }
    }
    assert!(
        grew.is_empty(),
        "bug-733: peak live bytes grew for 8x the rounds of a map/set that never holds \
         more than 65 entries: {grew:?}"
    );
    let _ = std::fs::remove_dir_all(&project);
}

/// The reclaim must terminate and report the right values when moved values
/// leave the packed layout with fewer alignment pads than the entry-order live
/// total (bug-733's first reclaim computed `dataLength - live`, which then
/// underflowed, and the grow retried the repack forever — the program hung).
#[test]
fn a_map_reclaim_terminates_when_moved_values_pack_tighter() {
    let project = common::temp_project("b733_moved", MAP_MOVED_VALUES_PROGRAM);
    let exe = common::build_project(&project);
    let (status, stdout) = common::run_bounded(
        &exe,
        std::time::Duration::from_secs(30),
        "bug-733: the map reclaim repeated forever",
    );
    assert!(status.success(), "the program failed: {stdout}");
    assert_eq!(stdout, "map grow 40 4000\n");
    let _ = std::fs::remove_dir_all(&project);
}

/// Run `exe args` with a deadline; return its stderr, or panic naming a hang.
fn run_with_deadline(exe: &Path, args: &[String], seconds: u64) -> (String, String) {
    let mut child = Command::new(exe)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run the program");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    loop {
        if child.try_wait().expect("poll the program").is_some() {
            break;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{args:?} did not finish within {seconds}s");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let output = child.wait_with_output().expect("collect the output");
    assert!(output.status.success(), "{args:?} failed");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// bug-732 C7: a list that keeps a few elements whose payloads keep changing length
/// must stay small. Every in-place grow of the data region stepped the ENTRY
/// capacity too, and the dead-byte reclaim (bug-732) repacked into a data region
/// sized from the live bytes without shrinking the entries — so a list of two
/// strings alternated repack and grow and doubled its entry capacity on every
/// grow: 1 KB after 150 rounds, 933 KB after 1,200 (3.1 GB for records, and an
/// `insert` shape that never finished).
#[test]
fn a_small_list_under_length_changing_churn_stays_small() {
    let project = common::temp_project("b732_small", SMALL_CHURN_PROGRAM);
    let exe = common::debug_report::build_debug_project("b732_small", &project);
    let mut grew = Vec::new();
    for shape in [
        "strAppendRemoveFirst",
        "recAppendRemoveFirst",
        "recPrependRemoveLast",
        "recPrependPop",
        "recInsertRemoveLast",
    ] {
        let peak = |n: u64| {
            let (stdout, stderr) = run_with_deadline(&exe, &[shape.to_string(), n.to_string()], 60);
            assert!(
                stdout.starts_with(&format!("{shape} 4 ")),
                "{shape} {n}: wrong element count: {stdout}"
            );
            counter(&stderr, "arena.0.peak_live_bytes ")
        };
        let small = peak(150);
        let large = peak(1_200);
        eprintln!("{shape}: peak_live_bytes {small} at 150, {large} at 1200");
        if large > small + small / 4 {
            grew.push(format!("{shape}: {small} -> {large}"));
        }
    }
    assert!(
        grew.is_empty(),
        "bug-732 C7: a list holding two elements grew with the rounds: {grew:?}"
    );
    let _ = std::fs::remove_dir_all(&project);
}
