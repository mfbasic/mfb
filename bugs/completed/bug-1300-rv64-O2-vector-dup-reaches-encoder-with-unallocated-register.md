# bug-1300: at `-O2`/`-O3`, a riscv64 build of a `math` SIMD program fails with `unknown rv64 integer register '%vN'`

Last updated: 2026-11-07
Effort: unknown
Severity: MED
Class: Correctness (codegen; a build failure, not a miscompile)

Status: Fixed (bug-staging-34, agent B)
Regression Test: src/arch/riscv64/select/tests/rvv_gpr_operand.rs (`cargo test --release --bin mfb -- rvv_gpr_operand`)

Found by bs33-agent-c1 (bug-staging-33) while sweeping every fixture through the
encoder for bug-1106 (`tests/rt-behavior`, `tests/rt-error`, `tests/byte-identity`,
`examples` at `-O 2` on macos-aarch64, linux-x86_64, linux-riscv64, windows-x86_64).
Pre-existing: reproduced with main's `mfb` at `53bf0347a`. Not fixed (filed for a
later phase).

**The single correct behavior a fix produces:** the program builds for linux-riscv64 at
every `-O` level, as it does at `-O0`/`-O1`.


## Cause (coordinator, bug-staging-34)

- Rule: every register operand a selected instruction carries is visible to the register allocator. The allocator learns which fields hold registers only from the shared field vocabulary (`regalloc::analysis` `DEF_FIELDS`/`USE_FIELDS`, `is_register_field`).
- Where: the RVV arm builds `rv.vop vmv.v.x` with its GPR source in a field named `gpr` (`src/arch/riscv64/v128/rvv.rs`, `DupVFromX` arm), and `gpr` is not in `USE_FIELDS`. The allocator neither counts the read as a use nor substitutes the register, so `%vN` reaches the encoder. Measured on the repro (`mfb build -O 2 --target linux-riscv64 --ncode .`): the scalar arm of the same dispatch reads the value from `t3` (`str_u64 src=t3`), while the RVV arm keeps `gpr=%v19`.
- Fix: make `gpr` a use field of the vocabulary (one rule for every `rv.vop` that reads a GPR: `vmv.v.x`, `vmv.s.x`, the `.vx` forms), and make the selected-stream check reject a virtual register in any field the allocator does not treat as a register, so the next new field name fails at build time, not in the encoder. Delete nothing else. Record why `-O0`/`-O1` did not show it (measure, do not guess).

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


## Fix (bug-staging-34, agent B)

**Why `-O0`/`-O1` built (measured).** The allocator's rewrite (`linear_scan::substitute`)
substitutes a virtual register in *every* field, whatever its name; only liveness reads the
field vocabulary. At `-O0`/`-O1` the broadcast value `%v19` (MIR: `ldr_u64 %v19, [sp+16]`, then
`v128.dup_from_gpr %vscratch0, %v19`) is still read by the scalar arm's `str_u64 src=%v19`, which
the allocator does see, so `%v19` has an interval spanning the RVV arm and its register is
written into `gpr` too (`--ncode -O 1`: `vmv.v.x dst=v1 gpr=t3`, the scalar arm stores `src=t3`).
At `-O2` an Opt2 row (copy propagation then DCE, by their rule — inferred from the two dumps, the row was not isolated; both rewrite and count only `USE_FIELDS`) forwarded the
scalar arm's read to the earlier value and deleted `%v19`'s now-"unused" definition, so `%v19`
had no interval, no assignment, and survived in `gpr` (`--ncode -O 2`: `gpr=%v19`). So `-O0`/`-O1`
were right only because another read kept the value alive: the RVV read itself was never live.
`the_rvv_gpr_operand_is_a_read_the_allocator_keeps_live` shows the consequence directly — with
`gpr` invisible a later value was given the broadcast value's register (`t3`/`t3`).

**Fix.** `gpr` is a use field (`regalloc::analysis::USE_FIELDS`), one rule for every `rv.vop`
that reads a GPR. `analysis::assert_virtual_registers_in_register_fields`, called at
`regalloc::allocate`'s entry, panics on a virtual register in any field outside
`DEF_FIELDS`/`USE_FIELDS`, naming the op and the field. Spec: `mfb spec architecture
mir-instruction-set` (the field vocabulary, now listing `idx` and `gpr`, and the refusal).
Nothing deleted.

**Verified.** The five fixtures build for linux-riscv64 at `-O0`..`-O3` (20 builds), and all 40
binaries (each also under `qemu-riscv64 -cpu rv64,v=true,vlen=128` and `v=false` on box 2232,
musl loader from 2229 via `-L`) print their `golden/build.log` output.

**Goldens expected to move:** riscv64 `.ncode`/`.ncodesum`/byte-identity artifacts of programs
whose functions take the RVV `vmv.v.x`/`vmv.s.x`/`.vx` arm — the `math` SIMD kernels (atan2,
the simd sign/abs/min/max helpers) at `-O2`+ and possibly `-O0`/`-O1`: the broadcast value is now
live at the `vmv.v.x`, so register choices in those functions can change, and the post-allocation
physical-register liveness (`optimizer::opt2::plans::reglive`, which reads `is_register_field`)
now sees the `gpr` read. No other target emits a `gpr` field.
