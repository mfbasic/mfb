# bug-1592: a `SUCCESS_ON`/`ERROR_ON`/`RETURN` expression over a floating-point value is silently wrong — a `CDouble`/`CFloat` ABI return reads the integer return register (`x0`), every float literal folds to `0`, and float slots compare as integer bit patterns

> **Cause (coordinator, phase 27).** Rule: `mfb spec language native-libraries` "Success gating": `SUCCESS_ON`/`ERROR_ON`/`RETURN` expressions are evaluated over integer slots and literals (`IrLinkExpr` has only `Int`/`Var`, `Compare` is an integer compare); a CDouble/CFloat return lives in the FP return register, which no expression can see.
> Place: no checker states it: `src/ir/verify/link.rs` (the LINK function checks), while `lower_link_thunk` binds the return name to the INTEGER return register regardless of `abi_return_ctype` and `src/ir/lower_link.rs:link_const_bits` folds a non-integer literal to 0 (`unwrap_or(0)`).
> Fix: the doc's own alternative: a float slot (CFloat/CDouble return or OUT) or a float literal inside a gate/RETURN expression is a located build diagnostic from `ir/verify/link.rs`; the bare `RETURN r` float path (finiteness gate) and integer gates stay as they are. Do NOT implement float comparison; and remove the silent `unwrap_or(0)` fold so no literal can reach it unvalidated.
> Deletes: the `unwrap_or(0)` fallback.

Last updated: 2026-11-14
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (error gates that never fire / fire at random; wrong Boolean results)

Status: Fixed (bug-staging-46, phase 27)
Regression Test: tests/syntax/native/native-link-expr-float-invalid (a CDouble ABI return in a computed RETURN and in ERROR_ON, a CFloat return in SUCCESS_ON, an OUT CDouble, an input CDouble, the literal `0.5`: each NATIVE_LINK_EXPR_FLOAT; `CONST a = 0.5` NATIVE_CONST_UNKNOWN_SLOT; a `2.5` BIND IN literal NATIVE_BIND_IN_INVALID; the bare `RETURN r` of a CDouble stays valid)
Found by: bug hunt 2026-11-11 (d5)

The LINK expression language (`SUCCESS_ON`, `ERROR_ON`, computed `RETURN`) is
integer-only in codegen, but the front end accepts float operands without complaint:

1. **The ABI return name of a floating-point return is bound to the wrong register.** The
   thunk stores `x0`/`rax` (the *integer* C return) to the status slot and maps the return
   name to that slot, while the actual `double` is in `d0`. So `SUCCESS_ON r > 0.5` on a
   `CDouble` return tests whatever the callee happened to leave in `x0` — the result
   depends on the callee's register allocation.
2. **Float literals fold to `0`** — in expressions and in `CONST` pins. `link_const_bits` parses the literal as `i64`/`u64`
   and falls back to `0`, so `0.5`, `100.0`, `-1.0` are all `0` — `RETURN r = 0.5` on a
   `CInt32` `r` of `0` is `TRUE`.
3. **`OUT CDouble` slots compare as raw bits** with signed integer compares, so even with
   (2) fixed, negative doubles would order wrongly.

Nothing is diagnosed. A binding that writes `ERROR_ON r < 0.0` to reject a negative
result, or `SUCCESS_ON r > 0.5`, builds clean and gates on garbage.

**Correct behavior:** either (preferred) floating-point slots and literals in LINK
expressions are evaluated as IEEE doubles (the return name reads `d0`, `CFloat` widened
first, literals keep their value, comparisons use `fcmp` semantics), or a float operand /
float literal in a LINK expression is a located build error. Silent integer evaluation is
never correct.

References:

- `mfb man link` — Result gates: "The condition is a Boolean expression over ABI slot
  names"; Native functions: "compute a value from the slots (RETURN status = 100 for a
  Boolean result)".
- `mfb spec language native-libraries` §17 — "Naming the result (`RETURN <expr>`) … the
  same expression language `SUCCESS_ON` uses".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64). Project
`/tmp/bughunt/link/r1592/` — vendored `libn.dylib` from `n.c` and `g.s`:

```c
int outdbl(double* o){ *o=3.25; return 0; }
int i32id(int a){ return a; }
```
```asm
_two_x0_zero:          ; double two_x0_zero(void) — returns 2.0, leaves x0 = 0
  fmov d0, #2.0
  mov x0, #0
  ret
_two_x0_neg:           ; double two_x0_neg(void)  — returns 2.0, leaves x0 = -1
  fmov d0, #2.0
  mov x0, #-1
  ret
```
```
LINK "n" AS n
  FUNC gtA() AS Boolean
    SYMBOL "two_x0_zero"
    ABI () AS r CDouble
    RETURN r > 1.0
  END FUNC
  FUNC eqA() AS Boolean
    SYMBOL "two_x0_zero"
    ABI () AS r CDouble
    RETURN r = 7.5
  END FUNC
  FUNC valB() AS Float
    SYMBOL "two_x0_neg"
    ABI () AS r CDouble
    ERROR_ON r < 0.0
    RETURN r
  END FUNC
  FUNC half(a AS Integer) AS Boolean
    SYMBOL "i32id"
    ABI (a CInt32) AS r CInt32
    RETURN r = 0.5
  END FUNC
  FUNC outGt() AS Boolean
    SYMBOL "outdbl"
    ABI (o OUT CDouble) AS st CInt32
    RETURN o > 100.0
  END FUNC
END LINK
FUNC main AS Integer
  io::print("2.0 > 1.0 -> " & toString(n::gtA()))
  io::print("2.0 = 7.5 -> " & toString(n::eqA()))
  io::print("0 = 0.5 -> " & toString(n::half(0)))
  io::print("3.25 > 100.0 -> " & toString(n::outGt()))
  io::print("2.0 with ERROR_ON r < 0.0 -> " & toString(n::valB()))
  RETURN 0
END FUNC
```

`mfb build -q . && ./build/r1592.out` (builds with no diagnostic):

- Observed:
  ```
  2.0 > 1.0 -> FALSE
  2.0 = 7.5 -> TRUE
  0 = 0.5 -> TRUE
  3.25 > 100.0 -> TRUE
  Thread:   0x00000000
  Error:    7-703-0008
  Message:  Native `LINK` binding call failed its `SUCCESS_ON` gate.
  Location: src/main.mfb:35:56
  ```
- Expected: `TRUE`, `FALSE`, `FALSE`, `FALSE`, `2.0 with ERROR_ON r < 0.0 -> 2.00` (or a
  build error at each float expression, if floats are to be rejected).

With an ordinary C `double dbl(double a){ printf(...); return a*2; }` the same
expressions gave different answers depending on whether `printf` ran (it leaves `x0 = 0`):
`RETURN r = 5.0` was `TRUE` after a `printf`, `FALSE` without — the dependence on a dead
register.

Contrast: `RETURN r` (bare) on a `CDouble` return is correct (`2.00`) — it takes the
dedicated float path; integer gates (`SUCCESS_ON status = 0`) are correct.

## Root Cause

- `src/codegen/link/thunk/link_thunk/lower_thunk.rs:lower_link_thunk` — "Derive the status
  value" loads `CRET_OFF` (the stored `abi::c_return(0)`, i.e. `x0`/`rax`) into
  `STATUS_OFF`, and `expr_offsets.insert(function.abi_return_name, STATUS_OFF)` binds the
  return name there regardless of `abi_return_ctype`; the double is stashed separately at
  `cretd_off`, which no expression can see.
- `src/ir/lower_link.rs:link_const_bits` — `decimal.parse::<i64>().or_else(u64)…
  .unwrap_or(0)`: a non-integer literal becomes `0`.
- `src/codegen/link/thunk/link_thunk/link_expr.rs:emit_link_expr` — `IrLinkExpr` has only
  `Int`/`Var`; `Compare` emits `compare_registers` + signed integer branches.
- No checker rejects a float slot or float literal in a LINK expression
  (`src/ir/verify/link.rs`).

## Goal

- The repro prints the expected values (or fails to build with a located diagnostic per
  float expression).

### Non-goals (must NOT change)

- Integer gates and `BUFFER … SIZE` / `LENGTH` arithmetic.
- The bare `RETURN r` float path (finiteness gate).

## Blast Radius

- `lower_thunk.rs` return-name binding — fixed here.
- `lower_link.rs:link_const_bits` — also used for `CONST` and `BIND IN` literals, with the
  same fold-to-0: measured, `CONST a = 0.5` on a `CDouble` slot of `dbl` made the C side
  print `C dbl 0` and the wrapper return `0.00` (`CONST a = 3` correctly gives `6.00`).
  Fixed here (a float literal either keeps its value or is rejected).
- `link_expr.rs:emit_link_expr` — float compare support, or a verifier rejection.

## Fix

Took the doc's own alternative (the Cause note's ruling): a float operand is a build
error; no float comparison was implemented.

- Float SLOTS (`ir/verify/link.rs:check_link_function`, at the ABI line): a name in
  `SUCCESS_ON`/`ERROR_ON`, in a computed `RETURN`, or in `RETURN … LENGTH` whose ctype
  is `CFloat`/`CDouble` — the ABI return, an `OUT` slot or an input slot — is
  `NATIVE_LINK_EXPR_FLOAT` (new, 2-203-0155). A bare `RETURN` of the ABI return or an
  `OUT` slot is the marshaled passthrough and is not checked; integer gates unchanged.
- Float LITERALS: `lower_link.rs:link_const_bits` now returns `Option<i64>` (the
  `unwrap_or(0)` is deleted). Placement differs from the Cause note's "from
  ir/verify/link.rs" for this half, by `.ai/compiler.md`'s checking topology: lowering
  keeps only integer immediates, so a literal's spelling is evidence lowering erases,
  which is the shape pass's (the same reason `CONST` foldability already lives there).
  `ir/shape/declarations.rs:walk_link` reports a non-integer literal in any LINK
  expression (`NATIVE_LINK_EXPR_FLOAT`); `ir/shape/mod.rs:link_const_foldable` asks
  `link_const_bits` too, so `CONST a = 0.5` is the existing `NATIVE_CONST_UNKNOWN_SLOT`;
  a `BIND IN` literal lowers to "neither param nor literal", which verify already
  rejects (`NATIVE_BIND_IN_INVALID`). `lower_link_expr` keeps a total arm for the
  rejected literal (`unwrap_or_default`, beside its existing operator tail), reached
  only on a build the shape diagnostic has already failed.
- A decoded `.mfp` cannot carry a float literal (IR holds `i64` only); the slot rule
  runs in `ir::verify`, so it covers packages.

Runs:

- RED: the pre-fix compiler (tree at 25be459d17 + nothing) built the fixture clean,
  exit 0. GREEN: 8 located diagnostics, `ok` (bare `RETURN r` of a CDouble) clean.
- Diagnostic sets of the 79 ABI fixtures and 124 importer fixtures against their goldens
  (`/tmp/bs46b/diagprobe2.sh`): no diff.

Goldens expected to move: none existing; the new fixture's golden is created here.
No emitted code moves: the only lowering change is for literals that now fail the build.

`bash scripts/test-fast.sh --accept 'native-link-expr-float-invalid'`
(`CARGO_TARGET_DIR=/tmp/bs46-b-target`) -> fmt/check/build/skips/tests/release-mfb/accept ok:
`test-fast: ok`.
