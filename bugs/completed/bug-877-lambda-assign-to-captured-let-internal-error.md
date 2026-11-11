# bug-877: a lambda assignment body targeting a captured `LET` reaches the NIR validator as an internal error

## Cause (coordinator, bug-staging-42)

**Rule:** assigning to a binding a lambda captured by value is the same user error as assigning any immutable
binding (`TYPE_ASSIGN_REQUIRES_MUT`, located at the assignment); the NIR validator never sees it first.
**Where:** captures lower to `IrOp::Bind { value: Capture }` (`src/ir/lower/expression.rs`), which
`src/ir/verify/ops.rs` deliberately leaves out of `muts`, so `check_assign_target` stays silent; the
lambda-site check `check_closure_captures` (`src/ir/verify/compat.rs`) only rejects a by-value capture of a MUT.
Only `src/target/shared/validate/body.rs` catches it.
**Fix changes:** the assignment-target check knows a capture's mutability comes from its source binding, and
reports `TYPE_ASSIGN_REQUIRES_MUT` for a captured LET, without double-reporting the escaping-MUT case that already gets
`TYPE_LAMBDA_CAPTURE_UNSUPPORTED`. Also fix shape's "not a local binding" `TYPE_UNKNOWN_VALUE` for a top-level LET
target in `src/ir/shape/expressions.rs` if it fires here. A top-level MUT global target is outside this doc: if the fix
would decide it, STOP and report. **Deletes:** nothing; the validator check stays as an invariant.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed (bug-staging-42, agent A; top-level target settled by the coordinator, below)
Regression Test: tests/syntax/functions/lambda-assign-captured-let-invalid

The grammar's assignment-bodied lambda (`LAMBDA(a AS Integer) -> n = a`) whose target `n` is a
captured immutable `LET` is not diagnosed by the verifier. The build instead dies late with the
unstructured `error: NIR assignment targets immutable local 'n'` — no rule code, no source location.
The same happens inside the sanctioned non-escaping position
(`collections::forEach(xs, LAMBDA(x AS Integer) -> total = total + x)` with `LET total`).

Correct behavior: a located `TYPE_ASSIGN_REQUIRES_MUT` ("Binding `n` is immutable and cannot be
assigned"), exactly what the same lambda assigning its own parameter already reports.

References:

- src/docs/spec/language/19_grammar.md `lambda` production: "the `ident = expr` body mutates a captured MUT binding and yields Nothing".
- src/docs/spec/language/06_functions.md (Closures: capture `LET` by value; `MUT` only in the forEach non-escaping position).
- Found during B05 hardening (grammar + diagnostics sampling).

## Failing Reproduction

```
FUNC main() AS Nothing
  LET n = 5
  LET f = LAMBDA(a AS Integer) -> n = a
END FUNC
```

- Observed: `error: NIR assignment targets immutable local 'n'` (build rc=1, no diagnostic header).
- Expected: `main.mfb:3 error[2-203-0048 TYPE_ASSIGN_REQUIRES_MUT] ...`.

Contrast (measured): `MUT n` + same lambda → `TYPE_LAMBDA_CAPTURE_UNSUPPORTED` (correct);
`LAMBDA(a AS Integer) -> a = 3` → `TYPE_ASSIGN_REQUIRES_MUT` (correct); a top-level `LET g` as the
target → `TYPE_UNKNOWN_VALUE` "Assignment target `g` is not a local binding" (located, though
misleading); `MUT total` under `collections::forEach` compiles and runs (`6`).

## Root Cause

The mutability check for an assignment target runs on the lambda's own scope (parameters, own
bindings); a captured outer binding is not looked up, so nothing rejects it until
`src/target/shared/validate/body.rs` (the NIR validator, "NIR assignment targets immutable
local") — a backend invariant check whose message is not a diagnostic.

## Goal

- An assignment-bodied lambda whose target resolves to a captured immutable binding (local or top-level `LET`) is rejected with a located `TYPE_ASSIGN_REQUIRES_MUT`.

### Non-goals (must NOT change)

- The forEach by-reference `MUT` capture keeps working; escaping `MUT` capture stays `TYPE_LAMBDA_CAPTURE_UNSUPPORTED`.

## Blast Radius

- Top-level `LET` target case (`TYPE_UNKNOWN_VALUE` "not a local binding") — same family, wrong rule; fix together.

## Resolution (bug-staging-42, agent A)

**Rule restored (captured locals).** A capture's mutability is its source binding's:

- `src/ir/lower/expression.rs` (the `Lambda` arm): a capture's `IrOp::Bind.mutable` is now whether the captured
  binding is `MUT` (`context.mutable_locals`), not the by-ref proof. By-ref captures are always of a `MUT`, so their
  flag is unchanged; a by-value `LET` capture stays `false`; only an escaping by-value `MUT` capture (already rejected)
  changes, to `true`.
- `src/ir/verify/ops.rs`: a capture bind with `mutable = false` now enters `muts`, so `check_assign_target` reports
  `TYPE_ASSIGN_REQUIRES_MUT` at the assignment. A `MUT` capture stays out of `muts`: the lambda site judges it
  (`check_closure_captures` -> `TYPE_LAMBDA_CAPTURE_UNSUPPORTED` when escaping), so it is never reported twice.
  The NIR validator's check stays as the invariant.
- **The source-binding fact itself was wrong** (found while fixing, measured): `context.mutable_locals` was never
  reset between functions, and a `LET` never cleared an earlier `MUT` of the same name. So `FUNC other` declaring
  `MUT total` made `main`'s `LET total` capturable by reference in a `forEach` action, and the lambda silently wrote
  the `LET` (the probe printed `6`, pre-fix build). `lower_function` (`src/ir/lower/decls.rs`) now scopes the set
  to the function, and `LowerContext::note_binding_mutability` (`src/ir/lower/mod.rs`, called from the two `Bind`
  sites) records the binding now in scope (a local may not shadow a live one, `SYMBOL_DUPLICATE_LOCAL`, so the
  latest binding of a name is the one in scope). The fixture covers it (`sameNameElsewhere`).

Specs: `language/06_functions` (Closures). Man: `mfb man lambda` ("What is not possible").

**RED -> GREEN.** Pre-fix build: the repro failed with `error: NIR assignment targets immutable local 'n'` (no rule,
no location), and the same-name probe compiled and printed `6 1`. With the fix the fixture reports four located
`TYPE_ASSIGN_REQUIRES_MUT` (lines 9, 14, 17, 32). `tests/syntax/functions/lambda-mut-capture-invalid` still reports
exactly its six diagnostics (no double report for escaping `MUT`), and `tests/rt-behavior/functions/byref-capture-rt`
still prints `total=6` (the `forEach` by-reference `MUT` capture works).

**Top-level target (coordinator ruling, bug-staging-42): settled by the documented contract.** `LET g = 1` (top level) with `LAMBDA(a AS Integer) -> g = a` still reports
`TYPE_UNKNOWN_VALUE` "Assignment target `g` is not a local binding" (measured; a top-level `MUT h` target reports the
same). Making it `TYPE_ASSIGN_REQUIRES_MUT` means resolving a lambda's assignment target to a top-level binding, which
decides the top-level `MUT` case too (a lambda writing a global): outside this doc. Note `mfb man lambda` already
says "An assignment-bodied lambda may only assign a local binding", which the current diagnostic matches. Owner
question: keep `TYPE_UNKNOWN_VALUE` for any top-level target (then this Goal line is satisfied for locals only), or
resolve top-level targets (then decide whether a top-level `MUT` may be assigned from a lambda)?

**Expected golden moves (not regenerated).** `.ir` goldens move only where a lambda captures a binding by value
whose source is `MUT` (rejected programs, which emit no `.ir`) or where the stale cross-function `MUT` made a
capture by-ref (`LocalRef` -> by-value copy, `Bind.mutable` true -> false); none measured in the test-fast tier.

**Coordinator ruling (2026-11-11).** `mfb man lambda` already states the contract: "An assignment-bodied lambda may
only assign a local binding". A top-level target, `LET` or `MUT`, is therefore rejected, and it already is, with a
located `TYPE_UNKNOWN_VALUE` "Assignment target `g` is not a local binding" (measured by agent A). The bug, an
unlocated internal error from the NIR validator, no longer reproduces for any target. Whether a lambda may write a
top-level `MUT` would be a new feature, not this bug.
