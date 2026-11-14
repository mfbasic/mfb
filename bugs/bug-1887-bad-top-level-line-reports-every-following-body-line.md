# bug-1887: a misspelled or doubled declaration keyword at the top level (`FNUC main …`, `FUNC FUNC main …`) reports every following line of the function body as a separate "unexpected statement at the top level" — one typo, one error per body line

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Diagnostics (cascading errors after one real error)

Status: Open
Regression Test: (proposed) tests/syntax/errors/top-level-header-typo-no-cascade-invalid — the repro below must report one diagnostic at line 3 (plus, at most, one for the orphan `END FUNC`)
Found by: bug hunt 2026-11-11 (b4)

The top-level loop in `src/ast/parser.rs:parse_file` handles a line it cannot classify by
reporting `MFB_PARSE_UNEXPECTED_STATEMENT` ("Expected an IMPORT, LET, MUT, FUNC, TYPE, UNION,
ENUM, RESOURCE, or LINK declaration at the top level.") and `synchronize()`-ing to the end
of *that line only*. When the bad line was a function header, every body line that follows
is also not a declaration — `RETURN m`, `io::print(…)`, `IF …`, and the function's own
`END FUNC` — so each one gets the identical diagnostic. Body lines that happen to look like
declarations (`LET m = n + 1`) are silently accepted as top-level bindings. The same
happens for `FUNC FUNC name` (`MFB_PARSE_INVALID_IDENTIFIER` "Function name must be an
identifier." then the per-line cascade) and for any typo in `TYPE`/`UNION`/`ENUM`/`TESTING`.

In the mutation harness (`/tmp/bughunt/parse`), 16 `kw-misspell` and 16 `kw-dup` mutants on
header lines produced this exact shape, with up to 34 diagnostics for one typo
(`bug1111-sort-narrow-lanes-rt__kw-misspell__L10`: 11 errors for an 11-line function).

**Correct behavior:** one diagnostic at the bad header (ideally "`FNUC` is not a declaration;
did you mean FUNC?"), then recovery skips to the next line that begins a top-level
declaration *or* past the matching `END FUNC`, so the body is not reported line by line. An
`END FUNC` with no open function should say so ("END FUNC closes no open FUNC") rather than
the generic top-level message.

References:

- `mfb spec diagnostics` — one error per mistake.
- `bugs/bug-1587-…`, `bugs/bug-1886-…` — the same per-line top-level cascade reached from
  inside a function (an `END <kind>` ending the FUNC early); different trigger.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q`, macOS aarch64):

```
IMPORT io

FNUC helper(n AS Integer) AS Integer
  LET m = n + 1
  RETURN m
END FUNC

FUNC main() AS Nothing
  io::print(toString(helper(1)))
END FUNC
```

- Observed (3 diagnostics; line 4 silently accepted as a top-level `LET`):
  ```
  src/main.mfb:3 error[1-102-0004 MFB_PARSE_UNEXPECTED_STATEMENT]: Expected an IMPORT, LET, MUT, FUNC, TYPE, UNION, ENUM, RESOURCE, or LINK declaration at the top level.
  src/main.mfb:5 error[1-102-0004 MFB_PARSE_UNEXPECTED_STATEMENT]: Expected an IMPORT, LET, MUT, FUNC, … at the top level.
  src/main.mfb:6 error[1-102-0004 MFB_PARSE_UNEXPECTED_STATEMENT]: Expected an IMPORT, LET, MUT, FUNC, … at the top level.
  ```
- Expected: the line-3 diagnostic only.
- With `FUNC FUNC helper(…)`: `MFB_PARSE_INVALID_IDENTIFIER` at line 3, then the same
  line-5 and line-6 cascade.

Contrast (works): a single stray top-level line (`x = 1` between declarations) reports once.

## Root Cause

`src/ast/parser.rs:parse_file` — the fallback arm reports and `synchronize()`s one line; it
has no notion of "skip to the next declaration keyword / past the orphaned `END FUNC`". The
`END FUNC` line itself is not special-cased, so it is reported as a generic unexpected
statement.

## Goal

- The repro reports exactly one diagnostic (two if the orphan `END FUNC` is reported
  separately with a specific message).

### Non-goals (must NOT change)

- Correct top-level `LET`/`MUT` declarations between functions keep parsing.
- No golden re-baseline before the fix.

## Blast Radius

- `src/ast/parser.rs:parse_file` fallback arm — fixed here.
- `src/ast/items.rs:parse_function` header failures (`FUNC FUNC`, `FUNC 1x`) — same cascade
  via the same fallback; fixed by the same recovery.

## Fix Design

After the fallback report, skip lines until one starts with a top-level keyword
(IMPORT/LET/MUT/FUNC/ISOLATED/TYPE/UNION/ENUM/RESOURCE/LINK/TESTING/EXPORT/PUBLIC/PRIVATE/DOC)
or until an `END FUNC`/`END TYPE`/… line is consumed. Optionally, when the bad token is an
identifier within edit distance 1 of a declaration keyword, add a "did you mean" hint.

## Phases

### Phase 1 — failing test
- [ ] Golden `tests/syntax/errors/top-level-header-typo-no-cascade-invalid`.
### Phase 2 — the fix
- [ ] Declaration-aware recovery in `parse_file`.
### Phase 3 — validation
- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

## Validation Plan

- Regression test: the golden; harness `kw-misspell`/`kw-dup` on header lines → ≤2 diagnostics.
- Doc sync: none expected.

## Open Decisions

- Report the orphan `END FUNC` or swallow it silently as part of the broken unit — recommend
  swallow (one error per mistake).
