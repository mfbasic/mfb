# bug-1941: a mangled generic name (`Box$Float`) leaks into a diagnostic when it is the last word before the sentence period — regression of bug-697 for the operator-mismatch and comparability messages

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Footgun (diagnostic quotes compiler vocabulary)

Status: Open
Regression Test: (proposed) extend tests/syntax/monomorph/diagnostic-template-spelling-invalid with `Box[1] = Box[1.0]` and `Set OF Box OF List OF Integer` so the mangled name sits before a `.`

Found by: bug hunt 2026-11-11 (X)

bug-697 installed a render-time rewrite of mangled instantiation symbols (`Box$Integer`) to
their template spelling (`Box OF Integer`). The rewrite tokenizes a candidate as a maximal
run of `[A-Za-z0-9_.]` characters containing `$`. Because `.` is a token character, a
mangled name that immediately precedes the sentence-ending period is tokenized together with
that period (`Box$Float.`), the table lookup misses, and the mangled name is printed as is.
Every message whose last interpolation is a type name and that ends with `.` is affected:
the `=`/`<>` operator-mismatch and comparability messages are the ones measured here.

**The single correct behavior a fix produces:** a mangled symbol is rewritten wherever it
appears, including when the next character is a `.` that is not part of the symbol.

References:

- bugs/completed/bug-697-diagnostics-quote-mangled-generic-names.md — "every user-visible
  diagnostic renders an instantiated user generic in its template spelling ... whichever pass
  raises it."
- `./mfb spec architecture monomorphization` (diagnostics inside a body / spelling table).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
TYPE Box OF T
  v AS T
END TYPE
FUNC main() AS Nothing
  LET x AS Integer = Box[1]
  io::print(toString(Box[1] = Box[1.0]))
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:6 error[2-203-0007 TYPE_BINDING_MISMATCH]: ...
                 Binding `x` has initializer type Box OF Integer, expected Integer.
  ./src/main.mfb:7 error[2-203-0001 TYPE_BINARY_OPERATOR_MISMATCH]: ...
                 Operator `=` requires compatible comparable operands, got Box OF Integer and Box$Float.
  ```
  The same instantiation family is rewritten mid-sentence (line 6, followed by `,`; line 7
  left operand, followed by a space) and leaked at the end of the sentence (line 7 right
  operand, followed by `.`).
- Expected: `... got Box OF Integer and Box OF Float.`

Second shape, a nested instantiation on the comparability rule:

```
IMPORT io
TYPE Box OF T
  v AS T
END TYPE
FUNC main() AS Nothing
  LET a AS Box OF List OF Integer = Box[[1]]
  LET b AS Box OF List OF Integer = Box[[1]]
  io::print(toString(a = b))
END FUNC
```

- Observed: `error[2-203-0061 TYPE_REQUIRES_COMPARABLE]: ... Operator `=` requires compatible
  comparable operands, got Box OF List OF Integer and Box$List$OF$Integer.`
- Expected: `... got Box OF List OF Integer and Box OF List OF Integer.`

Contrast: the bug-697 golden (`tests/syntax/monomorph/diagnostic-template-spelling-invalid`)
only exercises names followed by `,` (`has initializer type Box OF Integer, expected Integer.`)
and inside backticks, which is why it stays green.

## Root Cause

`src/rules/mod.rs:is_mangled_token_char` admits `.` (because `sanitize_type_name` can emit a
`.` inside a package-qualified mangled name such as `pkg.Box$Integer`). In
`src/rules/mod.rs:source_spelling` (renamed from `rewrite_mangled_tokens` by bug-1970) the token is extended while
`is_mangled_token_char(chars[k])`, so the terminal period of the message is swallowed:
the looked-up token is `Box$Float.`, which is not a key of the spelling table
(`src/monomorph/lower/types.rs:template_spellings` keys are exact `ParameterType::name()`
renderings). The miss leaves the token untouched by design ("never guessed at by parsing").

The emitting sites whose format strings end with the type then a period:
`src/ir/verify/operands.rs` (`"... got {lt} and {rt}."`, both rule ids). Other sites that end a
sentence with a name are latent.

## Goal

- `source_spelling` rewrites `Box$Float` in `... and Box$Float.`, `... (Box$Float).`
  and `... Box$Float` at end of text.
- A trailing `.` (and any run of trailing `.`) is not part of the token; an interior `.`
  (`pkg.Box$Integer`) still is.

### Non-goals (must NOT change)

- Package-qualified mangled names with an interior `.` keep rewriting.
- Unknown `$` tokens stay untouched (no parsing of the lossy encoding).
- `-ir`/`-nir`/`.mfp` artifacts keep the mangled form.

## Blast Radius

- `src/rules/mod.rs:source_spelling` — fixed by this bug (trim trailing `.` from the
  candidate before lookup; if that misses, retry is unnecessary because a mangled name never
  ends in `.`).
- `src/ir/verify/operands.rs` operator-mismatch / comparability messages — observed to fail.
- Every other message ending `{type}.` — latent, fixed by the same tokenizer change.

## Fix Design

In the tokenizer, after computing `end`, back `end` up over trailing `.` characters (they
cannot end a mangled symbol: `sanitize_type_name` only produces `.` between identifier parts),
push those characters through unchanged. Add a unit test next to
`show_diagnostic_rewrites_mangled_generic_names_to_template_spellings` with the sentence-final
and parenthesized shapes. Rejected alternative: changing every format string to put the type in
backticks — fixes the measured sites, not the mechanism.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Unit test in `src/rules/tests/mod.rs`: `"got Box$Integer and Box$Float."` rewrites both.
- [ ] Extend the bug-697 syntax fixture with the two repros above.

Acceptance: both fail today for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Trim trailing `.` from the candidate token in `source_spelling`.

Acceptance: Phase 1 tests pass; existing rewrite tests unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Re-baseline only the extended fixture's golden; run the syntax golden gate.

Acceptance: gate green; no other golden shifts.
Commit: —

## Validation Plan

- Regression test(s): the unit test and the extended syntax fixture.
- Runtime proof: the two repros print template spellings.
- Doc sync: none expected (bug-697's contract already states it).
- Landing gate: `cargo test rules`, syntax golden gate.
- Full tier: the scheduled background run.

## Open Decisions

- None.

## Summary

A one-line tokenizer boundary fix; risk is only in not breaking interior-`.` package-qualified
names, which the existing unit tests pin.
