# bug-1681: a nested block missing its `END` (IF/WHILE/FOR/function-level TRAP) is reported as "expected an expression" at the enclosing `END FUNC`, swallows every later function, and never names the open block's line

> **Cause (coordinator, phase 40).** An unclosed nested block never sees `END FUNC` as its closer: the block loops (`parse_statement_block` / the function-body loop in `src/ast/items.rs:parse_function`) feed `END FUNC` to the statement parser. Fix: a block loop that meets an `END` of an enclosing kind reports one 'missing END <kind>' at the open block's header and returns without consuming it. Same END-pairing contract as 1886 (an `END <kind>` pairs with the innermost open block of that kind) — do 1681 and 1886 as one design.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Diagnostics (misplaced primary error + cascade)

Status: Open
Regression Test: (proposed) tests/syntax/errors/unclosed-if-before-end-func-invalid — the repro below must report one error, located at line 4 (the `IF`), and must not report anything in `other` or `main`
Found by: bug hunt 2026-11-11 (J)

Forgetting `END IF` (or `END WHILE`, `NEXT`, or the `END TRAP` of a function-level
`TRAP`) is one of the most common typing mistakes. Today the parser keeps the open
block running past `END FUNC`: each `END FUNC` and each following `FUNC` header is
fed to the statement parser and reported as `MFB_PARSE_EXPECTED_EXPRESSION` +
`MFB_PARSE_UNEXPECTED_STATEMENT`, the open block finally fails at end of file with
"IF block must end with END IF." on the last line, and `MFB_PARSE_UNTERMINATED_BLOCK`
names the enclosing `FUNC` line. No diagnostic points at the `IF` that is missing its
`END IF`, and every function after the mistake is reported as broken.

**Correct behavior:** one diagnostic, located at the open block's header line (the
`IF` on line 4 below), saying the block is missing `END IF`; an `END FUNC` met
while a nested block is open closes the nested block (reported) and then the
function, so later functions parse normally.

References:

- `mfb spec diagnostics` — one error per mistake is the house standard (compare
  bug-937's cascade fix and the related, distinct bug-1587, where an inline `TRAP`
  handler's `END TRAP` ends the function early).
- Found while checking the `mfb man errors` function-level `TRAP` claims: a handler
  written without its `END TRAP` produces the same cascade.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q`, macOS aarch64):

```
IMPORT io

FUNC helper(n AS Integer) AS Integer
  IF n > 0 THEN
    RETURN n
  RETURN 0
END FUNC

FUNC other() AS Integer
  RETURN 2
END FUNC

FUNC main() AS Nothing
  io::print(toString(helper(1) + other()))
END FUNC
```

- Observed (12 errors, none on line 4):
  ```
  main.mfb:7  error[1-102-0001 MFB_PARSE_EXPECTED_EXPRESSION]: parser expected an expression
  main.mfb:7  error[1-102-0004 MFB_PARSE_UNEXPECTED_STATEMENT]: parser found an unexpected statement
  main.mfb:9  error[1-102-0001 MFB_PARSE_EXPECTED_EXPRESSION] ...
  main.mfb:9  error[1-102-0004 MFB_PARSE_UNEXPECTED_STATEMENT] ...
  main.mfb:11 ... (same pair)
  main.mfb:13 ... (same pair)
  main.mfb:15 ... (same pair)
  main.mfb:16 error[1-102-0005 MFB_PARSE_UNEXPECTED_TOKEN]: parser found an unexpected token
               IF block must end with END IF.
  main.mfb:3  error[1-102-0006 MFB_PARSE_UNTERMINATED_BLOCK]: parser reached end-of-file inside a block
               Function block reached end-of-file before its END statement.
  ```
- Expected: one error at line 4 (`IF` block missing `END IF`).

Same cascade, measured: an indented `IF ... THEN` with its body and no `END IF`
directly before `END FUNC` (4 errors in a one-function file), and a function-level
handler with no `END TRAP`:

```
FUNC f() AS Integer
  RETURN toInteger("x")
  TRAP(e)
    io::print("x")
    RETURN 1
END FUNC
```

reports `MFB_PARSE_EXPECTED_EXPRESSION` at the `END FUNC` line and at every later
`END FUNC`, then `MFB_PARSE_UNTERMINATED_BLOCK`.

## Root Cause

`src/ast/stmt.rs:parse_statement_block` loops "while not at end and not at one of
my terminators", handing everything else to `parse_statement`. A foreign block end
(`END FUNC` inside an `IF` body) is not one of the IF's terminators, so it is parsed
as a statement: `END` is not a statement keyword, giving
`MFB_PARSE_EXPECTED_EXPRESSION`, then `synchronize()` skips to the next line and the
loop continues into the following `FUNC`. Only `src/ast/stmt.rs:parse_if_statement`'s
`consume_end_block` at end of file finally reports the missing `END IF`, located at
the EOF token, and `src/ast/items.rs` (the function-body loop) reports
`MFB_PARSE_UNTERMINATED_BLOCK` at the `FUNC` token.

## Goal

- `parse_statement_block` stops at any `END <kind>` / `NEXT` / `LOOP` that closes an
  *enclosing* block (or a top-level declaration keyword), reports the inner block's
  missing end once at the inner header's line, and returns, so the enclosing block
  consumes its own end.

### Non-goals (must NOT change)

- Valid programs parse identically.
- `MFB_PARSE_BLOCK_TOO_DEEP` and bug-1587's inline-TRAP recovery are separate.

## Blast Radius

- `src/ast/stmt.rs:parse_statement_block` — every nested block (IF/ELSEIF/ELSE,
  FOR, FOR EACH, WHILE, DO, MATCH CASE bodies, TRAP handlers) funnels through it —
  fixed by this bug.
- `src/ast/items.rs` function-body loop — the `MFB_PARSE_UNTERMINATED_BLOCK` site; its
  location should stay at the FUNC only when the FUNC itself is the unclosed block.
