# bug-1713: a crafted package whose IR `Call` node is retagged `CallResult` passes the merged-IR verifier; the importer silently reads the `Result` representation as the success value (`sum2(3, 4)` prints `0`, a `String` call returns empty)

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: HIGH
Class: Security (type confusion in decoded package IR accepted by the verifier → silently miscompiled importer)

Status: Open
Regression Test: (proposed) `src/ir/verify/tests/` — a function whose body is `RETURN CallResult{target: f, type_: Integer}` (or `LET p = CallResult{…, type_: Point}` then `p.x`) is rejected with `PACKAGE_BINARY_REPRESENTATION_VERIFY_TYPE`; plus the end-to-end `wrap_cr_add.mfp` package from this doc refused at build

Found by: bug hunt 2026-11-11 (b6)

The merged-IR verifier exists because "a crafted .mfp carries hand-serialized IR that never
passed any source check, so this pass re-establishes the semantic invariants codegen would
otherwise trust", and "a computed node's self-reported type is never taken on faith". A
`CallResult` (IR value tag 7) is the inline-`TRAP` form of a call: it yields a
`Result OF T`, with `type_` annotated as the success type `T` ("`type_` is the **success**
type (the `T` of `Result OF T`)", `src/ir/value.rs`). Changing one byte of a package's IR —
a plain `Call` (tag 6) to `CallResult` (tag 7) — produces IR in which a `Result` value is used
directly where `T` is expected (returned, bound to a `T` local, passed as an argument, field
read). The verifier accepts it (the annotation `T` matches the callee's declared return, which
is all `check_call_result_type` compares) and native lowering treats the `Result`
representation as the `T` value. The importer builds cleanly and computes garbage.

**The single correct behavior a fix produces:** the verifier types a `CallResult` node as
`Result OF T` for every consumer that is not a Result consumer (`ResultIsOk`/`ResultValue`/
the TRAP desugar's binding), so a `CallResult` in a `T` position is a
`PACKAGE_BINARY_REPRESENTATION_VERIFY_TYPE` refusal and the build exits 1.

References:

- `mfb spec package verifier-rules` — "Merge-time semantic verification"; "A Call/CallResult
  node must agree with the callee's declared return type"; "Type correctness — … call/
  constructor argument types, return types, assignment types …".
- `src/ir/value.rs` `IrValue::CallResult` / `Checked` doc comments (success-type annotation
  convention).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64),
`MFB_HOME=/tmp/bughunt/mfpfuzz/home`. Packages (all plain, unsigned, built by `mfb build`):

- `geo` (`/tmp/bughunt/mfpfuzz/pkgA`): `mk(x, y = 7) AS Point`, `add(a, b) AS Point`,
  `greet(n) AS String`.
- `wrap` (`/tmp/bughunt/mfpfuzz/pkgB`):
  `EXPORT FUNC sum2(x, y) AS Integer` = `LET p = geo::add(geo::mk(x, 0), geo::mk(y, 0))` /
  `RETURN p.x`.
- `wrapc` (`/tmp/bughunt/mfpfuzz/pkgC`): `EXPORT FUNC hi(n) AS String` =
  `LET s = geo::greet(n)` / `RETURN s & "!"`.

Crafting: in the IR section (id 16) flip the tag byte before the `Call` to `geo.add`
(`wrap` IR offset 144), `geo.mk` (offset 160), or `geo.greet` (`wrapc` IR offset 113) from
`0x06` to `0x07`, re-stamp `packageBinaryHash` (`tools/mkhdr.py:rebuild`) and the ABI_INDEX
sigHash the reader asks for (`tools/fixabi.py`). Importers call `wrap::sum2(3, 4)` /
`wrapc::hi("bob")`:

```
$ mfb build -q . && ./build/appWB.out          # original wrap.mfp
Wrote executable to ./build/appWB.out
7
$ cp wrap_cr_add.mfp packages/wrap.mfp && mfb build -q . && ./build/appWB.out
uses geo - [Unsigned]
uses wrap - [Unsigned]
Wrote executable to ./build/appWB.out
0
$ cp wrap_cr_mk.mfp packages/wrap.mfp && mfb build -q . && ./build/appWB.out
Wrote executable to ./build/appWB.out
4
$ ./build/appWC.out                              # original wrapc.mfp
hello, bob constant-string-pool-entry!
$ cp wrapc_cr.mfp packages/wrapc.mfp && mfb build -q . && ./build/appWC.out
Wrote executable to ./build/appWC.out
!
```

The same retag inside a LINK wrapper (`nat`'s `sqlver()` body, `RETURN sql::libversion()`,
IR offset 76) prints `481059930112` instead of `3043002`.

- Observed: build succeeds; wrong values (`0`, `4`, `""`, `481059930112`).
- Expected: build refused at the merged-IR verifier
  (`PACKAGE_BINARY_REPRESENTATION_VERIFY_TYPE: … CallResult used as Point`), exit 1.

Contrast: retagging the annotation instead (a `Call` to `greet` annotated `Integer`) is caught
by `check_call_result_type` (bug-162); deep or invalid structures are caught by the decoder.

## Root Cause

`src/ir/value.rs:IrValue::annotated_parameter_type` returns `type_` for `CallResult` — the
success type `T` — and the verifier's type inference (`src/ir/verify/env.rs` `infer_type`,
used by return/assignment/argument/member-access checks) appears to trust that, so a
`CallResult` is indistinguishable from a `Call` of the same callee wherever its value is
consumed (guess on the exact inference site; the measured outcome is that none of the return,
binding, argument or member-access checks fire). `src/ir/verify/compat.rs:check_call_result_type`
compares only the annotation against the callee's declared return type. Nothing checks that a
`CallResult` appears only where its `Result` is consumed.

## Goal

- All four crafted packages are refused at build with a located verifier diagnostic.

### Non-goals (must NOT change)

- Source-compiled inline-`TRAP` IR (which uses `CallResult` legitimately) keeps verifying and
  running unchanged.

## Blast Radius

- `IrValue::CallResult` consumers in `src/ir/verify/` — fixed by this bug.
- `IrValue::Checked` (tags 22/23) — same success-type annotation convention; same hazard
  likely (a `Checked` wrapping a value in a `T` position) — not measured; audit with the fix.

## Fix Design

Give the verifier a distinct inferred type for `CallResult`/`Checked` (`Result OF T`) and
allow it only in the positions the TRAP desugar emits (the `ResultIsOk` test / the hidden
result local), or add a structural rule rejecting `CallResult`/`Checked` anywhere else.

## Validation Plan

- Regression test(s): the verify unit test plus the end-to-end package.
- Runtime proof: rerun the four reproductions.
- Doc sync: `verifier-rules` — list the CallResult placement rule.
