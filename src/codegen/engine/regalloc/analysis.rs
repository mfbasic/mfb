//! Instruction-effect model, CFG, and liveness for the liveness-driven
//! allocation strategies (plan-03 Stage B). ISA-neutral: it reads register
//! operands by field role and classifies each value, but names no specific
//! physical register.
//!
//! Performance matters: generated functions (e.g. the regex engine) have
//! thousands of instructions and hundreds of virtual registers, so liveness uses
//! interned register ids and bitsets, and the result is compact — per-virtual-
//! register live *intervals* plus per-instruction physical-occupancy bitsets —
//! so the linear-scan coloring stays near-linear.

// --- codegen tier imports (migration) ---
use crate::codegen::engine::operand::*;
use crate::codegen::engine::types::*;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use crate::arch::ops::CodeOp;
use crate::target::shared::regmodel::{RegClass, RegisterModel};

/// A fast hasher for the allocator's dense-`u32` keys — interned virtual-register
/// ids, spill slots, per-vreg colorings. Rust's default `SipHash` is
/// DoS-hardened and comparatively slow; these keys are internal compiler data
/// (never attacker-controlled), and on the ~135k-vreg inlined regex body the
/// hashing dominated the liveness pass (plan-78-C: `HashMap::entry` +
/// `hashbrown` were the top self-time after the `str::eq` scan was removed). A
/// single multiplicative mix is well-distributed for small dense integers.
///
/// Iteration order of a map/set differs from the default hasher's, so this is
/// only applied where order does not affect output: every allocator structure
/// whose iteration feeds emitted bytes is sorted first (`vregs` by `(start,
/// id)`, `extra_callee_saved` before use — bug-87), and the liveness sets are
/// compared by set equality, so the swap is byte-identical (guarded by the gate).
#[derive(Default)]
pub(crate) struct U32Hasher(u64);

impl Hasher for U32Hasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        // Only the integer `write_u32`/`write_usize` paths are exercised by the
        // allocator's keys; keep a correct generic fallback anyway.
        for &byte in bytes {
            self.0 = (self.0.rotate_left(8) ^ byte as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
    }

    fn write_u32(&mut self, value: u32) {
        self.0 = (value as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }

    fn write_usize(&mut self, value: usize) {
        self.0 = (value as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

/// A `u32`-keyed map / set using [`U32Hasher`] (plan-78-C).
pub(crate) type U32Map<V> = HashMap<u32, V, BuildHasherDefault<U32Hasher>>;
pub(crate) type U32Set = std::collections::HashSet<u32, BuildHasherDefault<U32Hasher>>;

/// Fields that name a register the instruction *writes*. AArch64 is
/// three-address with no tied operands, so a `dst` field is always a pure
/// definition. `carry_out`/`borrow_out` are the second result of the
/// explicit-carry `add_carry`/`sub_borrow` ops (plan-00-G §4). `dst2` is the
/// second destination of an `ldp` (plan-171-A). `scratch` is the register a
/// riscv64 `tbz`/`tbnz` computes its bit test into (plan-171-B).
const DEF_FIELDS: &[&str] = &["dst", "dst2", "carry_out", "borrow_out", "scratch"];

/// Fields that name a register the instruction *reads*. `carry_in`/`borrow_in`
/// are the explicit-carry input of `add_carry`/`sub_borrow`; `src2` is the second
/// source of an `stp` (plan-171-A); `idx` is the register offset of a
/// plan-171-G `ldr_*_idx`/`str_*_idx` (not `index`, which is the lane
/// immediate of `umov_x_from_v`); `gpr` is the integer source an riscv64
/// `rv.vop` reads beside its vector operands (`vmv.v.x`, `vmv.s.x`, the `.vx`
/// forms — bug-1300).
///
/// A field name a backend gives a register operand must be in one of these two
/// lists: the allocator learns liveness from them and the optimizer rows rewrite
/// only them, so a register anywhere else is invisible to both.
/// [`assert_virtual_registers_in_register_fields`] refuses a selected stream that
/// breaks this.
const USE_FIELDS: &[&str] = &[
    "src",
    "idx",
    "gpr",
    "src2",
    "lhs",
    "rhs",
    "minuend",
    "base",
    "register",
    "addend",
    "carry_in",
    "borrow_in",
];

/// Whether `name` is one of the fields this analysis treats as a register — the
/// set `CodeInstruction::field` refuses text for (bug-721).
pub(crate) fn is_register_field(name: &str) -> bool {
    DEF_FIELDS.contains(&name) || USE_FIELDS.contains(&name)
}

/// Refuse a selected stream holding a virtual register in a field the
/// allocator does not treat as a register (bug-1300). Such a register is
/// neither counted as live nor reliably given a physical home: an optimizer row
/// may delete its only visible definition, leaving the `%vN` for the encoder to
/// reject long after the backend that named the field. Run at the allocator's
/// entry, so the new field name fails the build where it is introduced. A plain
/// `assert`, not a debug one (bug-550: CI builds release): one field-name scan
/// per operand that renders as a virtual register.
pub(crate) fn assert_virtual_registers_in_register_fields(instructions: &[CodeInstruction]) {
    for instruction in instructions {
        for (name, value) in &instruction.fields {
            let virtual_register = match value {
                Operand::VReg { .. } => true,
                Operand::Raw(text) => {
                    super::parse_vreg(text).is_some() || super::parse_fp_vreg(text).is_some()
                }
                Operand::Phys { .. } | Operand::Imm(_) | Operand::Abi { .. } => false,
            };
            assert!(
                !virtual_register || is_register_field(name),
                "virtual register {} in field `{name}` of `{}`, which the register allocator \
                 does not treat as a register (regalloc::analysis DEF_FIELDS/USE_FIELDS)",
                value.rendered(),
                instruction.op.mnemonic()
            );
        }
    }
}

/// Whether `name` is a field naming a register the instruction writes.
pub(crate) fn is_def_field(name: &str) -> bool {
    DEF_FIELDS.contains(&name)
}

/// Per-register-class hooks the allocator core queries: which operand strings are
/// this class's virtual registers, and which are its physical registers. The Int
/// class matches `%vN` / `x0`–`x30`; the Fp class matches `%fN` / `d0`–`d31`. A
/// register of the *other* class is invisible to a pass (the two physical files
/// never interfere), so cross-class moves (`fmov x, d`) are handled correctly by
/// each pass seeing only its own operands.
#[derive(Clone, Copy)]
pub(crate) struct ClassModel {
    /// This pass's register class. Lets [`effect`]/`occupied_at`/`substitute`
    /// read a typed `Operand::VReg`/`Operand::Phys` of the matching class
    /// directly (its `id`/`index` is already the value they need), skipping the
    /// `rendered()` + `parse_vreg`/`physical_index` string round-trip that a
    /// `Raw` operand still needs (plan-82-B). `is_fp` is derivable from this, but
    /// both are kept: `is_fp` selects clobber sets, `class` constructs `Phys`.
    pub(crate) class: RegClass,
    pub(crate) parse_vreg: fn(&str) -> Option<u32>,
    pub(crate) physical_index: fn(&str) -> Option<u32>,
    /// Whether this is the FP class (selects the FP vs integer clobber sets).
    pub(crate) is_fp: bool,
    /// This class's physical registers a PCS call destroys, as a bitmask over
    /// `physical_index`. Derived once per allocation from the target's own
    /// [`RegisterModel::caller_saved`] table by [`caller_saved_mask`] — never a
    /// hand-written per-ISA constant.
    ///
    /// bug-350: it *was* three hand-written constant pairs behind an `is_riscv`
    /// flag, with no x86 arm, so x86-64 silently inherited the AArch64 masks.
    /// The masks are indexed by physical-register *number* and the ISAs number
    /// their registers differently, so AArch64's `d8`–`d15` callee-saved hole
    /// read on x86 as "`xmm8`–`xmm14` survive a call" — which SysV flatly
    /// denies (it has no callee-saved xmm bank at all). Deriving the mask from
    /// the model states the ISA fact exactly once, so it cannot drift and the
    /// next backend cannot inherit the wrong one by omission.
    pub(crate) caller_saved: PhysMask,
}

/// Every physical register — forbidding all of them forces a spill across a
/// runtime-helper call whose integer clobber set has not been audited. Bits above
/// a target's register-number space name no register, so no candidate index can
/// match them and the extra bits are inert on every ISA.
const ALL_PHYS: PhysMask = PhysMask::MAX;

/// The `_mfb_*` runtime helpers audited to preserve every callee-saved integer
/// register on every target, so a call to one clobbers only the PCS caller-saved
/// set, exactly like a compiled `_mfb_fn_*` function (bug-774).
///
/// Each is emitted through the same vreg-allocated, PCS-framed pipeline as a
/// compiled function — its frame saves the callee-saved registers its allocation
/// used — and names no callee-saved register by hand, except the module-globals
/// base (`x19`, `r15`, `s11`), which it only reads. Everything they call is the
/// same: `_mfb_arena_fill_zero`, `_mfb_arena_flush_coalesce`,
/// `_mfb_arena_insert_free` and `_mfb_arena_free`, plus the OS allocator (`mmap`
/// by syscall, Win64 `VirtualAlloc`), which preserve callee-saved registers by
/// their own ABI. `tests/runtime/rt_runtime_helper_callee_saved.rs` re-derives
/// that from the `-ncode` dump of every target, so a helper that starts trampling
/// a callee-saved register fails there before it can corrupt a caller.
///
/// These three are the calls an in-place `append`/`set`/`insert` grow path and an
/// owned-collection drop make inside a loop. Treating them as `ALL_PHYS` put every
/// value live across such a path — a loop's whole state, for a grow path that
/// rejoins the loop — in memory (bug-774: `compress::inflate`'s decoder state).
pub(crate) const PCS_CLEAN_RUNTIME_HELPERS: &[&str] = &[
    "_mfb_arena_alloc",
    "_mfb_arena_free",
    crate::codegen::error::constants::DROP_OWNED_COLLECTION_SYMBOL,
];

/// Build the call-clobber mask for `class` from the target's own caller-saved
/// register table, mapping each name through this class's physical-index
/// function.
///
/// This is the single statement of "what a call destroys" the allocator uses.
/// `RegisterModel::caller_saved` is the authoritative, per-ISA-maintained list;
/// reading it here (rather than restating it as a constant) is what makes the
/// mask correct by construction on every target, including ones added later
/// (bug-350).
///
/// A name the index function does not recognize contributes no bit. That is
/// correct rather than lossy: such a register is outside the class's index
/// space, so it can never be a coloring candidate and excluding it would be a
/// no-op. (x86's FP table is `xmm0`–`xmm14`; `xmm15` is reserved as the SSE
/// encoder's fixed scratch and absent from the allocatable pool, so its bit
/// could not affect a decision either way.)
pub(crate) fn caller_saved_mask(
    model: &dyn RegisterModel,
    class: RegClass,
    physical_index: fn(&str) -> Option<u32>,
) -> PhysMask {
    model
        .caller_saved(class)
        .iter()
        .filter_map(|name| physical_index(name))
        .fold(0, |mask, index| mask | (1u64 << index))
}

/// The set of physical registers (of `is_fp`'s class) a call instruction
/// destroys, so a value live across it must avoid them (plan-03 §4.3). Every case
/// rests on the PCS contract that callee-saved registers (`x19`–`x28`, `d8`–`d15`)
/// survive any call; only the caller-saved set, plus any extra a given callee is
/// known to trample, is clobbered. Modeled per target:
/// - `_mfb_fn_*` / `_mfb_ifn_*` (user/built-in functions, compiled here with a PCS
///   frame that saves the callee-saved registers it uses) and libc clobber only
///   caller-saved registers.
/// - other `_mfb_*` runtime helpers clobber every integer register: their integer
///   clobber sets are unknown to the allocator (the helpers are hand-written and
///   varied), so the conservative `all_int` mask keeps a value out of every
///   caller-saved *and* callee-saved integer register across such a call.
///   The audited exceptions in [`PCS_CLEAN_RUNTIME_HELPERS`] clobber only the
///   caller-saved set. Every helper's FP clobber follows the PCS (caller-saved
///   only) — `_mfb_arena_alloc` touches no FP on its fast path and reaches `mmap`
///   (PCS) when it grows.
/// - `blr` is an indirect call to a PCS function; `svc` is a syscall (no FP).
pub(crate) fn call_clobber_mask(instruction: &CodeInstruction, model: &ClassModel) -> PhysMask {
    // The PCS clobber set for this class, derived from the target's own
    // caller-saved table (bug-350). `model.is_fp` already selected which class's
    // table was read, so this one value serves both classes.
    let caller_saved = model.caller_saved;
    match instruction.op {
        CodeOp::Svc => {
            // A syscall preserves callee-saved integer registers and touches no FP.
            if model.is_fp {
                0
            } else {
                caller_saved
            }
        }
        CodeOp::BranchLinkRegister => caller_saved,
        CodeOp::BranchLink => {
            // Read-only prefix sniff of the call target (a `Raw` symbol → borrow).
            let target = instruction
                .operand("target")
                .map(|t| t.rendered())
                .unwrap_or_default();
            let is_runtime_helper = target.starts_with("_mfb_")
                && !target.starts_with("_mfb_fn_")
                && !target.starts_with("_mfb_ifn_")
                && !PCS_CLEAN_RUNTIME_HELPERS.contains(&target.as_ref());
            if is_runtime_helper && !model.is_fp {
                // An unaudited runtime helper: every integer register is treated
                // as destroyed, because its integer clobber set is unknown to the
                // allocator.
                ALL_PHYS
            } else {
                // A compiled user/built-in function (`_mfb_fn_*`/`_mfb_ifn_*`) or
                // libc: PCS, preserves callee-saved. A runtime helper's FP clobber
                // also follows the PCS — `_mfb_arena_alloc` touches no FP on its
                // fast path and reaches `mmap` (PCS) when it grows.
                caller_saved
            }
        }
        _ => 0,
    }
}

/// x86-64 GPRs, in encoding order (rax=0 … r15=15). `rsp` (index 4) is the stack
/// pointer, excluded like AArch64 `sp`. Module-level so the plan-82-A round-trip
/// test iterates the real table (a register added here is then auto-covered).
const X86_GPRS: &[&str] = &[
    "rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12", "r13",
    "r14", "r15",
];

/// RISC-V lp64d GPRs, indexed by register number (`zero`=0 … `t6`=31, plan-99).
const RISCV_GPRS: &[&str] = &[
    "zero", "ra", "sp", "gp", "tp", "t0", "t1", "t2", "s0", "s1", "a0", "a1", "a2", "a3", "a4",
    "a5", "a6", "a7", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9", "s10", "s11", "t3", "t4",
    "t5", "t6",
];

/// RISC-V FP registers, indexed by register number (`ft0`=0 … `ft11`=31, plan-99).
const RISCV_FPRS: &[&str] = &[
    "ft0", "ft1", "ft2", "ft3", "ft4", "ft5", "ft6", "ft7", "fs0", "fs1", "fa0", "fa1", "fa2",
    "fa3", "fa4", "fa5", "fa6", "fa7", "fs2", "fs3", "fs4", "fs5", "fs6", "fs7", "fs8", "fs9",
    "fs10", "fs11", "ft8", "ft9", "ft10", "ft11",
];

/// The integer physical-register index, or `None`. AArch64 `x0`–`x30` map to
/// `0..=30`; x86-64 GPRs (plan-00-H) map to their encoding numbers `0..=15`. A
/// function is single-ISA, so the two name spaces never collide. Excludes
/// `x31`/`xzr`, `sp`/`rsp`, and FP registers.
pub(crate) fn int_physical_index(name: &str) -> Option<u32> {
    // AArch64 variant: the `%scratch`/`%sysnr` tokens realize INSIDE the AArch64
    // allocatable file at these indices, so their occupancy is modeled here.
    if let Some(idx) = aarch64_scratch_occupancy_index(name) {
        return Some(idx);
    }
    int_concrete_physical_index(name)
}

/// Non-AArch64 (x86-64 / rv64) integer physical-register index. The
/// `%scratch`/`%sysnr` tokens realize to *different* per-ISA registers on these
/// targets (via each backend's `map_scratch_register` / syscall-nr register) and
/// are lowered to concrete register names before `regalloc::allocate` sees them
/// (plan-34-D), so returning the AArch64-indexed scratch occupancy here would
/// mis-model a non-AArch64 stream. Skip the AArch64 scratch arms entirely; the
/// concrete-register lookup is ISA-neutral (bug-127).
pub(crate) fn int_physical_index_non_aarch64(name: &str) -> Option<u32> {
    int_concrete_physical_index(name)
}

/// The AArch64 occupancy index of a `%scratch`/`%sysnr` token, or `None` for any
/// other name. `%scratch0`–`%scratch9` realize `x9`–`x18`, `%scratch10`–`%scratch18`
/// realize `x20`–`x28`, `%sysnr` realizes `x8`, `%sysnr_darwin` realizes `x16`
/// (plan-34-D). The ABI convention/role banks (`%argMFB`/`%retMFB`/`%argC`/`%retC`/
/// `%argSys`/`%retSys`, realizations `x0`–`x7`) are deliberately unparsed — below
/// every allocatable file, so moot.
fn aarch64_scratch_occupancy_index(name: &str) -> Option<u32> {
    if let Some(rest) = name.strip_prefix("%scratch") {
        if let Ok(n) = rest.parse::<u32>() {
            return match n {
                0..=9 => Some(9 + n),
                10..=18 => Some(10 + n),
                _ => None,
            };
        }
    }
    // Callee-saved persistent-local pool (bug-387): `%local0`–`%local9` realize
    // `x19`–`x28`, so their occupancy is modeled at indices 19–28 exactly like the
    // high `%scratch` bank they neighbor.
    if let Some(rest) = name.strip_prefix("%local") {
        if let Ok(n) = rest.parse::<u32>() {
            return (n <= 9).then_some(19 + n);
        }
    }
    match name {
        "%sysnr" => Some(8),
        "%sysnr_darwin" => Some(16),
        _ => None,
    }
}

/// The concrete integer physical-register index (AArch64 `x0`–`x30`, x86-64 GPRs,
/// or rv64 lp64d ABI names), or `None`. ISA-neutral: a function is single-ISA and
/// the three name spaces never collide.
pub(crate) fn int_concrete_physical_index(name: &str) -> Option<u32> {
    // Fast-reject the sentinel-prefixed operands (`%vN` int / `%fN` fp virtual
    // registers, and any `%`-token not already resolved by the occupancy parser
    // upstream): none is a concrete physical name, so skip the three linear
    // register-name scans below. On the ~135k-vreg regex body this eliminates the
    // measured #1/#2 `str::eq` self-time — every cross-class vreg operand used to
    // fall through to the full `REG_ARRAY.position` scans here (plan-78-C).
    if name.starts_with('%') {
        return None;
    }
    if let Some(rest) = name.strip_prefix('x') {
        if let Ok(n) = rest.parse::<u32>() {
            return (n <= 30).then_some(n);
        }
    }
    // x86-64 GPRs, in encoding order (rax=0 … r15=15). `rsp` is the stack
    // pointer (excluded), like AArch64 `sp`.
    if let Some(i) = X86_GPRS
        .iter()
        .position(|&reg| reg == name)
        .filter(|&i| i != 4)
    {
        return Some(i as u32);
    }
    // RISC-V lp64d GPRs, indexed by their register number (`zero`=0 … `t6`=31,
    // plan-99). ABI names are distinct from the AArch64 `x*`/x86 spellings, so
    // this is additive.
    riscv_int_index(name)
}

/// The RISC-V lp64d GPR index (0–31) for an ABI register name, or `None`.
pub(crate) fn riscv_int_index(name: &str) -> Option<u32> {
    RISCV_GPRS
        .iter()
        .position(|&reg| reg == name)
        .map(|i| i as u32)
}

/// The FP/SIMD physical-register index, or `None`. AArch64 scalar `d0`–`d31` /
/// vector `v0`–`v31` (aliased) map to `0..=31`; x86-64 `xmm0`–`xmm15`
/// (plan-00-H) to `0..=15`.
pub(crate) fn fp_physical_index(name: &str) -> Option<u32> {
    // An `abi::FP_SCRATCH`/`VEC_SCRATCH` token occupies the physical index its
    // realization (`d{i}`/`v{i}`) maps to (plan-34-D). Builder-lowered bodies
    // realize tokens in `Backend::select` before [`allocate`] runs, but the
    // hand-built helper bodies (`finalize_vreg_body_with_locals`: runtime
    // helpers, link thunks) reach the allocator token-bearing — and `d0`–`d7`
    // lead `FP_ALLOCATABLE`, so the token must be visible to `phys_busy_at` or
    // the allocator would color a live `%fN` onto a busy scratch realization.
    if let Some(rest) = name
        .strip_prefix("%fscratch")
        .or_else(|| name.strip_prefix("%vscratch"))
    {
        if let Ok(n) = rest.parse::<u32>() {
            return (n <= 7).then_some(n);
        }
    }
    // Past the FP scratch tokens, a `%`-prefixed operand (`%vN`/`%fN` virtual
    // register of either class) is never a concrete FP register name, so skip the
    // `d`/`v`/`xmm`/riscv scans below — the fp-pass twin of the fast-reject in
    // `int_concrete_physical_index` (plan-78-C).
    if name.starts_with('%') {
        return None;
    }
    if let Some(rest) = name.strip_prefix('d').or_else(|| name.strip_prefix('v')) {
        if let Ok(n) = rest.parse::<u32>() {
            return (n <= 31).then_some(n);
        }
    }
    if let Some(n) = name
        .strip_prefix("xmm")
        .and_then(|rest| rest.parse::<u32>().ok())
        .filter(|n| *n <= 15)
    {
        return Some(n);
    }
    // RISC-V FP registers, indexed by their register number (`ft0`=0 … `ft11`=31,
    // plan-99). ABI names start with `f` and are distinct from the AArch64
    // `d*`/`v*` and x86 `xmm*` spellings.
    riscv_fp_index(name)
}

/// The RISC-V FP register index (0–31) for an ABI register name, or `None`.
pub(crate) fn riscv_fp_index(name: &str) -> Option<u32> {
    RISCV_FPRS
        .iter()
        .position(|&reg| reg == name)
        .map(|i| i as u32)
}

/// A register operand classified to this class's numbering: a physical-register
/// index, or a virtual-register id. [`effect`] computes this **once** per operand
/// (reading the operand string by borrow, no clone), so `analyze` and the
/// linear-scan rewrite loop consume it without ever re-parsing the string — the
/// plan-78-C hot-path win. A `Raw`/`Imm`/label operand that is not a register of
/// this class produces no `RegRef`.
#[derive(Clone, Copy)]
pub(crate) enum RegRef {
    Phys(u32),
    VReg(u32),
}

/// The registers (of one class) an instruction defines and uses, plus whether it
/// is a call/syscall (clobbers caller-saved registers). Each register is already
/// classified to a [`RegRef`], so no consumer re-parses an operand string.
pub(crate) struct Effect {
    pub(crate) defs: RegRefs,
    pub(crate) uses: RegRefs,
    pub(crate) is_call: bool,
}

/// How many [`RegRef`]s a [`RegRefs`] holds without a heap block.
const INLINE_REG_REFS: usize = 3;

/// The registers of one role of an [`Effect`]: up to [`INLINE_REG_REFS`] held
/// inline, more in a heap block. bug-1035: `linear_scan` keeps one `Effect` per
/// instruction alive through coloring and the rewrite, and two `Vec`s made that
/// two heap blocks per instruction (an instruction names at most three
/// registers of a role nearly always). It reads as a slice.
#[derive(Clone)]
pub(crate) enum RegRefs {
    Inline(u8, [RegRef; INLINE_REG_REFS]),
    Heap(Vec<RegRef>),
}

impl RegRefs {
    pub(crate) fn new() -> Self {
        RegRefs::Inline(0, [RegRef::Phys(0); INLINE_REG_REFS])
    }

    pub(crate) fn push(&mut self, reg: RegRef) {
        match self {
            RegRefs::Inline(len, refs) if (*len as usize) < INLINE_REG_REFS => {
                refs[*len as usize] = reg;
                *len += 1;
            }
            RegRefs::Inline(_, refs) => {
                let mut heap = refs.to_vec();
                heap.push(reg);
                *self = RegRefs::Heap(heap);
            }
            RegRefs::Heap(heap) => heap.push(reg),
        }
    }
}

impl std::ops::Deref for RegRefs {
    type Target = [RegRef];
    fn deref(&self) -> &[RegRef] {
        match self {
            RegRefs::Inline(len, refs) => &refs[..*len as usize],
            RegRefs::Heap(heap) => heap,
        }
    }
}

impl<'a> IntoIterator for &'a RegRefs {
    type Item = &'a RegRef;
    type IntoIter = std::slice::Iter<'a, RegRef>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for RegRefs {
    type Item = RegRef;
    type IntoIter = RegRefsIter;
    fn into_iter(self) -> RegRefsIter {
        RegRefsIter {
            refs: self,
            next: 0,
        }
    }
}

/// The owning iterator of a [`RegRefs`] (a `RegRef` is `Copy`).
pub(crate) struct RegRefsIter {
    refs: RegRefs,
    next: usize,
}

impl Iterator for RegRefsIter {
    type Item = RegRef;
    fn next(&mut self) -> Option<RegRef> {
        let reg = self.refs.get(self.next).copied();
        self.next += 1;
        reg
    }
}

/// Classify one operand to `model`'s class numbering, once. A typed operand of
/// this pass's class carries its id/index inline, so read it directly with no
/// string work (plan-82-B): a `VReg`/`Phys` of the *other* class is definitively
/// not this class's register, matching today's outcome where the other class's
/// spelling failed both `parse_vreg` and `physical_index`. Only a `Raw`/`Imm`
/// operand takes the `rendered()` + `parse_vreg`/`physical_index` string path —
/// the same classification order the previous `is_tracked` used, so the def/use
/// sets are byte-identical. Pre-plan-82-C every register operand is still `Raw`
/// and takes the fallback; post-C the typed fast path carries the hot load.
/// `#[inline]` + pub(crate): [`effect`] is the allocator hot path, and the
/// optimizer's SSA overlay (`optimizer::opt2::plans::ssa`) classifies field
/// operands through this same function so its view cannot drift from the
/// allocator's.
#[inline]
pub(crate) fn classify_ref(value: &Operand, model: &ClassModel) -> Option<RegRef> {
    match value {
        Operand::VReg { class, id } => (*class == model.class).then_some(RegRef::VReg(*id)),
        Operand::Phys { class, index, .. } => {
            (*class == model.class).then_some(RegRef::Phys(*index))
        }
        _ => {
            let spelling = value.rendered();
            if let Some(id) = (model.parse_vreg)(&spelling) {
                Some(RegRef::VReg(id))
            } else {
                (model.physical_index)(&spelling).map(RegRef::Phys)
            }
        }
    }
}

/// Whether `name` is one of the operand-field roles an instruction *reads*
/// ([`USE_FIELDS`]). pub(crate) for the optimizer's copy-propagation rewrite,
/// which must touch only use fields (a `dst` naming the same register is the
/// definition, never a forwardable read).
pub(crate) fn is_use_field(name: &str) -> bool {
    USE_FIELDS.contains(&name)
}

/// Whether `op` reads its `dst` as well as writing it: the read-modify-write
/// vector ops accumulate into (`fmla`/`fmls`) or select through (`bsl`/`bit`)
/// their destination. [`effect`] counts that `dst` as a use, and the riscv64
/// `v128` slot liveness (`arch::riscv64::v128`) reads the same answer, so the
/// two def/use views cannot drift.
pub(crate) fn reads_destination(op: CodeOp) -> bool {
    matches!(
        op,
        // plan-191-D: a bit-field insert keeps every `dst` bit outside the
        // field, so it reads `dst` like a vector multiply-accumulate.
        CodeOp::FMlaV | CodeOp::FMlsV | CodeOp::BslV | CodeOp::BitV | CodeOp::Bfi | CodeOp::Bfxil
    )
}

pub(crate) fn effect(instruction: &CodeInstruction, model: &ClassModel) -> Effect {
    let classify = |value: &Operand| -> Option<RegRef> { classify_ref(value, model) };
    let mut defs = RegRefs::new();
    let mut uses = RegRefs::new();
    for (name, value) in &instruction.fields {
        if DEF_FIELDS.contains(name) {
            if let Some(reg) = classify(value) {
                defs.push(reg);
            }
        } else if USE_FIELDS.contains(name) {
            if let Some(reg) = classify(value) {
                uses.push(reg);
            }
        }
    }
    // Read-modify-write ops accumulate into / select through `dst`, so `dst` is
    // also a SOURCE, not a pure definition. Without this, a spilled accumulator
    // is spilled *after* the op but never reloaded *before* it, so the
    // multiply-add lands on whatever stale value the scratch register held. This
    // only bites under the x86 file's FP pressure — AArch64's 32 vector registers
    // never spill these accumulators, so the same neutral MIR is correct there.
    // (Symptom: log/log10's `k*ln2` double-double lost its low word — cancelling
    // the high word to 0.0 — whenever a prior kernel like `exp` raised FP pressure
    // in the same function.)
    if reads_destination(instruction.op) {
        if let Some((_, dst)) = instruction.fields.iter().find(|(name, _)| *name == "dst") {
            if let Some(reg) = classify(dst) {
                uses.push(reg);
            }
        }
    }
    // A pre-/post-indexed pair (plan-171-A) or single writeback load
    // (plan-190-A) writes its base back, so the base is a definition as well as
    // the address it reads.
    if instruction.op.is_single_writeback()
        || matches!(instruction.op, CodeOp::Stp | CodeOp::Ldp)
            && instruction
                .operand("addressing")
                .is_some_and(|mode| mode.rendered() != "offset")
    {
        if let Some((_, base)) = instruction.fields.iter().find(|(name, _)| *name == "base") {
            if let Some(reg) = classify(base) {
                defs.push(reg);
            }
        }
    }
    let is_call = matches!(
        instruction.op,
        CodeOp::BranchLink | CodeOp::BranchLinkRegister | CodeOp::Svc
    );
    Effect {
        defs,
        uses,
        is_call,
    }
}

/// A basic block: a half-open instruction range `[start, end)` and its
/// successor block indices. pub(crate): the optimizer's Opt2 analyses
/// (`optimizer::opt2::plans`) build postdominators over this same CFG.
pub(crate) struct Block {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) succ: Vec<usize>,
}

pub(crate) fn is_block_terminator(op: CodeOp) -> bool {
    matches!(
        op,
        CodeOp::Branch
            | CodeOp::BranchEq
            | CodeOp::BranchNe
            | CodeOp::BranchGe
            | CodeOp::BranchLt
            | CodeOp::BranchGt
            | CodeOp::BranchLe
            | CodeOp::BranchVc
            | CodeOp::BranchVs
            | CodeOp::BranchHi
            | CodeOp::BranchLo
            | CodeOp::BranchHs
            | CodeOp::BranchMi
            | CodeOp::BranchPl
            | CodeOp::BranchLs
            // x86-only conditional branches `select_x86` emits for IEEE float
            // compares (`ucomisd` → jp/jnp/jae/…). The allocator runs AFTER
            // selection, so a block ending in one MUST split here — otherwise its
            // jump-target CFG edge is missing, liveness across the branch is wrong,
            // and a value the branch keeps live gets its register reused → the
            // transcendental (cos/sin/tan/exp) miscompiles under spill pressure.
            | CodeOp::X86Ja
            | CodeOp::X86Jb
            | CodeOp::X86Jbe
            | CodeOp::X86Je
            | CodeOp::X86Jne
            | CodeOp::X86Jae
            | CodeOp::X86Jp
            | CodeOp::X86Jnp
            // rv64 native compare-and-branch `select_riscv64` emits for flagless
            // fused compares (plan-99). Same reasoning as the x86 branches: the
            // allocator runs after selection, so a block ending in one must split
            // here or its jump-target CFG edge and cross-branch liveness are wrong.
            | CodeOp::RvBr
            // plan-171-B: the compare-with-zero / bit-test branches. Formed only
            // after selection (never in the allocator's input), but every CFG
            // over a final stream — the flags and register liveness that form
            // them — needs their taken edge.
            | CodeOp::Cbz
            | CodeOp::Cbnz
            | CodeOp::Tbz
            | CodeOp::Tbnz
            | CodeOp::Ret
            | CodeOp::BranchSelf
            // plan-171-F: the multiway branch; its successors are every `case`.
            | CodeOp::BrTable
    )
}

/// A terminator with no fall-through edge. `br_table` is one: control always
/// leaves through one of its `case` labels, never past it.
pub(crate) fn is_unconditional_terminator(op: CodeOp) -> bool {
    matches!(
        op,
        CodeOp::Branch | CodeOp::Ret | CodeOp::BranchSelf | CodeOp::BrTable
    )
}

/// plan-171-F: whether field `name` of an `op` instruction names a label that
/// control transfers to — the `target` of every branch terminator, each `case`
/// of a `br_table`. Every pass that reads or rewrites a branch's destination
/// goes through this (or [`branch_targets`]), so a new branch op is added here
/// and to [`is_block_terminator`], and every reader follows.
pub(crate) fn is_branch_target_field(op: CodeOp, name: &str) -> bool {
    match op {
        CodeOp::BrTable => name == "case",
        op if is_block_terminator(op) => name == "target",
        _ => false,
    }
}

/// plan-171-F: the labels a terminator may transfer control to, in field
/// order (a `br_table` lists each `case`, duplicates included). Empty for a
/// non-branch and for `ret`/`branch_self`.
pub(crate) fn branch_targets(instruction: &CodeInstruction) -> impl Iterator<Item = &Operand> {
    let op = instruction.op;
    instruction
        .fields
        .iter()
        .filter(move |(name, _)| is_branch_target_field(op, name))
        .map(|(_, value)| value)
}

pub(crate) fn build_cfg(instructions: &[CodeInstruction]) -> Vec<Block> {
    let n = instructions.len();
    if n == 0 {
        return Vec::new();
    }
    let mut is_leader = vec![false; n];
    is_leader[0] = true;
    for (i, instruction) in instructions.iter().enumerate() {
        if instruction.op == CodeOp::Label {
            is_leader[i] = true;
        }
        if is_block_terminator(instruction.op) && i + 1 < n {
            is_leader[i + 1] = true;
        }
    }
    let starts: Vec<usize> = (0..n).filter(|&i| is_leader[i]).collect();
    let mut block_of = vec![0usize; n];
    for (block_index, window) in starts.windows(2).enumerate() {
        block_of[window[0]..window[1]].fill(block_index);
    }
    if let Some(&last_start) = starts.last() {
        block_of[last_start..n].fill(starts.len() - 1);
    }
    let mut label_block = HashMap::new();
    for (i, instruction) in instructions.iter().enumerate() {
        if instruction.op == CodeOp::Label {
            // The label name (a `Raw` string) is the map key; borrow it and own
            // once on insert (the former `get()` + `.to_string()` allocated twice).
            if let Some(name) = instruction.operand("name") {
                label_block.insert(name.rendered().into_owned(), block_of[i]);
            }
        }
    }
    let mut blocks: Vec<Block> = Vec::with_capacity(starts.len());
    for (block_index, &start) in starts.iter().enumerate() {
        let end = starts.get(block_index + 1).copied().unwrap_or(n);
        let last = &instructions[end - 1];
        let mut succ = Vec::new();
        if is_block_terminator(last.op) {
            // Every destination (one `target`, or each `case` of a `br_table`,
            // deduplicated). Borrow the spelling to key the lookup.
            for target in branch_targets(last) {
                if let Some(&tb) = label_block.get(target.rendered().as_ref()) {
                    if !succ.contains(&tb) {
                        succ.push(tb);
                    }
                }
            }
            if !is_unconditional_terminator(last.op) && block_index + 1 < starts.len() {
                succ.push(block_index + 1);
            }
        } else if block_index + 1 < starts.len() {
            succ.push(block_index + 1);
        }
        blocks.push(Block { start, end, succ });
    }
    blocks
}

/// The compact liveness result the coloring consumes.
pub(crate) struct Liveness {
    /// Virtual register index -> `[min, max]` instruction indices over which it
    /// is busy. `allocate_register` temporaries are single-def, def-before-use,
    /// and statement-local, so the textual span from first to last occurrence is
    /// a sound, tight live interval (no dataflow needed for virtual registers).
    pub(crate) vreg_interval: U32Map<(usize, usize)>,
    /// Per-instruction occupancy of hardcoded physical registers: bit `p` set
    /// means physical `xP` is busy (live, used, or defined) at that instruction.
    /// Physical liveness *does* need dataflow (a value can be live across an
    /// instruction with no operand mentioning it), but over only 31 registers it
    /// fits one machine word, so it is cheap even on huge functions.
    pub(crate) phys_busy_at: Vec<PhysMask>,
    /// Call/syscall instructions and the set of this class's physical registers
    /// each one clobbers (`call_clobber_mask`), sorted by instruction index. A
    /// value live across a call must avoid that call's clobbered registers.
    pub(crate) call_clobber: Vec<(usize, PhysMask)>,
    /// Virtual register index -> the union of the clobber masks of the calls it
    /// is **live across** (live after the call, by the dataflow above — not
    /// merely inside `[min, max]`). A call inside a value's interval at which
    /// the value is dead — the raise sequence of a checked operation, which
    /// calls the error builders and returns — cannot destroy anything the
    /// value still needs, so only these calls constrain its register (the
    /// Level-1 "Stack slot promotion" row's companion; `linear_scan` reads it
    /// only when that row is on).
    pub(crate) vreg_live_across_clobber: U32Map<PhysMask>,
    /// Virtual register index -> its busy instructions as maximal runs
    /// `[a, b]`, ascending and disjoint, inside `vreg_interval`'s hull. The gaps
    /// are lifetime holes: the value is neither live nor defined there, so
    /// another value may hold the same register (the lowering reuses one vreg
    /// for several unrelated loops, whose hull spans everything between them).
    /// Two values whose runs never meet cannot clobber each other: a value live
    /// out of an instruction is live into it or defined by it, so it is busy
    /// there.
    pub(crate) vreg_ranges: U32Map<Vec<(usize, usize)>>,
}

/// Occupancy bitset over physical registers `x0`–`x30` (31 < 64 bits).
pub(crate) type PhysMask = u64;

pub(crate) fn physical_busy(bits: PhysMask, index: u32) -> bool {
    bits & (1u64 << index) != 0
}

/// Per-instruction **live-out** of the integer physical registers, computed over
/// a fully-colored stream (no virtual registers remain). `live_out[i]` is the set
/// of `x0`–`x30` whose value at the point *after* instruction `i` may still be
/// read before being overwritten. Used by the FP-shuttle peephole to prove a GPR
/// that only carried a float's bit pattern is dead and the shuttle can be dropped.
///
/// A call destroys its caller-saved registers, so they are modeled as definitions
/// (killed) at the call — a value left in one is not live across it.
///
/// `model` is the active backend's register model, threaded in explicitly from
/// the codegen entry point rather than sniffed out of operand strings, so a
/// label or symbol literally spelled like a register on another ISA cannot
/// select the wrong caller-saved set (bug-350; previously an `is_riscv` flag
/// that selected between two hand-written constant pairs and had no x86 arm).
pub(crate) fn integer_live_out(
    instructions: &[CodeInstruction],
    model: &dyn RegisterModel,
) -> Vec<PhysMask> {
    let model = ClassModel {
        class: RegClass::Int,
        parse_vreg: |_| None,
        physical_index: int_physical_index,
        is_fp: false,
        caller_saved: caller_saved_mask(model, RegClass::Int, int_physical_index),
    };
    let n = instructions.len();
    let blocks = build_cfg(instructions);
    let nb = blocks.len();

    let mut phys_def: Vec<PhysMask> = vec![0; n];
    let mut phys_use: Vec<PhysMask> = vec![0; n];
    for (i, instruction) in instructions.iter().enumerate() {
        let eff = effect(instruction, &model);
        if eff.is_call {
            phys_def[i] |= call_clobber_mask(instruction, &model);
        }
        for d in &eff.defs {
            if let RegRef::Phys(p) = *d {
                phys_def[i] |= 1u64 << p;
            }
        }
        for u in &eff.uses {
            if let RegRef::Phys(p) = *u {
                phys_use[i] |= 1u64 << p;
            }
        }
    }

    let mut phys_in: Vec<PhysMask> = vec![0; nb];
    let mut changed = true;
    while changed {
        changed = false;
        for b in (0..nb).rev() {
            let mut live = 0u64;
            for &s in &blocks[b].succ {
                live |= phys_in[s];
            }
            for i in (blocks[b].start..blocks[b].end).rev() {
                live = (live & !phys_def[i]) | phys_use[i];
            }
            if live != phys_in[b] {
                phys_in[b] = live;
                changed = true;
            }
        }
    }

    let mut live_out: Vec<PhysMask> = vec![0; n];
    for block in &blocks {
        let mut live = 0u64;
        for &s in &block.succ {
            live |= phys_in[s];
        }
        for i in (block.start..block.end).rev() {
            live_out[i] = live;
            live = (live & !phys_def[i]) | phys_use[i];
        }
    }
    live_out
}

/// The physical registers live into each block: a single-word backward
/// dataflow over `phys_def`/`phys_use`, plus each instruction's `kill` (what a
/// call destroys without naming it, plan-171-I) where given.
fn physical_live_in(
    blocks: &[Block],
    phys_def: &[PhysMask],
    phys_use: &[PhysMask],
    kill: Option<&[PhysMask]>,
) -> Vec<PhysMask> {
    let nb = blocks.len();
    let mut phys_in: Vec<PhysMask> = vec![0; nb];
    let mut changed = true;
    while changed {
        changed = false;
        for b in (0..nb).rev() {
            let mut live = 0u64;
            for &s in &blocks[b].succ {
                live |= phys_in[s];
            }
            for i in (blocks[b].start..blocks[b].end).rev() {
                let killed = phys_def[i] | kill.map_or(0, |kill| kill[i]);
                live = (live & !killed) | phys_use[i];
            }
            if live != phys_in[b] {
                phys_in[b] = live;
                changed = true;
            }
        }
    }
    phys_in
}

/// Run CFG construction and liveness, returning compact per-virtual-register
/// intervals and per-instruction physical occupancy.
///
/// Physical-register liveness uses a single machine word (31 registers).
/// Virtual-register liveness uses sparse interned-id sets — a temporary held
/// across a loop back-edge is live for the whole loop, which a textual span
/// would miss, so real dataflow is required; but the live set at any point is
/// small (statement-local temporaries), so it stays fast even on the
/// multi-thousand-block generated functions.
/// `effects[i]` is the precomputed [`effect`] of `instructions[i]` (plan-78-C
/// compute-once): the caller builds the per-instruction effects a single time and
/// shares them between this liveness pass and the linear-scan rewrite loop, so
/// each instruction is classified once instead of three times.
pub(crate) fn analyze(
    instructions: &[CodeInstruction],
    model: &ClassModel,
    effects: &[Effect],
    call_reads: Option<&super::call_reads::CallReads>,
) -> Liveness {
    let n = instructions.len();
    let blocks = build_cfg(instructions);
    let nb = blocks.len();

    // Per-instruction physical def/use masks, virtual-register def/use id lists,
    // and call indices. Virtual registers are interned to dense ids.
    let mut phys_def: Vec<PhysMask> = vec![0; n];
    let mut phys_use: Vec<PhysMask> = vec![0; n];
    let mut vdef: Vec<Vec<u32>> = vec![Vec::new(); n];
    let mut vuse: Vec<Vec<u32>> = vec![Vec::new(); n];
    let mut call_clobber: Vec<(usize, PhysMask)> = Vec::new();
    // Virtual-register index -> dense id, and the reverse.
    let mut vid_of: U32Map<u32> = U32Map::default();
    let mut vreg_of: Vec<u32> = Vec::new();
    let intern = |v: u32, vid_of: &mut U32Map<u32>, vreg_of: &mut Vec<u32>| -> u32 {
        *vid_of.entry(v).or_insert_with(|| {
            let id = vreg_of.len() as u32;
            vreg_of.push(v);
            id
        })
    };
    for (i, instruction) in instructions.iter().enumerate() {
        let eff = &effects[i];
        if eff.is_call {
            call_clobber.push((i, call_clobber_mask(instruction, model)));
        }
        for d in &eff.defs {
            match *d {
                RegRef::Phys(p) => phys_def[i] |= 1u64 << p,
                RegRef::VReg(v) => vdef[i].push(intern(v, &mut vid_of, &mut vreg_of)),
            }
        }
        for u in &eff.uses {
            match *u {
                RegRef::Phys(p) => phys_use[i] |= 1u64 << p,
                RegRef::VReg(v) => vuse[i].push(intern(v, &mut vid_of, &mut vreg_of)),
            }
        }
    }

    // Physical-register liveness (single-word backward dataflow). Where the
    // target models call argument reads (plan-171-I, `call_reads`), the
    // explicit pass gives the registers read before written at entry, the
    // calls and exits then read their reaching argument registers, and a call
    // kills what it destroys; the kill ends liveness but marks nothing busy.
    let phys_kill = call_reads.map(|reads| reads.kills(instructions));
    let mut phys_in = physical_live_in(&blocks, &phys_def, &phys_use, phys_kill.as_deref());
    if let (Some(reads), Some(kill)) = (call_reads, phys_kill.as_deref()) {
        let entry_live = phys_in.first().copied().unwrap_or(0);
        reads.add_reads(
            instructions,
            &blocks,
            &phys_def,
            kill,
            entry_live,
            &mut phys_use,
        );
        phys_in = physical_live_in(&blocks, &phys_def, &phys_use, Some(kill));
    }
    let kill_at = |i: usize| phys_kill.as_ref().map_or(0, |kill| kill[i]);
    let mut phys_busy_at: Vec<PhysMask> = vec![0; n];
    for block in &blocks {
        let mut live = 0u64;
        for &s in &block.succ {
            live |= phys_in[s];
        }
        for i in (block.start..block.end).rev() {
            let live_in_i = (live & !(phys_def[i] | kill_at(i))) | phys_use[i];
            phys_busy_at[i] = live_in_i | phys_def[i];
            live = live_in_i;
        }
    }

    // Virtual-register liveness (sparse backward dataflow over interned ids).
    let mut vin: Vec<U32Set> = vec![U32Set::default(); nb];
    let mut changed = true;
    while changed {
        changed = false;
        for b in (0..nb).rev() {
            let mut live: U32Set = U32Set::default();
            for &s in &blocks[b].succ {
                for &id in &vin[s] {
                    live.insert(id);
                }
            }
            for i in (blocks[b].start..blocks[b].end).rev() {
                for &d in &vdef[i] {
                    live.remove(&d);
                }
                for &u in &vuse[i] {
                    live.insert(u);
                }
            }
            if live != vin[b] {
                vin[b] = live;
                changed = true;
            }
        }
    }
    // Expand to virtual-register intervals: busy(i) = live-in(i) ∪ def(i).
    // At a call, `live` (before stepping over it) is the call's live-out: the
    // values the call must preserve.
    //
    // Per-value runs, not per-instruction sets (bug-2470): walking a block
    // backwards, a value that becomes live opens a run at its use (or at the
    // block's end if it is live out) and the run closes at its definition or the
    // block's start, so a block costs its instructions plus the values live
    // across its edges. Noting every live value at every instruction was
    // instructions x live values, quadratic for a literal whose N elements are
    // all live at once.
    let clobber_at: U32Map<PhysMask> = call_clobber
        .iter()
        .map(|&(index, mask)| (index as u32, mask))
        .collect();
    let mut vreg_live_across_clobber: U32Map<PhysMask> = U32Map::default();
    let mut vreg_interval: U32Map<(usize, usize)> = U32Map::default();
    let mut vreg_ranges: U32Map<Vec<(usize, usize)>> = U32Map::default();
    // Dense id -> end index of the run currently open in this block, or `NONE`.
    const NONE: usize = usize::MAX;
    let mut open_end: Vec<usize> = vec![NONE; vreg_of.len()];
    let mut note_run = |id: u32, start: usize, end: usize| {
        let v = vreg_of[id as usize];
        let entry = vreg_interval.entry(v).or_insert((start, end));
        entry.0 = entry.0.min(start);
        entry.1 = entry.1.max(end);
        vreg_ranges.entry(v).or_default().push((start, end));
    };
    for block in &blocks {
        let mut live: U32Set = U32Set::default();
        for &s in &block.succ {
            for &id in &vin[s] {
                if live.insert(id) {
                    open_end[id as usize] = block.end - 1;
                }
            }
        }
        for i in (block.start..block.end).rev() {
            if let Some(&mask) = clobber_at.get(&(i as u32)) {
                for &id in &live {
                    if !vdef[i].contains(&id) {
                        *vreg_live_across_clobber
                            .entry(vreg_of[id as usize])
                            .or_insert(0) |= mask;
                    }
                }
            }
            for &d in &vdef[i] {
                if live.remove(&d) {
                    note_run(d, i, open_end[d as usize]);
                    open_end[d as usize] = NONE;
                } else {
                    // A definition nothing reads is still busy at its own index.
                    note_run(d, i, i);
                }
            }
            for &u in &vuse[i] {
                if live.insert(u) {
                    open_end[u as usize] = i;
                }
            }
        }
        for &id in &live {
            note_run(id, block.start, open_end[id as usize]);
            open_end[id as usize] = NONE;
        }
    }

    for runs in vreg_ranges.values_mut() {
        runs.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::with_capacity(runs.len());
        for &(a, b) in runs.iter() {
            match merged.last_mut() {
                Some(last) if a <= last.1 + 1 => last.1 = last.1.max(b),
                _ => merged.push((a, b)),
            }
        }
        *runs = merged;
    }

    Liveness {
        vreg_interval,
        phys_busy_at,
        call_clobber,
        vreg_live_across_clobber,
        vreg_ranges,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::Hash;

    /// plan-171-B: a block ending in `cbz`/`cbnz`/`tbz`/`tbnz` is a conditional
    /// terminator — its taken edge comes from `target` and it falls through.
    #[test]
    fn a_block_ending_in_a_zero_or_bit_branch_has_both_edges() {
        for op in ["cbz", "cbnz", "tbz", "tbnz"] {
            let stream = vec![
                CodeInstruction::new("label").field("name", "entry"),
                CodeInstruction::new(op)
                    .physical_field("register", "x9")
                    .field("bit", "3")
                    .field("target", "far"),
                CodeInstruction::new("ret"),
                CodeInstruction::new("label").field("name", "far"),
                CodeInstruction::new("ret"),
            ];
            let blocks = build_cfg(&stream);
            assert_eq!(blocks.len(), 3, "{op}");
            assert_eq!(
                blocks[0].succ,
                vec![2, 1],
                "{op}: taken edge, then fallthrough"
            );
        }
    }

    /// plan-190-A: a single writeback load writes its base back, so `base`
    /// is a definition as well as a use, beside the loaded `dst`.
    #[test]
    fn a_single_writeback_access_defines_its_base() {
        let model = ClassModel {
            class: RegClass::Int,
            parse_vreg: |_| None,
            physical_index: int_concrete_physical_index,
            is_fp: false,
            caller_saved: 0,
        };
        let access = CodeInstruction::new("ldr_u8_wb")
            .physical_field("dst", "x10")
            .physical_field("base", "x9")
            .field("offset", "1")
            .field("addressing", "post");
        let effect = effect(&access, &model);
        let phys = |refs: &RegRefs| -> Vec<u32> {
            refs.iter()
                .map(|r| match *r {
                    RegRef::Phys(index) => index,
                    RegRef::VReg(_) => panic!("no virtual register here"),
                })
                .collect()
        };
        assert_eq!(phys(&effect.defs), vec![10, 9]);
        assert_eq!(phys(&effect.uses), vec![9]);
        let plain = CodeInstruction::new("ldr_u8")
            .physical_field("dst", "x10")
            .physical_field("base", "x9")
            .field("offset", "0");
        assert_eq!(phys(&super::effect(&plain, &model).defs), vec![10]);
    }

    /// The fast `U32Hasher` must behave as a real `Hasher`: a `U32Map` keyed by
    /// `u32` round-trips (exercises `write_u32` + `finish`), and the generic
    /// `write` byte path (used for any non-integer key) also produces a stable,
    /// key-sensitive hash. This is the allocator's hot-path hasher, so a silent
    /// break here would corrupt liveness/coloring.
    #[test]
    fn u32_hasher_backs_a_working_map_and_hashes_bytes() {
        let mut map: U32Map<&str> = U32Map::default();
        for id in [0u32, 1, 7, 42, 135_293, u32::MAX] {
            map.insert(id, "v");
        }
        assert_eq!(map.len(), 6);
        assert_eq!(map.get(&42), Some(&"v"));
        assert_eq!(map.get(&99), None);

        let mut set: U32Set = U32Set::default();
        set.insert(3);
        assert!(set.insert(4));
        assert!(!set.insert(3));
        assert_eq!(set.len(), 2);

        // The generic `write` fallback (never taken for `u32` keys, but required by
        // the `Hasher` contract) is order- and content-sensitive.
        let hash_of = |value: &str| {
            let mut hasher = U32Hasher::default();
            value.hash(&mut hasher);
            hasher.finish()
        };
        assert_ne!(hash_of("x0"), hash_of("x1"));
        assert_eq!(hash_of("rax"), hash_of("rax"));
    }

    /// plan-82-A Phase 2: the typed `Operand::Phys { class, index, name }` arm must
    /// round-trip byte-identically over **every** physical register name in every
    /// consuming arch's table — not a sample. For each `(name, class, index)`:
    ///
    /// 1. `physical_index(name) == index` — the index the allocator write-back
    ///    (plan-82-B) stores in `Phys.index` equals the register-table position.
    /// 2. `Operand::phys(class, index, name).render()/.rendered() == name` — the
    ///    rendered spelling is byte-identical to today's `Raw` string.
    /// 3. `physical_index(op.rendered()) == index` — reading `Phys.index` directly
    ///    (plan-82-D) yields exactly what the deleted `.position()` scan returned.
    ///
    /// Iterating the real tables (the module-level `X86_GPRS`/`RISCV_*` consts and
    /// the generated AArch64 `x`/`d`/`v` spellings) means a register added later is
    /// automatically in the denominator.
    #[test]
    fn phys_operand_round_trips_over_every_register_name() {
        // (name, expected class index). Integer class first, then FP.
        let mut int_names: Vec<(String, u32)> = Vec::new();
        let mut fp_names: Vec<(String, u32)> = Vec::new();

        // AArch64 integer x0–x30 and FP scalar d0–d31 / vector v0–v31.
        for n in 0..=30u32 {
            int_names.push((format!("x{n}"), n));
        }
        for n in 0..=31u32 {
            fp_names.push((format!("d{n}"), n));
            fp_names.push((format!("v{n}"), n));
        }
        // x86-64 GPRs (skip rsp at index 4, excluded) and xmm0–xmm15.
        for (i, &name) in X86_GPRS.iter().enumerate() {
            if i != 4 {
                int_names.push((name.to_string(), i as u32));
            }
        }
        for n in 0..=15u32 {
            fp_names.push((format!("xmm{n}"), n));
        }
        // RISC-V lp64d GPRs and FPRs, indexed by register number.
        for (i, &name) in RISCV_GPRS.iter().enumerate() {
            int_names.push((name.to_string(), i as u32));
        }
        for (i, &name) in RISCV_FPRS.iter().enumerate() {
            fp_names.push((name.to_string(), i as u32));
        }

        // Assert the three round-trip properties for one (name, class, index).
        // `name` must be a `&'static str` for the `Phys` arm; the corpus holds
        // owned `String`s, so match on the original static tables via the index fn
        // rather than leaking — construct `Phys` from the *rendered* borrow after
        // confirming the index, which is exactly what the write-back path does.
        let check_int = |name: &str, index: u32| {
            assert_eq!(
                int_concrete_physical_index(name),
                Some(index),
                "int register `{name}` should map to index {index}"
            );
        };
        let check_fp = |name: &str, index: u32| {
            assert_eq!(
                fp_physical_index(name),
                Some(index),
                "fp register `{name}` should map to index {index}"
            );
        };
        for (name, index) in &int_names {
            check_int(name, *index);
        }
        for (name, index) in &fp_names {
            check_fp(name, *index);
        }

        // The `&'static str` round trip for a representative name of each class
        // (the static-name property is uniform, so a per-name static is only
        // needed to *construct* the arm; the index equality above is the full-table
        // proof). Covers Int and Fp, AArch64 / x86 / riscv spellings.
        for (class, index, name) in [
            (RegClass::Int, 9u32, "x9"),
            (RegClass::Int, 0u32, "rax"),
            (RegClass::Int, 0u32, "zero"),
            (RegClass::Fp, 3u32, "d3"),
            (RegClass::Fp, 2u32, "xmm2"),
            (RegClass::Fp, 0u32, "ft0"),
        ] {
            let op = Operand::phys(class, index, name);
            assert_eq!(op.render(), name);
            assert_eq!(op.rendered(), name);
            let recovered = match class {
                RegClass::Int => int_concrete_physical_index(&op.rendered()),
                RegClass::Fp => fp_physical_index(&op.rendered()),
            };
            assert_eq!(
                recovered,
                Some(index),
                "reading Phys.index for `{name}` must equal physical_index(rendered())"
            );
        }
    }

    /// plan-82-B: `effect` must classify a register operand to the *same*
    /// `RegRef` whether it arrives typed (`VReg`/`Phys`) or as the equivalent
    /// `Raw` string. This is the invariant that makes the typed fast path in
    /// `classify` byte-identical to the pre-typing string path (the whole stream
    /// is `Raw` until plan-82-C, then typed after — both must color identically).
    #[test]
    fn a_pair_reads_and_writes_both_registers_and_a_write_back_writes_its_base() {
        let model = ClassModel {
            class: RegClass::Int,
            parse_vreg: super::super::parse_vreg,
            physical_index: int_physical_index,
            is_fp: false,
            caller_saved: 0,
        };
        let phys = |refs: &[RegRef]| {
            let mut numbers: Vec<u32> = refs
                .iter()
                .map(|r| match r {
                    RegRef::Phys(p) => *p,
                    RegRef::VReg(_) => panic!("physical operands only"),
                })
                .collect();
            numbers.sort_unstable();
            numbers
        };
        let pair = |op: &str, a: &str, b: &str, base: &str, addressing: &str| {
            let (first, second) = if op == "ldp" {
                ("dst", "dst2")
            } else {
                ("src", "src2")
            };
            CodeInstruction::new(op)
                .physical_field(first, a)
                .physical_field(second, b)
                .physical_field("base", base)
                .field("offset", "16")
                .field("addressing", addressing)
                .field("width", "8")
        };
        let load = effect(&pair("ldp", "x3", "x4", "x9", "offset"), &model);
        assert_eq!(phys(&load.defs), [3, 4]);
        assert_eq!(phys(&load.uses), [9]);
        let store = effect(&pair("stp", "x3", "x4", "x9", "offset"), &model);
        assert!(store.defs.is_empty());
        assert_eq!(phys(&store.uses), [3, 4, 9]);
        let post = effect(&pair("ldp", "x3", "x4", "x9", "post"), &model);
        assert_eq!(phys(&post.defs), [3, 4, 9]);
        let pre = effect(&pair("stp", "x3", "x4", "x9", "pre"), &model);
        assert_eq!(phys(&pre.defs), [9]);
        assert_eq!(phys(&pre.uses), [3, 4, 9]);
    }

    #[test]
    fn effect_classifies_typed_and_raw_operands_identically() {
        let model = ClassModel {
            class: RegClass::Int,
            parse_vreg: super::super::parse_vreg,
            physical_index: int_physical_index,
            is_fp: false,
            caller_saved: 0,
        };
        let key = |r: &RegRef| match r {
            RegRef::Phys(p) => (0u8, *p),
            RegRef::VReg(v) => (1u8, *v),
        };
        // dst = %v5 (def), lhs = x9 (physical use), rhs = %v5 (use), plus an
        // fp register the Int pass must ignore in both forms.
        // The raw (text) form, as selection leaves it — built through the backends'
        // `physical_field` (bug-721: `field` refuses text in a register field).
        let raw = CodeInstruction::new("add")
            .physical_field("dst", "%v5")
            .physical_field("lhs", "x9")
            .physical_field("rhs", "%v5")
            .physical_field("src", "d3");
        let typed = CodeInstruction::new("add")
            .field("dst", Operand::vreg(RegClass::Int, 5))
            .field("lhs", Operand::phys(RegClass::Int, 9, "x9"))
            .field("rhs", Operand::vreg(RegClass::Int, 5))
            .field("src", Operand::phys(RegClass::Fp, 3, "d3"));
        let er = effect(&raw, &model);
        let et = effect(&typed, &model);
        assert_eq!(
            er.defs.iter().map(key).collect::<Vec<_>>(),
            et.defs.iter().map(key).collect::<Vec<_>>(),
            "typed vs raw def sets diverge"
        );
        assert_eq!(
            er.uses.iter().map(key).collect::<Vec<_>>(),
            et.uses.iter().map(key).collect::<Vec<_>>(),
            "typed vs raw use sets diverge"
        );
        assert_eq!(er.is_call, et.is_call);
        // Sanity: the fp `d3` operand contributed no Int-class RegRef either way.
        assert!(!er.uses.iter().any(|r| matches!(r, RegRef::Phys(3))));
    }
}
