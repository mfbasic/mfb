# bug-1681: a nested block missing its `END` (IF/WHILE/FOR/function-level TRAP) is reported as "expected an expression" at the enclosing `END FUNC`, swallows every later function, and never names the open block's line

> **Cause (coordinator, phase 40).** An unclosed nested block never sees `END FUNC` as its closer: the block loops (`parse_statement_block` / the function-body loop in `src/ast/items.rs:parse_function`) feed `END FUNC` to the statement parser. Fix: a block loop that meets an `END` of an enclosing kind reports one 'missing END <kind>' at the open block's header and returns without consuming it. Same END-pairing contract as 1886 (an `END <kind>` pairs with the innermost open block of that kind) — do 1681 and 1886 as one design.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Diagnostics (misplaced primary error + cascade)

Status: Fixed (bug-staging-59, agent A)
Regression Test: tests/syntax/parser/unclosed-nested-block-invalid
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

## Fix (bug-staging-59, agent A)

One END-pairing contract for bug-1681, bug-1886 and bug-1587 (designed once; this commit holds
the code, the bug-1886 and bug-1587 commits that follow add their fixtures and doc moves):
**an `END <kind>` / `NEXT` / `LOOP` pairs with the innermost open block of that kind.**

- New `src/ast/block_pairing.rs`. The parser keeps `open_blocks` (outermost first, each with
  its header token). Every block parser opens its block after its header (`open_block`) and
  closes it after its body (`close_block`): when the cursor is on the block's own closer the
  caller consumes it; otherwise the block is missing its END and `MFB_PARSE_UNTERMINATED_BLOCK`
  is reported ONCE at the block's header (the existing "IF block must end with END IF." detail,
  now located at the `IF` line instead of at end-of-file), the closer is left unconsumed and
  the statement is returned, so the enclosing block pairs with it.
- Block body loops (`parse_statement_block`, the `MATCH` case loop, function-level and inline
  `TRAP` handlers, `TCASE` bodies) stop at the closer of ANY open block (`at_open_closer`), or at
  a top-level function/type declaration start (a function missing its `END FUNC` is reported
  once at its header, `Function block is missing its END FUNC before the next declaration.`).
  `END FUNC` met inside an unclosed `IF`/`WHILE`/`FOR`/`DO`/`MATCH`/`TRAP` therefore reports that
  block at its header and then closes the function, so the functions after it parse normally.
- A closer matching no open block (`END IF`, `NEXT`, `LOOP`, `END <word>`) closes nothing:
  `reject_stray_closer` reports it once ("`END IF` closes no open block.") and the statement
  fails, so its line is skipped; `parse_function` no longer takes any `END` for its own
  (bug-1886 defect 2). A bare `END` that is the last thing in the function body (only EOF or a
  declaration follows) is the function's own END without its `FUNC`: reported once, closes the
  function; any other bare `END` is reported once and skipped.
- `recover_failed_statement` (every block loop) resumes at the start of the next line without
  discarding a line when the failed statement already consumed its terminator (a block parsed
  through its END), and `synchronize_statement` skips a trailing `TRAP`/`TRAP(e)` header's
  handler block with the failed statement (bug-1587).
- bug-1886 defect 1 (failed headers spill their body): `IF`, `ELSEIF`, `MATCH`/`CASE`, `FOR`,
  `FOR EACH`, `WHILE`, `DO` always parse their body and END after a failed header
  (`src/ast/block_stmts.rs`, moved out of `stmt.rs`, which was at the file-size ceiling).

Measured: `tests/syntax/parser/unclosed-nested-block-invalid` (the bug's repro plus `WHILE`, `FOR`,
`FOR EACH`, `DO`, `MATCH`, an `IF` inside a `WHILE`, two nested unclosed blocks, and a
function-level `TRAP`) reports one `MFB_PARSE_UNTERMINATED_BLOCK` per open block, each at its
header, and nothing in `other`/`main`; the unfixed compiler reported 12 diagnostics for the
repro alone. Mutation harness (1000 single-line mutants of control-flow/trap/match fixtures,
old vs new compiler, same inputs): 2452 -> 824 diagnostics, no mutant gained one, accept/reject
verdicts identical; 630 more mutants over all rt-behavior dirs: 1001 -> 570, none worse.

Not covered, left open: a `FUNC` written inside a function body as a lambda
(`LET f = FUNC(x AS Integer) AS Integer ... END FUNC`, the second bug-1587 repro) still leaves the
inner `END FUNC` to close the enclosing function (4 diagnostics instead of 9).

Existing goldens that move with the END-pairing code (cascade lines vanish, nothing gains a
diagnostic except the relocated missing-END report): `syntax/control-flow/while-wend-removed-invalid`
(`WEND` is now an expression statement; the `WHILE` at line 3 is reported once as unterminated
at its header: the line-6/7 "Expected an expression" / "unexpected statement" /
"WHILE block must end with END WHILE" and the line-1 `FUNC` report are gone),
`syntax/control-flow/control-flow-invalid` (the stray `END WHILE` after the rejected inline
`WHILE` now reads "END WHILE closes no open block." at the `END` (it was "END must name the block
kind it closes." at the `WHILE`), and the two top-level "unexpected statement" lines for
`RETURN 0` / `END FUNC` vanish), `syntax/trap/inline-bare-trap-illegal-position` (the inline-IF
`TRAP` header's handler is skipped with the statement: only the "Expected end of statement after
binding" at the `TRAP` remains; the "TRAP must appear at the bottom of the function" line was the
stray `TRAP` leftover being taken for a function-level one). Not regenerated.
