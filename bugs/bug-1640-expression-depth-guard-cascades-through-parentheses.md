# bug-1640: the expression-depth guard reports once per unwound level — 261 diagnostics for a 300-deep parenthesised expression instead of one

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostic cascade; bug-501's one-diagnostic contract broken on the recursion path)

Status: Open
Regression Test: (proposed) `tests/cli/cli_parse_expression_tree_depth.rs` — a 300-deep `(((…1…)))`, a 300-deep `NOT NOT …`, and a 300-deep `- - - …` each yield exactly one located diagnostic; plus a golden `tests/syntax/parser/parser_paren_nesting_depth` pinning the single line

Found by: bug hunt 2026-11-11 (H)

`FileParser::enter_expr` (`src/ast/expr/mod.rs`) bounds the parser's recursion at
`MAX_EXPR_DEPTH = 256` and reports `MFB_PARSE_UNEXPECTED_TOKEN` / "Expression nesting is
too deep." when the cap is crossed. Unlike its two siblings — the statement-depth guard
(`src/ast/stmt.rs`, bug-183) and the type-depth guard (`src/ast/expr/type_names.rs`,
bug-191) — and unlike the tree-depth guard `note_expr_tree_depth` next to it (bug-501), it
does **not** latch `depth_exceeded` and `seek_to_end()` after reporting. Every enclosing
`parse_primary` grouped-expression frame then sees the cursor still inside the pathological
expression, fails its `)` consume, and reports again: one "Expected `)` after expression."
per unwound level. bug-501's design note promises the opposite: "latches `depth_exceeded` +
`seek_to_end` (the bug-183/191 recovery) so exactly one diagnostic renders."

The correct behavior a fix produces: a nesting-too-deep expression — whatever shape
(parentheses, `NOT`, unary minus, `^`) — reports exactly one located
`MFB_PARSE_UNEXPECTED_TOKEN` "Expression nesting is too deep." and nothing else for that
statement, exactly as the operator-chain form already does
(`tests/syntax/parser/parser_operator_chain_depth/golden/build.log`).

References:

- `bugs/completed/bug-501-frontend-operator-chain-stack-overflow.md` — Fix (A): "emits
  `MFB_PARSE_UNEXPECTED_TOKEN` / 'Expression nesting is too deep.' at the operator that
  crosses `MAX_EXPR_DEPTH`, then latches `depth_exceeded` + `seek_to_end` … so exactly one
  diagnostic renders."
- `bugs/completed/bug-183-stmt-block-recursion-stack-overflow.md`,
  `bugs/completed/bug-191-parse-type-name-recursion-overflow.md` — the sibling guards and
  their one-diagnostic recovery.
- `mfb spec diagnostics rule-codes` "Rendering cap" — the 100-diagnostic cap that this
  cascade hits (`... and 161 more diagnostics not shown`).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```
mfb init /tmp/pdeep
python3 -c "n=300; print('IMPORT io\nFUNC main() AS Nothing\n  LET v = ' + '('*n + '1' + ')'*n + '\n  io::print(toString(v))\nEND FUNC')" > /tmp/pdeep/src/main.mfb
mfb build -q /tmp/pdeep 2>&1 | grep -v '^ *[0-9]* |' | grep -v '^     |' | cut -c1-120 | sort | uniq -c
```

- Observed:
  ```
   100 pdeep/src/main.mfb:3 error[1-102-0005 MFB_PARSE_UNEXPECTED_TOKEN]: parser found an unexpected token
     1 ... and 161 more diagnostics not shown (only the first 100 are rendered)
  ```
  The detail lines (`grep '^               ' | sort | uniq -c`): 1 × "Expression nesting
  is too deep.", 99 × "Expected `)` after expression." (plus 161 withheld) — 261 located
  diagnostics for one mistake, all on line 3.
- Expected: exactly one diagnostic — `main.mfb:3 error[1-102-0005 MFB_PARSE_UNEXPECTED_TOKEN]`
  "Expression nesting is too deep." — as the chain form produces.

Contrast cases (same binary):

- `NOT ` × 300 `TRUE` and `-` × 300 `1` (also through `enter_expr`, in `parse_not` /
  `parse_unary`): 2 diagnostics each — the depth report plus one "Expected end of statement
  after binding." The right-recursive unary paths unwind through `operand?` without
  re-reporting, but the un-latched cursor still produces the trailing statement cascade that
  bug-501 says the latch exists to prevent.
- A 300-term `1+1+…` chain (`tests/syntax/parser/parser_operator_chain_depth`): exactly one
  diagnostic — `note_expr_tree_depth` latches.
- A 1030-deep `IF` block: exactly one `MFB_PARSE_BLOCK_TOO_DEEP` — the statement guard latches.
- 200-deep parentheses build and run (`io::print` of the value prints `1`), so the cap itself is
  right; only the recovery is wrong.

## Root Cause

`src/ast/expr/mod.rs:FileParser::enter_expr` — on the `expr_depth > MAX_EXPR_DEPTH` path it
calls `self.report(...)`, decrements the counter and returns `false`, but never calls
`latch_hostile_expression()` (which sets `depth_exceeded` — honoured by
`src/ast/parser.rs:FileParser::report` to swallow follow-on reports — and `seek_to_end()`).
The grouped-expression arm of `parse_primary` therefore gets `None` from
`parse_expression`, and each of the ~256 still-open grouped frames reports its own missing
`)`. `note_expr_tree_depth`, twelve lines below, does call the latch — the recursion guard was
simply never given the recovery its sibling got in bug-501.

## Goal

- A `MAX_EXPR_DEPTH` crossing on the recursion path yields exactly one located diagnostic
  for the statement, for the parenthesis, `NOT`, unary-minus and `^` shapes.

### Non-goals (must NOT change)

- `MAX_EXPR_DEPTH` (256) and the root-0 convention shared with `ir::verify::check_value_depth`:
  a 256-deep expression that builds today must still build.
- The rule code and detail text ("Expression nesting is too deep.") — the golden
  `parser_operator_chain_depth` pins them.
- Do not raise the rendering cap or dedupe identical diagnostics in `rules::show_diagnostic`
  to hide this; the parser must stop reporting.

## Blast Radius

(`grep -rn 'enter_expr()' src/ast --include='*.rs'`)

- `src/ast/expr/mod.rs:parse_expression` (line 95) — the parenthesis path; fixed by this bug.
- `src/ast/expr/mod.rs:parse_not` (203), `parse_power` (342), `parse_unary` (367) — same
  guard, same missing latch; the 2-diagnostic trailing cascade above; fixed by this bug.
- `src/ast/stmt.rs` statement-depth guard and `src/ast/expr/type_names.rs` type-depth guard —
  already latch; unaffected.
- `note_expr_tree_depth` — already latches; unaffected.

## Fix Design

Call `self.latch_hostile_expression()` in `enter_expr`'s failure arm, after the report
(the same order `note_expr_tree_depth` uses: report, then latch, since `report` is a no-op
once `depth_exceeded` is set). Rejected alternative: deduplicating repeated
`(rule, line, detail)` tuples in the renderer — it would mask the parser's unwinding and
change the golden-pinned behaviour of every other multi-diagnostic line.

## Phases

### Phase 1 — failing test

- [ ] Add to `tests/cli/cli_parse_expression_tree_depth.rs` three cases (300-deep parens, `NOT`,
      unary minus) asserting exit 1 and exactly one `error[` line on stderr. Confirm RED.

### Phase 2 — the fix

- [ ] Add the latch to `enter_expr`.

### Phase 3 — validation

- [ ] Re-run `tests/syntax/parser/parser_operator_chain_depth` and the bug-501 unit tests
      (`tree_depth_guard_*`, `chain_at_the_cap_still_compiles`); no golden should move.

## Validation Plan

- Regression test(s): the Phase 1 cases.
- Runtime proof: the reproduction above prints one diagnostic.
- Doc sync: none expected — `mfb spec language expressions` does not describe the recovery;
  bug-501's doc already states the intended one-diagnostic behaviour.
- Landing gate: `scripts/test-accept.sh` for `tests/syntax/parser`, `cargo test --test
  cli_parse_expression_tree_depth`.

## Summary

A one-line recovery omission in the recursion-depth guard; the risk is nil beyond confirming
no golden pins the cascade (none found: `grep -rl 'Expression nesting is too deep'
tests/syntax/*/*/golden` returns only `parser_operator_chain_depth`, which pins one line).
