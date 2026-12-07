> **Cause (coordinator, phase 55).** The `TESTING` desugar (`src/testing.rs`, `testing/desugar/`) names its generated functions `__mfb_test_case_<n>`, `__mfb_test_main`, `__mfb_cov_*` with plain identifiers a user can declare. Rule: bug-903's (a compiler-generated name carries the internal sigil). Fix: every generated name uses `INTERNAL_SIGIL`; test and coverage output render through `internal_name::display_name`, never showing the sigil.

# bug-1481: the `TESTING` desugar's generated functions (`__mfb_test_case_<n>`, …) collide with user functions of the same name

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed (bug-staging-74, agent B)
Regression Test: tests/syntax/testing/reserved-test-driver-names-valid (a user declaration of every generated name, run by `mfb test` and `mfb test --coverage`; goldens `.testrun`,
`.covmap.json`, `.covdata`, `.covfail`) and the unit test `generated_names_carry_the_internal_sigil` in `src/testing.rs`

Found while fixing bug-903 (bug-staging-42, agent A), the same class: a compiler-generated function's name must be one
user code cannot write (the internal sigil). Not fixed: filed for a later phase.

The `TESTING` desugar (`src/testing.rs`, `src/testing/desugar/`) names its generated functions and globals with
identifier-shaped names a user can type: `DRIVER_NAME = "__mfb_test_main"`, `format!("__mfb_test_case_{index}")`,
`format!("__mfb_test_chunk_{n}")`, and the coverage names `__mfb_cov`, `__mfb_cov_hit`, `__mfb_cov_fail`,
`__mfb_cov_dump`, `__mfb_cov_failed`, `__mfb_cov_zeros`, `__mfb_cov_empty_strings`.

## Failing Reproduction

```
FUNC __mfb_test_case_0 AS Integer
  RETURN 7
END FUNC
FUNC main AS Integer
  RETURN 0
END FUNC
TESTING
  TGROUP "g"
    TCASE "one"
      expectInteger(__mfb_test_case_0(), 7)
    END TCASE
  END TGROUP
END TESTING
```

- Observed (`mfb test`, bs42-agent-a's build of 2026-11-11): `error[2-203-0101 TYPE_OVERLOAD_AMBIGUOUS]` at lines 1 and
  10: "Call to `__mfb_test_case_0` matches 2 overloads that differ only by return type". The user function and the
  generated test case are treated as two overloads of one name.
- Expected: the test passes; the user's `__mfb_test_case_0` is an ordinary function.

## Goal

- Every name the `TESTING` desugar generates carries the internal sigil (`crate::internal_name::INTERNAL_SIGIL`), as
  bug-903 did for the global initializer, so no user declaration can share it. Check that test-report output and the
  coverage dump never show the sigil (render through `internal_name::display_name` if they print a name).

## Fix (bug-staging-74, agent B)

Reproduced on main (`/tmp/main-dbg-target/release/mfb test`) with the fixture: `SYMBOL_DUPLICATE_TOP_LEVEL` for `__mfb_test_main` and `__mfb_test_chunk_0` (and the
`TYPE_OVERLOAD_AMBIGUOUS` of the repro above for `__mfb_test_case_0`). Every generated name now starts with `INTERNAL_SIGIL`: `DRIVER_NAME` (`#mfb_test_main`), `test_case_name`,
`test_chunk_name`, `TEST_REPORT`, the seven `COV_*` names and the three `RENDER_*` names, each the `internalize` of its old spelling, so `display_name` gives the old text back in a
diagnostic. `function_symbol` already maps a sigil name into the reserved `_mfb_ifn_` namespace (bug-903). `coverage::is_generated` skips instrumenting the `#mfb_cov*` helpers.
Measured: `mfb test` and `mfb test --coverage` of the fixture print no `#`; the sidecars carry only file and line.

Existing tests that name the old spelling and were updated: `src/testing.rs` unit tests (`test_mode_desugars_cases_and_appends_the_driver`, `coverage_mode_…`,
`lower_group_skips_a_caseless_group_…`, `build_mode_drops_…`) and `src/testing/desugar/driver/tests.rs` pin the spelling of a generated name, which this bug changes by
definition. `tests/cli/cli_test_driver_report_size.rs` filters the `-vv` `lower_function` leaderboard on `__mfb_test_chunk_` and is NOT edited: the two leaderboard labels (`function_lowering/mod.rs`, `builder/lower_module.rs`) now go through `display_name`, as every user-facing name does, so the row still reads `__mfb_test_chunk_0` (measured: the trace printed `#mfb_test_chunk_0` before that change).

Goldens expected to move: none found (no golden under tests/ names a generated function; `grep -rl "__mfb_test\|__mfb_cov" tests` lists only `cli_test_driver_report_size.rs`
and fixtures that are unrelated `_mfb_arena_*` runtime symbols).
