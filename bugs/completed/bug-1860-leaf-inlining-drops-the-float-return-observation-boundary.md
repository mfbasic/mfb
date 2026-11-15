# bug-1860: leaf-function inlining removes a `Float` helper's return boundary: at `-O1`+ an overflow to infinity no longer raises, and the helper's product gets fused into the caller's `+`/`-`

> **Cause (coordinator, phase 28).** Rule: plan-17 / `.ai/codegen-invariants.md` "`Checked` is the observation boundary for a `Float`": a Float call result is checked at its boundary and is an opaque operand to the caller's arithmetic (no FMA contraction across it).
> Place: `src/optimizer/opt1/inline.rs:leaf_of`/`inline_call`/`substitute`: a leaf with a `Float` result (`is_word_scalar` includes Float) is replaced by its bare expression, which removes the return boundary; the caller's `fuse_scalar_fma` then fuses across it.
> Fix: restore the boundary where the call is replaced: the inlined Float result must still be observed (finiteness) and be opaque to contraction exactly like a bound local, through the existing observation node/mechanism, or (if none exists) do not inline a Float leaf whose body is more than a literal or parameter read. Measure both at -O1..-O3 on the two repros; prefer the one that keeps the inlining win for Integer/Byte/Boolean leaves untouched (doc non-goal).
> Deletes: nothing.

Last updated: 2026-11-15
Effort: small (<1h)
Severity: HIGH
Class: Correctness (`-O1` and `-O0` print different results; an error the spec requires goes missing)

Status: Fixed (bug-staging-47, phase 28)
Regression Test: tests/runtime/rt_optimizer_levels_agree.rs:an_inlined_float_leaf_keeps_its_return_finiteness_check (repro 1) and :an_inlined_float_leaf_product_is_not_contracted_into_the_caller (repro 2 plus an `Integer` leaf `twice` that stays inlined); built at `-O0`..`-O3`, stdout, stderr and exit status exact
Found by: bug hunt 2026-11-11 (S)

The Level-1 row "Leaf function inlining" (`src/optimizer/opt1/inline.rs`) swaps a call to a
one-expression helper (`FUNC f(x AS Float) AS Float  RETURN <expr>`) for the helper's
expression. A `Float` *return* is an observation boundary (`mfb spec language types`,
the `Float` finiteness rule: a check fires where a `Float` is "... returned, passed as an
argument ..."). Once inlined, the helper's result is just an unnamed intermediate in the
caller, so the boundary is gone. That changes behavior in two ways:

1. **A raise disappears.** If the helper's result is non-finite and the caller only
   compares it (a comparison is not a boundary), `-O0` raises `ErrFloatOverflow` at the
   helper's `RETURN`, but `-O1`/`-O2`/`-O3` take the branch and keep going.
2. **The answer changes.** The helper's `x * y`, now unnamed, meets the caller's `- c`,
   and the mandatory single-use `a * b ± c` contraction (§types: "Contraction is part
   of this contract, not an optimization — it is not affected by `-O`") turns it into
   one fused multiply-add. That rounds once instead of twice, so `-O1` prints a
   different number than `-O0`.

`.ai/codegen-invariants.md` "A pass belongs on the `-O` dial only if it can't change a
value or a trap" is the rule broken here.

**Correct behavior:** every optimization level gives the `-O0` result. The inlined
expression is still checked for finiteness where the call returned, and it never
becomes a contraction operand the call could not have been.

References:

- `mfb spec tooling cli-reference` (`src/docs/spec/tooling/07_cli-reference.md`, the `-O` row): "Every level is behavior-preserving, so the level changes only the emitted code, never a program's observable results".
- `mfb spec language types` (`src/docs/spec/language/04_types.md`, the `Float`
  finiteness rule and the contraction paragraph).
- `mfb spec language error-model` §8 rule 11 ("a `Float` expression keeps exactly the
  observation boundaries it has").
- `src/optimizer/opt1/inline.rs` module doc ("What stays the same, and why"). It argues
  that operators and trap locations are preserved, but never mentions the return
  boundary.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q -O<N> .`, macOS aarch64).

Repro 1, the missing raise:

```
IMPORT io

FUNC big(x AS Float) AS Float
  RETURN x * 1.0e308
END FUNC

FUNC main() AS Nothing
  LET a AS Float = 10.0
  IF big(a) > 1.0 THEN
    io::print("compared")
  END IF
END FUNC
```

- Observed `-O0`: `Error: 7-705-0015` / `Message: Floating-point arithmetic overflowed to
  infinity.` / `Location: src/main.mfb:4:12`, exit 255.
- Observed `-O1`, `-O2`, `-O3`: prints `compared`, exit 0.
- Expected: the `-O0` result at every level.

Repro 2, the changed value:

```
IMPORT io

FUNC sq(x AS Float) AS Float
  RETURN x * x
END FUNC

FUNC main() AS Nothing
  LET a AS Float = 1.0 + 1.0 / 1073741824.0
  LET one AS Float = 1.0
  LET r AS Float = sq(a) - one
  LET t AS Float = r * 1073741824.0 * 536870912.0
  io::print(toString(t, 20))
END FUNC
```

- Observed `-O0`: `1073741824.00000000000000000000` (`sq` rounds `a*a` to `1 + 2^-29`).
- Observed `-O1`, `-O2`, `-O3`: `1073741824.50000000000000000000` (fused `a*a - 1`
  keeps the `2^-60` term).
- Expected: `1073741824.00000000000000000000` at every level.

Contrast: under a `TRAP` (`LET r AS Boolean = big(a) > 1.0 TRAP(e) ... RECOVER FALSE`)
the trapped call becomes a `CallResult`, which `inline_call` skips. That case runs the
handler at every level.

## Root Cause

`src/optimizer/opt1/inline.rs:leaf_of` accepts a `Float` result
(`is_word_scalar` includes `ParameterType::Float`). `inline_call`/`substitute` then
replace the `Call` with the bare expression. Nothing marks where the old return
boundary was: the call's result went through the return-path finiteness check and was
an opaque operand to the caller's arithmetic, and the substituted `Binary` tree is
neither. The caller's FMA contraction (`fuse_scalar_fma`,
`src/codegen/compiler/opt/fma_fusion.rs`) then sees `a * b - c` and fuses it.

Hypotheses for the fix (not verified): (a) do not inline when the result is `Float`
and the body is anything but a literal or parameter read; or (b) wrap the substituted
expression in an observing node, so it is checked for finiteness and blocked from
contraction exactly like a bound local.

## Goal

- Both repros print the `-O0` output at `-O0`..`-O3`.

### Non-goals (must NOT change)

- Inlining of `Integer`/`Byte`/`Boolean` leaves (brogue's `gi`), which has no
  observation question.
- The contraction contract itself (it is mandatory lowering, not a dial row).

## Blast Radius

- `src/optimizer/opt1/inline.rs:leaf_of` / `inline_call`: fixed by this bug.
- `Fixed`/`Money` leaves: no finiteness boundary; probably unaffected (guess, not
  measured).
- A `Float` *argument* inside the leaf body passed to a builtin (`math::abs(x * x)`)
  keeps its boundary, because the builtin call survives the inlining (not measured
  separately).

## Fix

Measured cause: the Cause note holds. With the main compiler (`/tmp/main-dbg-target/release/mfb`
via `MFB_TEST_EXE`) repro 1 prints `compared`, exit 0, at `-O1`..`-O3` and repro 2 prints
`1073741824.50000000000000000000` there; `-O0` raises `7-705-0015` at `src/main.mfb:4:12` and
prints `1073741824.00000000000000000000`.

The two fixes the Cause note offers, measured against the code:

- (b) "keep the boundary through the existing observation node": there is no such node. The one
  NIR node that observes a `Float` is `Checked { observe: true }`, which CAPTURES the error into
  a `Result` (the inline-`TRAP` desugar's operator twin), so wrapping the inlined expression in it
  would turn an error that propagates into one that is swallowed. The finiteness check lives in
  codegen (`observe_float`, called by the `RETURN`, a bind, an argument ...), not in a NIR node, and
  adding one is a new NIR vocabulary entry well beyond this bug.
- (a) do not inline a `Float` leaf whose return the boundary checks. Taken, with the boundary's own
  test: `leaf_of` declines a `Float`-returning leaf when `float_arith_node(body)` holds, the
  predicate `observe_float` asks at the `RETURN`. A body that predicate lets through (a literal, a
  parameter or global read, a builtin whose result is constrained finite) has nothing checked at
  the return and stays inlined; so does every `Integer`/`Byte`/`Boolean`/`Fixed`/`Money` leaf.
  Contraction opacity follows: a product can be fused only from a `*` node, which the predicate
  always reports.

Measured with the fix: both repros print the `-O0` output at `-O0`..`-O3` (the two tests above).
The `Integer` leaf keeps its inlining: on repro 2's program, `mfb build -O1 -v` reports `Leaf
function inlining: 2` with the main compiler (`sq` and `twice`) and `1` with the fix (`twice`).

Catalog prose (`mfb man optimizations`, the "Leaf function inlining" row): one sentence added,
"A helper that computes a `Float` result keeps its call, so that result is still checked where
the helper returns it." Spec: no topic changes (the `-O` row's contract is restored).

Goldens expected to move: none expected. A scan of the 69 fixtures carrying native goldens
(`.nir`/`.ncode`/`.nplan`/`.nobj`/`.mir`) for a one-line `Float` helper over scalar parameters with
an arithmetic body found none; the `.ast`/`.ir` goldens are pre-optimizer, and `.run` outputs
change only where a program depended on the miscompile.
