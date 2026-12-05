> **Cause (coordinator, phase 50).** Same cause as bug-1882 (coordinator, phase 50): an `Unknown` argument keeps several builtin overloads alive and nothing counts them. One survivor-count fix closes both.

# bug-1823: `encoding::utf8Decode([])` fails the build with an unlocated `NIR call target 'encoding.utf8Decode' does not resolve` instead of a located diagnostic (or an empty String)

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostic missing; internal error reaches the user)

Status: Fixed (one fix with bug-1882)
Regression Test: tests/syntax/encoding/utf8-decode-empty-literal-ambiguous-invalid

Found by: bug hunt 2026-11-11 (Q)

`encoding::utf8Decode` is a parameter overload (`List OF Byte | List OF Integer -> String`,
`src/codegen/builtins/encoding/mod.rs`). A bare empty literal `[]` types as `List OF
Unknown`, matches both overloads, and the build dies with an internal validator message
that carries no rule code, no file and no line. Every other overload failure the compiler
reports is located (`TYPE_OVERLOAD_AMBIGUOUS`, `TYPE_CALL_ARGUMENT_MISMATCH`), and the
single-overload sibling `encoding::utf16Decode([])` compiles and returns `""`.

## Resolution

Fixed by bug-1882's survivor count in `ir::shape` (`src/ir/shape/overloads.rs`), not in the
monomorph overload step this document proposed: the monomorphizer still keeps the public name
for a call its built-in set cannot select (bug-443), and the shape pass now reports the located
`TYPE_OVERLOAD_AMBIGUOUS` naming both forms. See bug-1882 "Resolution" for the audit.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64:

```
IMPORT io
IMPORT encoding

FUNC main() AS Nothing
  LET s AS String = encoding::utf8Decode([])
  io::print("[" & s & "]")
END FUNC
```

```
$ mfb build -q .
error: NIR call target 'encoding.utf8Decode' does not resolve
```

- Observed: one unlocated line, exit non-zero; the same with the call inlined in an
  expression (`io::print("[" & encoding::utf8Decode([]) & "]")`).
- Expected: either a located diagnostic at line 5 naming the ambiguity (the way
  `len(encoding::utf8Encode(encoding::utf8Decode([])))` is reported — see contrast), or,
  if the empty literal is to be accepted, the `List OF Byte` overload selected and `""`
  returned at run time (what `utf16Decode([])` does).

Contrast cases (all measured on the same compiler):

- `LET ev AS List OF Byte = []` then `encoding::utf8Decode(ev)` → builds, prints `[]`.
- `encoding::utf16Decode([])` (one overload) → builds, prints `[]`.
- `toString([])` → located `TYPE_CALL_ARGUMENT_MISMATCH` at the call line ("argument
  type(s) (List OF Unknown), expected …").
- `len(encoding::utf8Encode(encoding::utf8Decode([])))` → located `TYPE_OVERLOAD_AMBIGUOUS`
  at the call line (for the `utf8Encode` return-type overload, not the inner call).

## Root Cause

`src/monomorph/lower/body.rs` (the `encoding_internal` rewrite, around the bug-443
comment): the argument type is computed as `List OF Unknown` (the literal has no element
to refine from — `builder_collection_layout::refined_list_literal_type` notes an empty `[]`
"has nothing to learn from"). `resolve_overload("#encoding_utf8Decode", …)` cannot pick
between `List OF Byte` and `List OF Integer` for that wildcard, so the call keeps the public
dotted name `encoding.utf8Decode` on purpose ("A call that fails overload resolution must
keep this resolvable, dotted name … before the former source checker can emit the real
TYPE_CALL_ARITY_MISMATCH / TYPE_CALL_ARGUMENT_MISMATCH (bug-443)"). For this input no
checker ever reports: the arity is right and the argument *does* match a parameter type, so
nothing fires, and the unresolved public name survives to
`src/target/shared/validate/body.rs` (`Err(format!("NIR call target '{target}' does not
resolve"))`, line 667), which has no location to give.

`utf16Decode` is immune because it has one overload; the bound-list case is immune because
the declared `List OF Byte` makes `arg_types` concrete.

## Goal

- `encoding::utf8Decode([])` produces a located diagnostic at the call (recommended:
  `TYPE_OVERLOAD_AMBIGUOUS` with the two candidate parameter types), or resolves to the
  `List OF Byte` overload — one or the other, never the unlocated validator error.

### Non-goals (must NOT change)

- The bug-443 behaviour for arity/argument mismatches (still located, still the same codes).
- Overload resolution for concrete argument types.

## Blast Radius

- `encoding::utf8Decode` — fixed by this bug.
- Any other parameter-overloaded builtin or user overload set reached with a `List OF
  Unknown` argument that matches more than one candidate — same mechanism; guess: user
  `FUNC f(x AS List OF Byte)` / `FUNC f(x AS List OF Integer)` called as `f([])` reproduces
  it. Verify in Phase 1.
- `collections::` internal rewrites on the same path (`collections_internal_callee`) — guess:
  unaffected because the generic instantiation binds `T` from the declared type; verify.

## Fix Design

In the monomorph overload step, when `resolve_overload` finds more than one candidate
accepting the argument vector *because* an argument is the `Unknown`/`List OF Unknown`
wildcard, report `TYPE_OVERLOAD_AMBIGUOUS` at `line` (the same code the return-type
ambiguity uses) rather than falling through to the public name. Alternatively prefer the
`List OF Byte` candidate for an empty list literal — rejected as a default because it hides a
real ambiguity for user overload sets; acceptable only if the language spec is updated to
say an empty literal prefers the first declared overload.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Syntax fixture with the reproduction; expected output is the located diagnostic.
      Confirm today's output is the unlocated error (the fixture harness should refuse it).
- [ ] Measure the user-overload variant and a `collections::` call with `[]`.

Acceptance: fixture fails for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Emit the located ambiguity diagnostic from the monomorph overload step.

Acceptance: fixture green; `tests/syntax/**` goldens otherwise unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all`; `scripts/test-accept.sh`.

Acceptance: only the new golden is new.
Commit: —

## Validation Plan

- Regression test(s): Phase 1 fixture.
- Runtime proof: `mfb build` of the reproduction prints a `./src/main.mfb:5 error[…
  TYPE_OVERLOAD_AMBIGUOUS]` line.
- Doc sync: none expected; if the accept-and-prefer-Byte option is chosen, update
  `mfb man encoding utf8Decode` and the overload-resolution spec topic.
- Landing gate: `scripts/test-gate.sh` for `tests/syntax/encoding/*`.
- Full tier: scheduled background run.

## Open Decisions

- Diagnose vs. accept — recommended: diagnose (consistent with `toString([])` and the
  return-type ambiguity code).

## Summary

A diagnostics gap on one specific input; the risk is in making the monomorph overload step
report instead of defer, without disturbing the bug-443 arity/argument paths.
