# MIR Instruction Set

The target-neutral machine IR (MIR) is the seam between the per-target code
builder and the backend: a single ISA-independent op vocabulary the backend
lowers *to* and selects *from*. It is the layer every backend plugs into, and
the `--mir` dump is its observable form. [[src/codegen/engine/mir/mir.rs:MirOp]]

> The op set, mnemonics, and grouping below catalogue the MIR vocabulary. The NIR
> the code builder derives from is `./mfb spec architecture native-ir`; how a
> backend realizes each MIR op as concrete instructions is the backend's own
> concern (for the AArch64 backend,
> `./mfb spec architecture aarch64-instruction-set`).

## Design contract: identity round trip

Before optimization, the raise/lower round trip `select ∘ lower_to_mir` is the
**identity** on the instruction stream: unfused backend ops map to one
`MirOp` and back, and the fused/expand ops re-expand to the exact instruction
sequence the builders emit today. [[src/codegen/engine/mir/mir.rs:lower_to_mir]]
[[src/arch/aarch64/select.rs:select_aarch64]]

The MIR is the **sole** code path; there is no no-MIR (`direct`) backend. A
coverage gap is a *compile* error, not a test miss — `from_code`/`to_code` are
exhaustive matches over the backend op set, so a missing variant fails the build.
[[src/codegen/engine/mir/mir.rs:from_code]] [[src/codegen/engine/mir/mir.rs:to_code]]

## Instruction model

A `MirInstruction` is `{ op: MirOp, fields: Vec<(&'static str, Operand)> }` — an
op tag plus named typed operands (field order matters for fused operations). The register
allocator's field-based liveness works unchanged across the seam: a register field is a
*definition* when named `dst`, `dst2` (an `ldp`'s second destination), `carry_out`,
`borrow_out` or `scratch` (a riscv64 `tbz`'s work register), and a *use* when named `src`, `src2` (an `stp`'s second source), `idx`
(an `ldr_*_idx`/`str_*_idx` index register), `gpr` (the integer source of a riscv64 `rv.vop`:
`vmv.v.x`, `vmv.s.x`, the `.vx` forms), `lhs`, `rhs`,
`minuend`, `base`, `register`, `addend`, `carry_in` or `borrow_in`; a pre- or post-indexed
pair's, or an `ldr_*_wb` load's, `base` is both. [[src/codegen/engine/regalloc/analysis.rs:effect]] These names are the
whole vocabulary: a backend that gives a register operand any other field name makes it invisible
to liveness and to the optimizer rows, so the allocator refuses a stream holding a virtual
register in any other field, naming the op and the field, before it colors anything.
[[src/codegen/engine/regalloc/analysis.rs:assert_virtual_registers_in_register_fields]]
[[src/codegen/engine/mir/mir.rs:MirInstruction]] Two neutral conventions replace
ISA-specific spellings in the field values:

- **`arena_base`** names the arena-state base pointer instead of a pinned
  physical register; a backend realizes it as whatever register or memory slot
  it pins the arena to. The rename is total and reversible because the arena
  base is pinned program-wide. [[src/codegen/engine/mir/mir.rs:ARENA_BASE]]
  [[src/codegen/engine/mir/mir.rs:rename_field_values]]
- Virtual registers (`%vN` integer, `%fN` float) appear in the pre-allocation
  `--mir` dump; the hand-written runtime helpers are shown over their final
  physical-register stream instead (see *The `--mir` dump*).

## Op groups

`MirOp` is one enum built from five groups by the `mir_ops!` macro; the group an
op belongs to decides how a backend maps it.
[[src/codegen/engine/mir/mir.rs:MirOp]]

| Group | Maps to | Mnemonic | Purpose |
|-------|---------|----------|---------|
| **mirror** | one backend op, 1:1 | the op's own mnemonic | shapes whose spelling is already ISA-neutral (universal ALU/move/load/branch, `clz`/`rbit`/`msub`, scalar FP) |
| **renamed** | one backend op, 1:1 | ISA-neutral semantic name | ISA-specific scalar shapes given a portable name; selection still byte-identical |
| **simd** | one backend op, 1:1 | `v128.*` | fixed-width vector lane ops |
| **fused** | *two* instructions | explicit | flagless control flow: a compare/arith setter folded together with the flag-reading branch that consumed it |
| **expand** | *two* instructions | explicit | one structural op a backend realizes as a short fixed sequence |

Mirror, renamed, and simd ops are 1:1 with a backend op (`to_code` returns it).
Fused and expand ops have no single backend op (`to_code` is `None`) — they are
produced by fusing adjacent instruction pairs in `lower_to_mir` and expanded
back byte-for-byte at selection. [[src/codegen/engine/mir/mir.rs:to_code]]

### renamed ops (neutral scalar names)

Each carries the ISA-neutral semantic name instead of an ISA-specific
instruction spelling. The mapping is 1:1, so selection and encoding stay
byte-identical; only the `--mir` mnemonic changes.
[[src/codegen/engine/mir/mir.rs:mir_ops]]

| MIR mnemonic | Meaning |
|--------------|---------|
| `mulhi_s` / `mulhi_u` | signed / unsigned 64×64 → high 64 |
| `addc` | add with carry in/out |
| `subc` | subtract with borrow in/out |
| `rotr` / `rotr_w` | variable rotate-right (64 / 32-bit) |
| `bswap` / `bswap_w` | byte reverse (64 / 32-bit) |
| `f2i_trunc` | f64→i64 toward zero |
| `f2i_floor` / `f2i_ceil` | f64→i64 toward −∞ / +∞ |
| `f2i_nearest` | f64→i64 nearest, ties away |
| `i2f` | signed i64 → f64 |
| `fmov_i2f` / `fmov_f2i` | reinterpret bits between i64 and f64 |
| `call` / `call_indirect` | direct call to a symbol / call via a register |
| `syscall` | trap into the OS |

The ABI register placement (which GPRs carry call args, the syscall number, the
result) is a per-backend detail, deliberately *not* named in the op.

### simd ops (`v128.*`)

The vector vocabulary is a set of fixed-width lane ops in the `v128.*`
namespace. Lanes are `2×f64` / `2×i64` / `16×i8` as the op needs. The lane
*semantics* — NaN propagation of `v128.fmin`/`v128.fmax`, `bsl`/`bit` mask
polarity, round-mode ties, lane-compare all-ones/all-zeros masks — are the
contract every backend must realize against, pinned by an executable
lane-semantics test matrix. [[src/codegen/engine/mir/mir.rs:mir_ops]] Examples:
`v128.load`/`v128.store`, `v128.fadd`/`v128.fmul`/`v128.fma`,
`v128.fmin`/`v128.fmax`, `v128.fcmp_gt`/`v128.icmp_ge`,
`v128.fround_even`/`v128.fround_trunc`, `v128.f2i_nearest`/`v128.i2f`,
`v128.and`/`v128.bsl`/`v128.bit`, `v128.dup_from_gpr`/`v128.umov_to_gpr`.

### fused ops (flagless control flow)

A flag-setter immediately followed by the flag-reading branch that consumed it
is fused into one flagless op, so the MIR carries no compare/branch pair with a
hidden condition-flag dependency. The operands and the branch condition are
carried explicitly; selection expands each back to the two instructions a
backend emits. [[src/codegen/engine/mir/mir.rs:fused_variant]]
[[src/codegen/engine/mir/mir.rs:fused_setter_codeop]]

| MIR mnemonic | Folds |
|--------------|-------|
| `br_cc` / `br_cc_imm` | compare-and-branch (register / immediate rhs) |
| `fbr_cc` / `fbr_cc_zero` | float compare-and-branch (vs register / vs zero) |
| `add_ovf` / `sub_ovf` | explicit-overflow arithmetic plus its overflow-trap branch |
| `syscall_br` | syscall plus its error-check branch |
| `set_cc` / `set_cc_imm` | integer compare (register / immediate rhs) plus the `cset` that reads it |
| `sel_cc` / `sel_cc_imm` | integer compare plus the `csel` that reads it |

The branch condition rides in a `cond` field; it marks the split point between
the setter operands and the branch operands. A second or third branch reading
the *same* comparison (a 3-way ordering such as `lo`/`hi` on one compare) carries
a `share` field so the backend emits only the branch, reusing the single shared
comparison. [[src/codegen/engine/mir/mir.rs:FUSED_COND_FIELD]]
[[src/codegen/engine/mir/mir.rs:FUSED_SHARE_FIELD]]

The conditional set and select (plan-171-D) are the only flag readers that are
not branches. A `cset`/`csel` is fused with the `cmp`/`cmp_imm` directly before
it, and the builders emit the two together (`abi::compare_and_set`,
`abi::compare_and_select`), so a **pre-allocation** MIR stream never carries an
unfused one — `assert_flag_readers_fused` panics on one, naming that contract.
After allocation the pair may be split by spill code (a `csel` names registers,
so a reload lands before it); `cset`/`csel` are therefore also mirror ops, and an
allocated stream re-lowered through the MIR keeps them unfused. Every
instruction the allocator inserts is flag-free on AArch64 and x86-64, which is
what makes the split pair correct there; riscv64, which has no flags, selects
the fused op into an `slt` sequence before allocation (see the riscv64 topic).
[[src/codegen/engine/mir/mir.rs:fused_reader_variant]]
[[src/codegen/engine/mir/mir.rs:assert_flag_readers_fused]]

The builders are not the only producer. From `-O3`, the "If-conversion
(predication)" row (plan-171-E) turns a branch diamond or triangle whose arms are
each one `mov` of an integer vreg or one `mov_imm` into the same register into
the compare and a `csel` (a `cset` for a 0/1 pair), on the selected stream in
`optimize_mir` — after selection, so after the fused-reader check, and before
allocation. It emits the compare directly before the reader (a constant arm is
hoisted into a fresh vreg *before* the compare), so the allocated stream
re-lowered through the MIR fuses the pair like a builder's. It runs only where
`Backend::has_conditional_select` is true — AArch64 and x86-64; riscv64, whose
select is a mask sequence, keeps the branch — and never converts an arm that
loads, stores, calls, can trap or writes the flags, or a branch other than an
integer condition read from a `cmp`/`cmp_imm` directly before it.
[[src/optimizer/opt2/ifconv.rs:convert]]
[[src/arch/riscv64/backend.rs:has_conditional_select]]

From `-O2`, the "Multi-way select / CSEL-chain formation" row (plan-190-D) runs
just before it on the same stream and takes a ladder of three or four ways — an
`IF … ELSEIF` chain, an `IF` nested in a `THEN`/`ELSE`, a small `MATCH` — whose
every way is such a one-move arm into one register, or keeps that register's
value. A rung is optional `mov_imm` setups (each defined once and read only by
its compare), a `cmp`/`cmp_imm` and an integer flag branch, or a bare branch
reading the previous rung's compare, which flag reuse leaves. The row replaces
the whole ladder, from rung 1's first setup to the join's labels, with a chain
emitted bottom-up one compare group at a time: the group's setups, a fresh vreg
per constant its selects read, the compare, then a `csel` per rung of the group,
each taking the next rung's result as one input (a `cset` for an innermost 0/1
pair). So **several selects can read one compare**, with no other instruction
between them; only rung 1's select writes the destination, after every compare
has read it. Every label inside the replaced range must be named only from
inside it, and the flags must be dead at the join. A longer ladder converts its
last four ways; riscv64 keeps every ladder's branches.
[[src/optimizer/opt2/selchain.rs:convert]]

### expand ops (structural)

| MIR mnemonic | Meaning |
|--------------|---------|
| `addr_of` | PC-relative address of a symbol (`dst`, `symbol`) |

`addr_of` is one neutral op for materializing a symbol's address; a backend
realizes it natively as whatever PC-relative sequence it uses (a single
instruction or a short pair). [[src/codegen/engine/mir/mir.rs:fuse_addr_of]]

## Authoring reference

This section is the per-op detail needed to *write* a well-formed MIR
instruction, not just read one.

### Operand grammar

Operands are typed `Operand` values; the following grammar describes their
rendering in dumps. ABI roles retain their convention, role, and index until
instruction selection. [[src/codegen/engine/operand/operand.rs:Operand]] [[src/codegen/engine/mir/mir.rs:MirInstruction]]

- **Registers.** `%vN` is a virtual integer/GPR value, `%fN` a virtual float
  value (`N` a decimal index), as they appear in the pre-allocation `--mir` dump.
  The hand-written runtime helpers are shown over physical registers instead.
  `arena_base` is the one named pinned operand (the arena-state base pointer).
- **Immediates.** A decimal integer literal as a string, carried in `value`
  (`mov_imm`), `imm` (`add_imm`/`sub_imm`/`and_imm`/`orr_imm`/`eor_imm`/`sub_sp`/`add_sp`), `shift` (shift-by-
  immediate), `offset` (load/store displacement), or `index` (lane index).
- **Labels.** A `label` op's `name` field *defines* a zero-width branch target;
  a branch's `target` field *references* one.
- **Symbols.** A link symbol (e.g. `_mfb_fn_…`, `_mfb_rt_…`, a data symbol) in
  the `symbol` field (`addr_of`) or a call's `target`.

The field bag is order-independent for every op **except the fused ops**, where
order is significant: the `cond` field marks the boundary between the setter's
operands (before it) and the branch's operands (after it).
[[src/codegen/engine/mir/mir.rs:FUSED_COND_FIELD]]

### Field signatures

Required fields per op (validated before encoding). Renamed and `v128.*` ops
carry the same fields as the shape they rename.
[[src/codegen/engine/builder/code_impl.rs:validate]]

| Op(s) | Required fields | Role |
|-------|-----------------|------|
| `label` | `name` | define a branch target (zero-width) |
| `mov` | `dst`, `src` | register copy |
| `mov_imm` | `dst`, `value` | load an immediate |
| `add` `sub` `and` `orr` `eor` `mul` `sdiv` `udiv` `lslv` `lsrv` `asrv` `mulhi_s` `mulhi_u` `rotr` `rotr_w` | `dst`, `lhs`, `rhs` | binary integer op |
| `mvn` `clz` `rbit` `bswap` `bswap_w` | `dst`, `src` | unary integer op |
| `msub` | `dst`, `lhs`, `rhs`, `minuend` | `dst = minuend − lhs*rhs` |
| `lsl_imm` `lsr_imm` `asr_imm` | `dst`, `src`, `shift` | shift by immediate |
| `add_imm` `sub_imm` | `dst`, `src`, `imm` | add/sub immediate |
| `adds_imm` | `dst`, `src`, `imm` | add an unsigned immediate and set the flags — produced only after allocation by the Level-2 row "Checked-operation fusion", with an immediate `Backend::adds_imm_encodable` accepts; never fused with its branch, refused by the riscv64 encoder (plan-188-B) |
| `and_imm` `orr_imm` `eor_imm` | `dst`, `src`, `imm` | `src` AND / OR / XOR the 64-bit constant `imm` — only a constant the backend encodes in the instruction (plan-171-C) |
| `add_sp` `sub_sp` | `imm` | adjust the stack pointer |
| `cmp` `cmp_imm` | `lhs`, `rhs` | compare (usually fused — see below) |
| `cset` | `dst`, `cc` | `dst = 1` if condition `cc` holds after the compare directly before it, else 0 — fused with it before allocation (plan-171-D) |
| `csel` | `dst`, `lhs`, `rhs`, `cc` | `dst = lhs` if `cc` holds, else `rhs`; fused like `cset`. Neither value may be the zero token (x86-64 has no zero register to `cmov` from) |
| `b` | `target` | unconditional branch |
| `branch_self` `ret` `syscall` | *(none)* | self-loop / return / OS trap |
| `br_table` | `src`, `dst`, `dst2`, `case`… | multiway branch: jump to the `src`-th `case` label (plan-171-F). The producer bounds-checks `src` first; `dst`/`dst2` are two def-only scratch registers the backend's expansion writes. An unconditional terminator with no fall-through whose successors are every `case` — a pass reads them through `branch_targets`/`is_branch_target_field`, never the `target` field alone. Its `case` field repeats, so read fields by iteration, not `get` (which returns the first) |
| `call` | `target` | direct call to a symbol |
| `call_indirect` | `register` | call via a register |
| `ldr_u64` `ldr_u32` `ldr_u16` `ldr_u8` `ldr_d` | `dst`, `base`, `offset` | load (width in the mnemonic) |
| `str_u64` `str_u32` `str_u16` `str_u8` `str_d` | `src`, `base`, `offset` | store |
| `stp` | `src`, `src2`, `base`, `offset`, `addressing`, `width` | AArch64 only: store two registers to `[base+offset]`/`+width` (`src` lower); `addressing` `offset`/`pre`/`post`, `width` 8 or 16 (plan-171-A) |
| `ldp` | `dst`, `dst2`, `base`, `offset`, `addressing`, `width` | AArch64 only: load pair, `dst` from the lower address; never one register twice |
| `ldr_u64_wb` `ldr_u32_wb` `ldr_u16_wb` `ldr_u8_wb` `ldr_d_wb` `ldr_q_wb` | `dst`, `base`, `offset`, `addressing` | AArch64 only, formed last on the final stream (plan-190-A): load from `base` (`post`) or `base + offset` (`pre`), then `base += offset`; `offset` −256…255; no store form |
| `mrs_dczid` | `dst` | AArch64 only: read `DCZID_EL0` (plan-183-A) |
| `dc_zva` | `base` | AArch64 only: zero the `dc zva` block at `base` |
| `rep_stosb_zero` | `base`, `src` | x86-64 only: zero `src` bytes at `base`; changes no register |
| `cbz` `cbnz` | `register`, `target` | AArch64 only: branch if `register` is / is not zero (plan-171-B) |
| `ldr_u64_idx` `ldr_u32_idx` `ldr_u16_idx` `ldr_u8_idx` `ldr_d_idx` | `dst`, `base`, `idx`, `scaled` | AArch64 only, formed after `finalize_frame` (plan-171-G): load from `base + (idx << (scaled ? log2(size) : 0))`; `idx`, the index register, is a read (`USE_FIELDS`) and never `sp` |
| `str_u64_idx` `str_u32_idx` `str_u16_idx` `str_u8_idx` `str_d_idx` | `src`, `base`, `idx`, `scaled` | AArch64 only: the register-offset store |
| `add_shift` `sub_shift` | `dst`, `lhs`, `rhs`, `kind`, `shift` | AArch64 only: `dst = lhs ± (rhs <kind> #shift)`, `kind` `lsl`/`lsr`/`asr`, `shift` 1–63; no `sp` operand |
| `madd` | `dst`, `lhs`, `rhs`, `addend` | AArch64 only: `dst = addend + lhs*rhs` (`msub`'s counterpart) |
| `ubfx` `sbfx` `ubfiz` `sbfiz` | `dst`, `src`, `lsb`, `width` | AArch64 only: extract `width` bits of `src` from `lsb` (zero- / sign-extended), or insert the low `width` bits at `lsb` in zero; `lsb + width` ≤ 64 |
| `bfi` `bfxil` | `dst`, `src`, `lsb`, `width` | AArch64 only, formed on the final stream (plan-191-D): `bfi` replaces bits `[lsb, lsb+width)` of `dst` with `src`'s low `width`, `bfxil` bits `[0, width)` with `src`'s `[lsb, lsb+width)`; every other `dst` bit stays, so `dst` is read too (`reads_destination`); no flags |
| `csinc` `csneg` | `dst`, `lhs`, `rhs`, `cc` | AArch64 only: `dst = cc ? lhs : rhs + 1` / `cc ? lhs : −rhs`, reading the flags like `csel` (never fused; formed on the allocated stream only) |
| `tbz` `tbnz` | `register`, `bit`, `target` (+ `scratch` on riscv64) | branch if bit `bit` of `register` is clear / set; x86-64 and riscv64 encode it as a bit test plus a branch |
| `fadd_d` `fsub_d` `fmul_d` `fdiv_d` `fminnm_d` `fmaxnm_d` | `dst`, `lhs`, `rhs` | binary f64 op (`fminnm_d`/`fmaxnm_d` = IEEE-number min/max: a finite operand wins over a NaN) |
| `fmov_d_from_d` `fneg_d` `fabs_d` `fsqrt_d` `fcvt_s_from_d` `fcvt_d_from_s` `i2f` `f2i_trunc` `f2i_floor` `f2i_ceil` `f2i_nearest` `fmov_i2f` `fmov_f2i` | `dst`, `src` | unary f64 / convert / reinterpret |
| `fmadd_d` `fmsub_d` `fnmsub_d` `fnmadd_d` | `dst`, `addend`, `lhs`, `rhs` | scalar fused multiply-add (one round): `fmadd_d = addend + lhs*rhs`, `fmsub_d = lhs*rhs - addend`, `fnmsub_d = addend - lhs*rhs`, `fnmadd_d = -(lhs*rhs) - addend` |
| `addr_of` | `dst`, `symbol` | PC-relative symbol address |
| `v128.load` | `dst`, `base`, `offset` | 128-bit vector load |
| `v128.store` | `src`, `base`, `offset` | 128-bit vector store |
| `v128.fadd` `v128.fsub` `v128.fmul` `v128.fdiv` `v128.fmin` `v128.fmax` `v128.fcmp_gt` `v128.fcmp_ge` `v128.fcmp_eq` `v128.add` `v128.sub` `v128.icmp_gt` `v128.icmp_ge` `v128.icmp_eq` `v128.sshl` `v128.ushl` `v128.and` `v128.or` `v128.xor` | `dst`, `lhs`, `rhs` | binary lane op |
| `v128.fma` `v128.fms` `v128.bsl` `v128.bit` | `dst`, `lhs`, `rhs` | binary lane op where `dst` is **also a source** (accumulator / mask) |
| `v128.fabs` `v128.fneg` `v128.fsqrt` `v128.fround_*` `v128.f2i_trunc` `v128.f2i_nearest` `v128.i2f` `v128.neg` `v128.abs` `v128.fcmp_*_zero` | `dst`, `src` | unary lane op |
| `v128.shl_imm` `v128.sshr_imm` `v128.ushr_imm` | `dst`, `src`, `shift` | lane shift by immediate |
| `v128.dup_from_gpr` | `dst`, `src` | broadcast a GPR into all lanes |
| `v128.umov_to_gpr` | `dst`, `src`, `index` | extract lane `index` to a GPR |

`cbz`/`cbnz`/`tbz`/`tbnz` are mirror ops only so the exhaustive `from_code`/`to_code`
hold: they never appear in MIR proper. The Level-1 row "Compare-with-zero branch
(cbz/cbnz) formation" forms them after the **last** selection of a function, at the
end of `route_function_through_mir`, where the stream is final; they name a register
at a terminator, so `regalloc::allocate` refuses them (an eviction restore around one
would have to land on both edges). [[src/codegen/engine/mir/mir.rs:route_function_through_mir]]
[[src/codegen/engine/regalloc/mod.rs:allocate]]

`and_imm`/`orr_imm`/`eor_imm` are mirror ops whose `imm` is a constant the active
backend can carry in the instruction — `Backend::logical_immediate_encodable`: an
AArch64 bitmask immediate, an x86-64 sign-extended imm32, a riscv64 12-bit signed
immediate. Every producer asks first; each encoder refuses any other value rather
than materialize it into a scratch register. The Level-1 row "Logical-immediate
combining" forms them from `mov_imm m, K` and a register `and`/`orr`/`eor` reading
`m`: before allocation, on the SSA overlay (`opt2::logimm::combine` — in
`optimize_mir` for the builder functions and in `finalize_vreg_body_with_locals` for
the vreg-built runtime helpers, so they appear in the allocator's input and after),
and on the final stream for the hand-written physical bodies (`combine_final`). [[src/codegen/engine/mir/mir.rs:logical_immediate_encodable]]
[[src/optimizer/opt2/logimm.rs:combine]] [[src/optimizer/opt2/logimm.rs:combine_final]]
[[src/codegen/engine/util/vreg_frame.rs:finalize_vreg_body_with_locals]]

`smulh`/`umulh` (the high 64 bits of a signed/unsigned 64×64 product) are also
how a division by a constant is computed. From `-O1` the Level-1 row
"Division-by-constant lowering" replaces an `sdiv`/`udiv` whose divisor is a
virtual register with one definition, a `mov_imm` (directly or through at most
eight single-definition `mov`s), by a multiply-high and shifts that give the
same truncated quotient for every dividend — `asr_imm`/`lsr_imm`/`add` for a
power of two, `mov_imm` of the magic number, `smulh`/`umulh`, a sign or `add`
fix-up and the shifts otherwise (Hacker's Delight §10) — in `optimize_mir` and
in `finalize_vreg_body_with_locals`, before allocation. The divisors `0`, signed
`-1` and `i64::MIN`, and unsigned divisors `≥ 2^63`, are never rewritten: x86-64
`idiv` raises `#DE` on `MIN / -1` and on a zero divisor, so those stay behind
the checks that guard them. The user operator does the same for an Integer or
Byte `/` or `MOD` whose right operand is a literal outside `{0, -1, MIN}` and
emits neither the zero-divisor nor the `MIN / -1` check, which cannot fire for
it; a `MOD` keeps its `msub` against the literal. `-O0` emits `sdiv`/`udiv`
and both checks. [[src/optimizer/opt2/divconst.rs:expand]]
[[src/optimizer/opt2/divconst.rs:lower]]
[[src/codegen/engine/operators/builder_numeric/binary_emit.rs:emit_integer_binary_checked]]

The carry/borrow family (`addc`/`subc`) carries carry or borrow as explicit
`carry_in`/`carry_out` or `borrow_in`/`borrow_out` operand **values** (0/1), never through a flags register;
`carry_in`/`carry_out` may be `xzr` (no carry-in / carry-out discarded). Each
backend realizes it in its own flag-local form (AArch64 `cmp; adcs; cset`,
x86 `adc`, rv64 `add`+`sltu`). [[src/arch/ops.rs:AddCarry]] MIR stays flagless:
only on the final stream, after the last selection, may the carry-chain row link
adjacent steps through the hardware carry flag, recording it in a `carry_flag`
field (`in`/`out`/`through`) that never appears in MIR.
[[src/optimizer/opt2/carrychain.rs:form]]

### Fused-op layout

A fused op's field bag is `[<setter fields>, cond=<condition>, <branch fields>,
share?]`. The setter fields are those of the compare/arith it folded; the branch
fields are the branch's (`target`). [[src/codegen/engine/mir/mir.rs:lower_to_mir]]

| Op | Setter fields | Branch fields | Notes |
|----|---------------|---------------|-------|
| `br_cc` | `lhs`, `rhs` | `target` | integer compare-and-branch |
| `br_cc_imm` | `lhs`, `rhs` | `target` | `rhs` is an immediate |
| `fbr_cc` | `lhs`, `rhs` | `target` | float compare-and-branch |
| `fbr_cc_zero` | `src` | `target` | float compare vs zero |
| `add_ovf` `sub_ovf` | `dst`, `lhs`, `rhs` | `target` | branch taken on overflow |
| `syscall_br` | *(none)* | `target` | branch taken on syscall error |
| `set_cc` `set_cc_imm` | `lhs`, `rhs` | `dst`, `cc` | `cond` is `cset`; `rhs` an immediate for `_imm` |
| `sel_cc` `sel_cc_imm` | `lhs`, `rhs` | `dst`, `lhs`, `rhs`, `cc` | `cond` is `csel`; the reader's `lhs`/`rhs` are the true/false values (a second `lhs`/`rhs` after `cond`) |

An optional `share` field (value `"true"`) marks a branch that reuses the
immediately preceding fused op's comparison rather than recomputing it — used for
multi-way branches on one compare, and, from `-O2` on AArch64 and x86-64, for a
branch directly after an `add_ovf`/`sub_ovf` whose zero test the flag-reuse
rows deleted (`./mfb spec architecture native`, "MIR flag reuse"): it reads the
arithmetic's flags, which the riscv64 selector, re-emitting the setter for a
shared branch, refuses for an arithmetic setter (it never receives one — the
rows do not run there). [[src/codegen/engine/mir/mir.rs:FUSED_SHARE_FIELD]]

### Condition codes

The `cond` field carries the branch condition as one of these values:

`b.eq` `b.ne` `b.ge` `b.lt` `b.gt` `b.le` `b.hi` `b.lo` `b.hs` `b.mi` `b.pl` `b.ls` `b.vc` `b.vs`

— or, for a compare-and-set/select, the reader's mnemonic `cset`/`csel`, whose
own `cc` field is one of the ten integer conditions `eq` `ne` `lt` `ge` `gt` `le`
(signed) and `lo` `hs` `hi` `ls` (unsigned). Float comparisons have no
set/select form; their value is still a branch diamond. [[src/arch/ops.rs:CondCode]]

Signed orderings use `b.ge`/`b.lt`/`b.gt`/`b.le`; unsigned use
`b.hi`/`b.lo`/`b.ls`; `b.vs`/`b.vc` test overflow (set/clear) for `add_ovf`/
`sub_ovf` and the syscall error check. [[src/arch/ops.rs:CodeOp]] `b.hs`
(C set) has one producer, the Level-2 checked-operation fusion row, which ends
an `adds` with `Backend::carry_set_branch` — `b.hs` on AArch64, `b.lo` (`jb`) on
x86-64, because the condition names describe a compare (after a compare
AArch64 C = 1 means *no* borrow; x86-64 CF = 1 is both borrow and carry). An
`adds` + carry branch lowers to `add_ovf` with that `cond` like any `adds` +
flag branch. [[src/optimizer/opt2/checkfuse.rs:fuse]]
`b.pl` (N clear) is the exact complement of `b.mi`; its one producer is the
Level-1 layout rows, which replace a branch by `CodeOp::inverse_branch` after
selection (plan-188-C). [[src/optimizer/opt2/layout.rs:invert_fallthroughs]]

## The `--mir` dump (`mfb build --mir`)

`--mir` is the neutral counterpart to `--ncode`: it serializes the MIR stream
captured **before** register allocation and instruction selection, as stable,
versioned JSON. The whole-module form is deliberately ISA-independent — no
`target` / `arch` field, but this does not guarantee identical dumps across targets: platform
entry/helpers, imports, and physical-register helper streams can differ. [[src/codegen/engine/mir/mir.rs:MirPlan]]
[[src/codegen/engine/builder/lower_module.rs:lower_module_mir_for_platform]]

Builder-emitted functions appear with their pre-allocation MIR (virtual
registers `%vN`/`%fN`); the hand-written runtime helpers, which never pass
through the pre-allocation seam, appear over their final physical-register
stream — so the dump is complete and honest about what is neutral versus not.
[[src/codegen/engine/mir/mir.rs:build_mir_plan]]

Relocations carry their **neutral intent** (`call`, `data_addr_hi`,
`data_addr_lo`, `got_load_hi`, `got_load_lo`) rather than the concrete reloc kind
a backend picks. [[src/codegen/engine/mir/mir.rs:MirRelocation]]
[[src/codegen/engine/types/types.rs:RelocIntent]]

```json
{
  "format": "mfb-mir",
  "version": 1,
  "project": "demo",
  "entrySymbol": "_mfb_fn_main",
  "functions": [
    {
      "name": "main",
      "symbol": "_mfb_fn_main",
      "returns": "Nothing",
      "params": [],
      "instructions": [
        { "op": "addr_of", "dst": "%v0", "symbol": "_mfb_str_0" },
        { "op": "mov", "dst": "%v1", "src": "%v0" },
        { "op": "call", "target": "_mfb_rt_io_io_print" }
      ],
      "relocations": [
        { "from": "_mfb_fn_main", "to": "_mfb_rt_io_io_print",
          "intent": "call", "binding": "global", "library": null }
      ]
    }
  ]
}
```

## See Also

- ./mfb spec architecture native-ir — the NIR the code builder derives from
- ./mfb spec architecture native — the per-target code plan and code generation
- ./mfb spec architecture artifacts — the `--mir` dump among build outputs
- ./mfb spec architecture aarch64-instruction-set — how the in-tree backend realizes MIR ops as concrete instructions
- ./mfb spec memory native-calling-convention — the register/ABI rules a backend realizes
- ./mfb spec linker symbols-and-relocations — how the neutral reloc intents are emitted
