# bug-1883: `mfb spec language templates` says template arguments are inferred from "expected result types", but a FUNC template never consults the expected type — `LET a AS List OF Integer = mk()` is refused and `LET r AS List OF Integer = g([])` instantiates `g` over `Unknown`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (spec/implementation drift; one silent `Unknown` instantiation behind it)

Status: Open
Regression Test: (proposed) a spec-cite check in tests/syntax/monomorph/return-type-only-template-argument-invalid (the existing bug-226 wording) once the spec sentence is corrected; or, if the owner chooses the spec's side, tests/rt-behavior/monomorph/template-argument-from-expected-result-rt

Found by: bug hunt 2026-11-11 (T)

`mfb spec language templates` §3 states: "Template arguments are inferred only from explicit
argument, parameter, field, and expected result types." For a FUNC template the compiler does the
opposite, by owner decision (bug-226, commit 703626fb76): a type parameter the arguments do not
pin down is refused with `TYPE_CALL_ARGUMENT_MISMATCH` "cannot infer template argument(s) `T` from
its arguments (they appear only in the return type). Supply them at a position the arguments
determine." (`src/monomorph/lower/instantiate.rs`, `TemplateBindFailure::Unbound`). The expected
result type is never read for a function instantiation. Only a *constructor* uses it
(`mfb spec architecture monomorphization`: "A constructor instantiates its type either from the
expected (contextual) type, or by binding field types"; measured: `LET c AS Box OF Integer =
Box[[]]` is `Box$Integer`). The two spec topics and the implementation therefore disagree about
functions, and a reader who trusts the templates sentence writes programs the compiler refuses —
or, worse, programs it accepts with the wrong instantiation.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64
(`/tmp/bughunt/infer/s1.mfb`, `/tmp/bughunt/infer/u5.mfb`):

```
IMPORT io

FUNC mk OF T() AS List OF T
  LET r AS List OF T = []
  RETURN r
END FUNC

FUNC g OF T(xs AS List OF T) AS List OF T
  io::print("g sees " & typeName(xs))
  RETURN xs
END FUNC

FUNC main() AS Nothing
  LET a AS List OF Integer = mk()
  io::print(typeName(a))
END FUNC
```

- Observed: `main.mfb:14 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: Call to `mk` cannot infer
  template argument(s) `T` from its arguments (they appear only in the return type). Supply them
  at a position the arguments determine.`
- Expected per the templates sentence: `T = Integer` from the expected result type; the program
  builds and prints `List OF Integer`. Expected per bug-226 and the implementation: the refusal —
  in which case the sentence is wrong.

With `mk()` removed and `LET r AS List OF Integer = g([])` / `io::print(typeName(r))` in `main`:

- Observed: builds; prints `g sees List OF Unknown` then `List OF Integer`. The expected result
  type did not reach the instantiation (`T = Unknown`, from the empty literal — bug-1880 for the
  missing refusal); the binding then accepts `List OF Unknown` as `List OF Integer`.
- Expected per the sentence: `g sees List OF Integer`. Expected per bug-226: a refusal. Neither
  side admits a silent `Unknown` instance.

Contrast: `LET c AS Box OF Integer = Box[[]]` → `typeName(c)` is `Box$Integer` (constructors do
use the expected type, as the monomorphization topic says); `g([1])` → `g sees List OF Integer`.

## Root Cause

Documentation: `src/docs/spec/language/03_templates.md` §3 ("… and expected result types") was
written before, and not updated by, bug-226's decision to report `TemplateBindFailure::Unbound`
rather than "thread `expected_type` into the return-type unification" (both options are listed in
`bugs/completed/bug-226-monomorph-mangle-and-return-type-infer.md`; the fix chose the first).
`src/docs/spec/architecture/12_monomorphization.md` describes only the constructor's use of the
expected type, consistent with the code. The `g([])` instantiation over `Unknown` is bug-1880's
missing check (`src/monomorph/lower/instantiate.rs` binds `T := Unknown` from the literal and does
not refuse).

## Goal

- The templates topic and the implementation agree. Recommended: reword §3 to "explicit argument,
  parameter and field types (and, for a constructor, the expected type); a type parameter that
  appears only in a function's result type is refused — supply it at a position the arguments
  determine", citing bug-226. Alternative (owner's call): implement the sentence by seeding the
  function instantiation from the expected result type, which would also give
  `LET r AS List OF Integer = g([])` its `Integer`.

### Non-goals (must NOT change)

- Constructor instantiation from the expected type (monomorphization topic; bug-1563 is tightening it, not removing it).
- bug-226's diagnostic wording and its regression test, unless the owner picks the alternative.

## Blast Radius

- `src/docs/spec/language/03_templates.md` §3 — the drifted sentence; fixed by this bug.
- `mfb man` guide `types`/`tour` — grep `expected result` finds no second statement (`grep -rn "expected result" src/docs/man` → none); unaffected.
- `LET r AS List OF Integer = g([])` — bug-1880 (refusal of an `Unknown` instance) regardless of which side wins here.
- Builtin generics (`collections::sort([])` at a typed LET) — a different rule (type-inference rule 3's seed), bug-1881.

## Fix Design

Documentation-only on the recommended side: one sentence in §3 plus a cross-reference to the
monomorphization topic's constructor rule. If the alternative is chosen, it is a monomorph change
(seed `bind_template` from the expected type when `Unbound` would otherwise fire) with its own rt
fixture; bug-226's syntax fixture would then flip to a valid program.

## Phases

### Phase 1 — decision + failing check

- [ ] Owner picks spec-side or implementation-side.
- [ ] Spec-side: the §3 sentence as the failing citation. Implementation-side: an rt fixture for `mk()` / `g([])` expecting `List OF Integer`.

Acceptance: the chosen artifact fails/mismatches today.
Commit: —

### Phase 2 — the fix

- [ ] Apply the reword (or the seeding) and update the sibling topic so both say the same thing.

Acceptance: `mfb spec language templates` and `mfb spec architecture monomorphization` agree with the measured behaviour.
Commit: —

### Phase 3 — validation

- [ ] `cargo test` doc/spec gates; rerun the two programs.

Acceptance: green.
Commit: —

## Validation Plan

- Regression test(s): per the chosen side above.
- Runtime proof: the two programs' output matches the corrected text.
- Doc sync: this IS the doc sync.
- Landing gate: spec render + the monomorph syntax goldens.
- Full tier: not needed for a wording change.

## Open Decisions

- Spec-side (recommended, matches a landed owner decision) vs implementation-side (more inference, more surface).

## Summary

A one-sentence drift with a real consequence: readers of the templates topic expect the result
type to drive inference, the compiler refuses or (with `[]`) silently instantiates over `Unknown`.
Which side to move is the only decision; nothing else changes.
