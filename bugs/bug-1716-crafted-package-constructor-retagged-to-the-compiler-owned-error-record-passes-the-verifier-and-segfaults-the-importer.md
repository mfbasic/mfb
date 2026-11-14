# bug-1716: a crafted package whose `Constructor` node names the compiler-owned `Error` (or `ErrorLoc`) record passes the merged-IR verifier with no arity or argument-type check; the importer builds an ill-formed Error record and segfaults

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: HIGH
Class: Security (type confusion in decoded package IR accepted by the verifier → importer segfault / malformed record)

Status: Open
Regression Test: src/ir/verify/tests/ — a function whose body is `RETURN Error[... args whose count or types do not match the Error record ...]` (a non-`error()` origin) is rejected with a located `PACKAGE_BINARY_REPRESENTATION_VERIFY_*`/`TYPE_CONSTRUCTOR_*`; plus the end-to-end `ctor_err.mfp` package from this doc refused at build.

Found by: bug hunt 2026-11-11 (a8)

The merged-IR verifier re-establishes the semantic invariants codegen would otherwise
trust, because "a crafted `.mfp` carries hand-serialized IR that never passed any source
check" and "a computed node's self-reported type is never taken on faith" (`mfb spec
package verifier-rules`). The spec's own list promises "Type correctness — … call/
**constructor argument types** …" and "Arity & shape — … **exact constructor arity** (records
have no field defaults)".

`src/ir/verify/compat.rs:check_constructor` enforces neither for a constructor naming a
**compiler-owned record that is absent from the project records table**, specifically
`Error` and `ErrorLoc`. The function's structure is:

1. `is_opaque_builtin` / `read_only_record_type` — reject opaque/read-only records. But
   `src/ir/verify/mod.rs:read_only_record_type` lists only `term::is_read_only_record`,
   `net.Address`, and `audio.AudioDevice`; **`Error`/`ErrorLoc` are not in it**. (By design:
   its sibling comment at the `read_only_record_type` call notes that "lowering itself emits
   `Constructor{Error}` for the `error()` builtin … so on the IR a user `Error[..]` is
   indistinguishable from a legitimate synthesized one", so the read-only rule deliberately
   does *not* fire on `Error`.)
2. `if !self.records.contains_key(type_)` — if the type is not a project record, the code
   reports only when it is a known UNION/ENUM, and **returns silently otherwise** ("an
   unknown name is left alone (could be a builtin record)"). `Error`/`ErrorLoc` are
   compiler-owned, not in `self.records`, and not unions/enums, so this is the branch taken:
   **every subsequent check — arity, per-field argument type — is skipped.**

Net effect: a one-byte (type-name) retag of any legitimate `Constructor` to `Error` — or an
`error()`'s own `Constructor{Error}` with its arguments altered — is accepted by the
verifier with no arity or argument-type reconciliation. Native lowering then builds an Error
record whose fields are laid out from mismatched arguments (e.g. an Integer where the Error's
String `message` pointer belongs), and a later read of that record dereferences a
pointer-shaped integer — a segfault.

**The single correct behavior a fix produces:** a `Constructor{Error}`/`Constructor{ErrorLoc}`
whose arity or argument types do not match the compiler-owned record's real field list is a
located verifier refusal and the build exits 1 (the `error()`-origin constructors lowering
legitimately emits still verify and run unchanged).

References:

- `mfb spec package verifier-rules` — "Type correctness — … constructor argument types …";
  "Arity & shape — … exact constructor arity (records have no field defaults)"; "a computed
  node's self-reported type is never taken on faith".
- `src/ir/verify/compat.rs:check_constructor` (the `!self.records.contains_key(type_)` silent
  return), `src/ir/verify/mod.rs:read_only_record_type` (Error/ErrorLoc absent).
- Sibling type-confusion family: bug-1713 (`Call`→`CallResult`), bug-1714
  (`UnionExtract` on a non-union). This is the Constructor-node analogue.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64),
`MFB_HOME=/tmp/bughunt/irverify2/home`.

Leaf package `rich` (`/tmp/bughunt/irverify2/pkgR/src/lib.mfb`, built `mfb build -q .`)
exports, among others:

```
EXPORT TYPE Rect
  w AS Integer
  h AS Integer
  tag AS String
END TYPE

EXPORT FUNC mkRect(a AS Integer, b AS Integer) AS Rect
  RETURN Rect[w := a, h := b, tag := "q"]
END FUNC

EXPORT FUNC mustPos(n AS Integer) AS Integer
  IF n < 0 THEN FAIL error(77050002, "negative")   ' a legitimate Constructor{Error}
  RETURN n
END FUNC
```

Crafting (`/tmp/bughunt/irverify2/tools/irsub.py`, built on the earlier hunters'
`tools/mfp.py`/`mkhdr.py`/`fixabi.py`): in the IR section (id 16) retag the `mkRect` body's
`Constructor` type string from `Rect` to `Error` (the arg-count byte is left at 3; the Error
record's own field types differ from Rect's, and no check compares them), then re-stamp
`packageBinaryHash` and the ABI_INDEX sigHash. Crafted file: `ctor_err.mfp`. The importer
(`/tmp/bughunt/irverify2/ri`) calls `rich::mkRect(2, 9)` then reads `r.w`/`r.h`/`r.tag`:

```
$ mfb build -q . && ./build/appRI.out          # original rich.mfp
Wrote executable to ./build/appRI.out
15
2
2,9q
...                                             # mkRect prints "2,9q"
$ cp ctor_err.mfp packages/rich.mfp && mfb build -q . ; echo rc=$?
uses rich - [Unsigned]
Wrote executable to ./build/appRI.out
rc=0                                            # verifier + build accept it
$ ./build/appRI.out ; echo rc=$?
15
2
rc=139                                          # SIGSEGV reading the Error record as a Rect
$ mfb pkg verify
rich @ 1.0.0 : OK (1.0.0) [Unsigned]            # the verifier reports OK
```

- Observed: build succeeds, `pkg verify` reports OK, the importer segfaults (rc 139) when it
  reads the record `mkRect` returned.
- Expected: build refused at the merged-IR verifier (a located `TYPE_CONSTRUCTOR_*` /
  `PACKAGE_BINARY_REPRESENTATION_VERIFY_*`: the `Error` constructor's arguments do not match
  its field list), exit 1.

Contrast: the same retag to another *project* record (`Circle`, which IS in `self.records`)
is caught today — `TYPE_CONSTRUCTOR_ARITY_MISMATCH` / `TYPE_CONSTRUCTOR_ARGUMENT_MISMATCH`.
Only the compiler-owned `Error`/`ErrorLoc` names, absent from the records table, slip the
whole check.

## Root Cause

`src/ir/verify/compat.rs:check_constructor`: the `if !self.records.contains_key(type_)` guard
returns without a diagnostic for any name that is neither a project record nor a known
UNION/ENUM. `Error`/`ErrorLoc` are compiler-owned records not registered in `self.records`,
and `src/ir/verify/mod.rs:read_only_record_type` does not list them, so a `Constructor{Error}`
reaches neither the read-only rejection nor the arity/argument-type checks. `infer_type`
subsequently reports the constructor's `type_` (`Error`) for downstream consumers, so the
fabricated record is indistinguishable from a real one until it is dereferenced.

## Goal

- A crafted `Constructor{Error}`/`Constructor{ErrorLoc}` whose arity or argument types do not
  match the compiler-owned record is refused at build with a located verifier diagnostic.

### Non-goals (must NOT change)

- The `Constructor{Error}`/`Constructor{ErrorLoc}` that lowering emits for `error()`/`FAIL`
  and the trap machinery keeps verifying and running unchanged.

## Blast Radius

- `check_constructor`'s compiler-owned-record path. Register `Error`/`ErrorLoc`'s field lists
  (code/message/… ) in a table the constructor check can reconcile against, or reject any
  user-reachable `Constructor{Error|ErrorLoc}` whose arguments do not match the one shape
  lowering emits.
- Audit the other compiler-owned records reachable as a `Constructor` name the same way.

## Fix Design

Give the verifier the field list of the compiler-owned `Error`/`ErrorLoc` records (the same
layout `ir::shape` lowers) and run the existing arity + argument-type reconciliation against
it, so a mismatched `Constructor{Error}` is rejected while the `error()`-shaped one passes.

## Validation Plan

- Regression test(s): a verify unit test plus the end-to-end `ctor_err.mfp` package.
