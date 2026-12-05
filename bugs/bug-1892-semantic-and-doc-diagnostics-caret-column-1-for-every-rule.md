> **Cause (coordinator, phase 50).** The report boundary drops the column: `rules::PendingDiagnostic` has only a line and `render_pending` passes `(1, 1)`; `resolver::Resolver::report`, `Parser::report_at` (DOC) and `manifest/entry.rs` hard-code the same, and `ir/verify` `TypeEnv::emit` records only `current_line`. Rule: `mfb spec diagnostics rule-codes`, Located diagnostics (start/end columns). Fix: the emit APIs take the judged node's span (no narrower span => the statement's first non-blank column), carried from HIR/IR, never a per-rule table of columns.

# bug-1892: every semantic, resolver and DOC diagnostic carets column 1 (145 rules), pointing into the indentation instead of the offending token

Last updated: 2026-11-11
Effort: large (3h–1d)
Severity: MED
Class: Other (diagnostic location)

Status: Open
Regression Test: (proposed) tests/syntax/diagnostics/semantic-caret-column-invalid — one indented line per pass (resolver, shape, verify, DOC) whose golden pins the caret under the offending token
Found by: bug hunt 2026-11-11 (g7)

A located diagnostic is rendered with a caret row under the echoed source line. For the
lexer, the parser and most project.json rules the caret is under the offending token. For
every diagnostic that comes from the resolver, from `ir::shape`/`ir::verify` (the
type/ownership/resource checks), from the DOC block checks, and from `project.json`
entry checks, the caret is a single `^` in **column 1**, whatever the line holds. On any
indented line, which is nearly every statement, the caret points into the leading
whitespace. When a line has several possible culprits (`LET x AS Integer = f(f("s")) + 1`)
the reader cannot tell which one is meant.

Measured over the whole rule registry: I re-ran one golden fixture per rule (172 rules)
with the HEAD compiler and ran about 120 probe programs of my own. **145 rules always caret
column 1** in every instance seen. 64 rules carry a real column (lexer, parser, project.json
fields, `CONTINUE_UNKNOWN`/`EXIT_UNKNOWN`, `OS_CONFIG_TYPE_MISMATCH`). The full list is in
`/tmp/bughunt/rules/col1_rules.txt` and the per-rule table is
`/tmp/bughunt/rules/rule_status.tsv`, column `caret`. Affected families: every `TYPE_*`
rule (except the two above), every `SYMBOL_*`, `DOC_*` (1-103 and 2-205), `NATIVE_*`
semantics, `TESTING_EXPECT_*`, `EXIT_NO_MATCHING_LOOP`, `CONTINUE_NO_MATCHING_LOOP`,
`UNREACHABLE_AFTER_EXIT`, `UNKNOWN_FOR_IDENTIFIER`, `CRYPTO_SHA1_INSECURE`,
`EXPORT_IN_EXECUTABLE`, `IMPORT_PACKAGE_*`, `PROJECT_ENTRY_INVALID`, `MONEY_*`, `RESOURCE_CLOSE_*`.

**The single correct behavior a fix produces:** a located diagnostic's caret starts at the
column of the token or expression the rule is about (the call, the operand, the
identifier, the DOC keyword) and spans it. A rule that genuinely has no narrower span
names the statement's first non-blank column, never column 1 of an indented line.

Contract: `mfb spec diagnostics rule-codes`, "Located diagnostics" says a located
diagnostic carries "a line, and 1-based start/end columns". Its "Caret underline" section
says the underline runs from start to end. The same page also documents the
current shortcut, "render_pending supplies columns (1, 1), producing a single caret when
source context is available". So the spec records the limitation for the pending
(shape/verify) stream only. It says nothing about the resolver or the DOC checks, which take
the same shortcut. I believe the code is wrong and that sentence describes a stopgap. The
lexer/parser path shows the intended rendering, and the HIR already carries the columns
(below).

References:

- `src/docs/spec/diagnostics/01_rule-codes.md` — "Located diagnostics", "Caret underline",
  the `render_pending` sentence.
- bug-1541 (open): the same column-1 loss in a *runtime* `ErrorLoc` (`MapLiteral`). It is a
  different path.
- bug-1641 (open): `TESTING_EXPECT_OUTSIDE_TCASE` has no source window at all. It is a
  different defect.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Project from
`mfb init`, `src/main.mfb`:

```
FUNC f(a AS Integer) AS Integer
  RETURN a
END FUNC
FUNC main() AS Integer
  LET x AS Integer = f(f("s")) + 1
  RETURN x
END FUNC
```

`mfb build -q .`

- Observed:
  ```
     3 | END FUNC
     4 | FUNC main() AS Integer
     5 |   LET x AS Integer = f(f("s")) + 1
       | ^
  ./src/main.mfb:5 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
                 Call to `f` has argument type(s) (String), expected Integer.
  ```
- Expected: the caret under the inner call `f("s")` (column 24) or its argument `"s"`
  (column 26), not column 1 (the line's first two columns are blanks).

More measured cases. Each one prints `     | ^` in column 1:

| program line | rule |
| --- | --- |
| `  LET x AS Integer = nope + 1` | `SYMBOL_UNKNOWN_IDENTIFIER` |
| `  RETURN "s"` | `TYPE_RETURN_MISMATCH` |
| `  LET p = P[1, 2]` | `TYPE_CONSTRUCTOR_ARITY_MISMATCH` |
| `  PROP zz no` (in a `DOC TYPE P` block) | `DOC_PROP_UNKNOWN` |
| `    CONTINUE FOR` at depth 2 (golden `continue-loop-invalid`) | `CONTINUE_NO_MATCHING_LOOP` |

Contrast, same render function with real columns: `  LET x AS Integer = 1 ~ 2` gives
`MFB_LEX_UNEXPECTED_CHARACTER` with the caret under `~` (column 24). `  CONTINUE BOGUS` gives
`CONTINUE_UNKNOWN` at column 14. An indented `p.a = 2` gives `MFB_PARSE_RECORD_FIELD_ASSIGNMENT`
at column 7.

Script: `/tmp/bughunt/rules/tools/fix.sh` (one fixture per rule) and
`/tmp/bughunt/rules/tools/r <case>` (probe cases under `/tmp/bughunt/rules/cases/`). The
caret census over the HEAD outputs is the inline python in this hunt's work dir. It produced
`col1_rules.txt`.

## Root Cause

Every non-lexer/parser emit path hard-codes `(1, 1)`, or has no column to pass:

- `src/resolver/mod.rs:Resolver::report` calls
  `rules::show_diagnostic(rule, detail, …, line, 1, 1)`. This covers `SYMBOL_*`, `IMPORT_*`,
  `DOC_*` semantics and `RESOURCE_CLOSE_*`.
- `src/rules/mod.rs:PendingDiagnostic` has no column field, and
  `src/rules/mod.rs:render_pending` calls `show_diagnostic(…, d.line, 1, 1)`. This covers
  the whole `ir::shape` + `ir::verify` stream (`TYPE_*`, `NATIVE_*`, `TESTING_EXPECT_*`, …),
  which `src/cli/build/front_end.rs` hands to `render_pending`.
- `src/ir/verify/env.rs:TypeEnv::emit` records only a line (`current_line`) per diagnostic.
- `src/ast/parser.rs:Parser::report_at` (the DOC structure rules in `src/ast/doc_items.rs`)
  passes `(1, 1)`.
- `src/manifest/entry.rs` (the `PROJECT_ENTRY_INVALID` sites) passes `1, 1`.

The columns exist upstream. `src/hir/nodes.rs:HirExpression::{Binary,Unary,Call}` carry
`line` and `column`, `src/ir/types.rs:IrSourceLoc` has `column`, and the parser's tokens carry
`start`/`end`. They are dropped at the report boundary.

## Goal

- Each pass's diagnostic records the start/end column of the node it judges, and
  `render_pending`/`Resolver::report`/`report_at` pass them through. The proposed
  regression fixture pins a non-column-1 caret for at least one rule of each pass.

### Non-goals (must NOT change)

- Rule codes, names, messages, the header layout (`path:LINE severity[CODE NAME]`), the
  stream order of pending diagnostics.
- Lexer/parser/project.json carets, which are already right.
- Do not "fix" this by dropping the caret row for column-less diagnostics. The caret is
  supposed to point at the token.

## Blast Radius

- Every syntax golden that pins a `     | ^` under a semantic diagnostic will change. These
  are the expected targets: 682 files under `tests/` hold a column-1 caret row
  (`grep -rl -E '^     \| \^$' tests | wc -l`). Not every one of those is a semantic
  rule; a column-1 lexer/parser token also renders that way.
- `src/docs/spec/diagnostics/01_rule-codes.md` — the `render_pending supplies columns (1, 1)`
  sentence is updated with the fix.
- bug-1541 (runtime `ErrorLoc` column) — same symptom, separate path, not fixed by this.
