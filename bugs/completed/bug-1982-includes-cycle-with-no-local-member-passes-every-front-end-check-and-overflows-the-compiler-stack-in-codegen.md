# bug-1982: an `INCLUDES` cycle between unions with no local member passes every front-end check and aborts the compiler with a native stack overflow in codegen (regression of bug-194); a cycle that does have a local member is reported as a misleading `TYPE_DUPLICATE_VARIANT`

> **Cause (coordinator, phase 34).** Rule: an `INCLUDES` cycle is refused in the front end as bug-194 refused it in `ir/lower/mod.rs:expanded_union_variants` (a `visiting` set on the path); no later stage may recurse unguarded, and bug-1568's ONE expansion (`src/ir/union_includes.rs:expand_union`, cycle-guarded) is the shared walk.
> Place: `src/codegen/engine/function/function_lowering/local_analysis.rs:expanded_nir_union_variants` recurses through `type_.includes` with no `visiting` set (reached from `module_analysis/mod.rs` and `validation/validation.rs` for every union type in the module); and no front-end check rejects a cycle between unions that have no local member (`src/resolver/resolution/mod.rs`, the `TypeDeclKind::Union` arm).
> Fix: (1) a located front-end diagnostic for the cycle (look for the existing cycle code from bug-194 first), (2) `expanded_nir_union_variants` walks through the shared `expand_union` instead of its own recursion (delete its recursion). The doc's other form (a cycle that does have a local member) must also end in a located error, never a stack overflow.
> Deletes: the private recursion in `local_analysis.rs`.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (compiler crash; invalid program never diagnosed)

Status: Fixed (bug-staging-53, agent B)
Regression Test: tests/syntax/types/union-includes-cycle-invalid (program 1), union-includes-cycle-three-invalid (program 2), union-includes-cycle-used-invalid (program 3), union-includes-cycle-member-invalid (program 4); each golden is one located `TYPE_UNION_INCLUDE_CYCLE` and exit 1. Unit tests `ir::verify::tests::union_include_cycles::*`

Found by: bug hunt 2026-11-11 (f8)

`UNION X INCLUDES Y` / `UNION Y INCLUDES X`, where neither union declares a local member,
builds past the resolver, the IR verifier and lowering (each of which has a cycle guard that
silently short-circuits the cycle) and reaches native codegen, where
`expanded_nir_union_variants` has no guard and recurses until the compiler thread overflows
its stack: `thread 'mfb' (…) has overflowed its stack / fatal runtime error: stack overflow,
aborting`, exit 134. The program never receives a diagnostic. The same happens for a
three-union cycle and when a fourth, used union includes the cycle. bug-194 fixed exactly
this crash in IR lowering (`src/ir/lower/mod.rs:expanded_union_variants`) and asked for "a
real include-cycle diagnostic"; neither the diagnostic nor the guard reached the codegen copy.

When the cycle *does* have a local member (`UNION X INCLUDES Y` + `A` / `UNION Y INCLUDES
X`) the member is seen twice through the cycle and the resolver reports
`TYPE_DUPLICATE_VARIANT` "Member type `A` in UNION `X` conflicts with a member included from
UNION `Y`" — a message that names a conflict that does not exist (Y declares nothing) and
hides the real defect, the cycle.

**The single correct behavior a fix produces:** an `INCLUDES` cycle is rejected once, at the
declaring union, with a located diagnostic that names the cycle (for example "UNION `X`
includes itself through UNION `Y`"), for every shape — with or without local members, used
or not — and the compiler exits 1.

References:

- `./mfb spec language types` §4.3 — "INCLUDES creates a new closed union whose member set is
  the included union's members plus the members declared locally"; a cycle has no such set.
- `bugs/completed/bug-194-union-include-cycle-overflow.md` — the same crash in IR lowering,
  fixed 2026-07-15 with a `visiting` guard; its Fix Design asked for an include-cycle
  diagnostic in the front end, which was never added.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64; repo HEAD
at the time of writing 57f6705b0e).

Program 1 (`/tmp/bughunt/unions/inc5/src/main.mfb`):

```
IMPORT io
UNION X INCLUDES Y
END UNION
UNION Y INCLUDES X
END UNION
FUNC main() AS Nothing
  io::print("hi")
END FUNC
```

- Observed (verbatim):
  ```
  thread 'mfb' (226525484) has overflowed its stack
  fatal runtime error: stack overflow, aborting
  ```
  exit 134 (SIGABRT). No diagnostic, no location.
- Expected: one located error at line 2 naming the include cycle; exit 1.

Program 2 (`inc7`): three unions `X INCLUDES Y`, `Y INCLUDES Z`, `Z INCLUDES X`, all
memberless — same abort. Program 3 (`inc8`): program 1 plus `UNION W INCLUDES X` / `A` and a
`main` that binds `LET w AS W = A[1]` and matches it — same abort.

Program 4 (`inc3`, the cycle with a local member):

```
IMPORT io
TYPE A
  a AS Integer
END TYPE
UNION X INCLUDES Y
  A
END UNION
UNION Y INCLUDES X
END UNION
FUNC main() AS Nothing
  LET v AS X = A[1]
  MATCH v
    CASE A(x) : io::print(toString(x.a))
  END MATCH
END FUNC
```

- Observed: `./src/main.mfb:6 error[2-203-0030 TYPE_DUPLICATE_VARIANT]: union variant is
  declared more than once` / `Member type `A` in UNION `X` conflicts with a member included
  from UNION `Y`.` (exit 1). `Y` declares no member; the only defect is the cycle.
- Expected: the include-cycle diagnostic at line 5 (and no `TYPE_DUPLICATE_VARIANT`, which
  is a consequence of walking the cycle, not a second defect).

Contrast (same HEAD): `UNION X INCLUDES X` / `A` is also reported as `TYPE_DUPLICATE_VARIANT`
("conflicts with a member included from UNION `X`") — the self-include is at least named. A
diamond (`Top INCLUDES L, R` where both include `Base`) is correctly `TYPE_DUPLICATE_VARIANT`
"provided by both included UNION `L` and included UNION `R`" (`/tmp/bughunt/unions/inc2`),
and an acyclic chain `UA INCLUDES UB INCLUDES UC` builds and runs (`inc1` prints `A1 B2 C3`).

Backtrace of program 1 (lldb, every frame identical):
`mfb::codegen::engine::function::function_lowering::local_analysis::expanded_nir_union_variants`.

## Root Cause

`src/codegen/engine/function/function_lowering/local_analysis.rs:expanded_nir_union_variants`
recurses through `type_.includes` with no `visiting` set — the exact shape bug-194 fixed in
`src/ir/lower/mod.rs:expanded_union_variants`. It is reached from
`src/codegen/engine/analysis/module_analysis/mod.rs` (the per-type loop near `for variant in
expanded_nir_union_variants(module, &type_.name)`) and
`src/codegen/engine/validation/validation.rs` for every union type in the module, so the
unions do not even have to be used.

Nothing upstream rejects the cycle. `src/resolver/resolution/mod.rs` (the `TypeDeclKind::Union`
arm) resolves each include name and checks local duplicates only; the transitive expansion in
`src/ir/verify/types.rs:expanded_union_variant_names`,
`src/ir/verify/env.rs:collect_union_variants`, `src/ir/shape/declarations.rs` (inner
`expanded_variants`) and `src/ir/lower/mod.rs:expanded_union_variants` each carry a
`visiting`/`seen` guard that returns an empty set on re-entry — so a memberless cycle looks
like an empty union everywhere, and a cycle with a member looks like a duplicate (program 4):
`src/ir/verify/types.rs:check_union_include_conflicts` sees `A` arrive once from the local
list and once through `Y → X`, and reports it as an include conflict.

## Goal

- Programs 1–4 each produce exactly one located include-cycle diagnostic at the first union
  of the cycle (in declaration order) and exit 1.
- No native stack overflow for any `INCLUDES` graph.

### Non-goals (must NOT change)

- Acyclic chains and the diamond rule (`TYPE_DUPLICATE_VARIANT` for a member reached by two
  includes) are unchanged.
- `TYPE_UNION_INCLUDE_REQUIRES_UNION` for a non-union include is unchanged.

## Blast Radius

- `src/codegen/engine/function/function_lowering/local_analysis.rs:expanded_nir_union_variants`
  — fixed by this bug (guard, so a verifier gap is never an abort).
- `src/ir/verify/types.rs` union checks (`check_union_include_conflicts` and its callers) —
  fixed by this bug (emit the cycle diagnostic before the conflict check, and skip the
  conflict check for a union on a cycle so program 4 reports one error).
- `src/ir/lower/mod.rs:expanded_union_variants`, `src/ir/shape/declarations.rs`,
  `src/ir/verify/env.rs:collect_union_variants` — guarded already; unaffected.
- `src/monomorph/lower/types.rs:collect_union_instantiations` (takes a `visited` set) and
  `src/monomorph/lower/mod.rs` (the `pending`/`seen` include walk) — guarded; unaffected.

## Fix Design

Add a rule `TYPE_UNION_INCLUDE_CYCLE` (registry row in `src/rules/table/type_check.rs`, spec
§4.3 sentence) and detect the cycle once in the IR verifier's type pass (DFS over `includes`
with an on-path set, reporting at the union where the path closes), then have the verifier
skip `check_union_include_conflicts` for any union on a reported cycle. Independently, give
`expanded_nir_union_variants` the same `visiting` guard as its IR twin so codegen can never
abort on a graph the verifier let through. Rejected: detecting the cycle in the resolver —
the resolver sees one file at a time and a cycle may cross files.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [x] Add `tests/syntax/types/union-includes-cycle-invalid` fixtures for programs 1, 2/3 and
      4; confirm programs 1–3 currently abort (exit 134) and program 4 reports
      `TYPE_DUPLICATE_VARIANT`.
- [x] Confirm the blast-radius list above by grepping every `.includes` walker.

Acceptance: fixtures fail for the documented reason.
Commit: —

### Phase 2 — the fix

- [x] Add the registry rule and the verifier cycle check; suppress the follow-on conflict
      report for unions on a cycle.
- [x] Guard `expanded_nir_union_variants`.
- [x] Spec §4.3: one sentence that an include cycle is `TYPE_UNION_INCLUDE_CYCLE`.

Acceptance: programs 1–4 each print one located error and exit 1; `inc1`/`inc2` unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Run the diagnostics-registry golden/sweep gates and the syntax-fixture tier.

Acceptance: landing tier green; no golden delta outside the new fixtures and the registry.
Commit: —

## Validation Plan

- Regression test(s): the three fixtures above.
- Runtime proof: `mfb build -q /tmp/bughunt/unions/inc5` exits 1 with the located error.
- Doc sync: spec §4.3 and the diagnostics registry.
- Landing gate: `scripts/test-accept.sh` syntax tier plus the registry citation sweep.
- Full tier: the scheduled background run.

## Open Decisions

- Report at the first union in declaration order vs. at every union on the cycle —
  recommended: once, at the first; the message lists the path.

## Summary

The risk is only in placing the new check before the conflict check so a cycle reports one
error rather than two. The codegen guard is mechanical and copies bug-194's fix.

## Outcome

- Cause note measured: (2) was already true at the branch base.
  `expanded_nir_union_variants` (`src/codegen/engine/function/function_lowering/local_analysis.rs`)
  walks through the shared `ir::union_includes::expand_union` since bug-1568 (`git log
  -S"expand_union(&union_name" -- …/local_analysis.rs` → e0017b19d7); no private recursion was
  left to delete. Programs 1–3 no longer overflow: at the base they BUILT AND RAN (exit 0, no
  diagnostic — `target/release/mfb build -q /tmp/bs53-b-1982/p{1,2,3}`), and program 4 reported
  the misleading `TYPE_DUPLICATE_VARIANT`. So the remaining defect was the missing diagnostic.
- No include-cycle rule existed (bug-194 asked for one and none was added:
  `grep -rn -i cycle src/rules/table/*.rs` finds only the recursive-record rule). New rule
  `TYPE_UNION_INCLUDE_CYCLE` `2-203-0156` (`src/rules/table/type_check.rs`, spec diagnostics
  rule-codes row), per this doc's Fix Design and its recommended Open Decision (once, at the first
  union in declaration order, the message naming the path).
- Fix: the ONE expansion, `src/ir/union_includes.rs:expand_union`, now records the include path
  from the root back to itself (`UnionExpansion::cycle`) where its existing on-path guard already
  stopped; `src/ir/verify/types.rs:check_type_declarations` asks it and reports a cycle once, at the first-declared union on it
  ("UNION `X` includes itself through UNION `Y`; an INCLUDES cycle has no member set.", or "UNION
  `X` includes itself."), and skips `check_union_include_conflicts` for every union on a cycle.
  It lives in the verifier, not the resolver, because a cycle may cross files (this doc's
  rejected alternative) — the verifier is the front end's second diagnostic pass, before codegen.
- GREEN: the 5 unit tests pass (`cargo test --release --bin mfb --
  ir::verify::tests::union_include_cycles`; 4 of them FAILED with the verifier change reverted);
  the four fixtures pass (`bash scripts/test-accept.sh target/release/mfb <tmp>
  'union-includes-cycle-*'` → 4 test(s) ran, passed); `types-union-include-conflict-invalid`
  (the diamond/local-duplicate rule) is unchanged (its golden diff is empty).
- Contract change, settled by this doc: `UNION X INCLUDES X` with a member, formerly
  `TYPE_DUPLICATE_VARIANT` ("conflicts with a member included from UNION `X`"), is now
  `TYPE_UNION_INCLUDE_CYCLE` "UNION `X` includes itself." (unit test
  `a_self_include_is_an_include_cycle`).
- Existing goldens expected to move: none. `grep -rl "conflicts with a member included" tests`
  finds only `types-union-include-conflict-invalid`, whose output is byte-identical; no fixture
  declares an include cycle. The spec rule-codes table gains a row (a doc, not a golden).
