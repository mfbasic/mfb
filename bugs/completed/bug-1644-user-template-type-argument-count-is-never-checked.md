# bug-1644: a user template's type-argument count is never checked at the use site — `Box OF (Integer, String)` builds, too few/too many via `OF` report inside the template body, a bare `Box` is "not a top-level project type"

> **Cause (coordinator, phase 36).** Rule: a template use site supplies exactly the number of type arguments the declaration takes (`mfb spec language`, templates).
> Place: `src/resolver/resolution/types.rs:resolve_type`, the `ParameterType::UserOf(head, args)` arm: it checks `head` and resolves each arg but never the arity (the resolver keeps declarations by name only); `src/monomorph/helpers.rs:bind_template_arguments` then zips and silently truncates.
> Fix: record each template's parameter count where the resolver records the declaration, compare it ONCE in that arm (bare `Box` for a template, too many, too few, nested `OF`), one located diagnostic at the use; leave the monomorph zip as is. Reuse an existing rule code if one fits; a new rule goes in the diagnostics rule table and spec.
> Deletes: nothing.

Last updated: 2026-11-16
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (an invalid program is accepted; the rejected shapes report at the wrong line with a misleading message)

Status: Fixed (phase 36, agent B)
Regression Test: (proposed) golden `tests/syntax/monomorph/user-template-type-argument-count-invalid` — one use per shape (0 args, 2 args to a 1-param template via `OF (…)`, 2 via nested `OF`, 1 arg to a 2-param template), each pinning one located diagnostic **at the use line** naming the template and the expected/actual count

Found by: bug hunt 2026-11-11 (H)

`mfb spec language` §3 (templates): "A template with one parameter is written `OF T`. A
template with more than one is written with a parenthesized list, at the declaration and at
every use … A bare `OF T` takes exactly one argument". The compiler never compares the number
of type arguments a use site supplies with the number the declaration takes:

- `resolve_type`'s `ParameterType::UserOf(head, args)` arm (`src/resolver/resolution/types.rs`)
  checks only that `head` is a declared type and resolves each `arg`; it never looks up the
  template's parameter list.
- Monomorphization then pairs parameters with arguments positionally
  (`src/monomorph/helpers.rs:bind_template_arguments`, `.zip(...)`), which truncates extras and
  leaves a missing parameter unbound.

Observable consequences (one root cause, four symptoms):

1. **Too many arguments, parenthesised — accepted.** `LET d AS Box OF (Integer, String) =
   Box[value := 3]` for `TYPE Box OF T` builds and runs; `T` silently binds to the first
   argument and `String` is discarded (`Box OF (String, Integer)` makes `value` a `String`).
2. **Too many via nested `OF` — wrong line, mangled name.** `LET c AS Box OF Integer OF String`
   reports `SYMBOL_UNKNOWN_TYPE` "Type `Integer OF String` is not a built-in or top-level
   project type" **at line 3, inside the template body** (`value AS T`), not at the use.
3. **Too few — wrong line.** `LET p AS Pairing OF Integer` for `TYPE Pairing OF (A, B)` reports
   "Type `B` is not a built-in or top-level project type" at the template's `second AS B` line.
4. **Zero — misleading message.** `LET d AS Box = Box[value := 3]` reports "Type `Box` is not a
   built-in or top-level project type" although `Box` is a declared top-level type; the
   problem is the missing `OF T`.

The built-in templates already get this right at the parser (`List OF (Integer, String)` is a
parse error "Expected `)` after grouped type"), so the gap is specific to user templates.

The correct behavior a fix produces: every use of a user template whose argument count differs
from its declared parameter count is a located error **at the use line** that names the
template and both counts (a new resolver rule, e.g. `TYPE_TEMPLATE_ARGUMENT_COUNT`, or
`SYMBOL_UNKNOWN_TYPE` with a count-specific detail); no body-line report, no silent
truncation.

References:

- `mfb spec language` §3 "Templates" (the paragraph quoted above).
- `mfb spec architecture monomorphization` — binding of template parameters at a use site.
- `bugs/completed/bug-642-generic-builtin-type-errors-report-a-line-inside-the-injected-body.md`
  — the same "reported inside the injected body" symptom, fixed for built-in generics only.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Common header:

```
IMPORT io
TYPE Box OF T
  value AS T
END TYPE
FUNC main() AS Nothing
  <use line 6>
  io::print(toString(d.value))
END FUNC
```

| use line 6 | Observed | Expected |
| --- | --- | --- |
| `LET d AS Box OF (Integer, String) = Box[value := 3]` | `Wrote executable …`; running prints `3` | error at line 6: `Box` takes 1 type argument, 2 given |
| `LET d AS Box OF (String, Integer) = Box[value := 3]` | `main.mfb:6 TYPE_CONSTRUCTOR_ARGUMENT_MISMATCH … Argument 1 for \`Box OF (String, Integer)\` has type Integer, expected String` (T = first arg, second dropped) | same as above |
| `LET c AS Box OF Integer OF String = Box[value := 2]` | `main.mfb:3 error[2-201-0015 SYMBOL_UNKNOWN_TYPE] … Type \`Integer OF String\` is not a built-in or top-level project type.` (caret on `value AS T`) | error at line 6, count mismatch |
| `LET d AS Box = Box[value := 3]` | `main.mfb:6 SYMBOL_UNKNOWN_TYPE … Type \`Box\` is not a built-in or top-level project type.` | error at line 6: `Box` takes 1 type argument, 0 given |

Two-parameter template, too few:

```
TYPE Pairing OF (A, B)
  first AS A
  second AS B
END TYPE
FUNC main() AS Nothing
  LET p AS Pairing OF Integer = Pairing[first := 1, second := "s"]
  …
```

- Observed: `main.mfb:4 error[2-201-0015 SYMBOL_UNKNOWN_TYPE] … Type \`B\` is not a built-in
  or top-level project type.` (line 4 is `second AS B`).
- Expected: error at line 7 (the use): `Pairing` takes 2 type arguments, 1 given.

Contrast: `LET c AS Box OF Nope = …` reports `Type \`Nope\`…` correctly at the use line (the
argument resolver works; only the count is unchecked); `List OF (Integer, String)` is rejected
at parse.

## Root Cause

- `src/resolver/resolution/types.rs:resolve_type`, arm `ParameterType::UserOf(head, args)`:
  membership test on `head` + per-arg recursion; no arity comparison against the declaration
  (the resolver has the declarations — `self.types` — but stores them by name only).
- `src/resolver/resolution/types.rs:resolve_leaf` — a bare `Box` is `Named("Box")`;
  `self.types.contains(&ParameterType::declared("Box"))` is false because the declared entry is
  the template form, so the generic unknown-type message fires.
- `src/monomorph/helpers.rs:bind_template_arguments` — `.zip(pairs.iter())` silently truncates
  the longer side; a missing argument leaves the parameter as an unresolved `Var`, which the
  body's field types then report at their own lines (symptoms 2 and 3).

## Goal

- Argument-count mismatch on a user template (record, union, or FUNC `OF` list used as a
  type) is one located error at the use site; monomorphization never sees a mismatched list.

### Non-goals (must NOT change)

- Inference of template parameters from call arguments (no explicit `OF` at a call) — untouched.
- Built-in template parsing (`List`, `Map`, `Pair OF (A, B)`), bug-833's "type parameter must
  be last" rule, bug-1136's by-field constructor inference.

## Blast Radius

- `resolve_type` `UserOf` arm — fixed by this bug (count check).
- `resolve_leaf` bare-template case — fixed by this bug (count-specific message).
- `bind_template_arguments` — defensive: debug-assert equal lengths once the resolver guarantees it.
- Union members `Some OF T` inside `UNION Opt OF T` and `INCLUDES` — same arm; covered.
- Function-type positions `FUNC(Box OF Integer) AS Integer` — same arm; covered.

## Fix Design

Record each template's parameter count alongside its name when the resolver collects
declarations (`self.types` or a sibling map `template_arity: HashMap<String, usize>`); in the
`UserOf` arm compare `args.len()` and report once at `line`; in `resolve_leaf`, when a bare name
matches a template, report the 0-vs-N form instead of "not a top-level project type". New rule
row in `mfb spec diagnostics rule-codes` (2-201 range) and one sentence in `mfb spec language`
§3. Rejected: checking in monomorph — it runs after resolution and has only the instantiation's
line, which is how symptoms 2–3 ended up on the body line.

## Phases

### Phase 1 — failing golden

- [ ] Add the golden above; confirm it pins the current outputs (RED against the intended log).

### Phase 2 — the fix

- [ ] Arity map + check in the resolver; rule row; spec sentence.

### Phase 3 — validation

- [ ] `scripts/test-accept.sh` for `tests/syntax/monomorph` and `tests/syntax/types`; no other
      golden moves (every existing instantiation is well-formed).

## Validation Plan

- Regression test(s): the new golden; a resolver unit test for each of the four shapes.
- Runtime proof: the `Box OF (Integer, String)` program fails to build.
- Doc sync: `mfb spec language` §3, `mfb spec diagnostics rule-codes`.
- Landing gate: `cargo test resolver`, `scripts/test-accept.sh` (monomorph, types).

## Summary

A missing arity comparison lets a mis-instantiated template through (truncation) or diagnoses
it from inside the template body; the fix is one lookup in the resolver, and the only
engineering care is choosing the rule/message and threading the count into the declarations map.

## Fix (phase 36, agent B)

- `src/resolver/mod.rs`: `template_arity` records each template TYPE/UNION's parameter count where
  the declaration is collected.
- `src/resolver/resolution/types.rs:check_type_argument_count`, called once from the `UserOf` arm
  (with `args.len()`) and from the leaf for a bare known type (with 0): a project type's use must
  supply its template's count, zero for a non-template; a mismatch is ONE `SYMBOL_UNKNOWN_TYPE` at the
  use line ("Type `Box OF (Integer, String)` is not a built-in or top-level project type: `Box` takes 1
  type argument, 2 given."), and the arguments are not resolved further. Reused rule: the spelling
  names no type, and the rule's header ("type name could not be resolved") fits; no new code.
  Template parameters and package-qualified heads (an imported package's template, whose count the
  resolver does not hold) are not counted.
- `resolve_inferred_type`: a constructor (`Box[value := 3]`) and a `CASE` pattern infer their
  arguments, so a bare template name is complete there (first measured run without it reported every
  `Box[...]` constructor).
- `bind_template_arguments` left as is (Cause note).
- Nested `Box OF Integer OF String` reports at the use line, at its inner `Integer OF String`
  ("`Integer` takes 0 type arguments, 1 given"), since `Box`'s own count (1) matches.

Regression: `tests/syntax/monomorph/user-template-type-argument-count-invalid` (too many, nested, bare,
too few, a non-template with an argument, plus well-formed `Box OF Integer` / `Pairing OF (Integer,
String)` uses with no report). RED at HEAD (`/tmp/bs55-b-head-target/release/mfb`): the two-argument
use built silently; the nested and too-few uses reported at lines 6 and 11 (template body). GREEN: five
reports, at lines 19, 24, 29, 34, 38.

Probe (not a gate): every fixture under `tests/{syntax,rt-behavior,rt-error}` (1819, copied to /tmp)
built `-q -ast -ir` with the HEAD and the fixed compiler; the sorted `error[` lines differ only for this
fixture and bug-1564's new one (`/tmp/bs55b-probe/cmp.out`).

Spec: `mfb spec language templates`. Goldens expected to move: none besides the new fixture's own.
