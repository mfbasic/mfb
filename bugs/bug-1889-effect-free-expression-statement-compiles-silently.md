# bug-1889: an expression statement with no possible effect — a bare identifier (`ENDIF`, `NXET`), a literal, a comparison (`5 = i`, `i < 5000`), an arithmetic expression (`i + 1`) — compiles with no diagnostic, so a dropped `RETURN`/`WHILE` keyword or a misspelled `END IF`/`NEXT` is never reported at its line

> **Cause (coordinator, phase 40).** No pass asks whether a non-call expression statement can have an effect (`exprStmt = expr`); the parser accepts it and no later check rejects it. Fix: one new check (proposed `TYPE_EXPRESSION_STATEMENT_NO_EFFECT`) at the statement-typing site rejecting any expression statement that is not a call (or trapped call); call statements stay accepted. Independent of 1681/1884–1886 beyond being a statement-level rule — check that existing fixtures/examples/packages do not already contain effect-free statements before choosing the site.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (an invalid program is accepted; the root mistake goes unreported)

Status: Open
Regression Test: (proposed) tests/syntax/errors/effect-free-expression-statement-invalid — every statement in the repro below must get a located diagnostic; tests/syntax/errors/effect-free-expression-statement-valid pins that call statements (`collections::append(xs, 1)`, `f()`) stay accepted
Found by: bug hunt 2026-11-11 (b4)

The grammar admits `exprStmt = expr` so that a call can be made for its effect
(`io::print(…)`, or a `collections::append` whose result is deliberately discarded, §12). But
no later pass asks whether a non-call expression statement can do anything at all. The
following all build and run silently inside a `FUNC`: `5`, `i`, `i < 3`, `i + 1`, `"xy"`,
`TRUE`, `NOT i = 1`, `5 = i`, `i + 1 = 5`, `toString(i) = "3"`. The spec already recognises
the hazard for one spelling: `value.field = expr` is refused with
`MFB_PARSE_RECORD_FIELD_ASSIGNMENT` because it "would otherwise parse as an equality
comparison whose Boolean result is discarded, silently losing the write" (`mfb spec language
types` §4.4). The same loss happens for every discarded comparison and every discarded pure
expression, and the parser-recovery consequences are the costly part:

- A misspelled block terminator (`ENDIF`, `NXET`, `Loop_`) is a bare identifier → accepted
  as a statement; the block is then unterminated and the file cascades per bug-1681 while **no
  diagnostic ever names the misspelled line** (mutant
  `chunks-string-native-rt__kw-misspell__L20`: first error 4 lines later; the probe `ENDIF`
  below).
- `WHILE i < 5000` with `WHILE` dropped → `i < 5000` accepted; `END WHILE` then ends the FUNC
  (bug-1886) — again no diagnostic at the mutated line (`bug147_set_error_path_leak__kw-delete__L26`).
- `RETURN fallback` / `RETURN i + 1` with `RETURN` dropped → `fallback` / `i + 1` accepted;
  the function compiles and reaches its later `RETURN` or `TYPE_FUNC_MISSING_RETURN` far away
  (`user-generic-collection-rt__kw-delete__L27`, `overflow-elision-soundness__kw-delete__L36`).

In the harness (`/tmp/bughunt/parse`), 6 keyword-deletion mutants and 36 line-duplication
mutants were **ACCEPTED** (built and ran) for this reason.

**Correct behavior:** an expression statement whose expression is not a call (and not a
trapped expression) is rejected with a located diagnostic — proposed
`TYPE_EXPRESSION_STATEMENT_NO_EFFECT` "This expression has no effect; its value is
discarded." — at the statement's line. A bare identifier that is one edit from a block
terminator (`ENDIF`, `NXET`, `WEND`) may additionally carry a hint. Call statements, including
pure built-ins whose result is deliberately discarded, stay accepted (§12 contract).

References:

- `mfb spec language grammar` — `exprStmt = expr`.
- `mfb spec language types` §4.4 (`MFB_PARSE_RECORD_FIELD_ASSIGNMENT` rationale: a discarded
  comparison silently loses the write) — the rule this bug generalises.
- `mfb spec language collections` §12 — a discarded `collections::append` result is legal;
  the fix must keep that.
- `bugs/bug-1681-…`, `bugs/bug-1886-…` — the cascades this silence feeds.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q`, macOS aarch64):

```
IMPORT io

FUNC main() AS Nothing
  MUT i AS Integer = 1
  5
  i
  i < 3
  i + 1
  "xy"
  5 = i
  toString(i) = "3"
  io::print("done")
END FUNC
```

- Observed: `Wrote executable …`; running prints `done`, exit 0. Zero diagnostics.
- Expected: one located diagnostic per line 5–11.

Consequence repro — a misspelled `END IF`:

```
IMPORT io

FUNC main() AS Nothing
  LET i = 1
  IF i = 1 THEN
    io::print("one")
  ENDIF
  io::print("after")
END FUNC
```

- Observed: `src/main.mfb:9` `MFB_PARSE_EXPECTED_EXPRESSION` + `MFB_PARSE_UNEXPECTED_STATEMENT`
  (at `END FUNC`), `src/main.mfb:10` "IF block must end with END IF.", `src/main.mfb:3`
  `MFB_PARSE_UNTERMINATED_BLOCK`. Line 7 is never mentioned.
- Expected: one diagnostic at line 7.

Contrast (works): `p.x = 1` → `MFB_PARSE_RECORD_FIELD_ASSIGNMENT` at the line;
`i = i + 1 = 5` → `TYPE_ASSIGNMENT_MISMATCH` (Boolean into Integer) at the line.

## Root Cause

`src/ast/stmt.rs:parse_statement` builds `Statement::Expression` for any expression; no
pass in the resolver / `src/ir/verify` inspects the expression's kind. The only guarded
spellings are `a.b = c` and `pkg::Name = v` (parser special cases, bug-468 / bug-551).

## Goal

- Every line 5–11 of repro 1 is reported; the `ENDIF` repro reports at line 7; the
  `-valid` twin (call statements, discarded `collections::append`, a trapped bare call)
  still builds.

### Non-goals (must NOT change)

- Call expression statements of any kind, including infallible / pure built-ins and user
  functions, and the inline-`TRAP` bare-statement form (`f() TRAP(e) … END TRAP`).
- The grammar rule itself (`exprStmt = expr`) — the check is semantic.

## Blast Radius

- `src/ir/verify` statement walk (where `Statement::Expression` is typed) — new check.
- `src/ast/stmt.rs:parse_statement` — optional parser-level hint for near-keyword identifiers.
- Fixtures under `tests/` that use a bare non-call expression statement intentionally —
  audit with `mfb fmt`/grep before landing; none are expected.

## Fix Design

In the verifier's statement pass: if `Statement::Expression`'s expression is not a `Call`
(or a `Trapped` wrapping a call), emit `TYPE_EXPRESSION_STATEMENT_NO_EFFECT` at the
statement line. For `Expression::Identifier` whose name is within edit distance 1 of
`ENDIF`/`NEXT`/`WEND`/`LOOP`/`END`, append a hint. Register the new rule in
`src/rules/table` and the diagnostics spec.

## Phases

### Phase 1 — failing tests
- [ ] `tests/syntax/errors/effect-free-expression-statement-invalid` (both repros) and the `-valid` twin.
### Phase 2 — the fix
- [ ] Verifier check + rule registration.
### Phase 3 — validation
- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`; confirm no valid fixture regresses.

## Validation Plan

- Regression tests: the two goldens; rerun the harness's `kw-delete` mutants — zero ACCEPTED.
- Doc sync: `mfb spec diagnostics rule-codes` (new rule), `mfb spec language grammar`
  footnote on `exprStmt`.

## Open Decisions

- Error vs. warning: recommend error (the §4.4 precedent is an error).
- Whether a discarded pure built-in call (`len(xs)`) should also be flagged — recommend no
  for now (§12 explicitly allows discarded helper results).

## Blocked: existing programs use effect-free expression statements (bug-staging-59, agent A)

Not fixed. The pre-fix survey the Cause note asks for found existing programs that the proposed
rule would reject, so per the round's rules the fix stopped and nothing was edited. Measured with a
throwaway build whose shape pass (`src/ir/shape/statements.rs`, the `HirStatement::Expression`
arm: report unless the expression is a `Call`, or a `Trapped` wrapping one) emitted
`TYPE_EXPRESSION_STATEMENT_NO_EFFECT`, run as `mfb build -ir -q` over every `project.json` under
`tests/`, `examples/`, `packages/` and `repository/` (1997 projects): 5 hits, all deliberate.

| fixture | statement | what it relies on |
| --- | --- | --- |
| `tests/rt-error/arithmetic/arithmetic-add-sub-invalid-rt` | `x - y` (Byte underflow) | the discarded arithmetic TRAPS at runtime |
| `tests/rt-error/arithmetic/arithmetic-fixed-invalid-rt` | `value / zero` (Fixed) | divide-by-zero trap |
| `tests/rt-error/arithmetic/arithmetic-float-mod-invalid-rt` | `value MOD zero` (Float) | modulo-by-zero trap |
| `tests/syntax/arithmetic/arithmetic-fixed-invalid` | `value + text` | pins the operand-type mismatch diagnostic |
| `tests/rt-behavior/trap/inline-trap-call-free-operator-chain-rt` | `i / z + 3 TRAP(e) … END TRAP` | "the bare-statement form" of a trapped call-free operator chain |

So "an expression statement that is not a call has no effect" is false for the language as built:
an arithmetic expression statement can trap, and an inline `TRAP` on a call-free expression is a
tested, documented form. The rule needs a ruling before it is coded: reject only expressions that
cannot trap (identifiers, literals, comparisons of non-trapping operands) and keep arithmetic and
trapped expressions, or reject everything and change those five fixtures. Either way the
`ENDIF` repro of this doc is served by the parser fix (bug-1681 now reports the unclosed `IF` at
its header, line 5, not the misspelled line 7; naming line 7 still needs this rule or a
parser-level hint) and the site is `src/ir/shape/statements.rs` (lowering drops the expression, so
the IR has no evidence: `ir::verify` cannot hold it). The next free rule code is `2-203-0157`.
