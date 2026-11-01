# bug-1119: `IF datetime::isLeapYear(year) THEN` fails to build at -O1 with an internal string-literal error

Last updated: 2026-10-31
Effort: small (≤1h)
Severity: MED
Class: Compiler (optimizer / codegen)

Status: Fixed (bs26-agent-h, fix agent I)
Regression Test: `tests/runtime/rt_leaf_inlining.rs:an_inlined_away_builtin_helper_builds_at_every_level` (the doc's program at -O0..-O3, each printing `29`)

The second example on `mfb man datetime isLeapYear` does not build at the
default optimization level. It builds and runs at `-O0`.

```
IMPORT datetime
IMPORT io

FUNC main() AS Nothing
  LET year AS Integer = 2024
  MUT days AS Integer = 28
  IF datetime::isLeapYear(year) THEN
    days = 29
  END IF
  io::print(toString(days))
END FUNC
```

`mfb build` (default `-O1`) →
`error: native code string literal 'builtins/datetime.mfb' has no data object while lowering if`.
`mfb build -O0` → builds.

**The correct behavior a fix produces:** the program builds at every `-O`
level and prints `29`; the page example stays as written.

References:

- Found by the plan-125 A–C recheck: `bash scripts/man-run-examples.sh datetime --run`
  → `failures: datetime::isLeapYear#2(build)`.
- Likely the inlined/folded `isLeapYear` body leaves a reference to the
  package's source-name string (used for error locations) whose data object was
  pruned; guess, not investigated (documentation task).

## Cause (coordinator, bug-staging-26)

- Rule: every string a function's emitted code references has a data object (`string_symbols`), collected from the code that is actually emitted.
- Where: `src/codegen/memory/data/data_objects/mod.rs` (the loop "Source file paths back `ErrorLoc.filename`") collects a source-file name only from each SURVIVING function's `file`. At -O1 `datetime::isLeapYear`'s body is inlined into `main`'s `IF` condition and the helper itself is dropped, but the inlined code still references `builtins/datetime.mfb` for its error locations, so that string has no data object (measured: builds at -O0, fails at -O1, main 51325db61).
- Fix: collect the file name from wherever the emitted code carries one (the inlined values/ops' own source file), through the NIR visitor (`nir::visit`), not from the function list. `string_values.rs`'s hand-written op walk has already missed cases twice (bug-118, bug-361A); if the fix is easiest as a visitor-based collection, that replaces the per-function loop. No per-builtin or per-statement case.


## Fix (bs26-agent-h, fix agent I, bug-staging-26)

- `string_symbols` (`src/codegen/memory/data/data_objects/mod.rs`) no longer collects
  source-file names from the function list alone. The new
  `string_values.rs:collect_source_file_values` first takes each function's own file, the
  `loc.file == 0` meaning, in the old order. Then a `nir::visit::NirVisitor` walk over every
  function body takes each file a node's location names (`source_file_name(loc.file)`).
- The set of located nodes lives with the types: `NirValue::source_loc` / `source_loc_mut` and
  `NirOp::source_loc` in `src/target/shared/nir/mod.rs`. The inliner's private `located` matcher
  now uses `source_loc_mut`, so the tagger and the collector cannot disagree. No builtin,
  statement or callee name is consulted.
- Measured, RED → GREEN:
  - Probe `/tmp/bs26i/p1119`, the doc's program, with this worktree's compiler at `aa6bb7167`:
    `-O0` built; `-O1`, `-O2` and `-O3` each failed with "native code string literal
    'builtins/datetime.mfb' has no data object while lowering if".
  - With the fix, all four build and print `29`.
  - `bash scripts/man-run-examples.sh datetime --run`: `examples: 116 built: 116 ran: 116 failed: 0`.
    `isLeapYear` example 2 prints `29`.
- Spec: `architecture native-ir` (which nodes carry a location, and how their files get data
  objects).

### Goldens expected to move (the coordinator proves and regenerates)

- Data order is unchanged for every module whose located nodes name only surviving functions'
  files: those files are pushed first, in the old order.
- A module gains one `builtins/<pkg>.mfb` (or `src/<file>.mfb`) string data object only when -O1+
  leaf inlining moved a located node out of a function that then did not survive. Before this
  fix, such a module either failed to build (as this bug did, when an error path referenced the
  file) or built without the string. Only the second kind can be a committed golden that moves:
  its `.ncode`/`.nobj` data section and its binary/`.ncodesum` gain the string, appended after
  the other values.
- Candidates are fixtures that call a one-expression scalar builtin helper and have no other
  caller of it — `datetime::isLeapYear` in `tests/byte-identity/datetime`,
  `tests/rt-behavior/datetime/datetime-civil-valid` and `datetime-arith-errors-rt`.
  - Measured: `test-fast.sh --artifact datetime` is green, so `byte-identity/datetime` does not
    move.
  - The two rt-behavior fixtures and the rest of the tree are a guess; only the coordinator's full
    golden gates can settle them.
- `.ir`/`.ast` goldens cannot move: the change is codegen-only.
