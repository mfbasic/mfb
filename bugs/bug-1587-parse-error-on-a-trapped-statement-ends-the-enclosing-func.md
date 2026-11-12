# bug-1587: a parse error in a statement that carries an inline `TRAP` leaves its `END TRAP` unmatched, which ends the enclosing `FUNC` — every later line is reported as an unexpected top-level statement

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Diagnostics (cascading errors after one real error)

Status: Open
Regression Test: (proposed) tests/syntax/errors/trapped-statement-parse-error-no-cascade-invalid — the repro below must report exactly the one `MFB_PARSE_RECORD_FIELD_ASSIGNMENT`
Found by: bug hunt 2026-11-11 (E)

When a statement with a postfix inline `TRAP(e) ... END TRAP` fails to parse, the
statement's recovery drops the rest of its line — including the `TRAP(e)` header —
but not the handler block. The handler's statements are then parsed as body
statements, and its `END TRAP` reaches the function-body loop, which takes any
`END` as the function's own end: `END must name the block kind it closes.`, then
`synchronize()` and the whole `FUNC` is abandoned. Every remaining line of the
function, and its `END FUNC`, is reported as `MFB_PARSE_UNEXPECTED_STATEMENT`
("Expected an IMPORT, LET, MUT, FUNC, ... declaration at the top level"). One
mistake yields one error per remaining line.

**Correct behavior:** one diagnostic for the one mistake (here the helpful
`MFB_PARSE_RECORD_FIELD_ASSIGNMENT`); the handler block is skipped with its
statement, or an `END <kind>` that does not close the function is reported once
and skipped without ending the function.

References:

- `mfb spec diagnostics` (diagnostic rendering; one error per mistake is the house standard — compare bug-937's cascade fix).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build`, macOS aarch64):

```
IMPORT io
FUNC main() AS Nothing
  MUT p = 1
  p.x = toInteger("1") TRAP(e)
    RECOVER 10
  END TRAP
  io::print("a")
  io::print("b")
END FUNC
```

- Observed (5 errors):
  ```
  ./src/main.mfb:4 error[1-102-0013 MFB_PARSE_RECORD_FIELD_ASSIGNMENT]: record field assignment is not supported
  ./src/main.mfb:6 error[1-102-0005 MFB_PARSE_UNEXPECTED_TOKEN]: parser found an unexpected token      (END must name the block kind it closes.)
  ./src/main.mfb:7 error[1-102-0004 MFB_PARSE_UNEXPECTED_STATEMENT]: parser found an unexpected statement
  ./src/main.mfb:8 error[1-102-0004 MFB_PARSE_UNEXPECTED_STATEMENT]: parser found an unexpected statement
  ./src/main.mfb:9 error[1-102-0004 MFB_PARSE_UNEXPECTED_STATEMENT]: parser found an unexpected statement
  ```
  (lines 7–9: "Expected an IMPORT, LET, MUT, FUNC, TYPE, UNION, ENUM, RESOURCE, or LINK declaration at the top level.")
- Expected: only the line-4 error.

A 26-line file (`p.x = mf(-1) TRAP(e)` on line 12 of a 16-line `main`) produced 13 errors. The
same mechanism fires for other statement-level errors followed by a nested block
whose `END` is then unmatched, e.g. writing the (non-existent) `LET f = FUNC(x AS Integer) AS Integer ... END FUNC`
lambda form inside a function: the 8-line program
`LET f = FUNC(x AS Integer) AS Integer / RETURN x * 2 / END FUNC / io::print("a") / io::print("b") / END FUNC`
in `main` gives 9 errors (counted with `grep -c 'error\['`).

Contrast: `LET x = 1 +` followed by an `IF ... END IF` block reports 2 errors and no top-level cascade.

## Root Cause

`src/ast/stmt.rs:parse_simple_statement` returns `None` after reporting
`MFB_PARSE_RECORD_FIELD_ASSIGNMENT` without consuming an attached inline `TRAP`
(`maybe_attach_postfix_trap` is never reached), so the handler body is left in the
token stream. The function-body loop in `src/ast/items.rs` (the `check_keyword(Keyword::End)`
arm) treats every `END` as `END FUNC`; on `END TRAP` it reports, calls
`synchronize()` and returns `None`, discarding the function and dropping the parser
back to top level.

## Goal

- The repro reports exactly one error; the function's later statements are still parsed (so their own errors, if any, are reported normally).

### Non-goals (must NOT change)

- The `MFB_PARSE_RECORD_FIELD_ASSIGNMENT` message and location.

## Validation Plan

- Regression test: the repro as a `tests/syntax` invalid fixture with its exact diagnostic list; a second fixture with the lambda-as-`FUNC` mistake.
