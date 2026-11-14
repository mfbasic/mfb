# bug-1717: the merged-IR verifier trusts an inferred (`explicit_type: false`) binding's stored type and never reconciles it against the value, so a crafted package that retags the value to a differently-typed node passes the verifier and segfaults the importer

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: HIGH
Class: Security (type confusion in decoded package IR accepted by the verifier → importer segfault)

Status: Open
Regression Test: src/ir/verify/tests/ — a `Bind { explicit_type: false, type_: #Result OF Integer, value: Call{…}:Integer }` (and the sibling `Bind { explicit_type:false, type_: Error, value: ResultIsOk{…}:Boolean }`) is rejected with a located `PACKAGE_BINARY_REPRESENTATION_VERIFY_TYPE`; plus the end-to-end `cr2call.mfp` / `rerr2isok.mfp` packages from this doc refused at build.

Found by: bug hunt 2026-11-11 (a8)

The merged-IR verifier re-establishes the invariants codegen trusts because "a crafted
`.mfp` carries hand-serialized IR that never passed any source check" and "a computed
node's self-reported type is never taken on faith" (`mfb spec package verifier-rules`). The
spec promises "Type correctness — … assignment types …" and "binding/parameter
well-formedness where it survives lowering".

But `src/ir/verify/ops.rs` (the `IrOp::Bind` arm) gates the binding/value reconciliation on
the binding's own `explicit_type` flag:

```rust
// Only an explicit `AS T` annotation can disagree with
// the initializer; an inferred type is the initializer's
// type by construction (matches the former source checker).
if !range_errored && *explicit_type {
    self.check_binding_type(name, type_, value, locals);
}
```

That "by construction" premise holds for *source-lowered* IR, but it is exactly what a
decoded, attacker-controlled package can violate: the wire format stores the binding's
`type_` string and its value independently (`src/ir/binary/op_codec.rs`: `put_str(type_)` …
`put_opt_value(value)` … `put_bool(explicit_type)`). A crafted package can keep a binding's
trusted stored `type_` while retagging its value to a node that produces a *different* type,
with `explicit_type: false`. The verifier skips `check_binding_type` entirely, so the lie is
never caught; `src/ir/verify/env.rs:infer_type` and native lowering then act on the stored
binding type, operating on the value's real (incompatible) representation — a segfault.

Two one-byte retags of the TRAP desugar demonstrate it (both binds are inferred,
`explicit_type: false`, measured below):

1. The inline-TRAP result temp `Bind { name: "$trap_res2", type_: "#Result OF Integer",
   value: CallResult{mustPos}, explicit_type: false }`. Retag the value's tag byte
   `CallResult` (7) → `Call` (6): the value now produces a bare `Integer`, but the trusted
   stored type is still `#Result OF Integer`, and the downstream `ResultIsOk`/`ResultValue`/
   `ResultError` read an `Integer` as a `Result`.
2. The handler binding `Bind { name: "e", type_: "Error", value: ResultError{$trap_res2},
   explicit_type: false }`. Retag the value's tag byte `ResultError` (13) → `ResultIsOk`
   (11): the value now produces a `Boolean` (`ResultIsOk`'s fixed
   `annotated_parameter_type`), bound to an `Error`-typed name, and the handler's
   `e.code` reads a record field off a `Boolean`.

Each is accepted and segfaults. (Note the retagged *values* here carry fixed or stored
annotations that `check_binding_type` *would* catch if it ran — `ResultIsOk` → `Boolean`,
`Call{mustPos}` → its stored `Integer` — so the **only** thing letting them through is the
`explicit_type` gate.)

**The single correct behavior a fix produces:** an inferred binding whose stored `type_` is
not compatible with its value's derivable type is a located verifier refusal and the build
exits 1; a well-formed inferred binding (stored type == value type, as source lowering
always emits) still verifies and runs unchanged.

References:

- `mfb spec package verifier-rules` — "Type correctness — … assignment types …";
  "binding/parameter well-formedness where it survives lowering"; "a computed node's
  self-reported type is never taken on faith".
- `src/ir/verify/ops.rs` (the `IrOp::Bind` arm, the `*explicit_type` gate on
  `check_binding_type`); `src/ir/binary/op_codec.rs` (`type_` and `explicit_type` are
  independent wire fields); `src/ir/value.rs:annotated_parameter_type`
  (`ResultIsOk` → `Boolean`, `ResultError` → `Error`).
- Sibling type-confusion family: bug-1713 (`Call`→`CallResult`), bug-1714 (`UnionExtract`
  on a non-union), bug-1716 (`Constructor{Error}`). This is the binding-reconciliation hole:
  those cover value-node annotations; this covers the binding's trusted inferred type.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64),
`MFB_HOME=/tmp/bughunt/irverify2/home`.

Leaf package `rich` (`/tmp/bughunt/irverify2/pkgR/src/lib.mfb`, built `mfb build -q .`)
exports:

```
EXPORT FUNC mustPos(n AS Integer) AS Integer
  IF n < 0 THEN FAIL error(77050002, "negative")
  RETURN n
END FUNC

EXPORT FUNC safe(n AS Integer) AS Integer
  LET v = mustPos(n) TRAP(e)
    RECOVER e.code
  END TRAP
  RETURN v
END FUNC
```

`safe` lowers to the inline-TRAP chain: `$trap_res2 = CallResult{mustPos}` (an inferred bind
typed `#Result OF Integer`), `ResultIsOk($trap_res2)`, `ResultValue{$trap_res2}`, and the
handler's `e = ResultError{$trap_res2}` (an inferred bind typed `Error`). Crafting flips one
tag byte in the IR section (id 16) and re-stamps `packageBinaryHash` + the ABI_INDEX sigHash
(`/tmp/bughunt/mfpfuzz/tools/mkhdr.py`, `fixabi.py`):

- `cr2call.mfp`: payload offset 5740, `CallResult` (0x07) → `Call` (0x06).
- `rerr2isok.mfp`: payload offset 5919, `ResultError` (0x0d) → `ResultIsOk` (0x0b).

The importer (`/tmp/bughunt/irverify2/ri`) calls `rich::safe(5)` / `rich::safe(-1)`:

```
$ mfb build -q . && ./build/appRI.out             # original rich.mfp
...
5 77050002                                        # safe(5)=5, safe(-1)=errcode
$ cp cr2call.mfp packages/rich.mfp && mfb build -q . ; echo rc=$?
Wrote executable to ./build/appRI.out
rc=0                                              # verifier + build accept it
$ ./build/appRI.out ; echo rc=$?
...
xy                                                # output stops before safe()
rc=139                                            # SIGSEGV
$ cp rerr2isok.mfp packages/rich.mfp && mfb build -q . && ./build/appRI.out ; echo rc=$?
...
xy
rc=139                                            # same, via the ResultError->ResultIsOk retag
$ mfb pkg verify
rich @ 1.0.0 : OK (1.0.0) [Unsigned]              # the verifier reports OK for both
```

Measured `explicit_type` bytes (both `0` = inferred), from decoding the Bind ops:
`$trap_res2` bind value ends at payload 5781, `explicit_type` byte at 5781 = `0`; the `e`
bind value ends at payload 5935, `explicit_type` byte = `0`.

- Observed: build succeeds, `pkg verify` reports OK, `safe(...)` segfaults (rc 139).
- Expected: build refused at the merged-IR verifier (a located
  `PACKAGE_BINARY_REPRESENTATION_VERIFY_TYPE`: the binding's stored type disagrees with its
  value), exit 1.

Contrast: the same divergence on an *explicit* binding (`explicit_type: true`) is caught
today by `check_binding_type`; only inferred bindings skip the check.

## Root Cause

`src/ir/verify/ops.rs` (`IrOp::Bind` arm): `check_binding_type` runs only when
`*explicit_type`, on the premise that an inferred binding's stored type equals its value's
type "by construction". On decoded package IR the stored `type_` and the value are
independent attacker-controlled wire fields, so the premise is false: a retagged value whose
derivable type diverges from the trusted stored type is never reconciled, and
`infer_type`/native lowering act on the stored type.

## Goal

- An inferred binding whose stored `type_` is incompatible with its value's derivable type is
  refused at build with a located verifier diagnostic.

### Non-goals (must NOT change)

- A well-formed inferred binding (stored type == value type, as source lowering emits) keeps
  verifying and running unchanged. `$`-prefixed temps are still reconciled by type, not
  exempted by name.

## Blast Radius

- Every `IrOp::Bind` with `explicit_type: false` in decoded package IR — the inline-TRAP
  desugar's `$trap_res`/`$trap_val`, the `TRAP(e)` handler binding, match-arm bindings, and
  every ordinary inferred `LET`/`MUT`. Reconciling the stored type against the value for
  inferred binds too (skipping only when the value type is genuinely underivable) closes it.

## Fix Design

Run `check_binding_type` for inferred bindings as well, comparing the stored `type_` against
`infer_type(value)` and skipping only when the value's type is genuinely underivable
(`Unknown`/`None`) — mirroring the documented validation limit. Keep the explicit-only path
for the *literal-coercion* leniencies if those must stay source-only.

## Validation Plan

- Regression test(s): a verify unit test per symptom plus the two end-to-end packages.
