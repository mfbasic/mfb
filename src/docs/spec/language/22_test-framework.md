# 22. Test Framework (`TESTING` blocks + `mfb test`)

A `TESTING … END TESTING` block declares tests for the program it lives beside.
Under an ordinary `mfb build` the blocks are **dropped before codegen** — the
emitted binary is byte-identical to one whose blocks were deleted, so tests never
affect a release build. Under `mfb test` the blocks are compiled into a runnable
driver that executes every case, streams a pass/fail tree, and exits non-zero iff
any case failed.

```basic
TESTING
  TGROUP "arithmetic"
    TCASE "adds two numbers"
      expectInteger(add(2, 3), 5)
    END TCASE
    TCASE "parsing bad input traps"
      expectTrap(parseInt("nope"))
    END TCASE
  END TGROUP
END TESTING
```

## Structure

```
TESTING NEWLINE Group* END TESTING
Group  := TGROUP <string> NEWLINE Member* END TGROUP
Member := Case | Group
Case   := TCASE  <string> NEWLINE Statement* END TCASE
```

- A `TESTING` block appears anywhere a top-level declaration may appear, in any
  source file, any number of times. Blocks run in declaration order across files.
- A `TGROUP` contains `TCASE` cases and/or nested `TGROUP` sub-groups, in
  declaration order; nesting shares the parser's statement-depth limit of 256; exceeding it is
  `MFB_PARSE_BLOCK_TOO_DEEP`. Cases and sub-groups may interleave within one
  group. [[src/ast/testing.rs:parse_test_group]] [[src/ast/stmt.rs:MAX_STMT_DEPTH]] A `TCASE` body is an ordinary statement block.
  Both `TGROUP` and `TCASE` take a **string-literal** description used verbatim in
  the report.
- A `TGROUP` with no `TCASE` anywhere in its subtree emits nothing in the report;
  cases still run and report in declaration order regardless of nesting depth.
- Only `TESTING` is a reserved keyword. `TGROUP` and `TCASE` are contextual — they
  are recognized only inside a `TESTING` block, so existing programs that use them
  as identifiers are unaffected.

## Assertion builtins

The assertion builtins are valid only inside a `TCASE` body (using one
elsewhere is `TESTING_EXPECT_OUTSIDE_TCASE`). Each produces `Nothing`; the first
failed assertion aborts its case, and sibling cases and groups continue.

| Builtin | Passes iff |
| --- | --- |
| `expectEqual(actual, expected)` | `actual = expected` (generic) |
| `expectNEqual(actual, expected)` | `actual <> expected` (generic) |
| `expectFloat`/`expectInteger`/`expectFixed`/`expectString`(a, b) | both are that type **and** `a = b` |
| `expectNFloat`/`expectNInteger`/`expectNFixed`/`expectNString`(a, b) | both are that type **and** `a <> b` |
| `expectTrap(expr)` | evaluating `expr` traps |
| `expectTrap(expr, code)` | evaluating `expr` traps **and** its `error.code = code` |
| `expectNTrap(expr)` | evaluating `expr` does **not** trap |

- The parameters are named — `actual`/`expected` for the equality and inequality
  forms, `expression`/`code` for `expectTrap` (`expression` for `expectNTrap`) — and
  arguments bind by name exactly as for every other builtin call (§6 named arguments,
  the same binder): `expectString(expected := "want", actual := "got")` reports
  `expected want, got got`. A name no parameter has is `TYPE_UNKNOWN_ARGUMENT_NAME`, a
  repeated one `TYPE_DUPLICATE_ARGUMENT_NAME`, and a parameter left out before a later
  named one `TYPE_CALL_ARITY_MISMATCH`; a call with such an error gets no further
  assertion diagnostics. [[src/ir/shape/calls.rs:bind_named_builtin_arguments]]
  [[src/ir/lower/call_args.rs:normalize_builtin_call_arguments]]
- `expectEqual`/`expectNEqual` reuse the language `=`/`<>` operators — the operands
  must be comparable with `=` (`TESTING_EXPECT_INCOMPARABLE`) and printable for the
  failure message: a scalar, `String`, `Byte`, or `List OF Byte` (`TESTING_EXPECT_NOT_PRINTABLE`).
  `Integer` and `Float` compare numerically.
- The **typed** forms (`expectFloat`, `expectInteger`, `expectFixed`,
  `expectString`, and their `expectN…` counterparts) additionally require both
  operands to be exactly the named type (`TESTING_EXPECT_TYPE_MISMATCH`) — an
  exact type-and-value check that needs no `toString`.
- `expectTrap`/`expectNTrap` evaluate their argument under a trap guard built on
  the inline-`TRAP` machinery, so they accept **any call** it accepts — the same
  uniform surface (§8.6): infallible built-ins, the index/range members, the
  callback members, and user `FUNC` calls. The only rejection is a scrutinee
  with no runtime call to trap — a non-call or a package constant
  (`TESTING_EXPECT_TRAP_REQUIRES_FALLIBLE`). On an infallible callee the assertion
  simply evaluates against the real outcome: `expectTrap` always fails at runtime
  (no trap occurs) and `expectNTrap` always passes — exactly as for an infallible
  user `FUNC`.
- A failed assertion raises the reserved internal error code `77069001`
  (`7-706-9001`, trap/failure subsystem); it is not part of the `errorCode::`
  registry and is recognized only by the driver, which uses it to distinguish an
  assertion failure from a genuine runtime error.

## Running (`mfb test`)

`mfb test [path] [--coverage] [-v]` compiles the project with its `TESTING` blocks
retained, replaces the normal entry point with a synthesized driver, builds a
host executable, and runs it. The driver streams a tree
that indents two columns per nesting level, so a nested `TGROUP` sits under its
parent and its cases sit under it:

```
* <group description>
  * [P] <case description>
  * [F] <case description>
    X <detail>  (<file>:<line>)
  * <nested group description>
    * [P] <case description>
...

Tests: <total>  Pass: <passed>  Fail: <failed>
```

- A case is `[P]` iff it ran with no failed assertion and no runtime trap.
- The failure `<detail>` reports the kind: an assertion mismatch
  (`expected …, got …`, or for the `expectN*` family `expected values to differ,
  but both were …`), a missing/unexpected trap, a trap-code mismatch, or a
  genuine `runtime error [<code>] <message>`.
- A mismatch renders each operand so that two unequal values never print the
  same, each by its own type (lowering's typing of that argument): a `Float` as
  the shortest decimal that reads back to it (`json::stringify`'s number form:
  `expected 0.3, got 0.30000000000000004`, `3e-30`); a `Fixed` as its exact value
  (`toString(x, 32)`) with trailing zeros removed down to one decimal place
  (`0.33333333325572311878204345703125`, `3.0`); a `Money` as its five stored
  digits (`1.12301`); any other type through `toString`. The renderers are
  generated `FUNC`s in the driver's file, which therefore also imports `json` and
  `strings`. [[src/testing/desugar/expect.rs:expect_render_helpers]]
  [[src/testing/desugar/expect.rs:render]] [[src/testing.rs:desugar_project]] The `(<file>:<line>)` is the error's
  stamped origin (`Error.source`).
- A genuine runtime error inside a case is reported as a failure — not a crash —
  and the remaining cases still run.
- Every name the desugar generates — the driver entry, each case's function, the driver
  chunks, the report helper, the renderers and the coverage runtime — starts with the
  internal sigil, which no user identifier can contain, so a user `FUNC` or global of
  the spelling `__mfb_test_case_0`, `__mfb_cov_hit` or `__mfb_test_main` is an ordinary
  declaration that never meets a generated one (bug-1481). A diagnostic names a
  generated function through `internal_name::display_name` (`__mfb_test_case_0`); no
  test report or coverage output prints one. [[src/testing.rs:DRIVER_NAME]]
  [[src/testing.rs:test_case_name]] [[src/internal_name.rs:INTERNAL_SIGIL]]
- The failure text (the `[F]` line and its `<detail>`) is built by ONE generated
  helper, `__mfb_test_report(Error, String, String) AS Nothing` (internal name
  `#mfb_test_report`), in the driver's
  file; each case's failure handler only marks the case failed and calls it with the
  error, the `[F]` line and the detail indentation. The driver's size per case is
  therefore a call and a constant-size dispatch, independent of the report's length
  (a suite of N cases never lowers N copies of the report). Under `--coverage` the
  same helper records the failed source line.
  [[src/testing/desugar/driver.rs:report_helper]] [[src/testing/desugar/driver.rs:case_call]]
- The driver exits `0` iff `Fail: 0`, and `mfb test` exits `0` only if the driver also
  *finished*: a run is complete only if the `Tests:` summary line came out (the CLI
  relays the program's stdout unchanged while watching for it). A program that ends
  without it — a case that calls `os::exit` (with any status, `0` included), or death by
  a signal — is an error on stderr and `mfb test` exits `1`. The error names how the
  program ended and the case that was running (the first case whose `[P]`/`[F]` line
  had not appeared), e.g. `error: the test program exited (status 0) during case
  "exit" before the run finished` or `error: the test program was killed by signal 11
  (SIGSEGV) during case "dies by SIGSEGV" before the run finished`. Later cases do not
  run. Otherwise `mfb test` exits `1` iff any case failed, so it is usable in CI.
  [[src/cli/build/test_mode.rs:run_test_binary]] [[src/cli/build/test_mode.rs:RunProgress]]
- `mfb test` always links the driver into a private temporary directory and removes it
  afterwards; it never writes to, or clears, the project's `build/`, so it cannot replace
  an `mfb build` artifact. With `--target <os-arch>` naming a target this host cannot
  run, the tests are compiled for it (so a target-specific error still surfaces) but no
  case runs, so `mfb test` reports `error: the test program was built for <target> but
  cannot run on this host; no case ran` and exits `1`; the driver is not kept.
  [[src/cli/build/test_mode.rs:run_test_session]]
- `-v`/`--verbose` adds the ordinary verbose *build* reporting (the `Building …`
  summary, `phase <name> <N>ms`, live `codegen: <stage>`, optimizer fire counts)
  while the tests are compiled; those lines go to stderr, so the tree above and
  the exit status are unchanged. Without it, `mfb test` builds quietly.

## Coverage (`mfb test --coverage`)

`mfb test --coverage` additionally instruments the program's own statements,
writes the exercised hit counts at exit, and emits `coverage.html` — a file tree
with per-file line-coverage stats and color-coded, annotated source. Coverage is
gated entirely behind `--coverage`; it never affects a normal build or a plain
`mfb test`.

The counts in the report are always this run's. Before the program runs, `mfb test
--coverage` deletes the run-written `coverage.covdata` and `coverage.covfail`; if the
program ends before its dump (`os::exit`, a signal) no `coverage.covdata` exists
afterwards, and `mfb test` warns `the test run wrote no coverage data` and writes no
report. A `coverage.covdata` whose count differs from the instrumented-line count of
this build is likewise refused with a warning.
[[src/cli/build/test_mode.rs:remove_coverage_sidecars]]
[[src/cli/build/test_mode.rs:generate_coverage_report]]

## See Also

- `./mfb spec diagnostics rule-codes` — the `TESTING_*` and
  `MFB_PARSE_TESTING_*` diagnostics.
- `./mfb man testing` — the assertion builtins.
- §8 `error-model` — the trap machinery the assertions reuse.
