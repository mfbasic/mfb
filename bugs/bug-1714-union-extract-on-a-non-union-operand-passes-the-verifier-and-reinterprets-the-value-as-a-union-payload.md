# bug-1714: a crafted package whose `UnionExtract` node wraps a non-union operand (e.g. a `Result`) passes the merged-IR verifier; the importer reinterprets the value as a union payload and computes garbage (`safeDiv(10, 2)` prints `481060061200`)

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: HIGH
Class: Security (type confusion in decoded package IR accepted by the verifier → silently miscompiled importer; completes the bug-162/bug-404 extractor-reconciliation family)

Status: Open
Regression Test: src/ir/verify/tests/ — a function body whose `ResultValue`/value in a `T` position is retagged `UnionExtract` (operand is a `Result`/primitive, not a union) is rejected with `PACKAGE_BINARY_REPRESENTATION_VERIFY_TYPE`; plus the end-to-end `feat_ue.mfp` package from this doc refused at build.

Found by: bug hunt 2026-11-11 (a7)

The merged-IR verifier re-establishes the semantic invariants codegen would otherwise
trust, because "a crafted `.mfp` carries hand-serialized IR that never passed any source
check" and "a computed node's self-reported type is never taken on faith" (`mfb spec
package verifier-rules`). bug-162/bug-404 made the extractor/annotation family reconcile its
attacker-controlled annotation against the operand: `check_union_extract` was to reject a
`UnionExtract` whose variant annotation is not a member of the operand's union.

That reconciliation is **one-sided**: `src/ir/verify/compat.rs:check_union_extract` only
emits a rejection inside `if let Some(variants) = self.union_variants(&union_type)`, i.e.
only when the operand's inferred type is a *known union*. When the operand is **not** a
union — a `Result OF T`, a primitive, a record — `union_variants` returns `None` and the
check does nothing. `src/ir/verify/env.rs:infer_type` then reports the `UnionExtract`'s own
`type_` annotation (the extracted variant type) for every downstream consumer, so a
`UnionExtract` applied to a non-union operand is accepted and native lowering performs a
union-payload extraction on a value that is not a union — reading garbage (and, when the
non-union value is a pointer-carrying representation such as a `Result`, a leaked
pointer-shaped integer).

A one-byte retag of a bug-404-protected `ResultValue` (IR value tag 12, `{type_, value}`)
to `UnionExtract` (tag 10, identical layout) constructs exactly this node: the former
`ResultValue` now extracts a "union variant" from a `Result` operand.

**The single correct behavior a fix produces:** the verifier types a `UnionExtract` as its
variant `type_` only when the operand actually is a union carrying that variant; a
`UnionExtract` whose operand's inferred type is a derivable non-union is a
`PACKAGE_BINARY_REPRESENTATION_VERIFY_TYPE` refusal and the build exits 1. An operand whose
type genuinely cannot be derived (`Unknown`/`None`) is still left unchecked (the documented
validation limit).

References:

- `mfb spec package verifier-rules` — "a computed node's self-reported type is never taken
  on faith: each is reconciled against an independent source of truth"; "Type correctness —
  … union-wrap variant membership, and match-pattern typing"; "When a type cannot be
  reconstructed, the compatibility checks may skip the comparison".
- bug-162 (`check_union_extract`) and `bugs/completed/bug-404-verify-unreconciled-type-annotations.md`
  — the extractor/annotation reconciliation family this completes. bug-404 fixed
  `ResultValue`/`UnionWrap`/`WithUpdate`; the `UnionExtract` operand side is the remaining hole.
- `src/ir/value.rs:IrValue::UnionExtract` / `ResultValue` (both `{type_, value}`).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64),
`MFB_HOME=/tmp/bughunt/irverify/home`.

Leaf package `feat` (`/tmp/bughunt/irverify/pkgF/src/lib.mfb`), built with `mfb build -q pkgF`:

```
EXPORT FUNC safeDiv(a AS Integer, b AS Integer) AS Integer
  LET r = a / b TRAP(e)
    RECOVER -1
  END TRAP
  RETURN r
END FUNC
```

The inline `TRAP` lowers `r` through a `ResultValue` (tag 12) that extracts the success
`Integer` from the captured division. Retag that one byte to `UnionExtract` (tag 10),
re-stamp `packageBinaryHash` (`/tmp/bughunt/mfpfuzz/tools/mkhdr.py:rebuild`) and the
ABI_INDEX sigHash (`tools/fixabi.py`). Crafted file: `/tmp/bughunt/irverify/feat_ue.mfp`
(in this build the tag byte is IR-section offset 1749). Importer calls `feat::safeDiv(10, 2)`:

```
$ mfb build -q .            # original feat.mfp
Wrote executable to ./build/appWB.out
$ ./build/appWB.out
11
 
12
 
5                          # safeDiv(10, 2)
 
-1
 
pos
$ cp feat_ue.mfp packages/feat.mfp && mfb build -q . && ./build/appWB.out
uses feat - [Unsigned]
Wrote executable to ./build/appWB.out
11
 
12
 
481060061200               # safeDiv(10, 2)  <-- garbage
 
-1
 
pos
$ mfb pkg verify
feat @ 1.0.0 : OK (1.0.0) [Unsigned]     # verifier accepts the crafted package
```

- Observed: build succeeds, `pkg verify` reports OK, `safeDiv(10, 2)` returns
  `481060061200` (a pointer-shaped value — the `Result` representation read as a union payload).
- Expected: build refused at the merged-IR verifier
  (`PACKAGE_BINARY_REPRESENTATION_VERIFY_TYPE: UnionExtract operand is not a union`), exit 1.

Contrast: a `UnionExtract` whose operand *is* a known union but names a non-member variant
is caught today (bug-162). The sibling `ResultValue`/`UnionWrap`/`WithUpdate` annotation
lies are caught (bug-404). Only the `UnionExtract`-on-a-non-union-operand direction slips.

## Root Cause

`src/ir/verify/compat.rs:check_union_extract`: the membership rejection is nested under
`if let Some(variants) = self.union_variants(&union_type)`, so a non-union operand (where
`union_variants` is `None`) bypasses every check. `src/ir/verify/env.rs:infer_type` returns
the node's `annotated_parameter_type()` (the variant `type_`) for return/assignment/argument/
member checks, so the fabricated extraction is indistinguishable from a real one downstream.

## Goal

- The crafted `feat_ue.mfp` is refused at build with a located verifier diagnostic.
- Source-compiled `UnionExtract` (real `MATCH`/union narrowing) keeps verifying and running.

### Non-goals (must NOT change)

- An operand whose type is genuinely underivable (`Unknown`/`None`) stays unchecked (the
  documented validation limit), not a rejection.

## Blast Radius

- `src/ir/verify/compat.rs:check_union_extract` — fixed by this bug.
- `src/ir/verify/values.rs:check_result_value_type` — same one-sided shape: it reconciles
  only when the operand carries a `Result OF T`, so a `ResultValue` whose operand is a
  non-`Result` is likewise accepted (the mirror of this gap). Audit/measure with the fix.
- `IrValue::UnionWrap`/`Checked`/`CallResult` — annotation-trust siblings; `UnionWrap` is
  reconciled (bug-404), `CallResult`/`Checked` are the separate position gaps (bug-1713).

## Fix Design

Make `check_union_extract` reject when the operand's inferred type is a derivable non-union
(not merely a union missing the variant), mirroring bug-404's skip-if-unknown shape: derive
the operand type, and if it is `Some(t)` and `union_variants(t)` is `None` (and `t` is not
`Unknown`/empty), emit `PACKAGE_BINARY_REPRESENTATION_VERIFY_TYPE`.

## Validation Plan

- Regression test(s): a verify unit test (`UnionExtract` over a `Result`/primitive operand
  rejected; real union narrowing still accepted) plus the end-to-end `feat_ue.mfp` package
  refused at build.
