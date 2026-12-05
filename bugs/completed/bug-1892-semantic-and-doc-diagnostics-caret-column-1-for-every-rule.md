> **Cause (coordinator, phase 50).** The report boundary drops the column: `rules::PendingDiagnostic` has only a line and `render_pending` passes `(1, 1)`; `resolver::Resolver::report`, `Parser::report_at` (DOC) and `manifest/entry.rs` hard-code the same, and `ir/verify` `TypeEnv::emit` records only `current_line`. Rule: `mfb spec diagnostics rule-codes`, Located diagnostics (start/end columns). Fix: the emit APIs take the judged node's span (no narrower span => the statement's first non-blank column), carried from HIR/IR, never a per-rule table of columns.

# bug-1892: every semantic, resolver and DOC diagnostic carets column 1 (145 rules), pointing into the indentation instead of the offending token

Last updated: 2026-11-11
Effort: large (3h–1d)
Severity: MED
Class: Other (diagnostic location)

Status: Fixed (see "Resolution"; 700 existing goldens await regeneration)
Regression Test: tests/syntax/diagnostics/{semantic,resolver,doc,entry,overload}-caret-column-invalid, and the caret unit tests in src/rules/position.rs
Found by: bug hunt 2026-11-11 (g7)

## Resolution

Re-measured: main's compiler puts all 17 diagnostics of the five new fixtures in column 1.

- `rules::show_node_diagnostic` takes a line and the judged node's column; column 0, or a column
  inside the indentation, is the line's first non-blank column, and the underline covers the token
  that starts there (`src/rules/position.rs`). `PendingDiagnostic` and `ir::verify::Diagnostic`
  carry the column. No rule has its own column.
- Each reporting pass keeps the innermost positioned expression it is judging and names it when it
  starts on the reported line: the resolver, the monomorphizer, `ir::shape` (over the HIR) and
  `ir::verify` (over `IrSourceLoc`). The `DOC` rules, the entry-point rules and
  `TESTING_EXPECT_OUTSIDE_TCASE` pass their own position.
- Names, constructors and member accesses had no position at all, so the AST and HIR nodes now
  carry one (`SourcePos`; not serialized into `.ast`, `.ir` or `.mfp`).
- A tab before a caret is now padded with a tab (any caret; no existing golden moved for it, per
  the measurement below, where every old row was exactly `     | ^`).

Where the position is coarser than the token (no position to carry, so the enclosing expression or
the statement is named):

- literals, lambdas, collection literals and `WITH` updates;
- in `ir::verify`, member accesses, constructors and local reads (the IR holds no location for
  them), e.g. `TYPE_UNKNOWN_FIELD` in `toString(point.zz)` carets `toString`, and
  `TYPE_CONSTRUCTOR_ARITY_MISMATCH` in `LET p = P[1, 2]` carets `LET`;
- type names (`SYMBOL_UNKNOWN_TYPE` in an `AS` clause carets the statement), inline `TRAP`
  bindings, and a built-in body's report relocated to the call that instantiated it.

### Existing goldens that move (not regenerated here)

700 goldens: 697 `build.log` (674 under `tests/syntax`, 22 under `tests/rt-behavior`, 1 under
`tests/byte-identity`), 1 `.audit` and 2 `.testrun`. All of them differ **only in caret rows**:
3425 rows changed, every one of them previously `     | ^`; 3278 now start past column 1 and 147
stay in column 1 (a statement or declaration at the left margin, now underlining its first token).
No rule code, message, header, detail, order or line count moved, and no `.ast`/`.ir` golden moved.
The measurement covered 805 fixtures (every one with a golden holding a diagnostic or a caret
row); 3 more `build.log`s that moved (16 caret rows) belong to the fixtures bug-1882/1823 added
immediately before this fix, and are updated with it.

Measured with this commit's `target/release/mfb`:

```sh
grep -rlE '(error|warn|info)\[[0-9]-[0-9]{3}-[0-9]{4}|^     \| +\^|^     \| \^' tests \
  | grep '/golden/' | sed 's#/golden/.*##' | xargs -n1 basename | sort -u > names.txt
bash -c 'n=(); while read -r x; do n+=("$x"); done < names.txt
  bash scripts/test-accept.sh target/release/mfb /tmp/accept "${n[@]}"' > accept.log 2>&1
grep -v 'empty-literal-ambiguous\|utf8-decode-empty-literal' accept.log > preexisting.log
python3 caret_only.py "$PWD" /tmp/accept preexisting.log
```

```
acceptance tests failed: 703 mismatch(es) (805 test(s) ran)
mismatching goldens: 700
moved only in caret rows: 700
caret rows changed: 3425
  previous row: {'column 1, one caret': 3425}
  new row: {'indented': 3278, 'column 1': 147}
differing in anything else: 0
```

`caret_only.py` replaces every caret row in the golden and in the new output by one placeholder
and requires the two files to be identical:

```python
import collections, re, sys
repo, actual, log = sys.argv[1:4]
caret = re.compile(r"^     \| [ \t]*\^+$")
mismatches = [l.split("mismatch: ", 1)[1].strip() for l in open(log) if l.startswith("mismatch: ")]
bad, rows, old, new, files = [], 0, collections.Counter(), collections.Counter(), 0
for name in mismatches:
    fixture, leaf = name.rsplit("/", 1)
    golden = open(f"{repo}/tests/{fixture}/golden/{leaf}", errors="surrogateescape").read().split("\n")
    got = open(f"{actual}/{fixture}/{leaf}", errors="surrogateescape").read().split("\n")
    mask = lambda lines: ["<caret>" if caret.match(l) else l for l in lines]
    if mask(golden) != mask(got):
        bad.append(name)
        continue
    files += 1
    for before, after in zip(golden, got):
        if before != after:
            rows += 1
            old["column 1, one caret" if before == "     | ^" else "other"] += 1
            new["column 1" if after.startswith("     | ^") else "indented"] += 1
print(f"mismatching goldens: {len(mismatches)}")
print(f"moved only in caret rows: {files}")
print(f"caret rows changed: {rows}")
print(f"  previous row: {dict(old)}")
print(f"  new row: {dict(new)}")
print(f"differing in anything else: {len(bad)}", *bad, sep="\n  ")
sys.exit(1 if bad else 0)
```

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
