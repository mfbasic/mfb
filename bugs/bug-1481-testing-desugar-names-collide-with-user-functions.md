> **Cause (coordinator, phase 55).** The `TESTING` desugar (`src/testing.rs`, `testing/desugar/`) names its generated functions `__mfb_test_case_<n>`, `__mfb_test_main`, `__mfb_cov_*` with plain identifiers a user can declare. Rule: bug-903's (a compiler-generated name carries the internal sigil). Fix: every generated name uses `INTERNAL_SIGIL`; test and coverage output render through `internal_name::display_name`, never showing the sigil.

# bug-1481: the `TESTING` desugar's generated functions (`__mfb_test_case_<n>`, …) collide with user functions of the same name

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Open
Regression Test: — (proposed: `tests/syntax/testing/reserved-test-driver-names-valid`, the repro below, which must pass)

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
