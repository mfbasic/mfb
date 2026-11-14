# bug-1985: `mfb spec language pattern-matching` says every non-ELSE union case "must bind one local", but a bare member arm (`CASE Circle`, `CASE Circle, Square`) is accepted, matches by tag and counts toward exhaustiveness — and `examples/water` relies on it; spec drift

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (spec drift; the compiler side is the intended behavior)

Status: Open
Regression Test: tests/rt-behavior/control-flow/bare-union-member-arm-rt (bare arm for a payload-less and a payload-carrying member, a comma list of bare arms, bare arm beside `CASE ELSE`; golden run prints `cq` / `ce` / `cqcq`) — pins the behavior the spec will document

Found by: bug hunt 2026-11-11 (f8)

`./mfb spec language pattern-matching` §9 states: "If the scrutinee type is a union type, each
non-`ELSE` union case must bind one local: `CASE MemberType(binding)`." The compiler does not
require the binding. `CASE Circle : RETURN "c"` over a `Shape` scrutinee builds, matches
exactly the `Circle` tag (a `Square` value falls through to the next arm), contributes
`Circle` to exhaustiveness (two bare arms with no `CASE ELSE` are exhaustive), and a comma
list of bare members (`CASE Circle, Square`) works the same way. Nothing in §9, §4.3 or the
grammar commentary describes this form, yet it is an established idiom: `examples/water`
matches `UNION Command` with `CASE Quit : running = FALSE` and `CASE Ignore`
(`examples/water/src/main.mfb:272-273`), and bugs 1703 and 1842 (open) treat the bare
payload-less arm `CASE json::JsonNull` as a feature whose aliasing is broken. The spec is the
drifted side: the rule it states would reject shipped examples.

**The single correct behavior a fix produces:** §9 documents the bare member arm — `CASE
MemberType` (optionally in a comma list of member names) matches the member by tag without
binding its payload, counts toward exhaustiveness exactly as the bound form does, and may be
mixed with bound arms; the grammar's `pattern = unionPattern | expr` comment notes that a bare
member name is read as an `expr` pattern and classified as a union arm by name resolution.

References:

- `./mfb spec language pattern-matching` §9, the bullet "must bind one local" (source
  `src/docs/spec/language/09_pattern-matching.md:25`).
- `./mfb spec language grammar` §19 `pattern = unionPattern | expr` — a bare identifier is an
  `expr`, so the grammar already derives the arm.
- `examples/water/src/main.mfb:272-273` — shipped use of bare arms over a user union.
- `bugs/bug-1703-…`, `bugs/bug-1842-…` — open bugs that presuppose the bare arm is valid.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64; repo HEAD
at the time of writing 57f6705b0e). Shared preamble:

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

Program 1 (`/tmp/bughunt/unions/dg_b2/src/main.mfb`):

```
FUNC which(s AS Shape) AS String
  MATCH s
    CASE Circle : RETURN "c"
    CASE Square : RETURN "q"
  END MATCH
END FUNC
FUNC main() AS Nothing
  io::print(which(Circle[1.0]) & which(Square[1.0]))
END FUNC
```

- Observed: builds (no `TYPE_MATCH_NOT_EXHAUSTIVE`, no `TYPE_FUNC_MISSING_RETURN`), prints
  `cq`, exit 0.
- Expected per §9 as written: a diagnostic at line 14 for the missing binding. Expected per
  the intended contract (examples, bug-1703/1842): exactly what is observed — so §9 must
  change.

Program 2 (`dg_b3`): `CASE Circle : RETURN "c"` + `CASE ELSE : RETURN "e"` — prints `ce`.
Program 3 (`dg_b4`): `CASE Circle, Square : RETURN "cq"` alone — exhaustive, prints `cqcq`.
Program 4 (`dg_b`): a bare arm for a member *with* a payload (`Circle` has `r`) beside a
bound arm `CASE Square(q)` — builds, prints `c`.

Contrast (same HEAD): `CASE Shape(x)` is `TYPE_MATCH_PATTERN_MISMATCH` "CASE `Shape` is not a
member of UNION `Shape`" (`dg_n`); `CASE Triangle(t)` with no such type is
`SYMBOL_UNKNOWN_TYPE` (`dg_d`); over an enum, a bare `CASE Red` is `SYMBOL_UNKNOWN_IDENTIFIER`
(`enum3`), which §9 does document.

## Root Cause

Documentation only. `src/ir/verify/matching.rs:check_match_patterns` classifies a bare
`IrValue::Local` spelled as a declared member type name as a union arm (bug-1940's root-cause
text describes the same classification), and `check_match_exhaustive` counts it; the lowering
emits a tag compare with no payload extraction. §9 was never updated to describe the form.

## Goal

- §9 describes the bare member arm (single and comma-list), its tag-only matching, its
  exhaustiveness contribution, and that it is legal for payload-carrying members too (or,
  if the owner prefers, restricts it to payload-less members — see Open Decisions).
- The grammar comment on `pattern` notes that a bare member name is an `expr` pattern
  classified by resolution.

### Non-goals (must NOT change)

- Compiler behavior: programs 1–4 keep building and printing as observed.
- The enum rule ("a bare `CASE Red` does not count") is unchanged.

## Blast Radius

- `src/docs/spec/language/09_pattern-matching.md:25` — fixed by this bug.
- `src/docs/spec/language/19_grammar.md:219` comment — fixed by this bug.
- `src/docs/spec/language/04_types.md` §4.3 "A union value's payload is reached with MATCH" —
  unaffected (still true; the bare arm reaches no payload).
- `./mfb man` union/MATCH guide pages — audit for the same "must bind" sentence; include in the
  same change if present.

## Fix Design

Replace the §9 bullet with two: the bound form `CASE MemberType(binding)` binds the payload as
the member's record type; the bare form `CASE MemberType` (or `CASE A, B`) matches the member
by tag without a binding. State once that both forms contribute the member to coverage. Add
the rt fixture above so the documented behavior is pinned. Rejected: making the compiler
reject bare arms — it would break `examples/water` and the json `JsonNull` idiom.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add `tests/rt-behavior/control-flow/bare-union-member-arm-rt` (programs 1–4 merged)
      with its golden; confirm it passes today.
- [ ] Grep `src/docs/` for "must bind" / "bind one local" and list every occurrence.

Acceptance: fixture green; occurrence list complete.
Commit: —

### Phase 2 — the fix

- [ ] Rewrite the §9 bullet and the §19 comment; render `mfb spec language pattern-matching`.

Acceptance: rendered text matches measured behavior.
Commit: —

## Validation Plan

- Regression test(s): the rt fixture.
- Runtime proof: programs 1–4 unchanged.
- Doc sync: §9, §19 comment, any man page found in Phase 1.
- Landing gate: spec render + citation sweep + the new fixture.

## Open Decisions

- Allow the bare arm for payload-carrying members (today's behavior, program 4) vs. restrict
  it to payload-less members — recommended: document today's behavior; a bare arm over a
  payload member is harmless (it simply ignores the payload) and restricting it would be a
  compiler change outside a drift fix.

## Summary

A one-bullet spec correction; the only judgment call is whether to narrow the form to
payload-less members, which would turn this from a doc fix into a language change.
