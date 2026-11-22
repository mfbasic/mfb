# bug-1695: the `mfb test` driver inlines the whole failure-report handler (about 15 string concatenations, `[F]` line, assertion/runtime detail) into every case's call site, so a suite of 2000 one-line cases takes 28.9 s user to build against 6.0 s for the same 2000 checks written as plain functions

> **Cause (coordinator, phase 45).** `case_call` (`src/testing/desugar/driver.rs`) builds the full failure-report handler (assertion/runtime detail over `#e.message`, `#e.code`, `#e.source.*`) afresh for every case, so the backend lowers it N times. Fix: emit the report once as a generated helper function that every case's handler calls with the description and the error, keeping the output byte-identical.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Other (performance: test-build time and driver code size grow about 5× faster than the code under test)

Status: Fixed (bug-staging-64)
Regression Test: `tests/cli/cli_test_driver_report_size.rs` (`a_chunk_of_cases_lowers_to_calls_not_to_reports`, `the_failure_report_text_is_unchanged`) and `src/testing/desugar/driver/tests.rs` (`the_failure_report_is_one_shared_helper_not_one_handler_per_case`); originally proposed as a perf guard in `tests/cli/` (or `benchmark/`) that builds a generated 1000-case suite under `mfb test` and asserts the driver's lowered size per case (the `-vv` "largest lower_function" for a `__mfb_test_chunk_*`) stays below a small constant, e.g. ≤ 1500 units for an 8-case chunk instead of 9279 today
Found by: bug hunt 2026-11-11 (g5)

Every case in the generated driver is a call wrapped in its **own** inline TRAP whose
handler builds and prints the whole failure report: the `[F]` line, an `IF e.code =
77069001` split, then an assertion detail or a runtime detail. Each detail is a
multi-part concatenation of indentation, `X `, the message, `[<code>]`,
`Error.source.filename`, `:` and the line. The handler is synthesized fresh per case,
not called from a shared helper. Per case, the native backend therefore lowers about 15
`Concat`s, 4 `io::print`s and 2 `Error`/`ErrorLoc` constructors. For a suite of trivial
cases this is ~5× the code of the cases themselves, and every phase after lowering
(regalloc, finalize frame, code-plan validation, encoding, linking) scales with it.

Measured on generated suites of N cases `TCASE "c<i>" / expectInteger(<i> + 1, <i+1>)`
(`/usr/bin/time -p mfb test .`, user seconds), against the same N checks as N plain
FUNCs called from `main` (each `LET a = i + 1`, `LET e = i+1`, `IF NOT (a = e) THEN FAIL
error(77069001, "expected " & … & ", got " & …)`; `mfb build -q .`):

| N | `mfb test` | plain `mfb build` | ratio |
| --- | --- | --- | --- |
| 500 | 5.26 s | 1.03 s | 5.1× |
| 1000 | 11.65 s | 2.18 s | 5.3× |
| 2000 | 28.87 s | 6.03 s | 4.8× |
| 3000 | 48.22 s | — | — |

(The host was loaded by parallel agents, so absolute numbers are noisy. The ratio is
the claim.) `tests/acceptance` has 785 TCASEs (`cat tests/acceptance/src/*.mfb | grep
-c '^\s*TCASE'`), so the acceptance gate pays this on every run.

**Correct behavior:** the per-case driver code is a call plus a constant-size dispatch.
The report formatting lives in **one** generated helper (e.g. `__mfb_test_report(e AS
Error, header AS String, indent AS Integer)`) that each case's handler calls. A
2000-case suite then builds in time comparable to the plain-function equivalent (within
~1.5×), and the report text is byte-identical to today's.

References:

- `mfb spec language test-framework` "Running (`mfb test`)" — the report format the
  helper must reproduce byte-for-byte.
- bug-445 (completed) — introduced `DRIVER_CHUNK_SIZE` chunking to bound each driver
  function's frame. Chunking fixed the stack size, but not the per-case code volume.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```
mfb init big2000
python3 - <<'EOF'
n=2000
s='IMPORT io\nFUNC main() AS Nothing\n  io::print("x")\nEND FUNC\nTESTING\n  TGROUP "g"\n'
for i in range(n):
    s+=f'    TCASE "c{i}"\n      expectInteger({i} + 1, {i+1})\n    END TCASE\n'
s+='  END TGROUP\nEND TESTING\n'
open('big2000/src/main.mfb','w').write(s)
EOF
cd big2000 && /usr/bin/time -p mfb test . >/dev/null
mfb test -vv . 2>vv.txt >/dev/null
```

Observed (`-vv`, verbatim excerpts):

```
phase codegen+link 26414ms
    lower_function                            13122.8ms   3292.7ms     2252   47.8%
    validate code plan                         3363.8ms   3363.8ms        2   12.3%
  linking executable                           3213.2ms   3213.2ms        1   11.7%
  encoding image                               3060.0ms   3060.0ms        1   11.1%
--- trace: largest lower_function (20 of 2252 items, 2605062 total) ---
        9304  __mfb_test_chunk_0
        9279  __mfb_test_chunk_1
--- trace: costliest expansion (40 of 2271 keys, 2550024 total, exclusive) ---
      906099     30003x  binop:Concat
      272082      8003x  rtcall:io.print
      234000      4000x  val:Constructor
```

The 2000 cases account for 30003 `Concat`s (15 per case) and 8003 `io::print`s (4 per
case). The 250 chunk functions (8 cases each) are the largest functions in the program,
at 9279 units each (about 1160 per case). Each case call's own expansion is 174 units
(`callres:__mfb_test_case_*`).

- Expected: per-case driver cost of a call plus a handler that calls a shared reporter,
  and a build time near the plain-function column.

## Root Cause

`src/testing/desugar/driver.rs:case_call` builds, for every case, a
`Statement::Expression { Expression::Trapped { call(sub_name), handler } }`. The
`handler` is a fresh vector containing `print_line(str_lit("{pad}* [F] {description}"))`
and `if_else(e.code = TEST_ABORT_CODE, [print_line(assertion_detail(..))],
[print_line(runtime_detail(..))])`. `assertion_detail` / `runtime_detail` are
multi-concat expressions over `#e.message`, `#e.code` and `#e.source.*`. `build_chunk`
emits one `case_call` per case. Nothing is shared, so the backend lowers and allocates
registers for the whole report N times.

## Goal

- Driver code per case is O(1) and small (a call, the trap check, a helper call). The
  `-vv` chunk size drops from 9279 to a value dominated by 8 calls.
- The report bytes (stdout) for every existing `mfb test` golden are unchanged.

### Non-goals (must NOT change)

- Report text, ordering, summary line, exit status.
- Chunking (`DRIVER_CHUNK_SIZE`) and the per-case function bodies.
- Coverage's `COV_FAIL` recording (move it into the helper, same data).

## Blast Radius

- `src/testing/desugar/driver.rs:case_call`, `assertion_detail`, `runtime_detail`,
  `build_chunk` — fixed here.
- The generated helper name joins the reserved `__mfb_` set (bug-1481's collision class;
  use the same prefix).
- Every `.testrun`/`mfb test` golden — must be byte-identical (proof the refactor is
  neutral). Run the acceptance gate in full.

## Fix Design

Emit one public helper FUNC in the driver's file: `__mfb_test_fail(e AS Error, header AS
String, indent AS String) AS Nothing`. It prints the `[F]` header and the
assertion-or-runtime detail, and with coverage it also calls `COV_FAIL`. The per-case
handler becomes `#ok = FALSE`, `#failed = #failed + 1`, `__mfb_test_fail(#e, "<pad>* [F]
<desc>", "<pad>  ")`, `RECOVER`. The `[P]` print stays inline (one `io::print` of a
literal) or also moves into a helper.

## Validation Plan

- The perf guard above, plus the before/after table re-measured.
- `scripts/test-accept.sh` in full and the `mfb test` goldens: byte-identical.

## Fix (bug-staging-64)

`case_call` now emits a constant-size handler (`#ok = FALSE`, `#failed = #failed + 1`,
`__mfb_test_report(#e, "<pad>* [F] <desc>", "<pad>  ")`, `RECOVER`); the report
formatting and, under `--coverage`, the `__mfb_cov_fail` record live once in
`report_helper` (`src/testing/desugar/driver.rs`), pushed beside the driver in
`src/testing.rs`. The helper is a separate generator rather than part of
`build_driver`'s return value so the existing chunk-count tests (entry LAST) keep
their meaning.

Measured (500 passing cases + 1 failing, `mfb test -vv`, loaded host):

| | before | after |
| --- | --- | --- |
| `binop:Concat` expansions (exclusive units) | 906099 (30003x at N=2000) | 1562 (520x) |
| `__mfb_test_chunk_*` largest lower_function | 8469 | 3897 |
| all lower_function items, total units | 593012 | 307368 |
| `phase codegen+link` | 4095 ms | 2210 ms |
| `mfb test` user time | 4.48 s | 2.49 s |

stdout and exit status are byte-identical before/after on a mixed suite (passing case,
assertion failure, runtime error, string failure, nested groups) with and without
`--coverage`; `coverage.covdata`, `.covfail`, `.covmap.json` and `.html` are identical
to the parent compiler's.

Deviation from the proposed target: the doc's "at most 1500 units for an 8-case chunk"
is not reachable by this fix. An eight-case chunk is now 3897 units, and 1344 of it is
the eight `callres:__mfb_test_case_*` expansions (168 each, measured in the `-vv`
"costliest expansion" trace), which are the cases' own calls and the trap result
handling, not the report. What the goal asks for (a call plus constant-size dispatch,
no per-case report) holds; the guard bounds a chunk at 5500 (between 3897 and 8444).

Existing goldens expected to move: none. Report bytes are unchanged, and
`grep -rln '__mfb_test_chunk\|__mfb_test_main' tests` finds no golden naming a driver
function (only the new guard test), so no IR/asm dump of a driver exists to move.
