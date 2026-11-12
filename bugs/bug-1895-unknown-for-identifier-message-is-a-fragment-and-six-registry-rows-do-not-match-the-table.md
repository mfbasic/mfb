# bug-1895: `UNKNOWN_FOR_IDENTIFIER`'s message template is a sentence fragment ("…]: is not the variable of an enclosing FOR loop"), and the spec's registry rows for `2-203-0148`–`0153` do not reproduce the table's messages

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (diagnostic text / spec drift)

Status: Open
Regression Test: (proposed) a `rules::tests` guard that parses the rule-codes page's registry table and asserts each non-reserved row's message equals `Rule::message`; the `exit-for-unknown-identifier-invalid` golden then pins the new header
Found by: bug hunt 2026-11-11 (g7)

Two related defects in the rule registry text.

1. **A fragment as a message.** The rendered header is
   `error[2-203-0148 UNKNOWN_FOR_IDENTIFIER]: is not the variable of an enclosing FOR loop`.
   There is no subject; the name the sentence is about appears only in the detail line. Every
   other rule's template is a self-contained clause. The spec gives this row the intended
   text: "the name in EXIT FOR or CONTINUE FOR is not the variable of an enclosing FOR loop".
   I believe the table is wrong here and the spec states the intended message.
2. **Spec rows that are not the message.** `mfb spec diagnostics rule-codes` says "Each row is
   code | NAME | severity | message, matching the table except that reserved entries describe
   their non-emission status". For the six newest `2-203` rules the row holds a *description*
   (with `[[…]]` citations in two of them) rather than the template the compiler prints.
   Each row is code, spec row (abridged), and the template the compiler prints (`src/rules/table/type_check.rs`):

   | code | spec row (abridged) | template the compiler prints |
   | --- | --- | --- |
   | 2-203-0148 | the name in EXIT FOR or CONTINUE FOR is not the variable of an enclosing FOR loop | is not the variable of an enclosing FOR loop |
   | 2-203-0149 | an expression lowers to more than 256 nested levels (each union-wrapped argument adds a level …) | expression nesting is too deep |
   | 2-203-0150 | a by-field constructor leaves out a field whose type has no default | a constructor leaves out a field whose type has no default |
   | 2-203-0151 | a module-level initializer cannot start a thread (directly, or through a function …); every worker re-runs … | a module-level initializer cannot start a thread |
   | 2-203-0152 | a constant argument (a literal, or a negated one) is outside the range … `toString`'s `precision` must be in 0..32 … [[…]] | a constant argument is outside the range its parameter accepts |
   | 2-203-0153 | a `Fixed` literal (an `F` suffix, …) whose decimal spelling is not exactly a Q32.32 value; … [[…]] | Fixed literal is not exactly representable and is stored rounded |

   For 0149–0153 the template is the intended message, and the prose belongs in the
   rules' language/spec topics (it largely is there already). The table row should be the
   template.

**The single correct behavior a fix produces:** 0148's template becomes a full clause (the
spec's wording). Every non-reserved row of the registry table equals its `Rule::message`
byte for byte, and a test keeps it that way.

References:

- `src/docs/spec/diagnostics/01_rule-codes.md` — "The Rule Registry" ("matching the table").
- bug-883 (open) — the same page's counts/dangling-section drift and the seven unemitted
  rules; it found "every row's code, name, severity and message otherwise match" at the
  time. These six rows were added after it (0148 by `817f7d2623`, plan-180-C). Measured
  today: the table has 280 entries (`cat src/rules/table/*.rs | grep -c '^    Rule {'`) and
  the page still says "All 270". That count is bug-883's item 1, not re-filed here.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64:

```
FUNC main() AS Integer
  FOR i = 1 TO 3
    EXIT FOR j
  NEXT
  RETURN 0
END FUNC
```

`mfb build -q .`

- Observed:
  ```
  ./src/main.mfb:3 error[2-203-0148 UNKNOWN_FOR_IDENTIFIER]: is not the variable of an enclosing FOR loop
                 j is not the variable of an enclosing FOR loop.
  ```
- Expected:
  `…]: the name in EXIT FOR or CONTINUE FOR is not the variable of an enclosing FOR loop`.

Table/spec comparison: a script parses `src/rules/table/*.rs` (`code`/`name`/`severity`/
`message`) and the `| \`code\` | \`NAME\` | sev | message |` rows of `01_rule-codes.md`.
It reports exactly these six rows as differing (outside quoting differences). Script:
`/tmp/bughunt/rules/rules.tsv` is the parsed table, and the comparison is inline in this hunt's log.

## Root Cause

`src/rules/table/type_check.rs` — the `UNKNOWN_FOR_IDENTIFIER` entry's `message` was written
as the tail of the detail sentence (`"{name} is not the variable …"`), not as a header.
The 0149–0153 spec rows were written as explanations when the rules were added. No test
compares the page's rows with `Rule::message`, so nothing caught either.

## Goal

- The header of the reproduction reads the spec's sentence; the comparison script reports no
  non-reserved differences; a `rules::tests` guard enforces it.

### Non-goals (must NOT change)

- Codes, names, severities, detail texts.

## Blast Radius

- The only golden that pins the 0148 header is
  `tests/syntax/control-flow/exit-for-unknown-identifier-invalid/golden/build.log`
  (`grep -rl UNKNOWN_FOR_IDENTIFIER tests`).
