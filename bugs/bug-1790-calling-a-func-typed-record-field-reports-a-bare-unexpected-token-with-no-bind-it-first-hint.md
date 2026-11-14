# bug-1790: calling a FUNC-typed record field (`ops.f(10)`) is rejected with a bare "Expected end of statement" / "Expected `)` after call arguments" at the `(`; nothing says a field cannot be called or that `LET g = ops.f` is the spelling

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Footgun (diagnostic quality)

Status: Open
Regression Test: (proposed) tests/syntax/lambda/call-through-record-field-invalid — the three spellings below, golden pinning one located `MFB_PARSE_EXPECTED_EXPRESSION` per program whose message names the field and gives the `LET g = ops.f` / `g(10)` rewrite

Found by: bug hunt 2026-11-11 (e8)

`mfb man lambda` says: "Only a name can be called: to call a function held in a record
field or a list, bind it to a LET first (LET g = ops.f then g(10)); ops.f(10) and
collections::get(fs, 0)() are parse errors." The rejection itself is correct. The problem
is what it reports. For a call on a call result (`get(fs, 0)()`) the parser has a
dedicated message: "Only identifiers can be called by the current parser." For the far
more common record-field spelling it has none. `parse_member_access` builds the
`MemberAccess`, sees no `(` handling, and returns. The `(` is left behind as a stray token,
and the error depends on where the expression sits:

- `LET r = ops.f(10)` → "Expected end of statement after binding."
- `ops.g(10)` → "Expected end of statement after expression."
- `io::print(toString(ops.f(10)))` → "Expected `)` after call arguments." (the caret is on
  the field's `(`), followed by a cascade "Statement is not recognized by the current parser."

None of these says that the target is a record field, that a field cannot be called
directly, or how to rewrite it. A user who comes from any language with method or field
calls will hit this, and gets an error that suggests a missing parenthesis.

**The single correct behavior a fix produces:** when `(` directly follows a member access,
the parser reports one located `MFB_PARSE_EXPECTED_EXPRESSION` at that `(`, for example:
"`ops.f` is a record field; a function value must be bound to a name before it is called:
`LET g = ops.f` then `g(…)`." It then resynchronizes, so no cascade follows on that line.

References:

- `mfb man lambda` (Description: "Only a name can be called …").
- bugs/bug-1884-statement-end-error-reparses-the-rest-of-the-line.md covers the generic
  cascade after a failed statement terminator. That is the second diagnostic in the third
  case. This bug is only about the missing root message for a field call.

## Failing Reproduction

mfb at HEAD f9945411b3, `mfb build -q .`, macOS aarch64:

```
IMPORT io
IMPORT collections
TYPE Ops
  f AS FUNC(Integer) AS Integer
  g AS FUNC(Integer) AS Nothing
END TYPE
FUNC main() AS Nothing
  LET ops = Ops[LAMBDA(b AS Integer) -> b + 1, LAMBDA(b AS Integer) -> io::print("x")]
  LET r = ops.f(10)
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:9 error[1-102-0005 MFB_PARSE_UNEXPECTED_TOKEN]: parser found an unexpected token
                 Expected end of statement after binding.
  ```
  (caret on the `(` after `ops.f`). Replacing the line with `ops.g(10)` gives "Expected end
  of statement after expression.", and with `io::print(toString(ops.f(10)))` gives
  "Expected `)` after call arguments." plus "Statement is not recognized by the current parser."
- Expected: one diagnostic saying that a record field cannot be called directly, with the
  `LET g = ops.f` rewrite.

Contrast: `LET r = collections::get(fs, 0)()` already gets the dedicated "Only identifiers
can be called by the current parser." (followed by the bug-1884 cascade), and
`LET g = ops.f` then `g(10)` builds and runs.

## Root Cause

`src/ast/expr/mod.rs:parse_member_access` loops over `.member` and returns as soon as the
next token is not `.`. It never checks for a following `(`. The "Only identifiers can be
called" check is in `parse_call_or_constructor`, and that runs before the member loop, so a
`(` after a member access reaches whatever production comes next: the statement
terminator check or the enclosing argument list.

## Goal

- The three spellings above each produce one located diagnostic that names the field call
  and gives the bind-first rewrite. Nothing else follows on that line.

### Non-goals (must NOT change)

- Calling a field must stay a parse error. This bug does not add field calls to the
  grammar (`mfb spec language grammar`, `primary`/call rules).
- `LET g = ops.f` / `g(10)` keeps building.

## Blast Radius

- `src/ast/expr/mod.rs:parse_member_access`: fixed by this bug.
- `src/ast/expr/mod.rs:parse_call_or_constructor` ("Only identifiers can be called"): its
  message could gain the same rewrite hint. It is unaffected otherwise.
