# bug-1862: at `-O3`, recovery-region simplification deletes a function-level `TRAP` whose body has a `FOR` loop, so a `FOR` increment overflow (or the `Fixed`-bound conversion) skips the handler and kills the program

> **Cause (coordinator, phase 28; same family as bug-1863).** Rule: the optimizer's "cannot raise" oracle may only say "cannot" for what lowering provably never raises; a `FOR` raises `ErrOverflow` on its per-iteration `counter + step` and on the bound conversion into a `Fixed` counter.
> Place: `src/optimizer/opt1/recovery.rs:op_cannot_raise`: `NirOp::For` falls to the `_` arm which checks only the `start/end/step` leaves and the body.
> Fix: model what `lower_numeric_for` (`codegen/engine/control/builder_control/loops.rs`) and `numeric_value_as` raise: a numeric `FOR` is not "cannot raise" unless its counter arithmetic provably cannot overflow (fold the proof into the one oracle, no per-repro cases); `WHILE`/`DO`/`IF` over pure values and `FOR EACH` stay removable (doc non-goal).
> Deletes: nothing.

Last updated: 2026-11-15
Effort: small (<1h)
Severity: HIGH
Class: Correctness (`-O3` changes an error the program handles into an uncaught one; exit 0 becomes exit 255)

Status: Fixed (bug-staging-47, phase 28)
Regression Test: tests/runtime/rt_optimizer_levels_agree.rs:a_for_loop_keeps_its_function_trap (both repros in one program, built at `-O0`..`-O3`, stdout, stderr and exit status exact); unit test `opt1::recovery::tests::a_numeric_for_keeps_the_handler_unless_its_increment_provably_fits`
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

## Fix

Measured cause: the Cause note holds. With the main compiler (`/tmp/main-dbg-target/release/mfb`
via `MFB_TEST_EXE`) the regression program prints `9223372036854775806` and then dies at `-O3`
with the uncaught `7-705-0010` at `src/main.mfb:5:1`, exit 255; `-O0`..`-O2` run both handlers.

- `NirOp::for_increment(counter, step, loc)` is now the one construction of the `counter + step`
  node a numeric `FOR` evaluates after every iteration. `lower_numeric_for` lowers it over the
  counter's read (it built the same `Binary Add` inline, so the emitted code is unchanged).
- `recovery::op_cannot_raise` gives a numeric `FOR` one more condition,
  `for_counter_cannot_raise`: the header's two unspelled evaluations must provably not raise.
  The start/bound conversion into the counter type is absent only when `start`, `end` and `step`
  are constants of the counter's type. The increment is safe when the same node over the
  counter's extreme, `end + step`, folds without trapping (`constant_folding::
  folds_without_trapping`, the checked domain the runtime computes in): the increment runs only
  after an iteration the bound test admitted, and nothing but the increment writes the counter (a
  source assignment is `TYPE_ASSIGN_REQUIRES_MUT`), so it never passes `end`. Anything else (a
  run-time bound, a `Fixed`/`Float` counter, which the folder never folds) keeps the handler.
- A first version without the constant proof (every numeric `FOR` keeps its handler) failed the
  existing unit test `opt_recovery::a_handler_guarding_only_pure_statements_of_every_kind_is_dropped`
  (`src/codegen/builtins/tests/opt_recovery.rs`, from ae99ef359e): its region holds `FOR i = 0 TO 9
  STEP 1`, which cannot overflow. The test was right, so the proof went into the oracle and the test
  is unchanged and passes.

Measured with the fix: every level prints `9223372036854775806`, `handler: 77050010`, `-1`, `1`,
`handler: 77050010`, `-1`, exit 0 (the test above). `WHILE`/`DO`/`IF` over pure values, `FOR EACH`
and a constant `FOR` whose last increment fits stay removable (the row's unit tests, incl.
`a_numeric_for_keeps_the_handler_unless_its_increment_provably_fits`: end `n` keeps, end
`i64::MAX` keeps, end `i64::MAX - 1` drops).

Spec: no topic changes (the `-O` row's contract is restored; `mfb spec language control-flow`
§10 already states the increment and conversion raises).

Goldens expected to move: none expected. Only `-O3` output changes, and only for a function whose
function-level `TRAP` guards a body of pure value flow that contains a numeric `FOR` over a
non-constant bound, a non-`Integer`/`Byte` counter, or a constant bound whose last increment
overflows; the native goldens are built at the default level (`scripts/test-accept.sh`'s level
note).
