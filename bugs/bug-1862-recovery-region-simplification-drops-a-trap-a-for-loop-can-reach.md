# bug-1862: at `-O3`, recovery-region simplification deletes a function-level `TRAP` whose body has a `FOR` loop, so a `FOR` increment overflow (or the `Fixed`-bound conversion) skips the handler and kills the program

> **Cause (coordinator, phase 28; same family as bug-1863).** Rule: the optimizer's "cannot raise" oracle may only say "cannot" for what lowering provably never raises; a `FOR` raises `ErrOverflow` on its per-iteration `counter + step` and on the bound conversion into a `Fixed` counter.
> Place: `src/optimizer/opt1/recovery.rs:op_cannot_raise`: `NirOp::For` falls to the `_` arm which checks only the `start/end/step` leaves and the body.
> Fix: model what `lower_numeric_for` (`codegen/engine/control/builder_control/loops.rs`) and `numeric_value_as` raise: a numeric `FOR` is not "cannot raise" unless its counter arithmetic provably cannot overflow (fold the proof into the one oracle, no per-repro cases); `WHILE`/`DO`/`IF` over pure values and `FOR EACH` stay removable (doc non-goal).
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: HIGH
Class: Correctness (`-O3` changes an error the program handles into an uncaught one; exit 0 becomes exit 255)

Status: Open
Regression Test: (proposed) tests/rt-behavior/optimizer/recovery-region-for-increment — both repros below must print the `-O0` output at `-O0`..`-O3`
Found by: bug hunt 2026-11-11 (S)

The Level-3 row "Recovery-region simplification" (`src/optimizer/opt1/recovery.rs`)
deletes a function-level `TRAP` when it can prove nothing in the guarded body raises.
The proof inspects only the values a statement holds (`own_values`), its `MATCH`
guards, and its nested bodies. A `FOR` loop raises in places that are not values:

- the **increment** (`ErrOverflow` when the counter steps past the type's range,
  `mfb spec language control-flow` §10: "a loop from the maximum Integer to that same
  value executes its body and then raises `ErrOverflow` on the increment");
- the **bound conversion** of a `Fixed` loop ("a `Float` or `Integer` operand of a
  `Fixed` loop outside the `Fixed` range raises `ErrOverflow` … attributed to the
  `FOR` location").

When `start`/`end`/`step` are literals or locals and the body is pure value flow, the
row decides the region "cannot raise" and removes the handler. At `-O3` the error then
propagates to the caller (here, out of `main`), where `-O0`..`-O2` run the handler and
return its value.

**Correct behavior:** a body containing a `FOR` is treated as able to raise (or the
increment/conversion is proven safe first), so the handler stays, and every level prints
the `-O0` output.

References:

- `mfb spec tooling cli-reference` (`-O` row): "Every level is behavior-preserving".
- `mfb spec language control-flow` §10 (counted-loop increment overflow and `Fixed`
  bound conversion, both attributed to the `FOR` location).
- `mfb spec language error-model` §8.6 rule 3 (the function-level trap is entered by a
  failure from the normal body, including a checked operator).
- `src/optimizer/opt1/recovery.rs` module doc: "all arithmetic, which is checked and
  raises `ErrOverflow`" is listed as excluded, yet the loop's own checked add is never
  seen.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q -O<N> .`, macOS aarch64).

Repro 1, the increment:

```
IMPORT io

FUNC lastIndex(n AS Integer) AS Integer
  MUT last AS Integer = 0
  FOR i = 9223372036854775806 TO n
    last = i
  NEXT
  RETURN last
TRAP(e)
  io::print("handler: " & toString(e.code))
  RETURN -1
END TRAP
END FUNC

FUNC main() AS Nothing
  io::print(toString(lastIndex(9223372036854775806)))
  io::print(toString(lastIndex(9223372036854775807)))
END FUNC
```

- Observed `-O0`, `-O1`, `-O2`: `9223372036854775806`, `handler: 77050010`, `-1`, exit 0.
- Observed `-O3`: `9223372036854775806`, then `Error: 7-705-0010` /
  `Location: src/main.mfb:5:1`, exit 255.
- Expected: the `-O0` output at every level.

Repro 2, the `Fixed` bound conversion (same shape):

```
IMPORT io

FUNC fixedLoop(n AS Integer) AS Integer
  MUT c AS Integer = 0
  FOR x = 1F TO n
    c = 1
  NEXT
  RETURN c
TRAP(e)
  io::print("handler: " & toString(e.code))
  RETURN -1
END TRAP
END FUNC

FUNC main() AS Nothing
  io::print(toString(fixedLoop(2)))
  io::print(toString(fixedLoop(9223372036854775807)))
END FUNC
```

- Observed `-O0`..`-O2`: `1`, `handler: 77050010`, `-1`, exit 0.
- Observed `-O3`: `1`, then uncaught `Error: 7-705-0010` at `src/main.mfb:5:1`, exit 255.
- Expected: the `-O0` output at every level.

Contrast: a body with a call or with explicit arithmetic (`last = i + 0`) keeps the
handler, because those are not `pure_non_trapping`.

## Root Cause

`src/optimizer/opt1/recovery.rs:op_cannot_raise` handles `Fail`, `Trap` and a
resource-closing `Bind` explicitly. Every other op, `NirOp::For` included, falls to the
`_` arm. That arm checks `own_values(op)` (for a `For`: the `start`/`end`/`step`
leaves, all `pure_non_trapping`) and recurses into the body. Nothing models the
per-iteration checked `counter + step`
(`src/codegen/engine/control/builder_control/loops.rs:lower_numeric_for`) or the bound
conversion into a `Fixed` counter (`numeric_value_as`), both of which raise
`ErrOverflow`.

## Goal

- Both repros print the `-O0` output at `-O0`..`-O3`.

### Non-goals (must NOT change)

- Removing a handler over a body that truly cannot raise (`WHILE`/`DO`/`IF` over pure
  values, a `FOR EACH`). The row's existing unit tests keep passing.

## Blast Radius

- `opt1::recovery::op_cannot_raise`: fixed by this bug.
- The loop rows (`fuse`, `fission`) already reason about the increment overflow
  explicitly (`plans::loops::locals_survive_a_raise`), so they are unaffected
  (inspected).
- A `Bind`/`Assign` of a `String`/collection `Local` deep-copies a block and can in
  principle raise `ErrOutOfMemory`, which `pure_non_trapping` also treats as unable to
  raise. Not measured, and probably out of reach in practice (guess).
