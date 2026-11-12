# bug-1984: the grammar's `patternList = pattern { "," pattern }` with `pattern = unionPattern | expr` admits `CASE Circle(c), Square(q)` and `CASE Circle(c), 5`, but the parser refuses any union pattern followed by a comma — spec drift

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (spec/grammar drift; the parser side is the intended contract)

Status: Open
Regression Test: tests/syntax/match/union-pattern-in-pattern-list-invalid (expects the located parse error; doubles as the grammar's pin once §19 is corrected)

Found by: bug hunt 2026-11-11 (f8)

`mfb spec language grammar` (§19) spells a CASE arm as

```
caseClause     = "CASE" ( "ELSE" | patternList ) [ "WHEN" expr ] block ;
patternList    = pattern { "," pattern } ;
pattern        = unionPattern | expr ;       (* expr covers enum members and literals *)
unionPattern   = (ident | qualifiedIdent) "(" ident ")" ;
```

so by the grammar a union pattern may appear anywhere in a comma-separated list: `CASE
Circle(x), Square(x)` and `CASE Circle(c), 5` are both derivable. The parser accepts a union
pattern only alone: either spelling is `MFB_PARSE_UNEXPECTED_TOKEN` "Expected end of statement
after CASE pattern." The parser is right — `mfb spec language pattern-matching` §9 says "each
non-ELSE union case must bind one local: CASE MemberType(binding)", and a two-member arm
would bind one name to two types (or two names, one of them unbound in the body) — so the
grammar production is the drifted side.

**The single correct behavior a fix produces:** §19 derives exactly what the parser accepts:
a union arm is one `unionPattern`, and a comma list is a list of `expr` patterns only, e.g.

```
caseClause     = "CASE" ( "ELSE" | unionPattern | exprPatternList ) [ "WHEN" expr ] block ;
exprPatternList = expr { "," expr } ;
```

References:

- `./mfb spec language grammar` §19 — `caseClause`/`patternList`/`pattern` (source
  `src/docs/spec/language/19_grammar.md`, the four lines quoted above).
- `./mfb spec language pattern-matching` §9 — "each non-ELSE union case must bind one local".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64; repo HEAD
at the time of writing 57f6705b0e). Preamble shared by both programs:

```
IMPORT io
TYPE Circle
  r AS Float
END TYPE
TYPE Square
  s AS Float
END TYPE
UNION Shape
  Circle
  Square
END UNION
```

Program 1 (`/tmp/bughunt/unions/multi1/src/main.mfb`):

```
FUNC f1(s AS Shape) AS String
  MATCH s
    CASE Circle(x), Square(x) : RETURN "either"
  END MATCH
END FUNC
FUNC main() AS Nothing
  io::print(f1(Circle[1.0]))
END FUNC
```

Program 2 (`multi2`): `CASE Circle(c), 5 : RETURN "mixed"` followed by `CASE Square(q) :
RETURN "sq"`.

- Observed (both): `error[1-102-0005 MFB_PARSE_UNEXPECTED_TOKEN]: parser found an unexpected
  token` / `Expected end of statement after CASE pattern.` at the arm, then the usual
  `MFB_PARSE_EXPECTED_EXPRESSION` / `MFB_PARSE_UNEXPECTED_STATEMENT` recovery pair; exit 1.
- Expected per the grammar as written: both parse. Expected per §9 and the intended contract:
  both are refused — so the grammar text must change, not the parser.

Contrast (same HEAD): `CASE Color.Red, Color.Green : RETURN "rg"` over an enum and `CASE "B",
"C"` over a String parse and run (`/tmp/bughunt/unions/ex1` prints `rgb`); a lone
`CASE Circle(c)` parses.

## Root Cause

Documentation only. `src/docs/spec/language/19_grammar.md` lines 217–220 generalize the
pattern list over both pattern kinds; the parser (`src/parser/…` statement parser for `CASE`,
which reads one union pattern and then requires the statement end — the "Expected end of
statement after CASE pattern" message) never did.

## Goal

- §19 derives `CASE Circle(c)`, `CASE 1, 2`, `CASE Color.Red, Color.Green`, `CASE ELSE`, each
  with an optional `WHEN`, and does not derive a union pattern in a comma list.

### Non-goals (must NOT change)

- The parser: do not start accepting multi-member union arms.
- §9's one-binding rule.

## Blast Radius

- `src/docs/spec/language/19_grammar.md:caseClause`/`patternList`/`pattern` — fixed by this bug.
- `./mfb spec language pattern-matching` §9 — unaffected (already states the rule).

## Fix Design

Rewrite the three productions as in the summary above; keep the `(* expr covers enum members
and literals *)` comment on the expr list. Rejected: changing the parser to accept a shared
binding name across members — it would need a union-of-members type for the binding, which §9
rules out.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the two programs as `tests/syntax/match/union-pattern-in-pattern-list-invalid`
      fixtures pinning the parse error.

Acceptance: fixtures pass today (they pin current behavior) and document the contract.
Commit: —

### Phase 2 — the fix

- [ ] Edit §19 as above; run the spec citation sweep.

Acceptance: `mfb spec language grammar` shows the corrected productions.
Commit: —

## Validation Plan

- Regression test(s): the fixtures above.
- Runtime proof: n/a (doc change).
- Doc sync: §19 only.
- Landing gate: spec render + citation sweep.

## Open Decisions

- None.

## Summary

Grammar text overstates what a CASE arm may hold; one production rewrite, no code.
