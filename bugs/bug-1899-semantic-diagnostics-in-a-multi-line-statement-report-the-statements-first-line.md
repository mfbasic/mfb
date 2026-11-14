# bug-1899: a semantic error inside a statement written across lines (an open bracket) is reported on the statement's first line, not the line of the offending argument, element or operand

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: LOW
Class: Other (diagnostic location)

Status: Open
Regression Test: (proposed) tests/syntax/diagnostics/multi-line-statement-error-line-invalid — the five probes below; golden pins each error on the offending element's line
Found by: bug hunt 2026-11-11 (g7)

Inside an open `(`, `[` or `{` a statement may continue over many lines
(`mfb spec language lexical-structure` §2.6). Lexer and parser errors in such a statement
are reported on the right line. Every resolver and type-check error is reported on the
**first** line of the statement instead, with the source window ending there. The offending
line is not shown at all. For a long call or literal the reader has to find the bad
argument themselves. The spec's own rendering example shows the opposite: a three-line
call `foo(` / `1, 2,` / `3)` with the arity error at `main.mfb:5`, the line of the extra
argument.

**The single correct behavior a fix produces:** a diagnostic about one argument, element or
operand is reported at that node's line (and column, see bug-1892), and the context window
ends there. A diagnostic about the whole call (arity) uses the line of the first surplus
argument, or the call's closing line, as the spec example shows.

References:

- `src/docs/spec/diagnostics/01_rule-codes.md`, "A full example": `LET x = foo(` / `1, 2,` /
  `3)` reported as `main.mfb:5 error[2-203-0022 TYPE_CALL_ARITY_MISMATCH]` with the caret on
  line 5.
- `src/docs/spec/language/02_lexical-structure.md` §2.6 (newlines inside open brackets).
- bug-1892 (open): the column half of the same location loss. It is filed separately because
  the line is taken from the *statement* even where the node's own line is available.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64, `mfb build -q .`:

```
FUNC f(a AS Integer, b AS Integer, c AS Integer) AS Integer
  RETURN a
END FUNC
FUNC main() AS Integer
  LET x AS Integer = f(
    1,
    "two",
    3)
  RETURN x
END FUNC
```

- Observed:
  ```
     3 | END FUNC
     4 | FUNC main() AS Integer
     5 |   LET x AS Integer = f(
       | ^
  ./src/main.mfb:5 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
                 Argument 2 for `f` has type String, expected Integer.
  ```
- Expected: `./src/main.mfb:7 …`, with the window ending on `    "two",`.

All measured; each one reports the statement's first line (probes
`/tmp/bughunt/rules/cases/ML__*.mfb`):

| offending element (its line) | rule | reported line |
| --- | --- | --- |
| `"two",` (7) in a 3-line call | `TYPE_CALL_ARGUMENT_MISMATCH` | 5 |
| surplus `3)` (8), `f` takes 2 | `TYPE_CALL_ARITY_MISMATCH` | 5 (spec example: the surplus line) |
| `nope)` (7), undeclared | `SYMBOL_UNKNOWN_IDENTIFIER` ("Identifier `nope` is not declared") | 5 |
| `"three"` (5) in a 5-line `List OF Integer` literal | `TYPE_LIST_ELEMENT_MISMATCH` | 2 |
| `TRUE)` (4) in `(1 +` / `2 +` / `TRUE)` | `TYPE_BINARY_OPERATOR_MISMATCH` | 2 |

Contrast: a lexer error in the same position (`~` on line 7) is reported at line 7.

## Root Cause

The semantic passes report a statement-level line. `src/ir/verify/env.rs:TypeEnv::emit` uses
`current_line`, set per statement/op (`env.current_line.set(...)` at the statement walk).
`src/ir/shape/**` passes the statement's `line` into every `self.emit(…, line)`. The resolver
(`src/resolver/resolution/body.rs`) reports with the line of the statement it is walking.
The nodes carry their own position: `src/hir/nodes.rs:HirExpression::{Binary,Unary,Call}`
have `line`/`column`, and `IrSourceLoc` has both. Literal elements and plain identifiers
(`HirExpression::Identifier`, list elements) may carry none. Adding a position there is
part of the fix (hypothesis, not traced for every variant).

## Goal

- Each probe row reports the "offending element" line; the arity row matches the spec example.

### Non-goals (must NOT change)

- Single-line statements' lines; diagnostic order; lexer/parser locations.

## Blast Radius

- Goldens with multi-line bracketed statements that pin a semantic error will move to the
  inner line. Fix it together with bug-1892, since both touch every `emit` site.
