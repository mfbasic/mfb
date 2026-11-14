# bug-1793: passing a function whose return is a union member (`FUNC(Integer) AS Circle` for `FUNC(Integer) AS Shape`), or whose parameter is the union (`FUNC(Shape)` for `FUNC(Circle)`), to a user FUNC passes the source checker and is rejected only by the merged gate — as one bare unlocated line per build, and not at all while any other error exists

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Footgun (diagnostic quality; checker disagreement)

Status: Open
Regression Test: (proposed) tests/syntax/functions/func-argument-variance-invalid — repro 1 below, golden pinning all three located `TYPE_CALL_ARGUMENT_MISMATCH` diagnostics (lines 33, 34) plus the line-35 `TYPE_BINARY_OPERATOR_MISMATCH`, in one build

Found by: bug hunt 2026-11-11 (e8)

Two checkers disagree about function-typed arguments. The source checker
(`ir::shape`) compares callable types *variantly*: parameters contravariantly (bug-173 A)
and the return covariantly, and a union "accepts any of its variants". So it accepts
`FUNC(Integer) AS Circle` where `FUNC(Integer) AS Shape` is expected, and `FUNC(Shape)`
where `FUNC(Circle)` is expected. The IR verifier (`ir::verify::compat`) compares callable
types *exactly* (modulo `RES` and the isolated→plain widening) and rejects both. Exact
matching is the rule the native representation needs. A `Shape` return is a tagged union
box, but `mkC` returns a bare `Circle` record pointer, so the verifier's answer is the
correct one, and every other position (a `LET`/`MUT` binding, an assignment, a `RETURN`,
a constructor field, a `WITH` update, a map value, a builtin's callback) already reports
it as a proper source diagnostic.

For a **user FUNC call argument**, the source checker is the only one that disagrees,
with two visible effects:

1. While the program has any other source-level error, the mismatched argument is **never
   reported**. The build stops after the source checker, so the user fixes everything shown
   and only then learns of a new error.
2. Once nothing else is wrong, the merged gate reports it as a bare
   `error: src/main.mfb:N: TYPE_CALL_ARGUMENT_MISMATCH: …` line, with no code number, no
   column and no snippet. Only the **first** such mismatch is reported per build, so N
   mistakes take N rebuilds.

**The single correct behavior a fix produces:** the source checker compares callable types
exactly as `ir::verify::compat` does: parameter and return types equal modulo `RES`/`STATE`,
plus the isolated→plain widening that `mfb spec language functions` documents. Every
mismatched function argument is then reported in the first build as a located
`error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]` with its snippet.

References:

- `mfb spec language functions`: "Isolation widens in one direction, everywhere a callable
  type is matched … This one rule governs every position a callable type is matched against
  another: a `LET`/`MUT`/assignment/return/field/argument (`TypeEnv::assignable`) … and a
  built-in's own callback parameter". The spec documents no other variance, and
  `mfb spec language templates` says: "no variance".
- bugs/completed/bug-173-builtins-syntaxcheck-typecheck-nits.md, finding A. It made the old
  syntax checker's parameters contravariant to close an unsound covariant hole. That
  contravariance is still in the source checker, but the verifier never adopted it.
- bugs/bug-1966-statements-after-a-diverging-statement-skip-the-source-checker-and-surface-as-one-bare-merged-gate-line.md
  and bugs/bug-1701-importer-misuse-of-imported-record-falls-to-merged-gate-bare-first-error-only.md
  show the same bare-merged-gate symptom with different causes.

## Failing Reproduction

mfb at HEAD f9945411b3, `mfb build -q .`, macOS aarch64. Common prelude:

```
IMPORT io
TYPE Circle
  r AS Integer
END TYPE
TYPE Sq
  s AS Integer
END TYPE
UNION Shape
  Circle
  Sq
END UNION
FUNC describe(s AS Shape) AS String
  MATCH s
    CASE Circle(c)
      RETURN "C" & toString(c.r)
    CASE Sq(q)
      RETURN "S" & toString(q.s)
  END MATCH
END FUNC
FUNC mkC(x AS Integer) AS Circle
  RETURN Circle[x * 100]
END FUNC
FUNC onlyCircle(c AS Circle) AS String
  RETURN toString(c.r)
END FUNC
FUNC useRet(f AS FUNC(Integer) AS Shape) AS String
  RETURN describe(f(7))
END FUNC
FUNC useArg(f AS FUNC(Shape) AS String) AS String
  RETURN f(Sq[3])
END FUNC
```

1. Three errors in `main` (lines 33–35):

   ```
   FUNC main() AS Nothing
     io::print(useRet(mkC))
     io::print(useArg(onlyCircle))
     io::print(toString(1 + "x"))
   END FUNC
   ```

   - Observed: only two diagnostics. Line 34 (`useArg(onlyCircle)`, the unsound direction,
     which the source checker does reject) and line 35. **Line 33 is not reported.**
   - Expected: a located `TYPE_CALL_ARGUMENT_MISMATCH` for line 33 as well ("Argument 1 for
     `useRet` has type FUNC(Integer) AS Circle, expected FUNC(Integer) AS Shape.").

2. Remove lines 34–35, leaving `io::print(useRet(mkC))` and
   `io::print(useArg2(fShape))`, where `fShape(s AS Shape) AS String` and
   `useArg2(f AS FUNC(Circle) AS String)`:

   - Observed (entire output):
     ```
     error: src/main.mfb:33: TYPE_CALL_ARGUMENT_MISMATCH: Argument 1 for `useRet` has type FUNC(Integer) AS Circle, expected FUNC(Integer) AS Shape.
     BUILD FAILED rc=1
     ```
     The bare format, and only the first. Deleting line 33 then reveals
     `error: src/main.mfb:33: TYPE_CALL_ARGUMENT_MISMATCH: Argument 1 for `useArg2` has type FUNC(Shape) AS String, expected FUNC(Circle) AS String.`
   - Expected: both, located, in one build.

Contrast. Each of these is reported as a proper located source diagnostic today:
`LET r AS FUNC(Integer) AS Shape = mkC` (`TYPE_BINDING_MISMATCH`), `f = mkC` on a `MUT`
(`TYPE_ASSIGNMENT_MISMATCH`), `RETURN mkC` from a `FUNC() AS FUNC(Integer) AS Shape`
(`TYPE_RETURN_MISMATCH`), `Holder[mkC]` and `WITH h { f := mkC }`
(`TYPE_CONSTRUCTOR_ARGUMENT_MISMATCH`), a map literal value (`TYPE_MAP_VALUE_MISMATCH`), and
`collections::transform([Circle[1]], fShape)` (`TYPE_CALL_ARGUMENT_MISMATCH`). A literal
lambda `useRet(LAMBDA(x AS Integer) -> Circle[x])` takes the bare-gate path like `mkC`.
Nothing reaches run time: the verifier always rejects, so no union/record representation
confusion was observed.

## Root Cause

`src/ir/shape/compat.rs:Walker::compatible`, the `(ParameterType::Func, ParameterType::Func)`
arm. Parameters are compared `self.compatible(actual, expected)` (contravariant) and the
return `self.compatible(expected_return, actual_return)` (covariant). Through the
union-accepts-variant rule in the same function, both directions accept a member for its
union. `src/ir/shape/calls.rs` checks a declared (user) callee's supplied arguments with
`expression_compatible` → `compatible`. `src/ir/verify/compat.rs` (the `Func`/`Func` arm
that `assignable` reaches) requires `expected_ret == actual_ret` and parameters equal
modulo `strip_res`, so it rejects. The merged gate then prints the verifier's first error
in the bare format. The other positions in the contrast list do not go through this arm
(they reach the binding, return, constructor and map checks, which are exact).

## Goal

- Repro 1 reports all three errors located in one build. Repro 2 reports both located in
  one build.
- No program that builds today stops building: the verifier already rejects every case the
  fix newly rejects at the source.

### Non-goals (must NOT change)

- Do NOT make the verifier variant to match the source checker. Callable variance would
  need wrapping thunks (union boxing of a member-returning function) and is not in the
  spec.
- The isolated→plain widening stays.

## Blast Radius

- `src/ir/shape/compat.rs:Walker::compatible` (Func arm): fixed by this bug.
- Every other caller of `Walker::compatible` that meets a callable inside a container
  (`List OF FUNC …` arguments) inherits the fix. Check that `[mkC]` passed to a
  `List OF FUNC(Integer) AS Shape` parameter is then a located error too.
