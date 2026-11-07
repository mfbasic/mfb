# bug-1300: at `-O2`/`-O3`, a riscv64 build of a `math` SIMD program fails with `unknown rv64 integer register '%vN'`

Last updated: 2026-11-07
Effort: unknown
Severity: MED
Class: Correctness (codegen; a build failure, not a miscompile)

Status: Open
Regression Test: none yet

Found by bs33-agent-c1 (bug-staging-33) while sweeping every fixture through the
encoder for bug-1106 (`tests/rt-behavior`, `tests/rt-error`, `tests/byte-identity`,
`examples` at `-O 2` on macos-aarch64, linux-x86_64, linux-riscv64, windows-x86_64).
Pre-existing: reproduced with main's `mfb` at `53bf0347a`. Not fixed (filed for a
later phase).

**The single correct behavior a fix produces:** the program builds for linux-riscv64 at
every `-O` level, as it does at `-O0`/`-O1`.

## Reproduction

```
mkdir -p /tmp/bug-1300 && cp -R tests/rt-behavior/math/bug131_float_atan2_origin/. /tmp/bug-1300/
cd /tmp/bug-1300 && rm -rf build golden
for o in 0 1 2 3; do mfb build -q -O $o --target linux-riscv64 . 2>&1 | tail -1; done
```

Observed (main `53bf0347a`): `-O0` and `-O1` write the executable; `-O2` and `-O3` fail with
`error: unknown rv64 integer register '%v19'`.

The same failure, `-O 2`, linux-riscv64 only (the other three targets build):
`tests/rt-behavior/math/math_package_valid` (`%v1763`),
`math_simd_signzero_tail_valid` (`%v24`), `bug121_simd_abs_min_max_clamp` (`%v561`),
`record-field-args` (`%v1344`).

## Where it shows

`mfb build -O 2 --target linux-riscv64 --ncode .` on the repro: `_mfb_fn_main`,
instruction 19, is `rv.vop vop=vmv.v.x dst=v1 gpr=%v19`: the `gpr` operand of the RVV
expansion of `dup_v_from_x` (`src/arch/riscv64/v128/rvv.rs`, the `DupVFromX` arm) is a
virtual register that was never allocated. Guess (not measured): an `-O2` row produces a
`dup_v_from_x` (or its source) after register allocation, or the expansion's `gpr`
field is not one the allocator rewrites.
