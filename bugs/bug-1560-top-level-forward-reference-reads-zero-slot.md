# bug-1560: a top-level initializer that reads a top-level binding declared later compiles clean and reads a zeroed slot — segfault for heap types, silent zero for scalars; an inferred one types `Unknown` with no root diagnostic

> **Cause (coordinator, phase 26).** Rule: `mfb spec language modules-and-packages` "Top-level bindings initialize before `main`": in source-file order, then declaration order; an initializer may read only bindings initialized before it.
> Place: the check does not exist anywhere; the information does: `src/resolver/resolution/mod.rs:resolve_binding` resolves an initializer against the whole global table, `src/ir/lower/typing.rs:infer_binding_types` is one ordered pass, `src/target/shared/nir/lower.rs:lower_global_initializer` stores in `ir.bindings` order.
> Fix: one located error at the reading binding, naming both bindings (`SYMBOL_TOP_LEVEL_FORWARD_REFERENCE`, the doc's recommendation; use it, the owner may rename), for a direct read and for a read through any function the initializer calls (reachability over callee bodies, as the `TRAP`-reads-a-local rule does). An inferred forward read must never type `Unknown`: the diagnostic is the root report. Put the check in the ONE pass that already knows global initialization order.
> Deletes: nothing; no initializer reordering (the order is the spec's).

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (memory-safety visible as a segfault; silent wrong results; unreported `Unknown`)

Status: Open
Regression Test: tests/syntax/scope/top-level-forward-reference-invalid (one diagnostic per forward read: same file, later file, through a function value call); tests/rt-behavior/scope/top-level-initializer-order-rt (contrast: a backward read sees the initialized value)

Found by: bug hunt 2026-11-11 (D)

Within one project, top-level bindings initialize "in source-file order, then declaration
order within each file" (`mfb spec language modules-and-packages`, "Top-level bindings
initialize before `main`"). Nothing checks that an initializer reads only bindings that
are initialized before it. The resolver resolves a top-level initializer against the
whole global table (`src/resolver/resolution/mod.rs:resolve_binding`), the global
initializer stores bindings in vector order
(`src/target/shared/nir/lower.rs:lower_global_initializer`), and the slot clear
zero-initializes every global (`mfb spec memory program-startup`). So `LET s = t & "!"`
with `LET t = "hello"` declared *below* it (or in a later file) compiles with no
diagnostic and concatenates a null string pointer at startup: **segmentation fault**. A
scalar forward read is worse because it is silent: `LET derived = base * 2 + other` with
`other` in a later file prints `20`, not `27`.

A second symptom of the same gap: `infer_binding_types`
(`src/ir/lower/typing.rs:infer_binding_types`) is one pass in declaration order, so a
forward read of a binding whose type is *inferred* (`LET xs = [1, 2, 3]`) finds no entry in
`binding_types` and the reading binding is typed `Unknown`. That `Unknown` is never
reported at its origin; the user sees only a downstream `TYPE_CALL_ARGUMENT_MISMATCH`
"argument type(s) (Unknown)" or `TYPE_UNKNOWN_VALUE` on an unrelated line in `main`
(`.ai/codegen-invariants.md`, "Left unchecked in a type check means `Unknown`").

**The single correct behavior a fix produces:** a top-level initializer that names a
top-level binding of the same project which initializes after it (later declaration in the
same file, or any declaration in a later file in the display-path order) is a located
compile error at the reading binding, naming both bindings — direct reads and reads
through a call are both forward reads, but a *function body* reading a global is not an
initializer and stays legal (the `later` contrast below is wrong only because the call
sits in an initializer). No zeroed slot is ever observable by user code.

References:

- `mfb spec language modules-and-packages` — "Within one project, bindings initialize in
  source-file order, then declaration order within each file."
- `mfb spec language bindings-and-scope` — "No implicit declaration" / "Initialization":
  a binding "starts at" its initializer's value; there is no uninitialized `LET`.
- `mfb spec memory program-startup` — step 4 "Global initializer"; "The global-slot clear
  zero-initializes these regions."
- bugs/completed/bug-613 — ordered *packages* dependencies-first and explicitly left the
  intra-project order untouched ("Within one project the declaration order is untouched",
  `src/ir/package.rs:order_bindings_dependencies_first` doc comment).
- bugs/completed/bug-612 — "Initialization ORDER (a top-level read of a global that is
  initialized later) is bug-613 and is not fixed here." bug-613 fixed only the package case.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

### A. Heap-typed forward read: segfault

```
IMPORT io
LET a = b + 1
LET b = 5
LET s = t & "!"
LET t = "hello"
LET viaFn = readLater()
LET later = 99
FUNC readLater() AS Integer
  RETURN later
END FUNC
FUNC main AS Integer
  io::print(toString(a) & " " & toString(b))
  io::print(s & " " & t)
  io::print(toString(viaFn) & " " & toString(later))
  RETURN 0
END FUNC
```

- Observed: builds clean (`Wrote executable to ./build/g5.out`); running it:
  `Segmentation fault: 11` (exit 139), no output.
- Expected: a compile error at line 2 (`a` reads `b`, declared line 3), line 4 (`s` reads
  `t`), line 6 (`viaFn` calls `readLater`, whose body reads `later`, line 7) — or, at the
  very least, no process fault.

Same with a list: `LET first = collections::get(items, 0)` / `LET items = ["x", "y"]` →
builds clean, `Segmentation fault: 11`.

### B. Scalar forward read across files: silent wrong value

`src/main.mfb`:
```
IMPORT io
LET base = 10
LET derived = base * 2 + other
FUNC main AS Integer
  io::print(toString(derived) & " " & toString(other))
  RETURN 0
END FUNC
```
`src/other.mfb`:
```
LET other = 7
```

- Observed: builds clean; prints `20 7`.
- Expected: `27 7`, or a compile error at `derived`. (`main.mfb` sorts before `other.mfb`,
  so `other` initializes after `derived` and `derived` reads the zeroed slot.)

### C. Forward read of an inferred binding: unreported `Unknown`

```
IMPORT io
LET n = len(xs)
LET xs = [1, 2, 3]
FUNC main AS Integer
  LET k AS Integer = n
  io::print(toString(k))
  RETURN 0
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:5 error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined
                 Initializer for binding `k` does not have a known type.
  ```
  Line 2, the forward read, is not reported. With `io::print(toString(n))` directly the
  only report is `TYPE_CALL_ARGUMENT_MISMATCH … argument type(s) (Unknown)` on that line.
  A `WITH p { x := 5 }` over a later `LET p = Pt[1, 2]` behaves the same (`r.x` is
  `Unknown`, two mismatch reports in `main`, nothing at the `WITH`).
- Expected: one located error at line 2 naming `n` and `xs`.

Contrast (works): the same programs with the declarations reordered so every read is
backward — `LET b = 5` before `LET a = b + 1` — print `6 5`, `hello! hello`, `99 99`,
and `3`. A function body reading a global declared later in the file (`readLater`
called from `main`, not from an initializer) is correct.

## Root Cause

- `src/resolver/resolution/mod.rs:resolve_binding` resolves the initializer expression
  against the full global table with an empty `locals` map; no "declared/initialized
  before" relation exists for top-level bindings, so a forward read resolves like a
  backward one.
- `src/ir/lower/typing.rs:infer_binding_types` is a single pass over files then items; a
  read of a later inferred binding finds nothing in `context.binding_types`, so
  `expression_type` returns `None` and the reader is `Unknown` with no report (symptom C).
- `src/target/shared/nir/lower.rs:lower_global_initializer` emits the stores in
  `ir.bindings` order; `src/ir/package.rs:order_bindings_dependencies_first` reorders only
  across *packages* ("Within one project the declaration order is untouched"). The slot
  read is a load from a region the startup clear zeroed, so a `String`/`List` read is a
  null pointer dereference in the first helper that touches it (symptom A), and an
  `Integer` read is `0` (symptom B).

## Goal

- A top-level initializer that reads (directly, or through any function it calls whose
  body reads) a top-level binding of the same project that initializes after it is a
  located compile error at the reading binding, naming both bindings. (Recommended rule
  name: `SYMBOL_TOP_LEVEL_FORWARD_REFERENCE`; owner to confirm. The call-mediated case
  needs a reachability walk over the callee bodies, as the `TRAP`-reads-a-local rule
  already does for locals.)
- A forward read of an inferred binding never types `Unknown`: the diagnostic above is
  the root report, and `binding_types` never silently lacks a declared binding.

### Non-goals (must NOT change)

- The documented order itself (file display-path order, then declaration order) and the
  package dependencies-first order of bug-613.
- Reads of a global from a *function body* (not an initializer) in any order.
- Do NOT "fix" by reordering bindings dependencies-first silently within a project: the
  spec defines the order, and a cycle (`LET a = b` / `LET b = a`) would still need the
  diagnostic.

## Blast Radius

- `src/resolver/resolution/mod.rs:resolve_binding` — fixed by this bug (add the order check).
- `src/ir/lower/typing.rs:infer_binding_types` — fixed by this bug (never leave a declared
  binding untyped; depends on the resolver refusing the forward read first).
- `src/ir/package.rs:order_bindings_dependencies_first` — unaffected (package layer).
- `tests/rt-behavior/scope/*` globals fixtures — all backward reads (`grep -L` for the
  forward pattern needed in Phase 1); unaffected.

## Fix Design

In the resolver, while walking a file's items in order, keep the set of top-level
bindings already declared (across files in display-path order). When resolving a
top-level initializer, every `Identifier` that resolves to a `Global` not in that set is
the forward-reference error. For call-mediated reads, compute per-function "globals read
transitively" once (callgraph is already built for DCE,
`tests/rt-behavior/functions/callgraph-dce-rt`) and apply the same check to every global
a called function reaches. Reject the lambda/function-value case the same way when the
callee is a named function; a call through a function *value* in an initializer can be
checked conservatively by the same transitive set of the lambda body.

Rejected: ordering bindings by dependency inside a project — changes a spec'd contract
and cannot handle cycles; emitting a runtime "uninitialized" trap — turns a static
property into a startup failure.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add `tests/syntax/scope/top-level-forward-reference-invalid` with the three
      forward reads of repro A (same file; later file; through a call) and C, each
      expecting one located error at the reading binding.
- [ ] Add `tests/rt-behavior/scope/top-level-initializer-order-rt` with the reordered
      (backward) programs and their outputs as the contrast guard.
- [ ] Audit every fixture under `tests/` with a top-level initializer for an existing
      forward read (any would be a fixture relying on the zero slot).

Acceptance: the new syntax test fails (no diagnostic today, segfault at run); the audit
list is written into this file.
Commit: —

### Phase 2 — the fix

- [ ] Resolver order check in `resolve_binding` (+ transitive callee walk).
- [ ] `infer_binding_types`: assert/report rather than silently skip a missing type.
- [ ] Spec: `mfb spec language modules-and-packages` and `bindings-and-scope` state the
      forward-reference rule and its rule code; `mfb man` guide topic on globals if any.

Acceptance: Phase 1 tests pass; contrast fixture unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all` and `scripts/test-accept.sh` (new rule code
      appears in the rules table golden).

Acceptance: only the intended goldens move.
Commit: —

## Validation Plan

- Regression test(s): the two fixtures above.
- Runtime proof: repro A and B rebuilt; A no longer builds, B no longer builds; the
  reordered programs run and print the expected values.
- Doc sync: the two spec topics named in Phase 2.
- Landing gate: `cargo test --test rules_table`, the syntax and rt-behavior harnesses for
  `scope/`, `scripts/artifact-gate.sh`.
- Full tier: scheduled background run.

## Open Decisions

- Rule code name and whether a forward read *through a call* is rejected (recommended:
  yes, it is the only way to make the `viaFn` segfault impossible) or documented as
  undefined. (Owner.)

## Summary

The risk is in the transitive-call walk (false positives on a function that reads a
later global but is never called from an initializer are impossible if the walk starts
only from initializers; false negatives through function values need the conservative
rule). Untouched: the documented initialization order and bug-613's package ordering.
