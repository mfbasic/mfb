# bug-1106: the native encoder accepts a floating-point register as the source of an integer store and stores another register's bits

Last updated: 2026-11-07
Effort: small (<1h)
Severity: MEDIUM
Class: Correctness (codegen robustness)

Status: Fixed (bug-staging-33, agent C1)
Regression Test: `src/arch/{aarch64,x86_64,riscv64}/encode/tests/register_classes.rs`
(`cargo test --release --bin mfb -- register_classes`)

Found by bs24-agent-f while fixing bug-845, reproduced by the bug-staging-24 coordinator,
and placed in a later phase.

An ncode `str_u64` whose `src` is a floating-point register (`d0`…) encodes without error,
as the general-purpose register with the same number, so the store writes some other
value. bug-845's fix corrected the one caller found (a Float `MATCH` scrutinee held in a
floating-point register was spilled with `str_u64`); the encoder still accepts the shape,
so the next caller that does the same is silently wrong too.

**The single correct behavior a fix produces:** a general-purpose memory instruction given
a floating-point register (or the reverse) fails to encode with an internal error naming
the instruction, instead of encoding a different register.


## Cause (coordinator, bug-staging-33)

- Rule: an encoder never silently substitutes one register class for another: a general-purpose memory instruction given a floating-point register (or the reverse) fails to encode with an internal error naming the instruction (this doc's correct behavior).
- Where: the native encoder's operand-to-register mapping (the per-arch `encode_operand` path) reads a register NUMBER and ignores its class, so `str_u64` with `d0` encodes as `x0`.
- Fix: the operand decoder checks each field's register class against the instruction's operand kind, once, in the shared encoder path (every arch), and reports the mismatch; any emitter that trips it is a real bug to fix in that emitter (report it).

## Reproduction (main `c60f81037`; the symptom bug-845 fixes on staging)

```
IMPORT io

FUNC main() AS Nothing
  LET z AS Float = 0.25 + 1.25
  MATCH z
    CASE 1.5
      io::print("one-point-five")
    CASE ELSE
      io::print("else")
  END MATCH
END FUNC
```

`mfb build -q . && ./build/<name>.out` prints `else`.


## Fix (bug-staging-33, agent C1)

- `src/arch/encode_operand.rs`: `RegisterClass` (`General`/`Float`/`Vector`), the
  `RegisterFile` trait (an ISA's strict per-class name tables), and `register` /
  `register_spelled`, the ONE place a field's class is checked. A spelling that decodes
  only in another class is `instruction '<op>' field '<f>' names the <found> register
  '<r>'; it takes a <wanted> register there`; an unknown name keeps the ISA's own error.
- AArch64: `reg` is the general-purpose table only (its `d0..d31` arm, the bug, is
  gone); `vreg` is the SIMD&FP file (`d`/`v`/`q`). Every emitter reads its fields through
  `gpr`/`fpr`/`shifted_gpr` (+`_spelled`). The scalar FP ops, `ldr_d`/`str_d`, the
  `d` data register of `ldr_d_idx`/`str_d_idx` and width-16 pairs are `Float`; every
  other field is `General`. The per-emitter `starts_with('d')` refusals in
  `emit_logical_immediate`, `emit_br_table` and `emit_zero_or_bit_branch` are deleted:
  the shared check now covers them (their tests still pass on the new message).
- x86-64 and riscv64 already had disjoint tables (no substitution), but their errors did
  not name the instruction; they now go through the same `register`.
- Existing test corrected: `operand_reg_decoding` asserted `reg("d5") == 5` (written in
  plan-12's coverage wave, b20ab6b56, pinning whatever `reg` did). That line is the
  defect this doc describes; it now asserts `reg("d5")` is refused and `vreg("d5") == 5`.

RED (before the fix): 7 of the 9 new tests failed — AArch64 encoded `str_u64 d0`,
`str_d x0`, `fadd_d x0` and the rest without error; x86-64/riscv64 refused them without
naming the instruction (`unknown x86-64 register 'xmm0'`, `unknown rv64 FP register 'a0'`).

Latent emitter bugs exposed: none. Every project under `tests/rt-behavior`,
`tests/rt-error`, `tests/byte-identity` and `examples` (1024 `project.json`) was built at
`-O 2` for macos-aarch64, linux-x86_64, linux-riscv64 and windows-x86_64 with the fixed
compiler (`/tmp/bs33-c1/corpus.sh`); no build failed with the class-mismatch error. The
sweep's only failures, five `tests/rt-behavior/math` fixtures on linux-riscv64
(`unknown rv64 integer register '%vN'`), fail identically with main's compiler and are an
unallocated register, not a class mistake: filed as bug-1300.

Expected golden movement: none. The change touches only error paths; every
right-class operand decodes to the same number (`artifact-gate.sh … collections`
unchanged).
