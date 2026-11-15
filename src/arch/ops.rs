#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CodeOp {
    Label,
    Mov,
    MovImm,
    Add,
    Adds,
    Sub,
    Subs,
    And,
    Orr,
    Eor,
    Mvn,
    Mul,
    SMulH,
    UMulH,
    /// Explicit-carry add (plan-00-G §4): `add_carry dst, carry_out, lhs, rhs,
    /// carry_in` — `dst = lhs + rhs + carry_in` (mod 2^64), `carry_out` = the
    /// unsigned carry (0/1) as a **value**, not the flags register. Unlike `adc`
    /// the carry is an explicit operand, so a 128-bit add survives register
    /// allocation (a spill/move between limbs can no longer clobber the carry).
    /// `carry_in`/`carry_out` may be `xzr` (no carry-in / carry-out discarded).
    /// Atomic: the AArch64 backend expands it to `adds; cset` (no carry-in) or
    /// `cmp; adcs; cset` (carry-in register) so the flag never escapes the op
    /// (x86 `adc`, rv64 add+`sltu`).
    AddCarry,
    /// Explicit-borrow subtract (plan-00-G §4): `sub_borrow dst, borrow_out,
    /// lhs, rhs, borrow_in` — `dst = lhs - rhs - borrow_in`, `borrow_out` the
    /// borrow (0/1) as a value. The subtractive counterpart to [`Self::AddCarry`].
    SubBorrow,
    Rorv,
    RorvW,
    Lslv,
    Lsrv,
    Asrv,
    Clz,
    Rbit,
    RevW,
    RevX,
    /// `sxtw Xd, Wn` — sign-extend the low 32 bits of `src` into the full 64-bit
    /// `dst`. Used to narrow a C function's `int` return (whose upper 32 bits are
    /// ABI-undefined per AAPCS64) before a 64-bit signed compare — see the flush
    /// `fsync` check (bug-04). The aarch64 `cmp_imm` is 64-bit, so a raw `-1`
    /// left with cleared upper bits would otherwise read as positive.
    Sxtw,
    SDiv,
    UDiv,
    MSub,
    LslImm,
    LsrImm,
    AsrImm,
    AddImm,
    /// plan-188-B: `adds_imm dst, src, #imm` — `dst = src + imm`, setting the
    /// flags (AArch64 `ADDS #imm12`, x86-64 `add r/m64, imm`). Produced only by
    /// the Level-2 checked-operation fusion row (`opt2::checkfuse`), with an
    /// immediate `Backend::adds_imm_encodable` accepts; riscv64 refuses it.
    AddsImm,
    SubImm,
    /// plan-171-C: `and_imm dst, src, #imm` — `dst = src & imm`, the logical
    /// immediate forms (AArch64 `and #bitmask`, x86-64 `and r/m64, imm32`,
    /// riscv64 `andi`). Only an immediate the active backend's
    /// `Backend::logical_immediate_encodable` accepts may be produced; an
    /// encoder handed any other value refuses it (a producer bug).
    AndImm,
    /// plan-171-C: `orr_imm dst, src, #imm` — `dst = src | imm` (see [`Self::AndImm`]).
    OrrImm,
    /// plan-171-C: `eor_imm dst, src, #imm` — `dst = src ^ imm` (see [`Self::AndImm`]).
    EorImm,
    SubSp,
    AddSp,
    CmpImm,
    Cmp,
    /// plan-171-D: conditional set — `cset dst, cc` writes 1 to `dst` when
    /// condition `cc` (a [`CondCode`] name) holds after the immediately
    /// preceding `cmp`/`cmp_imm`, else 0. Fields `dst`, `cc`. Produced only
    /// paired with its compare (`abi::compare_and_set`), which `lower_to_mir`
    /// fuses into the flagless `set_cc`/`set_cc_imm`; reads the flags, writes
    /// none on any backend (AArch64 `csinc`, x86-64 `setcc` + `movzx`; riscv64
    /// selects an `slt` sequence and never encodes it).
    Cset,
    /// plan-171-D: conditional select — `csel dst, lhs, rhs, cc` writes `lhs`
    /// to `dst` when `cc` holds after the preceding compare, else `rhs`. Fields
    /// `dst`, `lhs` (value if true), `rhs` (value if false), `cc`. Paired with
    /// its compare (`abi::compare_and_select`) like [`Self::Cset`]; AArch64
    /// `csel`, x86-64 `cmovcc` (plus a `mov` of the false value when `dst` is
    /// neither input), riscv64 a branch-free mask sequence.
    Csel,
    BranchEq,
    BranchNe,
    BranchGe,
    BranchLt,
    BranchGt,
    BranchLe,
    BranchVc,
    /// `b.vs` — branch if the overflow flag is set. After `fcmp`, V is set on an
    /// unordered (NaN) result, so this is the FP-domain non-finite NaN check
    /// (plan-16 Piece B).
    BranchVs,
    BranchHi,
    BranchLo,
    /// plan-188-B: `b.hs` — branch if C is set (AArch64 `HS`/`CS`). After a
    /// compare it is unsigned `>=`; after an `adds` it is "the add carried".
    /// x86-64 encodes it as `jae` (CF = 0), the compare meaning only — the
    /// carry branch after an x86 `add` is `b.lo` (`jb`); ask
    /// `Backend::carry_set_branch`.
    BranchHs,
    /// `b.mi` — branch if N (negative) is set. After `fcmp` an ordered
    /// less-than sets N and every other ordered relation (and an unordered NaN)
    /// clears it, so this is the IEEE float `<` (unordered ⇒ false; plan-17).
    BranchMi,
    /// plan-188-C: `b.pl` — branch if N is clear, the exact complement of
    /// `b.mi` (AArch64 `PL`, x86-64 `jns`). Produced only by the Level-1
    /// layout rows (`opt2::layout`), which invert a `b.mi`.
    BranchPl,
    /// `b.ls` — branch if C clear or Z set. After `fcmp` an ordered less-than
    /// (C=0) or equal (Z=1) takes it while greater and unordered (C=1, Z=0) do
    /// not, so this is the IEEE float `<=` (unordered ⇒ false; plan-17).
    BranchLs,
    /// x86-only float-compare branch helpers (plan-00-H). `ucomisd` sets CF/ZF/PF
    /// (not the AArch64 NZCV the `b.cc` mnemonics read), so `select_x86` rewrites
    /// a branch following a float compare into these: `X86Jae` (jae, CF=0 — the
    /// clean unordered-excluding `>=`), `X86Jp`/`X86Jnp` (jp/jnp — the parity
    /// = unordered test for `<>`/NaN and its complement). Never emitted for
    /// AArch64.
    X86Jae,
    X86Jp,
    X86Jnp,
    X86Ja,
    X86Jb,
    X86Jbe,
    X86Je,
    X86Jne,
    /// plan-171-B: compare-with-zero and single-bit-test branches. `cbz`/`cbnz`
    /// (fields `register`, `target`) branch when `register` is / is not zero;
    /// `tbz`/`tbnz` (fields `register`, `bit`, `target`, plus `scratch` on
    /// riscv64) branch when bit `bit` (0–63) of `register` is clear / set. They
    /// read no flags. AArch64 encodes them natively (flagless); x86-64 encodes
    /// `tbz`/`tbnz` as `test r, imm32` or `bt r, imm8` plus `jcc` (which write
    /// EFLAGS); riscv64 encodes `tbz`/`tbnz` as `andi`/`slli` into the dead
    /// `scratch` register plus a long-form branch. Produced only on the final,
    /// selected stream by the Level-1 row `optimizer::opt2::cbranch` — never in
    /// the register allocator's input (they name a register at a terminator,
    /// the bug-746 hazard). `cbz`/`cbnz` are formed for AArch64 only: x86-64
    /// encodes `cmp_imm r, 0` as `test r, r` directly, and riscv64's `rv.br`
    /// already compares with `zero`.
    Cbz,
    Cbnz,
    Tbz,
    Tbnz,
    Branch,
    BranchLink,
    BranchLinkRegister,
    BranchSelf,
    /// plan-171-F: multiway branch — `br_table src, dst, dst2, case…` jumps to
    /// the `src`-th `case` label (fields `src` the index, read; `dst`/`dst2`
    /// two def-only scratch registers the expansion writes; one `case` field
    /// per entry, in index order). The producer guarantees `0 <= src < count`
    /// (a bounds check branches to the default first). Each backend encodes it
    /// as one fixed-size unit whose table of unconditional jumps is part of the
    /// instruction: AArch64 `adr; add …, lsl #2; br; b case…`, x86-64
    /// `lea; lea [rip]; lea; jmp r; jmp rel32 case…`, riscv64 `slli; auipc;
    /// add; jalr; jal case…`. No data object, no relocation; writes no flags. An
    /// unconditional block terminator whose successors are every `case`
    /// (`regalloc::analysis::branch_targets`).
    BrTable,
    Svc,
    Ret,
    LdrU64,
    LdrU32,
    LdrU16,
    LdrU8,
    StrU64,
    StrU32,
    StrU16,
    StrU8,
    /// AArch64 store-release / load-acquire (`stlr Xt,[Xn]`, `ldar Xt,[Xn]`,
    /// `ldar Wt,[Xn]`), base register only, no offset (bug-564). A plain
    /// `str`/`ldr` may be observed by another core out of program order under
    /// the ARMv8 memory model; these are its one-way fences. A store-release
    /// becomes visible only after every program-order-prior store, and a
    /// load-acquire executes before every program-order-later load. They exist
    /// for a gate-then-payload publication shared with a thread the program does
    /// not own (the macOS Network.framework handlers). Never emitted for x86-64
    /// or riscv64.
    StlrU64,
    LdarU64,
    LdarU32,
    /// plan-183-A: `mrs Xd, DCZID_EL0` — read the AArch64 data-cache zero ID register
    /// (whether `dc zva` is permitted, and its block size). Emitted only by the
    /// AArch64 program entry. Never emitted for x86-64 or riscv64.
    MrsDczid,
    /// plan-183-A: `dc zva, Xn` — zero one `DCZID_EL0`-sized block of memory at the
    /// block-aligned address in `base`. Emitted only by the AArch64 arena zero fill.
    DcZva,
    /// plan-183-A: x86-64 `rep stosb` zero fill of `src` bytes at `base`. The encoder
    /// saves and restores the implicit `rdi`/`rcx`/`rax` around it, so the op has no
    /// register effect beyond its two reads. Emitted only by the x86-64 arena zero fill.
    RepStosbZero,
    /// plan-171-A: AArch64 store/load pair — `stp`/`ldp` of two X registers
    /// (`width` 8) or two Q registers (`width` 16) at `[base, #offset]`
    /// (`addressing` `offset`), `[base, #offset]!` (`pre`, base written back
    /// first) or `[base], #offset` (`post`, base written back after). Fields:
    /// `src`/`src2` (store) or `dst`/`dst2` (load) — `src`/`dst` at the lower
    /// address — then `base`, `offset` (signed bytes), `addressing`, `width`.
    /// Produced only after register allocation, by `finalize_frame`'s save area
    /// and the Level-1 pairing row, and only when the backend
    /// `supports_pair_access`. Never emitted for x86-64 or riscv64.
    Stp,
    Ldp,
    /// 64-bit FP scalar load/store (`ldr d`/`str d`), used to spill and reload an
    /// FP-class virtual register (plan-03 Stage C).
    LdrD,
    StrD,
    /// plan-171-G: AArch64-only combined forms, produced only after
    /// `finalize_frame` by the Level-1 combine row (`optimizer::opt2::combine`)
    /// and only for a backend that `supports_combined_forms`. Register-offset
    /// loads/stores `ldr_*_idx dst, [base, idx{, lsl #log2(size)}]` /
    /// `str_*_idx src, [base, idx{, lsl}]` (fields `dst`/`src`, `base`,
    /// `idx` — the index register; `index` is `umov`'s lane — and `scaled` 0/1); `add_shift`/`sub_shift dst = lhs ± (rhs <kind>
    /// #shift)` (`kind` lsl/lsr/asr, `shift` 1–63); `madd dst = addend +
    /// lhs*rhs`; `ubfx`/`sbfx`/`ubfiz`/`sbfiz dst, src, #lsb, #width`;
    /// `csinc dst = cc ? lhs : rhs+1`, `csneg dst = cc ? lhs : -rhs` (`cc` read
    /// from the flags, like `csel`). None reads or writes the flags except
    /// that `csinc`/`csneg` read them. x86-64 and riscv64 never receive them.
    LdrU64Idx,
    LdrU32Idx,
    LdrU16Idx,
    LdrU8Idx,
    LdrDIdx,
    StrU64Idx,
    StrU32Idx,
    StrU16Idx,
    StrU8Idx,
    StrDIdx,
    AddShift,
    SubShift,
    Madd,
    Ubfx,
    Sbfx,
    Ubfiz,
    Sbfiz,
    Csinc,
    Csneg,
    /// plan-189-D: AArch64-only bit-field inserts `bfi dst, src, #lsb, #width`
    /// (`dst<lsb+width-1:lsb> = src<width-1:0>`) and `bfxil dst, src, #lsb,
    /// #width` (`dst<width-1:0> = src<lsb+width-1:lsb>`), every other bit of
    /// `dst` kept: both READ `dst` (`regalloc::analysis::reads_destination`).
    /// Formed only on the final stream by the Level-1 bit-field insert row
    /// (`optimizer::opt2::bitinsert`), only for the AArch64 combine rules; they
    /// read and write no flags. x86-64 and riscv64 never receive them.
    Bfi,
    Bfxil,
    /// plan-190-A: AArch64-only single-register writeback accesses
    /// `<op>_wb data, [base], #offset` (`addressing` `post`: access at `base`,
    /// then `base += offset`) and `<op>_wb data, [base, #offset]!` (`pre`:
    /// `base += offset`, then access at the new `base`), `offset` the signed
    /// unscaled imm9 (−256…255). The base is a definition as well as a use
    /// (`regalloc::analysis::effect`). Formed only on the final stream, last in
    /// `machine::finish_selected`, by the Level-1 pre/post-index addressing row
    /// (`optimizer::opt2::writeback`); x86-64 and riscv64 never receive them.
    LdrU64Wb,
    LdrU32Wb,
    LdrU16Wb,
    LdrU8Wb,
    LdrDWb,
    LdrQWb,
    StrU64Wb,
    StrU32Wb,
    StrU16Wb,
    StrU8Wb,
    StrDWb,
    StrQWb,
    /// plan-171-J: x86-64-only memory-operand ALU forms `op_mem dst, lhs,
    /// [base, #offset]` (`dst = lhs OP mem64`), formed after `finalize_frame`
    /// by the combine row's R7 from `ldr_u64 t, [base, #offset] ; op dst, lhs,
    /// t`. Like the x86 `add`/`sub`/`imul` they replace, they write the flags
    /// (nothing reads them: the neutral ops they replace set none). AArch64 and
    /// riscv64 never receive them.
    AddMem,
    SubMem,
    AndMem,
    OrrMem,
    EorMem,
    MulMem,
    Adrp,
    AddPageOff,
    FMovXFromD,
    FMovDFromX,
    /// `fmov Dd, Dn` — move one scalar `d`-register into another, used to update a
    /// loop-promoted float local's resident register (plan-03 Stage D).
    FMovDFromD,
    FAddD,
    FSubD,
    FMulD,
    FDivD,
    /// `fminnm Dd, Dn, Dm` / `fmaxnm Dd, Dn, Dm` — scalar double min/max with the
    /// IEEE-754 number semantics (a finite operand wins over a NaN). Selected for
    /// `math::min`/`max(Float)` (plan-02 Phase 1).
    FMinnmD,
    FMaxnmD,
    FNegD,
    /// `fabs Dd, Dn` — scalar double absolute value, used by the FP-domain
    /// finiteness check to fold ±Inf together before the `fcmp` (plan-16 Piece B).
    FAbsD,
    FSqrtD,
    /// `fcvt Sd, Dn` / `fcvt Dd, Sn` — narrow a double to binary32 (round to
    /// nearest even) / widen a binary32 to a double, in the same FP register
    /// file. Used by `LINK` `CFloat` marshaling (bug-788).
    FCvtSFromD,
    FCvtDFromS,
    FCmpD,
    FCmpZeroD,
    SCvtfDFromX,
    FCvtzsXFromD,
    FCvtmsXFromD,
    FCvtpsXFromD,
    FCvtasXFromD,
    // --- NEON vector ops (plan-01-simd Phase 1) ---
    // 128-bit vector load/store.
    LdrQ,
    StrQ,
    // FP three-same `.2d` (two f64 lanes).
    FAddV,
    FSubV,
    FMulV,
    FDivV,
    FMlaV,
    FMlsV,
    FMinV,
    FMaxV,
    FCmGtV,
    FCmGeV,
    FCmEqV,
    // FP two-reg-misc `.2d`.
    FAbsV,
    FNegV,
    FSqrtV,
    FRintpV,
    FRintmV,
    FRintaV,
    FRintnV,
    FRintzV,
    FCvtzsV,
    FCvtasV,
    ScvtfV,
    // FP compare-against-zero `.2d`.
    FCmGtZeroV,
    FCmGeZeroV,
    FCmEqZeroV,
    FCmLtZeroV,
    FCmLeZeroV,
    // Integer three-same `.2d` (two i64 lanes).
    AddV,
    SubV,
    CmGtV,
    CmGeV,
    CmEqV,
    SshlV,
    UshlV,
    // Integer two-reg-misc `.2d`.
    NegV,
    AbsV,
    // plan-39 K2: `.8B` popcount + horizontal add (for `bits::popCount`).
    Cnt8bV,
    Addv8bV,
    // Bitwise three-same `.16b`.
    AndV,
    OrrV,
    EorV,
    BslV,
    BitV,
    // Shifted-immediate `.2d`.
    ShlV,
    SshrV,
    UshrV,
    // Lane broadcast / extract.
    DupVFromX,
    UmovXFromV,
    /// Scalar fused multiply-add: `dst = addend + lhs*rhs` (round once). Used by the
    /// Float transcendental kernels' scalar tail so it is bit-identical to the
    /// vector `fmla_v` Horner steps (plan-01-simd §4.6), and by scalar `a*b±c`
    /// fusion (plan-02 Phase 3).
    FMaddD,
    /// The other three scalar fused multiply-add sign combinations (plan-02 §5), all
    /// single-rounded, fields `dst`,`addend`,`lhs`,`rhs`. Neutral MIR semantics
    /// (each backend selects the native form that computes the same result):
    ///   `fmsub_d`  = `lhs*rhs - addend`
    ///   `fnmsub_d` = `addend - lhs*rhs`
    ///   `fnmadd_d` = `-(lhs*rhs) - addend`
    FMsubD,
    FNmsubD,
    FNmaddD,
    /// rv64-only native compare-and-branch (plan-99), synthesized by
    /// `select_riscv64` when it expands a flagless fused `br_cc`/`br_cc_imm` (or a
    /// float compare's `rv.fcmp` bool). RISC-V has no flags, so a compare-and-branch
    /// is a single B-type instruction: `b<cond> lhs, rhs, target`. Fields carry
    /// `lhs`/`rhs` (GPRs; `rhs` may be `zero`) plus a `cond` (`eq`/`ne`/`lt`/`ge`/
    /// `ltu`/`geu`) and a `target` label. Never emitted for AArch64/x86.
    RvBr,
    /// rv64-only float compare into a GPR (plan-99): `feq.d`/`flt.d`/`fle.d dst,
    /// lhs, rhs` — RISC-V's flagless float comparison writes a 0/1 GPR the
    /// following `rv.br` tests. Fields: `dst` (GPR), `lhs`/`rhs` (FP), `cmp`
    /// (`eq`/`lt`/`le`). Never emitted for AArch64/x86.
    RvFcmp,
    /// rv64-only signed set-less-than: `slt dst, lhs, rhs` → `dst = (lhs < rhs)`
    /// (signed) as 0/1. Synthesized by the `v128` scalarizer for lane-compare
    /// masks. Never emitted for AArch64/x86.
    Slt,
    /// rv64-only unsigned set-less-than (`sltu`). Never emitted for AArch64/x86.
    Sltu,
    /// rv64-only RISC-V Vector (RVV) instruction (plan-32-B). One CodeOp stands
    /// for the whole `OP-V` family; the specific vector mnemonic (`vfadd.vv`,
    /// `vsetivli`, `vle64.v`, …) is carried in a `vop` field and the encoder
    /// table-drives its `funct6`/`funct3`/`vm`/operand-shape from there (mirroring
    /// how `RvBr`/`RvFcmp` carry their sub-op in a `cond`/`cmp` field). Synthesized
    /// by the `v128` dual-path lowering (plan-32-C); never emitted for AArch64/x86.
    RvVop,
}

/// plan-188-C: the `rv.br` condition taken exactly when `cond` is not
/// (`eq`/`ne`, `lt`/`ge`, `ltu`/`geu`); `None` for any other spelling.
pub(crate) fn invert_rv_cond(cond: &str) -> Option<&'static str> {
    Some(match cond {
        "eq" => "ne",
        "ne" => "eq",
        "lt" => "ge",
        "ge" => "lt",
        "ltu" => "geu",
        "geu" => "ltu",
        _ => return None,
    })
}

impl CodeOp {
    pub(crate) fn mnemonic(self) -> &'static str {
        match self {
            CodeOp::Label => "label",
            CodeOp::Mov => "mov",
            CodeOp::MovImm => "mov_imm",
            CodeOp::Add => "add",
            CodeOp::Adds => "adds",
            CodeOp::Sub => "sub",
            CodeOp::Subs => "subs",
            CodeOp::And => "and",
            CodeOp::Orr => "orr",
            CodeOp::Eor => "eor",
            CodeOp::Mvn => "mvn",
            CodeOp::Mul => "mul",
            CodeOp::SMulH => "smulh",
            CodeOp::UMulH => "umulh",
            CodeOp::AddCarry => "add_carry",
            CodeOp::SubBorrow => "sub_borrow",
            CodeOp::Rorv => "rorv",
            CodeOp::RorvW => "rorv_w",
            CodeOp::Lslv => "lslv",
            CodeOp::Lsrv => "lsrv",
            CodeOp::Asrv => "asrv",
            CodeOp::Clz => "clz",
            CodeOp::Rbit => "rbit",
            CodeOp::RevW => "rev_w",
            CodeOp::RevX => "rev_x",
            CodeOp::Sxtw => "sxtw",
            CodeOp::SDiv => "sdiv",
            CodeOp::UDiv => "udiv",
            CodeOp::MSub => "msub",
            CodeOp::LslImm => "lsl_imm",
            CodeOp::LsrImm => "lsr_imm",
            CodeOp::AsrImm => "asr_imm",
            CodeOp::AddImm => "add_imm",
            CodeOp::AddsImm => "adds_imm",
            CodeOp::SubImm => "sub_imm",
            CodeOp::AndImm => "and_imm",
            CodeOp::OrrImm => "orr_imm",
            CodeOp::EorImm => "eor_imm",
            CodeOp::Cset => "cset",
            CodeOp::Csel => "csel",
            CodeOp::SubSp => "sub_sp",
            CodeOp::AddSp => "add_sp",
            CodeOp::CmpImm => "cmp_imm",
            CodeOp::Cmp => "cmp",
            CodeOp::BranchEq => "b.eq",
            CodeOp::BranchNe => "b.ne",
            CodeOp::BranchGe => "b.ge",
            CodeOp::BranchLt => "b.lt",
            CodeOp::BranchGt => "b.gt",
            CodeOp::BranchLe => "b.le",
            CodeOp::BranchVc => "b.vc",
            CodeOp::BranchVs => "b.vs",
            CodeOp::BranchHi => "b.hi",
            CodeOp::BranchLo => "b.lo",
            CodeOp::BranchHs => "b.hs",
            CodeOp::BranchMi => "b.mi",
            CodeOp::BranchPl => "b.pl",
            CodeOp::BranchLs => "b.ls",
            CodeOp::X86Jae => "x86.jae",
            CodeOp::X86Jp => "x86.jp",
            CodeOp::X86Jnp => "x86.jnp",
            CodeOp::X86Ja => "x86.ja",
            CodeOp::X86Jb => "x86.jb",
            CodeOp::X86Jbe => "x86.jbe",
            CodeOp::X86Je => "x86.je",
            CodeOp::X86Jne => "x86.jne",
            CodeOp::Cbz => "cbz",
            CodeOp::Cbnz => "cbnz",
            CodeOp::Tbz => "tbz",
            CodeOp::Tbnz => "tbnz",
            CodeOp::Branch => "b",
            CodeOp::BranchLink => "bl",
            CodeOp::BranchLinkRegister => "blr",
            CodeOp::BranchSelf => "branch_self",
            CodeOp::BrTable => "br_table",
            CodeOp::Svc => "svc",
            CodeOp::Ret => "ret",
            CodeOp::LdrU64 => "ldr_u64",
            CodeOp::LdrU32 => "ldr_u32",
            CodeOp::LdrU16 => "ldr_u16",
            CodeOp::LdrU8 => "ldr_u8",
            CodeOp::StrU64 => "str_u64",
            CodeOp::StrU32 => "str_u32",
            CodeOp::StrU16 => "str_u16",
            CodeOp::StrU8 => "str_u8",
            CodeOp::StlrU64 => "stlr_u64",
            CodeOp::LdarU64 => "ldar_u64",
            CodeOp::LdarU32 => "ldar_u32",
            CodeOp::MrsDczid => "mrs_dczid",
            CodeOp::DcZva => "dc_zva",
            CodeOp::RepStosbZero => "rep_stosb_zero",
            CodeOp::Stp => "stp",
            CodeOp::Ldp => "ldp",
            CodeOp::LdrD => "ldr_d",
            CodeOp::StrD => "str_d",
            CodeOp::LdrU64Idx => "ldr_u64_idx",
            CodeOp::LdrU32Idx => "ldr_u32_idx",
            CodeOp::LdrU16Idx => "ldr_u16_idx",
            CodeOp::LdrU8Idx => "ldr_u8_idx",
            CodeOp::LdrDIdx => "ldr_d_idx",
            CodeOp::StrU64Idx => "str_u64_idx",
            CodeOp::StrU32Idx => "str_u32_idx",
            CodeOp::StrU16Idx => "str_u16_idx",
            CodeOp::StrU8Idx => "str_u8_idx",
            CodeOp::StrDIdx => "str_d_idx",
            CodeOp::AddShift => "add_shift",
            CodeOp::SubShift => "sub_shift",
            CodeOp::Madd => "madd",
            CodeOp::Ubfx => "ubfx",
            CodeOp::Sbfx => "sbfx",
            CodeOp::Ubfiz => "ubfiz",
            CodeOp::Sbfiz => "sbfiz",
            CodeOp::Bfi => "bfi",
            CodeOp::Bfxil => "bfxil",
            CodeOp::LdrU64Wb => "ldr_u64_wb",
            CodeOp::LdrU32Wb => "ldr_u32_wb",
            CodeOp::LdrU16Wb => "ldr_u16_wb",
            CodeOp::LdrU8Wb => "ldr_u8_wb",
            CodeOp::LdrDWb => "ldr_d_wb",
            CodeOp::LdrQWb => "ldr_q_wb",
            CodeOp::StrU64Wb => "str_u64_wb",
            CodeOp::StrU32Wb => "str_u32_wb",
            CodeOp::StrU16Wb => "str_u16_wb",
            CodeOp::StrU8Wb => "str_u8_wb",
            CodeOp::StrDWb => "str_d_wb",
            CodeOp::StrQWb => "str_q_wb",
            CodeOp::Csinc => "csinc",
            CodeOp::Csneg => "csneg",
            CodeOp::AddMem => "add_mem",
            CodeOp::SubMem => "sub_mem",
            CodeOp::AndMem => "and_mem",
            CodeOp::OrrMem => "orr_mem",
            CodeOp::EorMem => "eor_mem",
            CodeOp::MulMem => "mul_mem",
            CodeOp::Adrp => "adrp",
            CodeOp::AddPageOff => "add_pageoff",
            CodeOp::FMovXFromD => "fmov_x_from_d",
            CodeOp::FMovDFromX => "fmov_d_from_x",
            CodeOp::FMovDFromD => "fmov_d_from_d",
            CodeOp::FAddD => "fadd_d",
            CodeOp::FSubD => "fsub_d",
            CodeOp::FMulD => "fmul_d",
            CodeOp::FDivD => "fdiv_d",
            CodeOp::FMinnmD => "fminnm_d",
            CodeOp::FMaxnmD => "fmaxnm_d",
            CodeOp::FNegD => "fneg_d",
            CodeOp::FAbsD => "fabs_d",
            CodeOp::FSqrtD => "fsqrt_d",
            CodeOp::FCvtSFromD => "fcvt_s_from_d",
            CodeOp::FCvtDFromS => "fcvt_d_from_s",
            CodeOp::FCmpD => "fcmp_d",
            CodeOp::FCmpZeroD => "fcmp_zero_d",
            CodeOp::SCvtfDFromX => "scvtf_d_from_x",
            CodeOp::FCvtzsXFromD => "fcvtzs_x_from_d",
            CodeOp::FCvtmsXFromD => "fcvtms_x_from_d",
            CodeOp::FCvtpsXFromD => "fcvtps_x_from_d",
            CodeOp::FCvtasXFromD => "fcvtas_x_from_d",
            CodeOp::LdrQ => "ldr_q",
            CodeOp::StrQ => "str_q",
            CodeOp::FAddV => "fadd_v",
            CodeOp::FSubV => "fsub_v",
            CodeOp::FMulV => "fmul_v",
            CodeOp::FDivV => "fdiv_v",
            CodeOp::FMlaV => "fmla_v",
            CodeOp::FMlsV => "fmls_v",
            CodeOp::FMinV => "fmin_v",
            CodeOp::FMaxV => "fmax_v",
            CodeOp::FCmGtV => "fcmgt_v",
            CodeOp::FCmGeV => "fcmge_v",
            CodeOp::FCmEqV => "fcmeq_v",
            CodeOp::FAbsV => "fabs_v",
            CodeOp::FNegV => "fneg_v",
            CodeOp::FSqrtV => "fsqrt_v",
            CodeOp::FRintpV => "frintp_v",
            CodeOp::FRintmV => "frintm_v",
            CodeOp::FRintaV => "frinta_v",
            CodeOp::FRintnV => "frintn_v",
            CodeOp::FRintzV => "frintz_v",
            CodeOp::FCvtzsV => "fcvtzs_v",
            CodeOp::FCvtasV => "fcvtas_v",
            CodeOp::ScvtfV => "scvtf_v",
            CodeOp::FCmGtZeroV => "fcmgt_zero_v",
            CodeOp::FCmGeZeroV => "fcmge_zero_v",
            CodeOp::FCmEqZeroV => "fcmeq_zero_v",
            CodeOp::FCmLtZeroV => "fcmlt_zero_v",
            CodeOp::FCmLeZeroV => "fcmle_zero_v",
            CodeOp::AddV => "add_v",
            CodeOp::SubV => "sub_v",
            CodeOp::CmGtV => "cmgt_v",
            CodeOp::CmGeV => "cmge_v",
            CodeOp::CmEqV => "cmeq_v",
            CodeOp::SshlV => "sshl_v",
            CodeOp::UshlV => "ushl_v",
            CodeOp::NegV => "neg_v",
            CodeOp::AbsV => "abs_v",
            CodeOp::Cnt8bV => "cnt8b_v",
            CodeOp::Addv8bV => "addv8b_v",
            CodeOp::AndV => "and_v",
            CodeOp::OrrV => "orr_v",
            CodeOp::EorV => "eor_v",
            CodeOp::BslV => "bsl_v",
            CodeOp::BitV => "bit_v",
            CodeOp::ShlV => "shl_v",
            CodeOp::SshrV => "sshr_v",
            CodeOp::UshrV => "ushr_v",
            CodeOp::DupVFromX => "dup_v_from_x",
            CodeOp::UmovXFromV => "umov_x_from_v",
            CodeOp::FMaddD => "fmadd_d",
            CodeOp::FMsubD => "fmsub_d",
            CodeOp::FNmsubD => "fnmsub_d",
            CodeOp::FNmaddD => "fnmadd_d",
            CodeOp::RvBr => "rv.br",
            CodeOp::RvFcmp => "rv.fcmp",
            CodeOp::Slt => "rv.slt",
            CodeOp::Sltu => "rv.sltu",
            CodeOp::RvVop => "rv.vop",
        }
    }

    /// plan-188-C: the conditional branch taken exactly when this one is not,
    /// for every flag state (an unordered `fcmp` included): AArch64 condition
    /// pairs differ only in bit 0 of their code, x86-64 `jcc` pairs only in bit 0
    /// of their opcode. `None` for every other op — `rv.br` inverts by its
    /// `cond` field ([`invert_rv_cond`]), and `cbz`/`tbz` and friends are formed
    /// only after the layout rows run.
    pub(crate) fn inverse_branch(self) -> Option<CodeOp> {
        use CodeOp::*;
        Some(match self {
            BranchEq => BranchNe,
            BranchNe => BranchEq,
            BranchGe => BranchLt,
            BranchLt => BranchGe,
            BranchGt => BranchLe,
            BranchLe => BranchGt,
            BranchVc => BranchVs,
            BranchVs => BranchVc,
            BranchHi => BranchLs,
            BranchLs => BranchHi,
            BranchLo => BranchHs,
            BranchHs => BranchLo,
            BranchMi => BranchPl,
            BranchPl => BranchMi,
            X86Jae => X86Jb,
            X86Jb => X86Jae,
            X86Ja => X86Jbe,
            X86Jbe => X86Ja,
            X86Je => X86Jne,
            X86Jne => X86Je,
            X86Jp => X86Jnp,
            X86Jnp => X86Jp,
            _ => return None,
        })
    }

    /// plan-190-A: the writeback form of a plain single `[base, #offset]`
    /// access (`ldr_u64` → `ldr_u64_wb`, …), or `None` for every other op.
    pub(crate) fn writeback_of(self) -> Option<CodeOp> {
        Some(match self {
            CodeOp::LdrU64 => CodeOp::LdrU64Wb,
            CodeOp::LdrU32 => CodeOp::LdrU32Wb,
            CodeOp::LdrU16 => CodeOp::LdrU16Wb,
            CodeOp::LdrU8 => CodeOp::LdrU8Wb,
            CodeOp::LdrD => CodeOp::LdrDWb,
            CodeOp::LdrQ => CodeOp::LdrQWb,
            CodeOp::StrU64 => CodeOp::StrU64Wb,
            CodeOp::StrU32 => CodeOp::StrU32Wb,
            CodeOp::StrU16 => CodeOp::StrU16Wb,
            CodeOp::StrU8 => CodeOp::StrU8Wb,
            CodeOp::StrD => CodeOp::StrDWb,
            CodeOp::StrQ => CodeOp::StrQWb,
            _ => return None,
        })
    }

    /// plan-190-A: one of the twelve single writeback accesses, whose `base`
    /// the access writes as well as reads.
    pub(crate) fn is_single_writeback(self) -> bool {
        matches!(
            self,
            CodeOp::LdrU64Wb
                | CodeOp::LdrU32Wb
                | CodeOp::LdrU16Wb
                | CodeOp::LdrU8Wb
                | CodeOp::LdrDWb
                | CodeOp::LdrQWb
                | CodeOp::StrU64Wb
                | CodeOp::StrU32Wb
                | CodeOp::StrU16Wb
                | CodeOp::StrU8Wb
                | CodeOp::StrDWb
                | CodeOp::StrQWb
        )
    }

    pub(crate) fn from_mnemonic(op: &str) -> Result<Self, String> {
        match op {
            "label" => Ok(CodeOp::Label),
            "mov" => Ok(CodeOp::Mov),
            "mov_imm" => Ok(CodeOp::MovImm),
            "add" => Ok(CodeOp::Add),
            "adds" => Ok(CodeOp::Adds),
            "sub" => Ok(CodeOp::Sub),
            "subs" => Ok(CodeOp::Subs),
            "and" => Ok(CodeOp::And),
            "orr" => Ok(CodeOp::Orr),
            "eor" => Ok(CodeOp::Eor),
            "mvn" => Ok(CodeOp::Mvn),
            "mul" => Ok(CodeOp::Mul),
            "smulh" => Ok(CodeOp::SMulH),
            "umulh" => Ok(CodeOp::UMulH),
            "add_carry" => Ok(CodeOp::AddCarry),
            "sub_borrow" => Ok(CodeOp::SubBorrow),
            "rorv" => Ok(CodeOp::Rorv),
            "rorv_w" => Ok(CodeOp::RorvW),
            "lslv" => Ok(CodeOp::Lslv),
            "lsrv" => Ok(CodeOp::Lsrv),
            "asrv" => Ok(CodeOp::Asrv),
            "clz" => Ok(CodeOp::Clz),
            "rbit" => Ok(CodeOp::Rbit),
            "rev_w" => Ok(CodeOp::RevW),
            "rev_x" => Ok(CodeOp::RevX),
            "sxtw" => Ok(CodeOp::Sxtw),
            "sdiv" => Ok(CodeOp::SDiv),
            "udiv" => Ok(CodeOp::UDiv),
            "msub" => Ok(CodeOp::MSub),
            "lsl_imm" => Ok(CodeOp::LslImm),
            "lsr_imm" => Ok(CodeOp::LsrImm),
            "asr_imm" => Ok(CodeOp::AsrImm),
            "add_imm" => Ok(CodeOp::AddImm),
            "adds_imm" => Ok(CodeOp::AddsImm),
            "sub_imm" => Ok(CodeOp::SubImm),
            "and_imm" => Ok(CodeOp::AndImm),
            "orr_imm" => Ok(CodeOp::OrrImm),
            "eor_imm" => Ok(CodeOp::EorImm),
            "cset" => Ok(CodeOp::Cset),
            "csel" => Ok(CodeOp::Csel),
            "sub_sp" => Ok(CodeOp::SubSp),
            "add_sp" => Ok(CodeOp::AddSp),
            "cmp_imm" => Ok(CodeOp::CmpImm),
            "cmp" => Ok(CodeOp::Cmp),
            "b.eq" => Ok(CodeOp::BranchEq),
            "b.ne" => Ok(CodeOp::BranchNe),
            "b.ge" => Ok(CodeOp::BranchGe),
            "b.lt" => Ok(CodeOp::BranchLt),
            "b.gt" => Ok(CodeOp::BranchGt),
            "b.le" => Ok(CodeOp::BranchLe),
            "b.vc" => Ok(CodeOp::BranchVc),
            "b.vs" => Ok(CodeOp::BranchVs),
            "b.hi" => Ok(CodeOp::BranchHi),
            "b.lo" => Ok(CodeOp::BranchLo),
            "b.hs" => Ok(CodeOp::BranchHs),
            "b.mi" => Ok(CodeOp::BranchMi),
            "b.pl" => Ok(CodeOp::BranchPl),
            "b.ls" => Ok(CodeOp::BranchLs),
            "x86.jae" => Ok(CodeOp::X86Jae),
            "x86.jp" => Ok(CodeOp::X86Jp),
            "x86.jnp" => Ok(CodeOp::X86Jnp),
            "x86.ja" => Ok(CodeOp::X86Ja),
            "x86.jb" => Ok(CodeOp::X86Jb),
            "x86.jbe" => Ok(CodeOp::X86Jbe),
            "x86.je" => Ok(CodeOp::X86Je),
            "x86.jne" => Ok(CodeOp::X86Jne),
            "cbz" => Ok(CodeOp::Cbz),
            "cbnz" => Ok(CodeOp::Cbnz),
            "tbz" => Ok(CodeOp::Tbz),
            "tbnz" => Ok(CodeOp::Tbnz),
            "b" => Ok(CodeOp::Branch),
            "bl" => Ok(CodeOp::BranchLink),
            "blr" => Ok(CodeOp::BranchLinkRegister),
            "branch_self" => Ok(CodeOp::BranchSelf),
            "br_table" => Ok(CodeOp::BrTable),
            "svc" => Ok(CodeOp::Svc),
            "ret" => Ok(CodeOp::Ret),
            "ldr_u64" => Ok(CodeOp::LdrU64),
            "ldr_u32" => Ok(CodeOp::LdrU32),
            "ldr_u16" => Ok(CodeOp::LdrU16),
            "ldr_u8" => Ok(CodeOp::LdrU8),
            "str_u64" => Ok(CodeOp::StrU64),
            "str_u32" => Ok(CodeOp::StrU32),
            "str_u16" => Ok(CodeOp::StrU16),
            "str_u8" => Ok(CodeOp::StrU8),
            "stlr_u64" => Ok(CodeOp::StlrU64),
            "ldar_u64" => Ok(CodeOp::LdarU64),
            "ldar_u32" => Ok(CodeOp::LdarU32),
            "mrs_dczid" => Ok(CodeOp::MrsDczid),
            "dc_zva" => Ok(CodeOp::DcZva),
            "rep_stosb_zero" => Ok(CodeOp::RepStosbZero),
            "stp" => Ok(CodeOp::Stp),
            "ldp" => Ok(CodeOp::Ldp),
            "ldr_d" => Ok(CodeOp::LdrD),
            "str_d" => Ok(CodeOp::StrD),
            "ldr_u64_idx" => Ok(CodeOp::LdrU64Idx),
            "ldr_u32_idx" => Ok(CodeOp::LdrU32Idx),
            "ldr_u16_idx" => Ok(CodeOp::LdrU16Idx),
            "ldr_u8_idx" => Ok(CodeOp::LdrU8Idx),
            "ldr_d_idx" => Ok(CodeOp::LdrDIdx),
            "str_u64_idx" => Ok(CodeOp::StrU64Idx),
            "str_u32_idx" => Ok(CodeOp::StrU32Idx),
            "str_u16_idx" => Ok(CodeOp::StrU16Idx),
            "str_u8_idx" => Ok(CodeOp::StrU8Idx),
            "str_d_idx" => Ok(CodeOp::StrDIdx),
            "add_shift" => Ok(CodeOp::AddShift),
            "sub_shift" => Ok(CodeOp::SubShift),
            "madd" => Ok(CodeOp::Madd),
            "ubfx" => Ok(CodeOp::Ubfx),
            "sbfx" => Ok(CodeOp::Sbfx),
            "ubfiz" => Ok(CodeOp::Ubfiz),
            "sbfiz" => Ok(CodeOp::Sbfiz),
            "bfi" => Ok(CodeOp::Bfi),
            "bfxil" => Ok(CodeOp::Bfxil),
            "ldr_u64_wb" => Ok(CodeOp::LdrU64Wb),
            "ldr_u32_wb" => Ok(CodeOp::LdrU32Wb),
            "ldr_u16_wb" => Ok(CodeOp::LdrU16Wb),
            "ldr_u8_wb" => Ok(CodeOp::LdrU8Wb),
            "ldr_d_wb" => Ok(CodeOp::LdrDWb),
            "ldr_q_wb" => Ok(CodeOp::LdrQWb),
            "str_u64_wb" => Ok(CodeOp::StrU64Wb),
            "str_u32_wb" => Ok(CodeOp::StrU32Wb),
            "str_u16_wb" => Ok(CodeOp::StrU16Wb),
            "str_u8_wb" => Ok(CodeOp::StrU8Wb),
            "str_d_wb" => Ok(CodeOp::StrDWb),
            "str_q_wb" => Ok(CodeOp::StrQWb),
            "csinc" => Ok(CodeOp::Csinc),
            "csneg" => Ok(CodeOp::Csneg),
            "add_mem" => Ok(CodeOp::AddMem),
            "sub_mem" => Ok(CodeOp::SubMem),
            "and_mem" => Ok(CodeOp::AndMem),
            "orr_mem" => Ok(CodeOp::OrrMem),
            "eor_mem" => Ok(CodeOp::EorMem),
            "mul_mem" => Ok(CodeOp::MulMem),
            "adrp" => Ok(CodeOp::Adrp),
            "add_pageoff" => Ok(CodeOp::AddPageOff),
            "fmov_x_from_d" => Ok(CodeOp::FMovXFromD),
            "fmov_d_from_x" => Ok(CodeOp::FMovDFromX),
            "fmov_d_from_d" => Ok(CodeOp::FMovDFromD),
            "fadd_d" => Ok(CodeOp::FAddD),
            "fsub_d" => Ok(CodeOp::FSubD),
            "fmul_d" => Ok(CodeOp::FMulD),
            "fdiv_d" => Ok(CodeOp::FDivD),
            "fminnm_d" => Ok(CodeOp::FMinnmD),
            "fmaxnm_d" => Ok(CodeOp::FMaxnmD),
            "fneg_d" => Ok(CodeOp::FNegD),
            "fabs_d" => Ok(CodeOp::FAbsD),
            "fsqrt_d" => Ok(CodeOp::FSqrtD),
            "fcvt_s_from_d" => Ok(CodeOp::FCvtSFromD),
            "fcvt_d_from_s" => Ok(CodeOp::FCvtDFromS),
            "fcmp_d" => Ok(CodeOp::FCmpD),
            "fcmp_zero_d" => Ok(CodeOp::FCmpZeroD),
            "scvtf_d_from_x" => Ok(CodeOp::SCvtfDFromX),
            "fcvtzs_x_from_d" => Ok(CodeOp::FCvtzsXFromD),
            "fcvtms_x_from_d" => Ok(CodeOp::FCvtmsXFromD),
            "fcvtps_x_from_d" => Ok(CodeOp::FCvtpsXFromD),
            "fcvtas_x_from_d" => Ok(CodeOp::FCvtasXFromD),
            "ldr_q" => Ok(CodeOp::LdrQ),
            "str_q" => Ok(CodeOp::StrQ),
            "fadd_v" => Ok(CodeOp::FAddV),
            "fsub_v" => Ok(CodeOp::FSubV),
            "fmul_v" => Ok(CodeOp::FMulV),
            "fdiv_v" => Ok(CodeOp::FDivV),
            "fmla_v" => Ok(CodeOp::FMlaV),
            "fmls_v" => Ok(CodeOp::FMlsV),
            "fmin_v" => Ok(CodeOp::FMinV),
            "fmax_v" => Ok(CodeOp::FMaxV),
            "fcmgt_v" => Ok(CodeOp::FCmGtV),
            "fcmge_v" => Ok(CodeOp::FCmGeV),
            "fcmeq_v" => Ok(CodeOp::FCmEqV),
            "fabs_v" => Ok(CodeOp::FAbsV),
            "fneg_v" => Ok(CodeOp::FNegV),
            "fsqrt_v" => Ok(CodeOp::FSqrtV),
            "frintp_v" => Ok(CodeOp::FRintpV),
            "frintm_v" => Ok(CodeOp::FRintmV),
            "frinta_v" => Ok(CodeOp::FRintaV),
            "frintn_v" => Ok(CodeOp::FRintnV),
            "frintz_v" => Ok(CodeOp::FRintzV),
            "fcvtzs_v" => Ok(CodeOp::FCvtzsV),
            "fcvtas_v" => Ok(CodeOp::FCvtasV),
            "scvtf_v" => Ok(CodeOp::ScvtfV),
            "fcmgt_zero_v" => Ok(CodeOp::FCmGtZeroV),
            "fcmge_zero_v" => Ok(CodeOp::FCmGeZeroV),
            "fcmeq_zero_v" => Ok(CodeOp::FCmEqZeroV),
            "fcmlt_zero_v" => Ok(CodeOp::FCmLtZeroV),
            "fcmle_zero_v" => Ok(CodeOp::FCmLeZeroV),
            "add_v" => Ok(CodeOp::AddV),
            "sub_v" => Ok(CodeOp::SubV),
            "cmgt_v" => Ok(CodeOp::CmGtV),
            "cmge_v" => Ok(CodeOp::CmGeV),
            "cmeq_v" => Ok(CodeOp::CmEqV),
            "sshl_v" => Ok(CodeOp::SshlV),
            "ushl_v" => Ok(CodeOp::UshlV),
            "neg_v" => Ok(CodeOp::NegV),
            "abs_v" => Ok(CodeOp::AbsV),
            "cnt8b_v" => Ok(CodeOp::Cnt8bV),
            "addv8b_v" => Ok(CodeOp::Addv8bV),
            "and_v" => Ok(CodeOp::AndV),
            "orr_v" => Ok(CodeOp::OrrV),
            "eor_v" => Ok(CodeOp::EorV),
            "bsl_v" => Ok(CodeOp::BslV),
            "bit_v" => Ok(CodeOp::BitV),
            "shl_v" => Ok(CodeOp::ShlV),
            "sshr_v" => Ok(CodeOp::SshrV),
            "ushr_v" => Ok(CodeOp::UshrV),
            "dup_v_from_x" => Ok(CodeOp::DupVFromX),
            "umov_x_from_v" => Ok(CodeOp::UmovXFromV),
            "fmadd_d" => Ok(CodeOp::FMaddD),
            "fmsub_d" => Ok(CodeOp::FMsubD),
            "fnmsub_d" => Ok(CodeOp::FNmsubD),
            "fnmadd_d" => Ok(CodeOp::FNmaddD),
            "rv.br" => Ok(CodeOp::RvBr),
            "rv.fcmp" => Ok(CodeOp::RvFcmp),
            "rv.slt" => Ok(CodeOp::Slt),
            "rv.sltu" => Ok(CodeOp::Sltu),
            "rv.vop" => Ok(CodeOp::RvVop),
            // This file is the arch-NEUTRAL op vocabulary for every backend
            // (bug-82 moved it out of `aarch64/`), so the message must not name
            // one -- a bad mnemonic on the x86 or riscv path misreported aarch64.
            other => Err(format!("code op '{other}' is not encodable")),
        }
    }
}

/// plan-171-D: the integer condition a [`CodeOp::Cset`]/[`CodeOp::Csel`] reads
/// after `cmp lhs, rhs` — the AArch64 names, carried as the `cc` field's text.
/// Signed `lt`/`ge`/`gt`/`le`, unsigned `lo`/`hs`/`hi`/`ls`, and `eq`/`ne`.
/// Float conditions are not here: a float comparison value stays a branch
/// (plan-171-D Open Decision 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CondCode {
    Eq,
    Ne,
    Lt,
    Ge,
    Gt,
    Le,
    Lo,
    Hs,
    Hi,
    Ls,
}

impl CondCode {
    /// Every condition, for exhaustive tests.
    #[cfg(test)]
    pub(crate) const ALL: [CondCode; 10] = [
        CondCode::Eq,
        CondCode::Ne,
        CondCode::Lt,
        CondCode::Ge,
        CondCode::Gt,
        CondCode::Le,
        CondCode::Lo,
        CondCode::Hs,
        CondCode::Hi,
        CondCode::Ls,
    ];

    /// The `cc` field spelling.
    pub(crate) fn name(self) -> &'static str {
        match self {
            CondCode::Eq => "eq",
            CondCode::Ne => "ne",
            CondCode::Lt => "lt",
            CondCode::Ge => "ge",
            CondCode::Gt => "gt",
            CondCode::Le => "le",
            CondCode::Lo => "lo",
            CondCode::Hs => "hs",
            CondCode::Hi => "hi",
            CondCode::Ls => "ls",
        }
    }

    /// Parse a `cc` field spelling.
    pub(crate) fn parse(text: &str) -> Option<CondCode> {
        Some(match text {
            "eq" => CondCode::Eq,
            "ne" => CondCode::Ne,
            "lt" => CondCode::Lt,
            "ge" => CondCode::Ge,
            "gt" => CondCode::Gt,
            "le" => CondCode::Le,
            "lo" => CondCode::Lo,
            "hs" => CondCode::Hs,
            "hi" => CondCode::Hi,
            "ls" => CondCode::Ls,
            _ => return None,
        })
    }

    /// The condition that holds exactly when this one does not.
    pub(crate) fn invert(self) -> CondCode {
        match self {
            CondCode::Eq => CondCode::Ne,
            CondCode::Ne => CondCode::Eq,
            CondCode::Lt => CondCode::Ge,
            CondCode::Ge => CondCode::Lt,
            CondCode::Gt => CondCode::Le,
            CondCode::Le => CondCode::Gt,
            CondCode::Lo => CondCode::Hs,
            CondCode::Hs => CondCode::Lo,
            CondCode::Hi => CondCode::Ls,
            CondCode::Ls => CondCode::Hi,
        }
    }

    /// Whether the condition holds after `cmp a, b` (64-bit operands).
    pub(crate) fn holds(self, a: u64, b: u64) -> bool {
        let (sa, sb) = (a as i64, b as i64);
        match self {
            CondCode::Eq => a == b,
            CondCode::Ne => a != b,
            CondCode::Lt => sa < sb,
            CondCode::Ge => sa >= sb,
            CondCode::Gt => sa > sb,
            CondCode::Le => sa <= sb,
            CondCode::Lo => a < b,
            CondCode::Hs => a >= b,
            CondCode::Hi => a > b,
            CondCode::Ls => a <= b,
        }
    }

    /// The `b.<cond>` branch the loop lowering may emit for the condition.
    /// `Hs` has none: `b.hs` exists since plan-188-B, but only the Level-2
    /// checked-operation fusion row produces it, so the loop lowering (the
    /// only caller) keeps its `-O0`/`-O1` code unchanged.
    pub(crate) fn branch_mnemonic(self) -> Option<&'static str> {
        Some(match self {
            CondCode::Eq => "b.eq",
            CondCode::Ne => "b.ne",
            CondCode::Lt => "b.lt",
            CondCode::Ge => "b.ge",
            CondCode::Gt => "b.gt",
            CondCode::Le => "b.le",
            CondCode::Lo => "b.lo",
            CondCode::Hi => "b.hi",
            CondCode::Ls => "b.ls",
            CondCode::Hs => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `CodeOp` round-trips: `from_mnemonic(op.mnemonic()) == Ok(op)`.
    /// The list is exhaustive, so a missing variant is a compile error via the
    /// match, and this drives both the `mnemonic` and `from_mnemonic` tables.
    #[test]
    fn mnemonic_round_trips_for_all_ops() {
        const ALL: &[CodeOp] = &[
            CodeOp::Label,
            CodeOp::Mov,
            CodeOp::MovImm,
            CodeOp::Add,
            CodeOp::Adds,
            CodeOp::Sub,
            CodeOp::Subs,
            CodeOp::And,
            CodeOp::Orr,
            CodeOp::Eor,
            CodeOp::Mvn,
            CodeOp::Mul,
            CodeOp::SMulH,
            CodeOp::UMulH,
            CodeOp::AddCarry,
            CodeOp::SubBorrow,
            CodeOp::Rorv,
            CodeOp::RorvW,
            CodeOp::Lslv,
            CodeOp::Lsrv,
            CodeOp::Asrv,
            CodeOp::Clz,
            CodeOp::Rbit,
            CodeOp::RevW,
            CodeOp::RevX,
            CodeOp::Sxtw,
            CodeOp::SDiv,
            CodeOp::UDiv,
            CodeOp::MSub,
            CodeOp::LslImm,
            CodeOp::LsrImm,
            CodeOp::AsrImm,
            CodeOp::AddImm,
            CodeOp::AddsImm,
            CodeOp::SubImm,
            CodeOp::AndImm,
            CodeOp::OrrImm,
            CodeOp::EorImm,
            CodeOp::Cset,
            CodeOp::Csel,
            CodeOp::SubSp,
            CodeOp::AddSp,
            CodeOp::CmpImm,
            CodeOp::Cmp,
            CodeOp::BranchEq,
            CodeOp::BranchNe,
            CodeOp::BranchGe,
            CodeOp::BranchLt,
            CodeOp::BranchGt,
            CodeOp::BranchLe,
            CodeOp::BranchVc,
            CodeOp::BranchVs,
            CodeOp::BranchHi,
            CodeOp::BranchLo,
            CodeOp::BranchHs,
            CodeOp::BranchMi,
            CodeOp::BranchPl,
            CodeOp::BranchLs,
            CodeOp::X86Jae,
            CodeOp::X86Jp,
            CodeOp::X86Jnp,
            CodeOp::X86Ja,
            CodeOp::X86Jb,
            CodeOp::X86Jbe,
            CodeOp::X86Je,
            CodeOp::X86Jne,
            CodeOp::Cbz,
            CodeOp::Cbnz,
            CodeOp::Tbz,
            CodeOp::Tbnz,
            CodeOp::Branch,
            CodeOp::BranchLink,
            CodeOp::BranchLinkRegister,
            CodeOp::BranchSelf,
            CodeOp::BrTable,
            CodeOp::Svc,
            CodeOp::Ret,
            CodeOp::LdrU64,
            CodeOp::LdrU32,
            CodeOp::LdrU16,
            CodeOp::LdrU8,
            CodeOp::StrU64,
            CodeOp::StrU32,
            CodeOp::StrU16,
            CodeOp::StrU8,
            CodeOp::StlrU64,
            CodeOp::LdarU64,
            CodeOp::LdarU32,
            CodeOp::MrsDczid,
            CodeOp::DcZva,
            CodeOp::RepStosbZero,
            CodeOp::Stp,
            CodeOp::Ldp,
            CodeOp::LdrD,
            CodeOp::StrD,
            CodeOp::LdrU64Idx,
            CodeOp::LdrU32Idx,
            CodeOp::LdrU16Idx,
            CodeOp::LdrU8Idx,
            CodeOp::LdrDIdx,
            CodeOp::StrU64Idx,
            CodeOp::StrU32Idx,
            CodeOp::StrU16Idx,
            CodeOp::StrU8Idx,
            CodeOp::StrDIdx,
            CodeOp::AddShift,
            CodeOp::SubShift,
            CodeOp::Madd,
            CodeOp::Ubfx,
            CodeOp::Sbfx,
            CodeOp::Ubfiz,
            CodeOp::Sbfiz,
            CodeOp::Csinc,
            CodeOp::Csneg,
            CodeOp::Bfi,
            CodeOp::Bfxil,
            CodeOp::LdrU64Wb,
            CodeOp::LdrU32Wb,
            CodeOp::LdrU16Wb,
            CodeOp::LdrU8Wb,
            CodeOp::LdrDWb,
            CodeOp::LdrQWb,
            CodeOp::StrU64Wb,
            CodeOp::StrU32Wb,
            CodeOp::StrU16Wb,
            CodeOp::StrU8Wb,
            CodeOp::StrDWb,
            CodeOp::StrQWb,
            CodeOp::AddMem,
            CodeOp::SubMem,
            CodeOp::AndMem,
            CodeOp::OrrMem,
            CodeOp::EorMem,
            CodeOp::MulMem,
            CodeOp::Adrp,
            CodeOp::AddPageOff,
            CodeOp::FMovXFromD,
            CodeOp::FMovDFromX,
            CodeOp::FMovDFromD,
            CodeOp::FAddD,
            CodeOp::FSubD,
            CodeOp::FMulD,
            CodeOp::FDivD,
            CodeOp::FMinnmD,
            CodeOp::FMaxnmD,
            CodeOp::FNegD,
            CodeOp::FAbsD,
            CodeOp::FSqrtD,
            CodeOp::FCvtSFromD,
            CodeOp::FCvtDFromS,
            CodeOp::FCmpD,
            CodeOp::FCmpZeroD,
            CodeOp::SCvtfDFromX,
            CodeOp::FCvtzsXFromD,
            CodeOp::FCvtmsXFromD,
            CodeOp::FCvtpsXFromD,
            CodeOp::FCvtasXFromD,
            CodeOp::LdrQ,
            CodeOp::StrQ,
            CodeOp::FAddV,
            CodeOp::FSubV,
            CodeOp::FMulV,
            CodeOp::FDivV,
            CodeOp::FMlaV,
            CodeOp::FMlsV,
            CodeOp::FMinV,
            CodeOp::FMaxV,
            CodeOp::FCmGtV,
            CodeOp::FCmGeV,
            CodeOp::FCmEqV,
            CodeOp::FAbsV,
            CodeOp::FNegV,
            CodeOp::FSqrtV,
            CodeOp::FRintpV,
            CodeOp::FRintmV,
            CodeOp::FRintaV,
            CodeOp::FRintnV,
            CodeOp::FRintzV,
            CodeOp::FCvtzsV,
            CodeOp::FCvtasV,
            CodeOp::ScvtfV,
            CodeOp::FCmGtZeroV,
            CodeOp::FCmGeZeroV,
            CodeOp::FCmEqZeroV,
            CodeOp::FCmLtZeroV,
            CodeOp::FCmLeZeroV,
            CodeOp::AddV,
            CodeOp::SubV,
            CodeOp::CmGtV,
            CodeOp::CmGeV,
            CodeOp::CmEqV,
            CodeOp::SshlV,
            CodeOp::UshlV,
            CodeOp::NegV,
            CodeOp::AbsV,
            CodeOp::Cnt8bV,
            CodeOp::Addv8bV,
            CodeOp::AndV,
            CodeOp::OrrV,
            CodeOp::EorV,
            CodeOp::BslV,
            CodeOp::BitV,
            CodeOp::ShlV,
            CodeOp::SshrV,
            CodeOp::UshrV,
            CodeOp::DupVFromX,
            CodeOp::UmovXFromV,
            CodeOp::FMaddD,
            CodeOp::FMsubD,
            CodeOp::FNmsubD,
            CodeOp::FNmaddD,
            CodeOp::RvBr,
            CodeOp::RvFcmp,
            CodeOp::Slt,
            CodeOp::Sltu,
            CodeOp::RvVop,
        ];
        for &op in ALL {
            assert_eq!(CodeOp::from_mnemonic(op.mnemonic()), Ok(op));
        }
    }

    #[test]
    fn unknown_mnemonic_errors() {
        let err = CodeOp::from_mnemonic("no_such_op").unwrap_err();
        assert!(err.contains("not encodable"), "got: {err}");
    }
}
