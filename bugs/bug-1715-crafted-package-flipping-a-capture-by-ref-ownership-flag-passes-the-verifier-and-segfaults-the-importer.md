# bug-1715: a crafted package that flips a lambda `Capture` node's `by_ref` ownership flag (by-value → by-ref) passes the merged-IR verifier; the importer dereferences the captured scalar as a slot pointer and segfaults (memory-unsafe)

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: HIGH
Class: Security (crafted `.mfp` yields memory-unsafe code — arbitrary-pointer dereference — in an importer the format promises to verify) / Memory-safety

Status: Open
Regression Test: src/ir/verify/tests/ — a decoded closure whose body `Capture` node's `by_ref` flag disagrees with the `Closure` site's capture mode (a by-value `Local` capture read with `by_ref = true`, or a `LocalRef` read with `by_ref = false`) is rejected with a located verifier diagnostic; plus the end-to-end `feat_byref.mfp` package from this doc refused at build.

Found by: bug hunt 2026-11-11 (a7)

The merged-IR verifier exists to re-establish the invariants codegen trusts on
hand-serialized IR (`mfb spec package verifier-rules`). An `IrValue::Capture` (value tag 5)
reads a closure-environment slot; its `by_ref` bool decides whether the slot holds the
value directly (by-value capture) or a *pointer* to the parent binding's slot (a
non-escaping `MUT` by-ref capture) — "reads and writes deref through the slot pointer"
(`src/ir/value.rs:IrValue::Capture`). The flag is a per-node byte in the package IR and is
attacker-controlled.

The verifier never reconciles a reading `Capture` node's `by_ref` against how its slot was
actually populated at the `Closure` site. `src/ir/verify/compat.rs:check_closure_captures`
inspects only the `Closure`'s `captures` vector — deriving each entry's mode structurally
(`IrValue::Local` ⇒ by-value, `IrValue::LocalRef` ⇒ by-ref) — and checks the mutable-capture
and `ThreadWorker` rules there. Nothing checks the `Capture` nodes inside the lambda body.
So flipping one `Capture`'s `by_ref` from `false` to `true` makes the importer's codegen
treat a by-value scalar slot (e.g. an `Integer` holding `5`) as a pointer and dereference
it — an out-of-bounds / arbitrary read driven by the captured scalar's value. The build
succeeds, the verifier reports the package OK, and the importer segfaults (SIGSEGV).

**The single correct behavior a fix produces:** the verifier reconciles each body `Capture`
node's `by_ref` against the capture mode recorded at its `Closure` site (or the enclosing
function's capture-slot modes); a disagreement is a located verifier refusal and the build
exits 1.

References:

- `mfb spec package verifier-rules` — "A crafted `.mfp` carries hand-serialized IR that
  never passed any source check, so this pass re-establishes the semantic invariants codegen
  would otherwise trust"; "Arity & shape — … closure-`Capture` indices within their site's
  slot count" (the index is bounded; the `by_ref` mode is **not**).
- `src/ir/value.rs:IrValue::Capture` (`by_ref` deref convention),
  `src/ir/value.rs:IrValue::Closure`/`LocalRef`.
- `bugs/completed/bug-99-verify-capture-unbounded-in-non-closure-body.md` — the sibling
  `Capture` structural rule that *was* added (index/non-closure-body); the ownership-flag
  rule is the missing one.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64),
`MFB_HOME=/tmp/bughunt/irverify/home`.

Leaf package `feat` (`/tmp/bughunt/irverify/pkgF/src/lib.mfb`), built with `mfb build -q pkgF`:

```
EXPORT FUNC applyAdd(n AS Integer) AS Integer
  LET a = n
  LET f AS FUNC(Integer) AS Integer = LAMBDA(v AS Integer) -> v + a
  RETURN f(f(1))
END FUNC
```

`a` is a `LET` (immutable), so it is captured **by value**: the body's `Capture` node for
`a` carries `by_ref = false`. Flip that one byte to `1`, re-stamp `packageBinaryHash`
(`/tmp/bughunt/mfpfuzz/tools/mkhdr.py:rebuild`) and the ABI_INDEX sigHash (`tools/fixabi.py`).
Crafted file: `/tmp/bughunt/irverify/feat_byref.mfp` (in this build the `by_ref` byte sits at
IR-section offset 2282, immediately after the `Capture{index:0, type:"Integer"}` header).
Importer calls `feat::applyAdd(5)`:

```
$ mfb build -q .            # original feat.mfp
$ ./build/appWB.out
11                         # applyAdd(5) = f(f(1)), f(v)=v+5
...
$ cp feat_byref.mfp packages/feat.mfp && mfb build -q .
uses feat - [Unsigned]
Wrote executable to ./build/appWB.out
$ mfb pkg verify
feat @ 1.0.0 : OK (1.0.0) [Unsigned]     # verifier accepts the crafted package
$ ./build/appWB.out ; echo "exit=$?"
exit=139                   # SIGSEGV: the Integer 5 dereferenced as a slot pointer
```

- Observed: build succeeds, `pkg verify` reports OK, the importer exits 139 (SIGSEGV).
- Expected: build refused at the merged-IR verifier with a located diagnostic
  (capture-mode disagreement), exit 1.

Contrast: a `Capture` *index* past the closure's slot count is rejected (bug-99); a mutable
by-value capture at the `Closure` site is rejected (`TYPE_LAMBDA_CAPTURE_UNSUPPORTED`,
`check_closure_captures`). Only the body `Capture`'s `by_ref` mode is unchecked.

## Root Cause

`src/ir/verify/compat.rs:check_closure_captures` validates the `Closure` node's `captures`
list (mode derived from `Local` vs `LocalRef`) but never the `by_ref` on the `Capture`
(tag 5) nodes that read the environment inside the lambda body. No pass ties the reader's
mode to the writer's. Codegen then honors the crafted `by_ref = true` and emits a
deref-through-slot-pointer for a slot that actually holds a plain `Integer` ⇒ arbitrary
pointer read ⇒ SIGSEGV. The captured scalar's value is attacker-influenced, so this is a
controlled wild read, not merely a crash.

## Goal

- The crafted `feat_byref.mfp` is refused at build with a located verifier diagnostic.
- Legitimate `MUT` by-ref captures (e.g. bug-1961's foreach-action lambdas) keep verifying
  and running unchanged.

### Non-goals (must NOT change)

- The source-lowered capture ABI (env-slot layout, by-ref pointer convention) is untouched;
  only a verifier rule is added.

## Blast Radius

- `src/ir/verify/compat.rs:check_closure_captures` and the body-`Capture` walkers in
  `src/ir/verify/mod.rs` (`visit_capture_indices` near line 1485) — the index is bounded
  there; the `by_ref` mode must be reconciled alongside it. Fixed by this bug.
- Every `IrValue::Capture` consumer in native lowering trusts `by_ref` — latent, memory-unsafe
  until the verifier gates the flag.

## Fix Design

During capture verification, record each `Closure` site's per-slot capture mode
(`Local` ⇒ by-value, `LocalRef` ⇒ by-ref, keyed by env index), then, when walking the
lambda body, reject any `Capture{index, by_ref}` whose `by_ref` disagrees with the recorded
mode for that index — the same shape as the existing index-bound check (fall back to the
smallest observed count / skip when the site is ambiguous, so a legitimate program is never
rejected).

## Validation Plan

- Regression test(s): a verify unit test (a body `Capture` whose `by_ref` disagrees with its
  `Closure` site is rejected; a real by-value and a real `MUT` by-ref capture still pass)
  plus the end-to-end `feat_byref.mfp` package refused at build.
- Runtime proof: the crafted importer no longer builds; the original `applyAdd(5)` still
  prints `11`.
