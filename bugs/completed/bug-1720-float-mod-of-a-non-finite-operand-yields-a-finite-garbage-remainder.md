# bug-1720: `Float MOD` with a non-finite dividend or divisor yields a finite garbage remainder instead of the NaN the observation boundary must trap

> **Cause (coordinator, phase 25).** Rule: `mfb man types numeric` "Float rules" (plan-17): a non-finite intermediate travels to the next observation boundary, so an operator must PROPAGATE inf/NaN (IEEE), never launder it; `fmod(±inf|NaN, y)` and `fmod(x, NaN)` are NaN.
> Place: `src/codegen/builtins/math/gen_fmod.rs:emit_float_fmod`, the musl port with its non-finite prologue (`uy<<1 == 0 || isnan(y) || ex == 0x7ff -> (x*y)/(x*y)`) deleted on the false premise "MFBASIC has no inf/NaN Float values".
> Fix: restore the prologue's `isnan(y)` and `ex == 0x7ff` arms (the `y == 0` arm stays where `binary_emit.rs:emit_float_binary`'s `Mod` pre-check already raises), and correct both stale comments (the kernel's and the call site's "result is always finite" claim, which now holds only for finite inputs). `x MOD inf = x` stays.
> Deletes: the false comments; no per-call-site special case.

Last updated: 2026-11-12
Effort: small (<1h)
Severity: HIGH
Class: Correctness (silent wrong result; the "no observable Float is non-finite" guarantee is bypassed)

Status: Fixed (bug-staging-44, phase 25)
Regression Test: tests/rt-behavior/arithmetic/float-mod-non-finite-operand-rt — `(67.0 / z) MOD 10.0`, `(0.0 / z) MOD 10.0`, `67.0 MOD (0.0 / z)` and `(1.0e308 * 10.0) MOD 7.0` with `z = 0.0` from a call, each under an inline `TRAP` printing `e.code`, plus one untrapped binding

Found by: bug hunt 2026-11-11 (L)

`Float MOD` is lowered to the in-tree exact `fmod` kernel, which is a port of musl's
64-bit `fmod` with the inf/NaN prologue deleted on the stated assumption that "MFBASIC
has no inf/NaN Float values". That assumption is false for the kernel's *inputs*: since
plan-17 a Float intermediate may be transiently non-finite and is only checked at an
observation boundary (`mfb man types numeric`, "Float rules"). So `(67.0 / z) MOD 10.0`
with `z = 0.0` feeds `+inf` into the kernel, which — instead of IEEE's NaN — walks the
infinity's exponent/mantissa bits as if they were a finite number and returns `6.0`. The
binding then observes a perfectly finite `6.00`, no `ErrFloatNaN` is raised, no inline
`TRAP` handler runs, and the program continues with a fabricated value. The same
happens for a NaN dividend (`4.0`), a NaN divisor (returns the dividend unchanged), and
an overflowed product as dividend (`2.0`).

This is dangerous because it is silent: every other operator (`+`, `*`, unary `-`, `^`)
delivers the infinity/NaN to the boundary where it is trapped as `77050015`/`77050013`;
only `MOD` launders it into a finite number.

**The single correct behavior a fix produces:** a `Float MOD` whose dividend is ±inf or
NaN, or whose divisor is NaN, yields NaN (IEEE `fmod` semantics, which is what the kernel
claims to be "bit-identical" to), so the next observation boundary raises `ErrFloatNaN`
(77050013) exactly as `(67.0 / z) * 0.0` does today. `67.0 MOD inf = 67.0` stays as it is
(IEEE).

References:

- `mfb man types numeric`, "Float rules": "no user-accessible Float is non-finite ... At a
  boundary a NaN fails with ErrFloatNaN and an infinity fails with ErrFloatOverflow";
  "Division, DIV, and MOD": "x / 0 yields ±infinity and 0.0 / 0.0 yields NaN, which are
  caught at the next observation boundary".
- `mfb spec language operators` §11 bullet on `MOD`: "A `Float`-result `MOD` lowers to an
  in-tree exact `fmod` kernel (the IEEE bitwise remainder over GPRs, bit-identical to
  libm ...)". IEEE/libm `fmod(±inf, y)`, `fmod(NaN, y)` and `fmod(x, NaN)` are NaN.
- `mfb spec language error-model` §8 rule 11: "A transient non-finite intermediate may
  still recover ... A non-finite value that reaches a boundary inside the trapped
  expression — an argument, or the bound value — ... run[s] the handler".
- `.ai/codegen-invariants.md`, "`Checked` is the observation boundary for a `Float`"
  (plan-17 moved the finiteness check from the operator to the first consumer).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q -O<n> .`, macOS aarch64;
identical output at `-O0`, `-O1`, `-O2`, `-O3`):

```
IMPORT io
FUNC pf(n AS Float) AS Float
  RETURN n
END FUNC
FUNC main() AS Nothing
  LET z = pf(0.0)
  LET a = (67.0 / z) MOD 10.0 TRAP(e)
    io::print("a E" & toString(e.code))
    RECOVER -1.0
  END TRAP
  io::print("a " & toString(a, 2))
  LET b = (0.0 / z) MOD 10.0 TRAP(e)
    io::print("b E" & toString(e.code))
    RECOVER -1.0
  END TRAP
  io::print("b " & toString(b, 2))
  LET c = 67.0 MOD (0.0 / z) TRAP(e)
    io::print("c E" & toString(e.code))
    RECOVER -1.0
  END TRAP
  io::print("c " & toString(c, 2))
  LET d = 67.0 MOD (1.0 / z) TRAP(e)
    io::print("d E" & toString(e.code))
    RECOVER -1.0
  END TRAP
  io::print("d " & toString(d, 2))
  LET f = (1.0e308 * 10.0) MOD 7.0
  io::print("f " & toString(f, 2))
END FUNC
```

- Observed (verbatim, every level):

```
a 6.00
b 4.00
c 67.00
d 67.00
f 2.00
```

- Expected:

```
a E77050013
a -1.00
b E77050013
b -1.00
c E77050013
c -1.00
d 67.00
f <exit 255 with Error 7-705-0013 at the LET>
```

  (`a`: `+inf MOD 10.0` is NaN; `b`: `NaN MOD 10.0` is NaN; `c`: `67.0 MOD NaN` is NaN;
  `d`: `67.0 MOD +inf` is `67.0` by IEEE and is the one line that is right today; `f`:
  the untrapped binding observes NaN and fails the program.)

Contrast cases measured with the same `z` (all correct): `67.0 / z` → `E77050015`;
`(67.0 / z) + 1.0` → `E77050015`; `(67.0 / z) ^ 2.0` → `E77050015`; `-(67.0 / z)` →
`E77050015`; `(67.0 / z) * 0.0` → `E77050013`; `67.0 MOD 10.0` → `7.00`; `(-67.0 / z) MOD 10.0`
→ `-6.00` (wrong, same bug, sign carried). `Float MOD 10b` and `Float MOD 10` (Byte/Integer
divisor promoted to Float) give the same `6.00`.

The kernel is architecture-neutral (GPR bit manipulation), and the program builds for
`linux-x86_64`, `linux-aarch64`, `linux-riscv64` and `windows-x86_64` with the same
lowering, so every target is affected (run only on macOS aarch64).

## Root Cause

`src/codegen/builtins/math/gen_fmod.rs:emit_float_fmod` — the doc comment states "MFBASIC
has no inf/NaN Float values, so libm's exception prologue is omitted". musl's `fmod`
begins with `if (uy<<1 == 0 || isnan(y) || ex == 0x7ff) return (x*y)/(x*y);` — the
`ex == 0x7ff` arm (dividend is inf or NaN) and the `isnan(y)` arm are the lines that were
dropped. Without them the exponent-walk loop treats the inf/NaN bit pattern as a finite
mantissa and produces a finite remainder (`6.0` for `+inf`, `4.0` for the default NaN
`0x7ff8...`), and for a NaN divisor the `|x| < |y|` magnitude compare returns `x`
unchanged.

The call site `src/codegen/engine/operators/builder_numeric/binary_emit.rs:emit_float_binary`
(`BinaryOp::Mod` arm) pre-checks only `b == 0` ("the in-tree exact fmod kernel below
requires a non-zero, finite divisor") and asserts "The result of a finite, non-zero-divisor
fmod is always finite, so no per-op finiteness check is needed (plan-17)" — true for finite
*inputs*, but plan-17 is precisely what lets a non-finite intermediate reach this operator.
The contrast cases are immune because `+`/`*`/`^`/unary `-` run on the FPU, which
propagates inf/NaN to the boundary by itself.

## Goal

- The repro prints the Expected block above at every `-O` level.
- `67.0 MOD 10.0` and every finite-operand `MOD` are bit-for-bit unchanged (the kernel's
  finite path is not touched).

### Non-goals (must NOT change)

- Do not reintroduce a per-operator finiteness check on `MOD`'s operands (plan-17's
  boundary model must hold: `f(1.0 / (1e200 * 1e200)) TRAP(e)` still passes `0.0`).
  The fix is to make the kernel *produce* NaN for non-finite inputs, not to raise at the
  operator.
- Do not change the `b == 0` → `ErrFloatDomain` pre-check (`mfb man math` documents it).

## Blast Radius

- `src/codegen/builtins/math/gen_fmod.rs:emit_float_fmod` — fixed by this bug (the only
  caller is `emit_float_binary`'s `Mod` arm; `grep -rn emit_float_fmod src` → 2 hits).
- `src/codegen/builtins/math/gen_pow.rs` (fdlibm `pow` port) — contrast: `inf ^ 2.0`
  measured as `E77050015`, so its non-finite handling is intact; unaffected.
- `Fixed MOD` (`emit_fixed_binary`) — unaffected (no non-finite Fixed exists).

## Fix Design

Restore musl's prologue in the kernel: after `ex`/`ey` are extracted, branch to a
`fmod_nan` block when `ex == 0x7ff` (dividend inf/NaN) or `uy` is a NaN pattern
(`(uy << 1) > 0xffe0000000000000`), and have that block load the canonical NaN bit
pattern (`0x7ff8000000000000`) into `result`. The existing boundary check then raises
`ErrFloatNaN`. Expected output shift: none for finite inputs; `.ncodesum` goldens that
contain a `Float MOD` move by the added compare/branch.

Rejected alternative: raising `ErrFloatNaN` inside the operator — violates plan-17's
model and the Non-goals above.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add `tests/rt-behavior/arithmetic/float-mod-non-finite-operand-rt` with the repro;
      confirm it prints the Observed block today.

Acceptance: the new test fails for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Add the non-finite prologue to `emit_float_fmod`; update the kernel's and the
      `Mod` arm's doc comments (they currently assert the wrong invariant).

Acceptance: the Phase 1 test passes; `tests/runtime` math goldens for finite `MOD` are
unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Regenerate `.ncodesum` goldens touched by the added branch; confirm only `MOD`
      sites moved.
- [ ] `scripts/artifact-gate.sh <mfb> all` and `scripts/test-accept.sh`.

Acceptance: gates green; the repro passes on every `-O` level.
Commit: —

## Validation Plan

- Regression test: the fixture above.
- Runtime proof: the repro's Expected block.
- Doc sync: `mfb spec language operators` §11 already claims IEEE/libm bit-identity; no
  text change needed once the kernel matches. `.ai/codegen-invariants.md` "`Checked` is
  the observation boundary" could gain one sentence: a GPR kernel fed a Float must handle
  non-finite inputs itself.
- Landing gate: `cargo test --test rt_codegen_forms` (or the suite that owns
  `tests/rt-behavior/arithmetic`), plus the artifact gate.

## Open Decisions

- None.

## Summary

The risk is entirely in the kernel edit (two extra compares at the top of a bit-exact
port); the finite path and the boundary model stay untouched.

## Fix

`emit_float_fmod` runs musl's prologue arms again, right after `ex`/`ey` are
extracted: `ex == 0x7ff` (dividend ±inf or NaN) or `(uy << 1) > 0xffe0…0` (NaN
divisor) branches to `fmod_ret_nan`, which returns the quiet NaN
`0x7ff8000000000000`; the boundary then raises `ErrFloatNaN`. The `y == 0` arm stays
the caller's `ErrFloatDomain` pre-check (a NaN divisor passes it on both encodings:
`fcmp` unordered sets NE on aarch64, and x86-64 lowers `b.ne` after `ucomisd` as
`jp target; jne target`, `src/arch/x86_64/select.rs`). `x MOD ±inf` still returns
`x` through the unchanged magnitude compare. The kernel's doc comment and the call
site's "result is always finite" comment now state the real invariant.
`mfb spec language operators` §11 states the propagation.

RED: the base compiler prints `a 6.00 / n -6.00 / b 4.00 / c 67.00 / … / f 2.00`,
exit 0. GREEN at -O0/-O1/-O2/-O3: `a/n/b/c/h E77050013` then `-1.00`, `d 67.00`,
`g -67.50`, finite cases unchanged (`7.00 -1.50`), and the untrapped `f` fails with
`7-705-0013` at `src/main.mfb:50:28`, exit 255.

Goldens expected to move: none measured. The only native-golden fixtures whose
source contains `MOD` (`integer-div-by-constant`, `indexed-access-forms`,
`multiply-add-forms`) and every `tests/byte-identity/*` program build `--ncode`
byte-identical (shasum) with the base and the fixed compiler on macos-aarch64; the
kernel is arch-neutral GPR code, so the other four targets follow (guess).
