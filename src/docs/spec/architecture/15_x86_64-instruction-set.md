# x86-64 Instruction Set

The `linux-x86_64` and `windows-x86_64` backends use the x86-64 ISA backend. It consumes the
**same neutral MIR** the shared builders and helpers produce and plugs in through
the `mir::Backend` trait, with no edits to the AArch64 path. Where the AArch64
backend turns each abstract op into one or more fixed 32-bit words, the x86-64
backend turns each into a variable-length x86-64 encoding (REX / ModRM / SIB /
opcode bytes). [[src/arch/x86_64/mod.rs:1]] [[src/arch/x86_64/backend.rs:X86_64Backend]]
This topic specifies the x86-64 op repertoire, its encodings, and how it differs
from AArch64. The register set and ABI are canonical in
`./mfb spec memory native-calling-convention`; the relocations are canonical in
`./mfb spec linker symbols-and-relocations`; the shared neutral MIR is
`./mfb spec architecture mir-instruction-set`.

## The op vocabulary is shared, not separate

x86-64 reuses the **same closed `CodeOp` enum**, shared throughout the x86
backend. There
is one neutral op set for both ISAs; the x86 encoder dispatches on
`instruction.op.mnemonic()`. The only x86-specific additions to the shared enum
are the branch variants `X86Jae`, `X86Jp`, `X86Jnp`, `X86Ja`, `X86Jb`, `X86Jbe`,
`X86Je`, `X86Jne` (never emitted for AArch64 — see *Float branches* below).
[[src/arch/x86_64/select.rs:1]] [[src/arch/ops.rs:CodeOp]] The encoder
rejects any op it cannot yet encode with a clear `Err`. [[src/arch/x86_64/encode/emitter/instruction.rs:encode_instruction]]

The backend is organized into a backend singleton, instruction selection, the
register model, relocation-intent mapping, and the machine-code
encoder. The platform layer supplies the program
entry, thread trampoline, arena mmap/munmap, and app-mode hooks. [[src/arch/x86_64/]] [[src/arch/x86_64/mod.rs:14]] [[src/target/linux_x86_64/]] [[src/target/linux_x86_64/code.rs:backend]]

## Instruction selection

`select_x86(Vec<MirInstruction>) -> Vec<CodeInstruction>` mirrors `select_aarch64`'s
structural conversion, reached through `Backend::select`. It consumes the MIR
stream by value so each non-fused instruction's field bag is moved (not cloned)
into the produced machine instruction. [[src/arch/x86_64/select.rs:select_x86]] [[src/arch/x86_64/backend.rs:select]]

- `MirOp::AddrOf` → a single `Adrp` (the x86 encoder turns it into a RIP-relative
  `lea`; AArch64's page-offset second instruction becomes zero bytes here).
- A fused flagless op is split via the shared `fused_setter_codeop` into its
  setter op plus the flag-reading branch (`cmp; jcc`), exactly the AArch64 shape.
- Non-fused MIR ops map 1:1 to a `CodeOp` via `op.to_code()`.
- After conversion, `ARENA_BASE` is renamed to `r15` and every ABI token is
  realized to its x86 register by a **direct table lookup** on its explicit
  convention (no control-flow inference).

[[src/arch/x86_64/select.rs:select_x86]]

**ABI realization is a direct table lookup keyed on a convention-explicit token.** Shared lowering names each call-boundary register by a token
that states its calling CONVENTION and role — the six-token vocabulary
`%argMFB`/`%retMFB` (MFB internal), `%argC`/`%retC` (platform C ABI), `%argSys`/
`%retSys` (kernel syscall). Every convention token is a typed
`Operand::Abi{convention, role, index}` in emission, parameter/result
locations, and fused compare-branch / `addr_of` expansion. Convention tokens
do not flow as `Raw` strings.
`select_x86` realizes each one directly:

- A typed `Operand::Abi{convention, role, index}` → `realize_abi_operand` (a direct
  table lookup). MFB's convention is **aligned**: `%argMFB`, `%retMFB`, and `%argC`
  all draw from the call-argument bank (`[rdi,rsi,rdx,rcx,…]` on SysV — an MFB result
  and its reuse as an argument are the SAME register, no staging move). Only a genuine
  C/kernel RETURN keeps `rax`: `%retC` → `rax:rdx`, `%retSys` → `rax`, `%argSys` → the
  syscall file (`rdi,rsi,rdx,r10,r8,r9`).
- The syscall-number register `%sysnr` (the one neutral token with no convention
  spelling) realizes to `rax`.
- `realize_x86_residual` then maps the mechanical leftover a selected stream still
  carries — the remaining neutral tokens (`%scratchN`/`%localN`/…) via
  `realize_abi_token` to `x9`–`x30`, then scratch `x9`–`x30` via `map_scratch_register`
  (avoiding `rax`/`rdx`, which `mul`/`div` use implicitly, and landing AArch64
  callee-saved `x19`–`x28` on x86 callee-saved `rbx`/`rbp`/`r12`/`r13`), `sp` → `rsp`,
  `x31`/`xzr` → the zero token, the `dN`/`vN`/`qN` float bank → `xmmN`, and the link
  register `x30`/`lr` dropped (`call` pushes / `ret` pops). A residual `x0`–`x8` would
  mean an unrealized ABI token escaped stage 1 and trips a `debug_assert`.

[[src/arch/x86_64/select.rs:realize_abi_operand]] [[src/arch/x86_64/select.rs:realize_x86_residual]] [[src/arch/x86_64/select.rs:map_scratch_register]]

## Encoding (REX / ModRM / SIB)

Bytes are produced by `encode_instruction` — the single source of truth for both
the emitted bytes and the reported size, so `emit_instruction` and
`instruction_size` cannot drift. An encoding's size may depend on its operands'
values — the shortest exact form is taken (plan-171-K): an ALU immediate in
−128…127 is `83 /digit ib`, else `81 /digit id`; a `[base + disp]` operand in
−128…127 is `disp8` (mod=01), else `disp32` (mod=10); `mov_imm` is `mov r32,
imm32` (`B8+rd`, which zero-extends) for `0…u32::MAX`, `mov r/m64, simm32` (REX.W
`C7 /0`) for a value that sign-extends from 32 bits, else `movabs` (REX.W
`B8+rd io`), and never `xor r, r`, which would write EFLAGS (`mov_imm` is
flag-preserving). No size depends on a distance: a label branch is `jmp rel8`/`jcc
rel8` (`EB`/`7x cb`, 2 bytes) when its `form` field is `short`, else `E9 cd`/`0F 8x
cd`, and `relax_x86_branches` chooses every form before encoding — each label
branch starts short, and a grow-only fixpoint makes long each one whose target is
outside −128…127 of the instruction's end. The patcher refuses a displacement out
of its form's reach rather than truncating it. A `br_table`'s entries stay `jmp
rel32` (the dispatch indexes a fixed 5-byte stride).
[[src/arch/x86_64/encode/relax.rs:relax_x86_branches]]
[[src/arch/x86_64/encode/emitter/integer.rs:enc_mov_imm64]]
[[src/arch/x86_64/encode/emitter/integer.rs:enc_alu_imm32]] [[src/arch/x86_64/encode/emitter/instruction.rs:encode_instruction]] [[src/arch/x86_64/encode/sizing.rs:instruction_size]]

Encoding primitives: [[src/arch/x86_64/encode/emitter/mod.rs:rex]]

- `rex(w,r,x,b)` — `0x40 | w<<3 | r<<2 | x<<1 | b`.
- `modrm(md,reg,rm)` and `sib(scale,index,base)`.
- `mem_disp32(reg,base,disp)` — `[base+disp8]` (mod=01) or `[base+disp32]`
  (mod=10), handling the rsp/r12 SIB requirement (base low bits == 4); rbp/r13
  need nothing special, since only mod=00 gives them the RIP meaning.
- `mem_rip(reg)` — `[rip+disp32]` (mod=00, rm=101); the disp32 placeholder is
  patched by a relocation.
- `alu_rr(opcode,dst,src)` — the MR reg-form (`rm := rm OP reg`).

Register numbering is architectural: `rax=0, rcx=1, rdx=2, rbx=3, rsp=4, rbp=5,
rsi=6, rdi=7, r8..r15=8..15` (with `r8`–`r15` setting the REX.B/R/X bit). A
synthetic zero token (`xzr`/`x31`) decodes to the sentinel `16` ("no register"),
used by explicit-carry ops for a "no carry-in" operand. `xmm0`–`xmm15` are
decoded by `fp_reg`. A field reads only its own class: an `xmm` name in a general-purpose field (or the
reverse) is an internal error naming the instruction (the shared class check, `./mfb spec architecture
aarch64-instruction-set`). [[src/arch/x86_64/encode/operand.rs:reg]] [[src/arch/x86_64/encode/operand.rs:fp_reg]]
[[src/arch/x86_64/encode/operand.rs:Registers]]

**Encoding correctness gate.** An encoder test asserts each op's
exact byte sequence (for example `mov rax,rbx` = `48 89 D8`). Unlike AArch64's
NEON encoding test, these are **hand-verified against the x86-64 instruction
reference, not asserted against a system assembler.** [[src/arch/x86_64/encode/tests/mod.rs:1]]
Every fixed-register expansion is also swept with each operand on each pool
register, in both preservation forms, and the sweep is executed under Rosetta 2
against each op's meaning (`tools/x86-pool-check`).
[[src/arch/x86_64/encode/tests/pool_registers.rs:every_expansion_encodes_on_every_pool_register]]

## Register model

`X86_64RegisterModel` answers the same questions the ISA-neutral linear-scan
allocator asks. [[src/arch/x86_64/regmodel.rs:X86_64RegisterModel]]

- **16 GPRs** in the integer class: `rax rbx rcx rdx rsi rdi rbp rsp r8..r15`.
- **Eleven allocatable integer registers** (plan-171-I), caller-saved first:
  `r10 r11 rcx rsi rdi r8 r9 r12 r14 rbp r13` (Win64 orders its preserved `rsi
  rdi` after the volatile ones). The argument registers, the internal 8th argument
  `rbp` and the closure environment `r13` are in the pool because the allocator's
  liveness knows what a call reads: each is busy from its setup to the call or
  function exit its definition reaches, and free outside that window (see
  `./mfb spec architecture native`, Register Allocation). A function that writes
  `rbp` or `r13` by name (an 8-argument call, a closure call), or on Win64
  `rsi`/`rdi`, saves it in its frame like a colored callee-saved register.
- **Reserved / non-allocatable, and why:** `rax` (the encoder's fixed scratch for
  `msub`, the high multiply, `rbit` and `fcvtas`; the 7th internal argument; the
  C and syscall return), `rdx` (`div_seq` overwrites it unsaved, `rbit` refuses
  it as a destination), `rbx` (the `%thread` register every function preserves),
  `rsp`, and `r15` (pinned `arena_base` — the analog of AArch64's pinned `x19`).
  `rcx` is allocatable: a variable shift saves it around the count. x86 has no
  `xzr`, so the residual `xzr`/`x31` selection path realizes as `r14`; but a zero
  *store* encodes an immediate `0` directly, so `r14` needs no pinning and stays
  allocatable.
- **Caller-saved (volatile):** `rax rcx rdx rsi rdi r8 r9 r10 r11`.
  **Callee-saved:** `rbx rbp r12 r13 r14 r15`.

[[src/arch/x86_64/regmodel.rs:INT_ALLOCATABLE]] [[src/arch/x86_64/regmodel.rs:arena_base]]

Floating point / SIMD uses `xmm0`–`xmm15`. `xmm0`–`xmm14` are allocatable; **`xmm15`
is a reserved fixed FP scratch** (the SSE encoder needs one for the non-commutative
`dst==rhs` `subsd`/`divsd` staging that has no in-place form), mirroring `r14`/`r15`
for the GPR bank. There is **no callee-saved xmm bank** under System V, so a float
live across a `call` must spill. Spill slots are 16 bytes; integer spills use the
low 8 bytes, FP spills use a 128-bit `movups` (a 64-bit `movsd` would drop a
spilled vector's high lane). [[src/arch/x86_64/regmodel.rs:FP_REGS]] [[src/arch/x86_64/regmodel.rs:spill_slot_bytes]]

## Calling convention (System V AMD64)

Arguments in `rdi rsi rdx rcx r8 r9`; return in `rax`; `syscall` (`0F 05`) with
the number in `rax` and arguments in `rdi rsi rdx r10 r8 r9`. The internal
`CALL_ARGS` table extends the six arg registers with `rax` (7th) and `rbp` (8th)
for internal 8-parameter MFBASIC calls only. An MFB result — the error-`Result`'s
fields included — is drawn from the same call-argument bank as the arguments (`rdi rsi rdx rcx …`), so a
result reused as an argument is the same register; a C call returns in `rax:rdx` (`C_RETS`).
[[src/arch/x86_64/select.rs:CALL_ARGS]] [[src/arch/x86_64/select.rs:realize_abi_operand]] [[src/arch/x86_64/select.rs:C_RETS]]

**16-byte stack alignment is the key ABI difference from AArch64.**
`frame_call_padding()` returns 8 for x86-64 (AArch64 returns 0). The `call`
instruction pushes the 8-byte return address, so a callee must add 8 to its
16-byte-aligned frame to keep `rsp` 16-byte-aligned at *its own* call sites —
otherwise libc's variadic `movaps` register-save faults. AArch64 needs none of
this because the link register is a register and nothing is pushed. The thread
trampoline applies the same re-bias (an extra `subtract_stack(8)`) since pthread
enters a C callee with `rsp ≡ 8 (mod 16)`. [[src/arch/x86_64/backend.rs:frame_call_padding]] [[src/target/linux_x86_64/code.rs:emit_thread_trampoline]]

**External-call vector marker.** An external (libc) call emits `mov eax, 8` before
`call rel32` — the System V variadic ABI's "number of vector registers used"
marker (8 is a safe superset). An internal `_mfb_*` call must **not** emit it
(internal functions may pass a 7th argument in `rax`, which the marker would
clobber). The choice is `target.starts_with("_mfb_")`. [[src/arch/x86_64/encode/emitter/instruction.rs:encode_instruction]]

Program entry reuses the shared `lower_program_entry` (Result-tag error reporting,
signal setup, RNG-seed, global init), with `select_x86` mapping neutral registers
to System V homes. x86-64 has no zero register — the neutral zero token encodes as
an immediate zero, so `r14` is allocatable. Program exit
uses `exit_group`. The `__libc_start_main` trampoline (7th argument on the stack)
applies to **app (GTK) mode only**, not console mode. [[src/target/linux_common/code.rs:emit_program_entry]] [[src/arch/x86_64/regmodel.rs:INT_ALLOCATABLE]]

## Op-specific lowerings and hazards

- **Float branches (the `X86J*` family).** After a float compare, `ucomisd` sets
  CF/ZF/PF (unordered ⇒ CF=ZF=PF=1), which differs from AArch64 `fcmp`'s NZCV, so
  the integer `b.cc → jcc` mapping would mishandle every NaN case. `x86_float_branch`
  rewrites each AArch64 float-relation branch into `x86.*` jumps reproducing the
  exact ordered-only / unordered truth set (e.g. `<` → `jp skip; jb target; skip:`;
  `!=` → `jp target; jne target`). These `x86.*` ops are inert to the shared
  `lower_to_mir`, so the stream is a fixed point on re-lowering. Integer `b.cc`
  map to `jcc` directly. [[src/arch/x86_64/select.rs:x86_float_branch]]
- **Flags are implicit.** x86 `add`/`sub` always set EFLAGS, so the flag-setting
  `adds`/`subs` share the same encoding as `add`/`sub` — except `subs d, a, d`
  (plan-189-B): `neg d; add d, a` would leave the add's CF and OF, so it is
  `xchg d, a; sub d, a; lea a, [a + d]`, whose flags are exactly `cmp a, d`'s
  and whose `lea` restores `a` without writing any. `and`/`or`/`xor` (every
  form) set SF, ZF and PF from the result and clear CF and OF, the flags of
  `test d, d`, so the Level-2 flag-reuse row drops the `cmp_imm d, 0` after one
  (`Backend::logical_ops_set_flags`); a zero-register `orr`/`eor` is a bare
  `mov` and is not one. [[src/arch/x86_64/encode/emitter/integer.rs:alu3]]
  [[src/arch/x86_64/encode/tests/checked_fusion.rs:subs_into_its_rhs_subtracts_with_the_exact_flags]]
- **A compare with zero is `test r, r`** (REX.W 85 /r, 3 bytes), for `cmp_imm r, 0`
  and `cmp r, xzr`, at every level (plan-171-B). It sets ZF, SF and PF from `r` and
  clears CF and OF exactly as `cmp r, 0` does — only AF, which nothing reads,
  differs — so every following `jcc` decides the same. Any other immediate keeps
  `cmp r/m64, imm` (REX.W 83 /7 ib or 81 /7 id). [[src/arch/x86_64/encode/emitter/integer.rs:enc_test_self]]
- **Single-bit tests** (`tbz`/`tbnz register, #bit, target`, plan-171-B): bits 0–30
  encode as `test r/m64, imm32` (REX.W F7 /0, the immediate `1<<bit`) plus `je`
  (bit clear) / `jne` (set); bits 31–63 — whose mask does not survive the imm32
  sign extension — as `bt r/m64, imm8` (REX.W 0F BA /4) plus `jae` (CF clear) /
  `jb` (set). Both write EFLAGS; the Level-1 row "Compare-with-zero branch
  (cbz/cbnz) formation" forms them, after selection, only where the flags are dead
  after the branch, from `mov_imm m, 2^k; and t, r, m; cmp t, 0; b.eq/b.ne` with
  `t` dead. The bytes are pinned against clang's assembler.
  [[src/arch/x86_64/encode/emitter/integer.rs:bit_test_branch]]
  [[src/arch/x86_64/encode/tests/bit_branches.rs:encodes_the_bit_tests_at_their_boundaries]]
- **Logical immediates** (`and_imm`/`orr_imm`/`eor_imm dst, src, #imm`,
  plan-171-C): `mov dst, src` unless they are one register, then
  `and`/`or`/`xor r/m64, imm` (REX.W 81 /4, /1, /6 id, or 83 ib for a value in
  −128…127). The CPU sign-extends the immediate, so `Backend::logical_immediate_encodable` holds exactly for a 64-bit
  value that is a sign-extended `i32` (`0x7fffffff` yes, `0x80000000` and
  `0xffffffff` no, `-1` yes); the encoder refuses any other value and the zero
  token, and never materializes a constant in a scratch (there is none free).
  Flags are those of `and r, r` — the row that forms them changes no flag a
  reader sees. The short `83 ib` form is not used (plan-171-K).
  [[src/arch/x86_64/encode/emitter/integer.rs:logical_immediate]]
  [[src/arch/x86_64/encode/tests/logical_immediates.rs:encodes_the_three_forms_with_a_sign_extended_imm32]]
- **Checked-operation fusion ops** (plan-188-B). `adds_imm dst, src, #imm` is
  `mov dst, src` unless they are one register (it writes no flags), then `add
  r/m64, imm` (REX.W 83 /0 ib, or 81 /0 id). The immediate is sign-extended, so
  CF is the unsigned 64-bit carry of `src + imm` only for `0…i32::MAX`;
  `Backend::adds_imm_encodable` holds for exactly those, and the encoder refuses
  any other value. `b.hs` is `jae` (CF clear: unsigned `>=` after a compare,
  short `73 cb` or near `0F 83 cd`). After an `add` CF = 1 means *carried*, which
  is the `b.lo` (`jb`) encoding, so `Backend::carry_set_branch` is `b.lo` here
  and `b.hs` on AArch64. After a float compare `b.hs` (≥, = or unordered) is
  `jp target; jae target`.
  [[src/arch/x86_64/encode/emitter/instruction.rs:encode_instruction]]
  [[src/arch/x86_64/encode/tests/checked_fusion.rs:adds_imm_takes_imm8_or_imm32_and_moves_first_when_dst_differs]]
  [[src/arch/x86_64/select.rs:x86_float_branch]]
- **`b.pl`** (plan-188-C) is `jns` (short `79 cb`, near `0F 89 cd`), the
  complement of `b.mi` (`js`); only the Level-1 layout rows produce it, by
  inverting a `b.mi`. After a float compare it is `jp target; jae target`
  (≥, = or unordered), like `b.hs`. Every conditional branch the selected
  stream carries and its `CodeOp::inverse_branch` encode to `jcc` opcodes that
  differ only in bit 0.
  [[src/arch/x86_64/encode/tests/checked_fusion.rs:inverse_branches_differ_in_opcode_bit_zero]]
- **A three-operand `add` is one `lea`** (plan-171-J), at every level: `add d, a,
  b` with `d` neither input encodes `lea d, [a + b]` (REX.W 8D, a SIB byte;
  `rsp` goes to the base, since SIB index 100 means "none"; an `rbp`/`r13` base
  takes an explicit `disp8 0`). `lea` writes no flags, and the neutral `add`
  promises none; `adds` keeps `mov d, a; add d, b`. The other ALU ops keep the
  `mov`, which the allocator avoids where it can: at Level 1 it colors the `dst`
  of an `add`/`sub`/`and`/`orr`/`eor`/`mul` with `lhs`'s register when `lhs`
  dies there (`RegisterModel::prefers_two_address`).
  [[src/arch/x86_64/encode/emitter/memory_forms.rs:lea_add]]
  [[src/target/shared/regmodel.rs:prefers_two_address]]
- **Combined forms** (plan-171-J, Level 1, the row "Instruction combining
  (machine)" with `CombineRules::X86`, on the selected stream): `ldr_*_idx`/
  `str_*_idx data, [base, idx]` address `[base + idx*scale]` (SIB; `scale` the
  access size when `scaled` is 1, else 1; never an `rsp` index or a zero-token
  datum); `add_shift d, a, s, lsl, k` for `k` in 1–3 is `lea d, [a + s*2^k]`
  (any other kind or amount, and `sub_shift`, is refused); and the memory-operand
  ALU ops `add_mem`/`sub_mem`/`and_mem`/`orr_mem`/`eor_mem`/`mul_mem d, l, [b,
  #o]` are `mov d, l` (unless one register) then `add`/`sub`/`and`/`or`/`xor`/
  `imul r64, [b + disp32]` (03/2B/23/0B/33 /r, 0F AF /r). They write the flags
  as the ops they replace do on x86; `d` may be `b` only when it is also `l`.
  The bytes are pinned against clang's assembler, and every form is executed on
  every pool register by `tools/x86-pool-check`.
  [[src/arch/x86_64/encode/emitter/memory_forms.rs:indexed_access]]
  [[src/arch/x86_64/encode/emitter/memory_forms.rs:add_shift]]
  [[src/arch/x86_64/encode/emitter/memory_forms.rs:alu_memory]]
  [[src/arch/x86_64/encode/tests/memory_forms.rs:memory_operand_alu_ops]]
- **Frame order** (plan-171-J, Level 1, `Backend::orders_frame_by_use`): before
  `finalize_frame`'s uniform shift, a function's frame is re-laid out by use
  density — each allocator spill slot, and each run of consecutive builder
  objects as one rigid block, moved whole with every `rsp` reference into it,
  the busiest nearest `rsp`; a function with no spill slot, or that uses `rsp`
  any other way, takes an address inside a spill slot, or reads across two
  objects keeps its layout. An access within 127 bytes of `rsp` takes the
  1-byte `disp8` (plan-171-K), which is where the ordering pays. [[src/codegen/engine/util/vreg_frame/frame_order.rs:order_by_use]]
- **Conditional set and select** (`cset dst, cc` / `csel dst, lhs, rhs, cc`,
  plan-171-D): `cset` is `setcc dst8` (0F 9x, an empty REX for `sil`/`dil`/`spl`/
  `bpl`) then `movzx dst, dst8` (REX.W 0F B6). `csel` (`lhs` when `cc` holds, else
  `rhs`) is one `cmovcc` (REX.W 0F 4x /r) when `dst` is `rhs` (`cmovcc dst, lhs`)
  or `lhs` (`cmov!cc dst, rhs`), otherwise `mov dst, rhs; cmovcc dst, lhs`; one
  register on both sides is a `mov`. The condition nibble is the `jcc` mapping
  (`lt`→`l`, `lo`→`b`, `hs`→`ae`, `hi`→`a`, `ls`→`be`, …). None of these writes
  EFLAGS, so the reader may follow its compare at any distance the allocator's
  (flag-free) spill code puts between them. The zero token is refused in every
  field: x86-64 has no zero register, and zeroing one would write the flags.
  The bytes are pinned against clang's assembler.
  [[src/arch/x86_64/encode/emitter/integer.rs:enc_conditional_set_select]]
  [[src/arch/x86_64/encode/tests/conditional.rs:cset_is_setcc_then_movzx_for_every_condition]]
- **Three-operand → two-operand.** The neutral `CodeOp` set is three-operand
  (`dst,lhs,rhs`); x86 ALU is two-operand (`dst OP= src`). `alu3` synthesizes the
  three-operand form with `dst==lhs` in place, `dst==rhs` by commutative swap (or,
  for `sub`, negate-then-add; for `subs`, the exchange above), else a `mov dst,lhs` first. It also handles a
  zero-token `lhs` (AArch64 freely sources `xzr`). `dst==src1` aliasing hazards are
  handled per op (mul/imul commutativity, `msub` minuend capture, SSE staging in
  `xmm15`, div staging the divisor when it aliases rax/rdx). [[src/arch/x86_64/encode/emitter/integer.rs:alu3]]
- **Synthesized instructions with no single-op x86 form:** `rbit` (bit-reverse via
  stride swaps + `bswap`), `clz` (`lzcnt`, ABM / x86-64-v2), `rev_w`/`rev_x`
  (`bswap`), variable shifts/rotate through CL, `mulhi` (`mul`/`imul` → rdx),
  `div`/`idiv` (rax/rdx + `cqo` / `xor rdx,rdx`). Explicit-carry `add_carry`/
  `sub_borrow` set CF from a register carry-in with `bt carry_in, 0` (which leaves
  the register unchanged), then `adc`/`sbb`, then `setc`+`movzx` for a register
  carry-out; with no carry-in it is `add`/`sub`, and a zero `rhs` with a wanted
  carry still emits `add d, 0`/`sub d, 0` so CF is the op's own (0), never the
  previous instruction's. A `carry_flag` marker (the carry-chain row) drops the
  `bt` for `in` (CF is the previous step's carry) and the `setc`+`movzx` for
  `out`, whose CF stays the carry-out: `sub_borrow` with `dst = rhs` then takes
  `cmp lhs, rhs; not dst; lea`, never `neg; add`.
  [[src/arch/x86_64/encode/emitter/integer.rs:enc_add_carry]]
  [[src/arch/x86_64/encode/emitter/integer.rs:enc_sub_borrow]]
- **`rep_stosb_zero base, src`** (plan-183-A, the arena zero fill): `rep stosb` needs
  rdi, rcx and al, which the allocator does not model. The encoder pushes rax, rcx and
  rdi, moves `base`/`src` into rdi/rcx through the stack (correct whichever registers
  they are), clears eax, runs `rep stosb` and pops the three back, so the op reads its
  two operands and changes no register. DF is clear at every call boundary in both
  ABIs. [[src/arch/x86_64/encode/emitter/instruction.rs:encode_instruction]]

- **`br_table src, dst, dst2, case…`** (plan-171-F, a dense `MATCH`): a fixed
  20-byte dispatch and one 5-byte `jmp rel32` per entry, the table inside the
  instruction — `lea dst2, [src + src*4 + 0]`, `lea dst, [rip + 8]` (the table
  follows the next two instructions), `lea dst, [dst + dst2 + 0]`, `jmp dst`
  (with a REX prefix always, so 3 bytes). Every form is `lea`, so the dispatch
  writes no flags, like its AArch64 and riscv64 forms; the `disp8 0` forms keep the
  size fixed whichever registers the allocator chose (an `rbp`/`r13` base needs a
  displacement, the others do not). `src` is read before either scratch is
  written, so either may alias it; the two scratches must differ, and none may be
  `rsp`. Each entry is a label patch, like `b`. x86-64 has no free scratch register
  outside the allocatable pool, which is why the op carries two allocator-chosen
  ones. [[src/arch/x86_64/encode/emitter/integer.rs:br_table]]
  [[src/arch/x86_64/encode/tests/br_table.rs:encodes_the_dispatch_and_its_entries]]

## Floating point and SIMD → xmm

- **Scalar doubles (SSE2).** The AArch64 `dN` bank maps 1:1 to `xmmN` (and the
  128-bit `vN`/`qN` aliases map to the same `xmmN`). Ops: `addsd/subsd/mulsd/divsd`,
  `sqrtsd`, `ucomisd` (`fcmp_d`), `movq` reinterprets, `movaps` copy, `cvtsi2sd`/
  `cvttsd2si` conversions, `cvtsd2ss`/`cvtss2sd` for the binary32 pair
  (`fcvt_s_from_d`/`fcvt_d_from_s`), SSE4.1 `roundsd` for directed rounding, and ties-away
  emulated as `trunc(x + copysign(0.5, x))`. `fneg`/`fabs` build the sign mask in
  `xmm15` — no memory-mask constant. `fminnm_d`/`fmaxnm_d` (`math::min`/`max(Float)`)
  order the zeros as AArch64 `fminnm`/`fmaxnm` and RISC-V `fmin.d`/`fmax.d` do
  (`-0.0 < +0.0`): a bare `minsd`/`maxsd` returns its second operand on a ±0 tie
  (`-1.0 * 0.0` reaches one), so each runs in both operand orders, one in `xmm15`,
  and the two results are combined with `orpd` for min (`-0.0` when either operand
  is) and `andpd` for max (`+0.0` when either is). The orders agree whenever the
  operands differ. A NaN operand is outside the contract.
  [[src/arch/x86_64/encode/emitter/sse.rs:sse_min_max_ordered_zeros]]
- **v128 SIMD (SSE2 / SSE4.1 / SSE4.2).** 128-bit load/store is `movups`. Packed
  f64×2 arithmetic uses the `66 0F` forms (`addpd`/`subpd`/`mulpd`/`divpd`, and
  `minpd`/`maxpd` combined per lane exactly as the scalar `minsd`/`maxsd` above, so
  `fmin_v`/`fmax_v` order the zeros too), packed i64×2 uses `paddq`/`psubq`, bitwise uses `pand`/`por`/`pxor`,
  plus `sqrtpd`, `roundpd`, and NaN-correct `cmppd`/`pcmpgtq`/`pcmpeqq`. Lane
  extract is `movq`/`pextrq`; broadcast is `movq`+`punpcklqdq`. [[src/arch/x86_64/encode/emitter/instruction.rs:encode_instruction]]
- **FMA3.** `fmla_v`/`fmls_v` use `vfmadd231pd`/`vfnmadd231pd` (3-byte VEX,
  x86-64-v3) for single-rounding parity with AArch64 `fmla`/`fmls`. The four scalar
  fused ops `fmadd_d`/`fmsub_d`/`fnmsub_d`/`fnmadd_d` use the matching 231-form
  `sd` opcodes (`vfmadd231sd` B9 / `vfmsub231sd` BB / `vfnmadd231sd` BD /
  `vfnmsub231sd` BF) — same VEX prefix as the packed form, opcode LSB odd. The
  `addend` is staged in the reserved `xmm15` so `dst` need not alias a source; as
  on AArch64 the neutral mnemonic names the result, so `fnmsub_d`→`vfnmadd231sd`
  and `fnmadd_d`→`vfnmsub231sd`. [[src/arch/x86_64/encode/emitter/sse.rs:enc_vfma231sd]]
- **Emulated where SSE has no form:** packed i64↔f64 conversions (`fcvtzs_v`/
  `scvtf_v`) run lane-serial through rax/rdx + `xmm15` (`pshufd 0xEE` brings lane 1
  to lane 0); `sshr_v` (arithmetic i64 lane shift-right) uses `psrlq` plus a
  sign-fill from `pcmpgtq`. At the AArch64-legal boundary `sshr_v #64` the fill is
  kept unshifted and `psrlq dst, 64` zeroes the lane, so the `por` yields the sign
  fill; `shl_v`/`ushr_v` take the same boundary as the zero an x86 count > 63
  already produces. A lane shift above 64 is rejected.
  [[src/arch/x86_64/encode/emitter/instruction.rs:encode_instruction]]

## Unsupported ops on x86-64

The encoder rejects ops it does not encode with an explicit `Err`
(`x86 encode: unsupported op {op}`) rather than miscompiling.
[[src/arch/x86_64/encode/emitter/instruction.rs:encode_instruction]]

- **AArch64-only forms:** `stp`/`ldp` (plan-171-A) and `cbz`/`cbnz` (plan-171-B) are
  refused by name — no producer emits them for x86-64 (`supports_pair_access` is
  false; a compare with zero is already `test r, r`) — and so are the plan-171-G
  combined forms outside the x86 rule set (`sub_shift`, `madd`, the bitfield
  extracts, `csinc`/`csneg`).
- **Unsupported SIMD ops:** `fcvtas_v` (nearest ties-away vector), `sshl_v`,
  `ushl_v` (per-lane variable shifts). The `sshl_v` rejection is pinned by the
  `unsupported_op_errors` test. [[src/arch/x86_64/encode/tests/image_and_coverage.rs:unsupported_op_errors]]
- **`arena_base` is pinned on `r15`** (the analog of AArch64's pinned `x19`),
  outside the integer allocatable set.

`str_u16` is a supported shared op; the encoder emits a 16-bit memory store.
[[src/arch/ops.rs:StrU16]] [[src/arch/x86_64/encode/emitter/instruction.rs:encode_instruction]]

## See Also

* ./mfb spec architecture aarch64-instruction-set — the sibling AArch64 op catalog
* ./mfb spec architecture mir-instruction-set — the shared neutral MIR both ISAs select from
* ./mfb spec memory native-calling-convention — registers, ABI, and clobber sets
* ./mfb spec linker symbols-and-relocations — the relocation kinds that patch RIP-relative references
* ./mfb spec linker linux-x86_64 — the x86-64 ELF container and dynamic linking
