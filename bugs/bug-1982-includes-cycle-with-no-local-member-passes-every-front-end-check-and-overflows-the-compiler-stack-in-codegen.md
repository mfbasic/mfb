# bug-1982: an `INCLUDES` cycle between unions with no local member passes every front-end check and aborts the compiler with a native stack overflow in codegen (regression of bug-194); a cycle that does have a local member is reported as a misleading `TYPE_DUPLICATE_VARIANT`

> **Cause (coordinator, phase 34).** Rule: an `INCLUDES` cycle is refused in the front end as bug-194 refused it in `ir/lower/mod.rs:expanded_union_variants` (a `visiting` set on the path); no later stage may recurse unguarded, and bug-1568's ONE expansion (`src/ir/union_includes.rs:expand_union`, cycle-guarded) is the shared walk.
> Place: `src/codegen/engine/function/function_lowering/local_analysis.rs:expanded_nir_union_variants` recurses through `type_.includes` with no `visiting` set (reached from `module_analysis/mod.rs` and `validation/validation.rs` for every union type in the module); and no front-end check rejects a cycle between unions that have no local member (`src/resolver/resolution/mod.rs`, the `TypeDeclKind::Union` arm).
> Fix: (1) a located front-end diagnostic for the cycle (look for the existing cycle code from bug-194 first), (2) `expanded_nir_union_variants` walks through the shared `expand_union` instead of its own recursion (delete its recursion). The doc's other form (a cycle that does have a local member) must also end in a located error, never a stack overflow.
> Deletes: the private recursion in `local_analysis.rs`.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (compiler crash; invalid program never diagnosed)

Status: Open
Regression Test: tests/syntax/types/union-includes-cycle-invalid (three fixtures: two-union cycle with no local members, three-union cycle, cycle included by a used union; each expects one located include-cycle diagnostic and exit 1, never SIGABRT)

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

- [ ] Add `tests/syntax/types/union-includes-cycle-invalid` fixtures for programs 1, 2/3 and
      4; confirm programs 1–3 currently abort (exit 134) and program 4 reports
      `TYPE_DUPLICATE_VARIANT`.
- [ ] Confirm the blast-radius list above by grepping every `.includes` walker.

Acceptance: fixtures fail for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Add the registry rule and the verifier cycle check; suppress the follow-on conflict
      report for unions on a cycle.
- [ ] Guard `expanded_nir_union_variants`.
- [ ] Spec §4.3: one sentence that an include cycle is `TYPE_UNION_INCLUDE_CYCLE`.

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
