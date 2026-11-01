use std::borrow::Cow;

use crate::codegen::engine::operand::AbiConvention;
use crate::codegen::engine::operand::AbiRole;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::operand::VirtualRegister;
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::regmodel::RegClass;

/// A register operand — the only thing a register-valued `abi::` operand takes
/// (bug-721).
///
/// Its representation is private, and there is no conversion from a string. The
/// only ways to hold one are:
///
/// * a register a minter handed out ([`VirtualRegister`], from `Vregs::next()` or
///   `CodeBuilder::allocate_register()` — every minter draws from one id source,
///   so two can never be equal by accident);
/// * an ABI role ([`mfb_arg`], [`c_arg`], [`mfb_return`], [`c_return`],
///   [`sys_arg`]) or a neutral role token this module defines ([`ZERO`], [`LR`],
///   [`ARENA`], [`CURRENT_THREAD`], [`SCRATCH`], …), which each backend realizes;
/// * a physical register the target's register model names
///   ([`Reg::from_model`]), for the few places an ABI mandates a specific one.
///
/// So a hand-picked register — `"%v9"`, `"x9"`, `"rax"`, a `format!`-built name —
/// is a compile error, not a gate finding. That class caused bug-721 (a literal
/// `%v9` aliasing a minted one: a double free on every Windows `tls::connect`) and
/// the bug-56 family before it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Reg(RegRepr);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RegRepr {
    Virtual(VirtualRegister),
    Abi {
        convention: AbiConvention,
        role: AbiRole,
        index: u8,
    },
    /// A neutral role token defined in this module, realized per backend.
    Token(&'static str),
    /// A physical register the allocator or a backend chose, with its register
    /// class and register-table index (what `Operand::Phys` carries).
    Physical {
        class: RegClass,
        index: u32,
        name: &'static str,
    },
}

impl Reg {
    /// A neutral role token. Private: only the constants in this module name one.
    const fn token(spelling: &'static str) -> Self {
        Reg(RegRepr::Token(spelling))
    }

    /// A physical register the register ALLOCATOR or a BACKEND chose — the frame
    /// finalizer saving the callee-saved registers the coloring used, a backend's
    /// spill code, the register model's ABI-mandated sets. Emission code never
    /// picks a physical register; it names a role or mints a vreg.
    /// `tests/guards/architecture_guards.rs::physical_registers_stay_in_the_backends`
    /// confines the callers to the allocator, the frame finalizer, the register
    /// models and `src/arch`.
    /// Panics unless `name` is a real physical register of some target — so this
    /// cannot become a way to spell a virtual register or a role by hand.
    #[track_caller]
    pub(crate) fn physical(name: &str) -> Self {
        use crate::codegen::engine::regalloc::analysis::{
            fp_physical_index, int_concrete_physical_index,
        };
        let (class, index) = if let Some(index) = int_concrete_physical_index(name) {
            (RegClass::Int, index)
        } else if let Some(index) = fp_physical_index(name).filter(|_| !name.starts_with('%')) {
            (RegClass::Fp, index)
        } else {
            panic!("`{name}` is not a physical register (bug-721)");
        };
        Reg(RegRepr::Physical {
            class,
            index,
            name: intern_physical(name),
        })
    }

    /// The operand this register is written into an instruction as.
    pub(crate) fn operand(self) -> Operand {
        match self.0 {
            RegRepr::Virtual(register) => Operand::from(register),
            RegRepr::Abi {
                convention,
                role,
                index,
            } => Operand::abi(convention, role, index),
            RegRepr::Token(spelling) => Operand::Raw(spelling.into()),
            // Typed, so `CodeInstruction::field` knows it is a register and not text.
            RegRepr::Physical { class, index, name } => Operand::phys(class, index, name),
        }
    }

    /// A hand-numbered virtual register for a test that builds an instruction
    /// stream by hand. Never available to production code.
    #[cfg(test)]
    pub(crate) fn test_vreg(id: u32) -> Self {
        Reg(RegRepr::Virtual(VirtualRegister::new_for_test(
            RegClass::Int,
            id,
        )))
    }

    /// Any register a hand-built test stream spells — `%vN`, `%fN`, a role token or
    /// a physical name. Never available to production code (bug-721).
    #[cfg(test)]
    pub(crate) fn test_named(text: &str) -> Self {
        use crate::codegen::engine::regalloc::{parse_fp_vreg, parse_vreg};
        if let Some(id) = parse_vreg(text) {
            return Reg(RegRepr::Virtual(VirtualRegister::new_for_test(
                RegClass::Int,
                id,
            )));
        }
        if let Some(id) = parse_fp_vreg(text) {
            return Reg(RegRepr::Virtual(VirtualRegister::new_for_test(
                RegClass::Fp,
                id,
            )));
        }
        if let Some(token) = role_token(text) {
            return Reg::token(token);
        }
        Reg::physical(text)
    }
}

impl From<VirtualRegister> for Reg {
    fn from(register: VirtualRegister) -> Self {
        Reg(RegRepr::Virtual(register))
    }
}

impl From<&VirtualRegister> for Reg {
    fn from(register: &VirtualRegister) -> Self {
        Reg(RegRepr::Virtual(*register))
    }
}

impl From<&Reg> for Reg {
    fn from(register: &Reg) -> Self {
        *register
    }
}

/// A lowered value's location as a register. A location is always a register
/// the engine produced — minted, an ABI role, or a role token — so anything else
/// is a compiler bug, and this panics naming it rather than letting text reach an
/// instruction as a register.
impl From<&Operand> for Reg {
    #[track_caller]
    fn from(operand: &Operand) -> Self {
        match operand {
            Operand::VReg { class, id } => {
                Reg(RegRepr::Virtual(VirtualRegister::from_operand(*class, *id)))
            }
            Operand::Abi {
                convention,
                role,
                index,
            } => Reg(RegRepr::Abi {
                convention: *convention,
                role: *role,
                index: *index,
            }),
            Operand::Phys { class, index, name } => Reg(RegRepr::Physical {
                class: *class,
                index: *index,
                name,
            }),
            Operand::Raw(text) => match role_token(text) {
                Some(token) => Reg(RegRepr::Token(token)),
                None => panic!("`{text}` is not a register operand (bug-721)"),
            },
            Operand::Imm(value) => panic!("immediate `{value}` is not a register operand"),
        }
    }
}

impl From<Operand> for Reg {
    #[track_caller]
    fn from(operand: Operand) -> Self {
        Reg::from(&operand)
    }
}

impl From<Reg> for Operand {
    fn from(register: Reg) -> Self {
        register.operand()
    }
}

impl From<&Reg> for Operand {
    fn from(register: &Reg) -> Self {
        register.operand()
    }
}

impl PartialEq<Operand> for Reg {
    fn eq(&self, other: &Operand) -> bool {
        self.operand() == *other
    }
}

impl std::fmt::Display for Reg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.operand().rendered())
    }
}

impl PartialEq<Reg> for Operand {
    fn eq(&self, other: &Reg) -> bool {
        *self == other.operand()
    }
}

/// The `&'static` spelling of a physical register name, so a [`Reg`] stays `Copy`.
/// The set is the handful of names the register models define, so it is bounded.
fn intern_physical(name: &str) -> &'static str {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static NAMES: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut names = NAMES
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .expect("physical-register interner poisoned");
    if let Some(interned) = names.get(name) {
        return interned;
    }
    let interned: &'static str = Box::leak(name.to_string().into_boxed_str());
    names.insert(interned);
    interned
}

/// A `Reg` parameter as the operand it is written into an instruction as.
fn reg(register: impl Into<Reg>) -> Operand {
    register.into().operand()
}

/// A bank of role tokens from their spellings.
const fn tokens<const N: usize>(spellings: [&'static str; N]) -> [Reg; N] {
    let mut out = [Reg::token(""); N];
    let mut i = 0;
    while i < N {
        out[i] = Reg::token(spellings[i]);
        i += 1;
    }
    out
}

/// The static spelling of every neutral role token this module defines, so a
/// token that has travelled as operand text is recognized as the role it names —
/// and nothing else is. Kept exhaustive by `every_role_token_round_trips`.
pub(crate) fn role_token(text: &str) -> Option<&'static str> {
    let fixed: &[&'static str] = &[
        ZERO_SPELLING,
        LR_SPELLING,
        SP_SPELLING,
        crate::codegen::engine::mir::ARENA_BASE,
        SYSNR_SPELLING,
        SYSNR_DARWIN_SPELLING,
        CLOSURE_ENV_SPELLING,
        CURRENT_THREAD_SPELLING,
        MATH_POOL_SPELLING,
        INCOMING_ARGS_SPELLING,
        OUTGOING_ARGS_SPELLING,
    ];
    fixed
        .iter()
        .chain(SCRATCH_SPELLINGS.iter())
        .chain(FP_SCRATCH_SPELLINGS.iter())
        .chain(VEC_SCRATCH_SPELLINGS.iter())
        .chain(LOCAL_SPELLINGS.iter())
        .copied()
        .find(|spelling| *spelling == text)
}

// There is deliberately no per-helper clobber list here: every internal
// `bl _mfb_*` runtime call destroys the entire caller-saved integer file
// `x0`–`x17` (and `v0`–`v7`) per this repo's register-lifetime rule
// (`.ai/compiler.md`), and the register allocator models that set itself in
// `regalloc/analysis.rs`'s call-clobber masks. The old `IO_PRINT_CLOBBERS`
// constant understated the real set and existed only to fill the runtime
// specs' unread `abi.clobbers` field, deleted with it by bug-329 (bug-120
// records why a per-call reader must never trust such a list).

pub(crate) fn argument_register(index: usize) -> Result<Reg, String> {
    if index < REGISTER_ARGUMENT_COUNT {
        Ok(mfb_arg(index))
    } else {
        Err(format!(
            "aarch64 code plan cannot pass argument {index}; stack arguments are not implemented"
        ))
    }
}

/// The first register-passed argument index; arguments at or beyond this go on
/// the stack (bug-08). The custom calling convention (`mfb spec memory
/// 06_native-calling-convention`) delivers arguments 0..[`REGISTER_ARGUMENT_COUNT`]
/// in `x0`–`x7` and the rest in a stack tail.
pub(crate) const REGISTER_ARGUMENT_COUNT: usize = 8;

/// Sentinel base register naming the callee's *incoming* stack-argument area —
/// the caller's outgoing tail, read relative to the entry stack pointer. The
/// real `sp`-relative offset is not known until the frame is finalized (it sits
/// above the whole frame), so `finalize_frame` rewrites this base to `sp` and
/// resolves the offset to `frame_size + entry_padding + k*8` (bug-08).
pub(crate) const INCOMING_ARGS_SPELLING: &str = "incoming_args";
pub(crate) const INCOMING_ARGS_BASE: Reg = Reg::token(INCOMING_ARGS_SPELLING);

/// Sentinel base register naming the caller's *outgoing* stack-argument area,
/// reserved at the very bottom of the caller frame so that at the call the args
/// sit at `[sp+0..]` where the callee expects them. `finalize_frame` rewrites
/// this base to `sp` (the offset `k*8` is already frame-bottom-relative and is
/// left unshifted) (bug-08).
pub(crate) const OUTGOING_ARGS_SPELLING: &str = "outgoing_args";
pub(crate) const OUTGOING_ARGS_BASE: Reg = Reg::token(OUTGOING_ARGS_SPELLING);

/// Load the `k`-th incoming stack argument (0-based beyond the 8 register
/// arguments) into `dst`. Resolved to a concrete `sp`-relative load in
/// `finalize_frame` (bug-08).
#[track_caller]
pub(crate) fn incoming_stack_arg_load(dst: impl Into<Reg>, k: usize) -> CodeInstruction {
    load_u64(dst, INCOMING_ARGS_BASE, k * 8)
}

/// Store `src` as the `k`-th outgoing stack argument (0-based beyond the 8
/// register arguments) into the caller's reserved outgoing area. Resolved to a
/// concrete `sp`-relative store in `finalize_frame` (bug-08).
#[track_caller]
pub(crate) fn outgoing_stack_arg_store(src: impl Into<Reg>, k: usize) -> CodeInstruction {
    store_u64(src, OUTGOING_ARGS_BASE, k * 8)
}

pub(crate) fn return_register() -> Reg {
    mfb_return(0)
}

// --- plan-85-A: convention-explicit ABI token accessors ---
//
// The six-token vocabulary that supersedes the two overloaded `%arg`/`%ret` role
// tokens. Each returns a typed [`Operand::Abi`] (a `Copy` payload — no
// `Box<str>`), realized per backend by a direct table lookup to its **final
// aligned** physical register (plan-85-A §2): on SysV `%argMFB`/`%retMFB`/`%argC`
// all collapse to the aligned bank `[rdi,rsi,rdx,rcx]` and `%retC` keeps `rax`,
// so a dual-role MFB value sits in the argument register with no staging hop.
//
// These are the constructors the emission-site conversion (plan-85-B/C) calls;
// they are a dormant primitive in plan-85-A (nothing emits them yet), exercised
// by the `abi::tests` round-trip below. The `#[allow(dead_code)]` mirrors
// `Operand::vreg`'s (plan-82): the primitive lands before its production writers.

/// MFB internal-convention argument register `index` (0..8).
pub(crate) const fn mfb_arg(index: usize) -> Reg {
    Reg(RegRepr::Abi {
        convention: AbiConvention::Mfb,
        role: AbiRole::Arg,
        index: index as u8,
    })
}

/// MFB internal-convention result register `index` (0..4).
pub(crate) const fn mfb_return(index: usize) -> Reg {
    Reg(RegRepr::Abi {
        convention: AbiConvention::Mfb,
        role: AbiRole::Ret,
        index: index as u8,
    })
}

/// Platform C-ABI argument register `index` (0..8).
pub(crate) const fn c_arg(index: usize) -> Reg {
    Reg(RegRepr::Abi {
        convention: AbiConvention::C,
        role: AbiRole::Arg,
        index: index as u8,
    })
}

/// Platform C-ABI result register `index` (0..2; `rax`/`rdx` on x86).
pub(crate) const fn c_return(index: usize) -> Reg {
    Reg(RegRepr::Abi {
        convention: AbiConvention::C,
        role: AbiRole::Ret,
        index: index as u8,
    })
}

/// Syscall-convention argument register `index` (0..6).
pub(crate) const fn sys_arg(index: usize) -> Reg {
    Reg(RegRepr::Abi {
        convention: AbiConvention::Sys,
        role: AbiRole::Arg,
        index: index as u8,
    })
}

/// Syscall-convention result register (`rax` on x86).
#[allow(dead_code)] // no emitter stages a syscall result explicitly today (they reuse mfb_return(0))
pub(crate) const fn sys_return() -> Reg {
    Reg(RegRepr::Abi {
        convention: AbiConvention::Sys,
        role: AbiRole::Ret,
        index: 0,
    })
}

/// The AArch64 `xN` bank an explicit ABI token realizes to (plan-85-A §2). On
/// AArch64 args and results coincide (the k-th argument and k-th result are both
/// `xN`), so **every** convention and role collapses to `x{index}` — the property
/// that makes the six-token vocabulary byte-identical on AArch64/RISC-V. The
/// `retC`/`argSys`/`retSys` indices all fall inside `x0..x7`.
const ABI_POSITIONAL_XREGS: [&str; 8] = ["x0", "x1", "x2", "x3", "x4", "x5", "x6", "x7"];

/// Realize an explicit ABI token to its AArch64 `xN` spelling (plan-85-A §2).
/// Convention and role are irrelevant on AArch64 — the bank is positional — so
/// only `index` is taken. RISC-V selection calls this too and then remaps
/// `xN`→`aN` through its existing positional `remap_register`, exactly as the
/// legacy tokens flowed. Panics on an out-of-range index (a construction bug).
pub(crate) fn realize_abi_positional(index: u8) -> &'static str {
    ABI_POSITIONAL_XREGS
        .get(index as usize)
        .copied()
        .unwrap_or_else(|| panic!("ABI token index {index} out of AArch64 positional range"))
}

/// The zero register as a register operand — the constant 0 readable as a source,
/// a discard as a destination. AArch64 spells it `xzr`; RISC-V maps it to the
/// hardware `zero`; x86-64 has none at all and realizes the token as an
/// *immediate* zero (`store xzr` → `mov r/m, 0`) or as a "no register" sentinel
/// (negate / carry). Never `"x31"`. (plan-34-A)
///
/// bug-300 E5: this used to say x86 "pins `r14` (`ZERO_REGISTER`)". It does not —
/// plan-34-C freed r14 for allocation, and `select_x86` maps the legacy `x31`
/// spelling to this token, never to r14. `ZERO_REGISTER` was dead and is gone.
pub(crate) const ZERO_SPELLING: &str = "xzr";
pub(crate) const ZERO: Reg = Reg::token(ZERO_SPELLING);

/// The link register (return address). AArch64 `x30`, RISC-V `ra`; x86-64 has no
/// such register — `call` pushes the return address, so shared LR save/restore is
/// dropped in x86 selection. Never `"x30"`. (plan-34-A)
pub(crate) const LR_SPELLING: &str = "lr";
pub(crate) const LR: Reg = Reg::token(LR_SPELLING);

/// The pinned arena base pointer — a program-wide invariant, reserved from
/// allocation on every ISA (`RegisterModel::arena_base`). The neutral MIR token;
/// each backend's selection realizes it (AArch64 `x19`, RISC-V `s11`, x86-64
/// `r15`). Never `"x19"`. (plan-34-A)
pub(crate) const ARENA: Reg = Reg::token(crate::codegen::engine::mir::ARENA_BASE);

// --- neutral `%`-sentinel call-boundary tokens ---
//
// These `%`-sentinel tokens name a call boundary by ROLE, not by an AArch64
// register number, so the three genuinely-distinct SysV banks (call args, syscall
// args, results) are not collapsed into one `x0..x7` namespace. The `%` prefix
// cannot collide with a physical register, immediate, symbol, label, or type name
// (the same guarantee `regalloc`'s vreg sentinel relies on). The arg/result banks
// are now the typed `Operand::Abi` six-token vocabulary (plan-85); the remaining
// `%`-string tokens below are the ones with no convention accessor (the
// syscall-number register, the scratch/local pools, and the pinned
// arena/closure/thread registers). Each backend realizes them during selection:
// AArch64 positional (`SYSNR` → `x8`, `CLOSURE_ENV` → `x28`), riscv64 remaps the
// `xN`, x86-64 by direct table lookup — no CFG inference (`remap_x86_abi` deleted).

// plan-85-B/D: the single-role arg/result/syscall-arg string arrays (`ARG`/`RET`/
// `SYSARG`) are gone — every emission site now names a typed `Operand::Abi` via the
// convention-explicit accessors (`mfb_arg`/`mfb_return`/`c_arg`/`c_return`/`sys_arg`;
// `return_register`/`argument_register`/`string_{length,data}_register` are typed
// aliases). The tokens no longer flow as `Raw` strings at emission, so there is no
// string to realize except where a codegen pass renders one (the fused
// compare-branch expansion), which the string realizers still cover.

/// The syscall-number register — AArch64/Linux `x8`, AArch64/macOS `x16`, riscv64
/// `a7`, x86-64 `rax`. Four realizations of one role, which is exactly why it
/// cannot be spelled as a register number. Kept as a neutral `%`-token (there is
/// no convention accessor for the syscall *number* — the six-token vocabulary
/// covers arg/result only).
pub(crate) const SYSNR_SPELLING: &str = "%sysnr";
pub(crate) const SYSNR: Reg = Reg::token(SYSNR_SPELLING);

/// The Darwin syscall-number register — macOS/AArch64 delivers the number in
/// `x16` (IP1), not Linux's `x8`, and the Phase-3b seam is ISA-wide (one
/// realization per token), so Darwin staging cannot spell [`SYSNR`]. Only the
/// macOS platform emitters name this token (plan-34-D).
pub(crate) const SYSNR_DARWIN_SPELLING: &str = "%sysnr_darwin";
pub(crate) const SYSNR_DARWIN: Reg = Reg::token(SYSNR_DARWIN_SPELLING);

/// The closure environment pointer — an implicit argument register, live from its
/// definition to the immediately following indirect call
/// (`spec: memory/09_closures.md`); the callee reads it. Not `arena_base`-style
/// pinned, but a call-boundary token selection places and the allocator cannot
/// color.
pub(crate) const CLOSURE_ENV_SPELLING: &str = "%closure_env";
pub(crate) const CLOSURE_ENV: Reg = Reg::token(CLOSURE_ENV_SPELLING);

/// The worker current-thread pointer — the thread control block a running worker's
/// `thread::` ops (`is_cancelled`, `transfer`, `accept`) read directly, pinned by
/// the trampoline across the worker call (`spec: memory/08_program-startup.md`,
/// threading). A program-wide pinned register like [`ARENA`]: reserved from
/// allocation on every ISA, realized AArch64 `x20` / x86-64 `rbx` / riscv64 `s2`.
/// Never spelled by an AArch64 register number in shared lowering.
pub(crate) const CURRENT_THREAD_SPELLING: &str = "%thread";
pub(crate) const CURRENT_THREAD: Reg = Reg::token(CURRENT_THREAD_SPELLING);

/// Machine-floor scratch register tokens. A handful of lowering routines run
/// where the register allocator *cannot*: the program entry stub reads argc/argv
/// off the raw `sp` before any frame is carved (`finalize_frame` never runs on
/// it — `spec: memory/08_program-startup.md`), and the thread trampoline
/// hand-saves the pinned arena/current-thread/closure registers across the worker
/// call and several `pthread_*` calls. Their scratch is hand-assigned with
/// hand-tracked liveness, so it cannot be a `%vN` the allocator colors. These
/// tokens give that hand-assigned scratch an architecture-neutral spelling:
/// shared lowering names `SCRATCH[i]`, [`realize_abi_token`] maps it to the
/// AArch64 register the code has always used (so the output is byte-identical),
/// and each backend then remaps that to its own file. Index order is the AArch64
/// scratch bank: `x9`–`x18`, then `x20`–`x28`. The high indices' realizations
/// overlap the pinned [`CURRENT_THREAD`] (`x20`, index 10) and [`CLOSURE_ENV`]
/// (`x28`, index 18) registers, which is sound: only the single-threaded entry
/// stub — where no worker thread or closure environment is live — ever uses those
/// indices as scratch; the trampoline confines its scratch to the low indices,
/// distinct from the current-thread register it pins.
pub(crate) const SCRATCH_SPELLINGS: [&str; 19] = [
    "%scratch0",
    "%scratch1",
    "%scratch2",
    "%scratch3",
    "%scratch4",
    "%scratch5",
    "%scratch6",
    "%scratch7",
    "%scratch8",
    "%scratch9",
    "%scratch10",
    "%scratch11",
    "%scratch12",
    "%scratch13",
    "%scratch14",
    "%scratch15",
    "%scratch16",
    "%scratch17",
    "%scratch18",
];
pub(crate) const SCRATCH: [Reg; 19] = tokens(SCRATCH_SPELLINGS);

/// Floating-point scratch register tokens — the FP counterpart of [`SCRATCH`]
/// (plan-34-D). The float builders and in-tree math kernels hand-stage values in
/// a short-lived FP bank with hand-tracked liveness (round-trips through
/// `fmov`, kernel argument staging, compare staging); that bank is spelled by
/// these tokens, never as a physical `d` register. [`realize_abi_token`] maps
/// `FP_SCRATCH[i]` to `d{i}` — the caller-saved low bank the code has always
/// used, so the output is byte-identical — and each backend then remaps that to
/// its own file (x86-64 `xmm{i}`, riscv64 via `map_fp_register`). The low bank
/// doubles as the AAPCS64 FP *argument* registers, which is why C-call float
/// argument staging (`link_thunk`) draws from the same pool — the aliasing is
/// deliberate, exactly like `SCRATCH`'s x20/x28 overlap. Unlike the int pool's
/// realizations, `d0`–`d7` sit *inside* `FP_ALLOCATABLE`, so the register
/// allocator's occupancy analysis parses these tokens directly
/// (`regalloc::analysis::fp_physical_index`) — a live `%fN` is never colored
/// onto a busy `FP_SCRATCH` realization.
pub(crate) const FP_SCRATCH_SPELLINGS: [&str; 8] = [
    "%fscratch0",
    "%fscratch1",
    "%fscratch2",
    "%fscratch3",
    "%fscratch4",
    "%fscratch5",
    "%fscratch6",
    "%fscratch7",
];
pub(crate) const FP_SCRATCH: [Reg; 8] = tokens(FP_SCRATCH_SPELLINGS);

/// Vector (NEON lane-view) scratch register tokens — the 128-bit view of the
/// same physical file [`FP_SCRATCH`] names in its scalar `d` view (plan-34-D).
/// The SIMD kernels (`builder_simd_*`) hand-stage lane data in `v0`–`v7` with
/// hand-tracked liveness; these tokens spell that bank neutrally.
/// [`realize_abi_token`] maps `VEC_SCRATCH[i]` to `v{i}` (byte-identical), and
/// the backends remap the realized name to their own file exactly as they do
/// the `d` view (x86-64 `xmm{i}` — NEON `v`/`q` alias the `d` register's full
/// 128 bits). Because the views alias, `VEC_SCRATCH[i]` and `FP_SCRATCH[i]`
/// occupy the same allocator index (`regalloc::analysis::fp_physical_index`),
/// mirroring today's `v{i}`/`d{i}` aliasing.
pub(crate) const VEC_SCRATCH_SPELLINGS: [&str; 8] = [
    "%vscratch0",
    "%vscratch1",
    "%vscratch2",
    "%vscratch3",
    "%vscratch4",
    "%vscratch5",
    "%vscratch6",
    "%vscratch7",
];
pub(crate) const VEC_SCRATCH: [Reg; 8] = tokens(VEC_SCRATCH_SPELLINGS);

/// The SIMD math-kernel constant-pool base — the register
/// `builder_simd_float_math` pins for a kernel's lifetime on backends whose
/// `RegisterModel::math_pool_base` names one (plan-34-D). One role, one
/// realization today: AArch64 `x2`, caller-saved scratch below the allocatable
/// file, so the pin never collides with a colored vreg. Backends without a
/// spare physical (x86-64) return `None` from `math_pool_base` and take the
/// vreg path instead.
pub(crate) const MATH_POOL_SPELLING: &str = "%mathpool";
pub(crate) const MATH_POOL: Reg = Reg::token(MATH_POOL_SPELLING);

/// Callee-saved *persistent-local* register tokens (bug-387). The hand-written
/// per-(OS,ISA) platform emitters — the GUI/app backends and the TLS block
/// trampolines — run below the register allocator (like [`SCRATCH`]) and
/// hand-assign the AArch64 callee-saved bank `x19`–`x28` as general persistent
/// locals with hand-tracked liveness: a value parked across an `_objc_msgSend` /
/// libc / GTK call. That bank is *not* the caller-saved [`SCRATCH`] pool, and its
/// registers were spelled raw (`"x19"`…`"x28"`) — the last AArch64 spellings the
/// neutral stream carried, and the load-bearing reason the x86 CFG remap could
/// not be deleted. These tokens give that hand-assigned callee-saved scratch an
/// architecture-neutral spelling: [`realize_abi_token`] maps `LOCAL[i]` to
/// `x{19+i}`, exactly the register the emitters have always used (byte-identical),
/// and each backend then remaps that to its own callee-saved file (x86-64 via
/// `map_scratch_register`, riscv64 via `map_scratch_register`). Index order is the
/// AArch64 callee-saved bank: `x19`–`x28`.
///
/// `LOCAL[0]` (`x19`) overlaps the pinned [`ARENA`] register and `LOCAL[1]`/
/// `LOCAL[9]` (`x20`/`x28`) overlap [`CURRENT_THREAD`]/[`CLOSURE_ENV`]; this is
/// sound because a GUI callback or TLS trampoline that parks a value there is not
/// simultaneously holding the arena base, current-thread, or closure-environment
/// pointer live in that register — exactly the same discipline that lets the
/// entry stub reuse `x20`/`x28` as high [`SCRATCH`] indices.
pub(crate) const LOCAL_SPELLINGS: [&str; 10] = [
    "%local0", "%local1", "%local2", "%local3", "%local4", "%local5", "%local6", "%local7",
    "%local8", "%local9",
];
pub(crate) const LOCAL: [Reg; 10] = tokens(LOCAL_SPELLINGS);

/// The Nth C-call floating-point argument register — the AAPCS64 `d0`–`d7` bank,
/// which [`FP_SCRATCH`] realizes to (the aliasing is deliberate; see its doc).
/// Errors past the register bank, mirroring [`argument_register`].
pub(crate) fn fp_argument_register(index: usize) -> Result<Reg, String> {
    FP_SCRATCH.get(index).copied().ok_or_else(|| {
        format!("aarch64 code plan cannot pass float argument {index}; stack arguments are not implemented")
    })
}

/// Translate a neutral call-boundary token to its AArch64 register spelling — the
/// seam **all three** backends apply during selection before their per-ISA remap
/// (AArch64 uses `xN` directly; riscv64 then remaps `xN` to its own file; x86-64
/// realizes it directly too, no CFG inference — `remap_x86_abi` was deleted in
/// plan-85-D). This covers only the neutral tokens with **no** convention spelling —
/// the syscall-number register (`%sysnr`/`%sysnr_darwin`), the machine-floor scratch
/// pools (`%scratchN`/`%fscratchN`/`%vscratchN`), the callee-saved persistent
/// locals (`%localN`), and the pinned `%closure_env`/`%thread`/`%mathpool`. The
/// convention-explicit six-token vocabulary is a typed `Operand::Abi` realized
/// directly by each backend's `Operand::Abi` handler and never reaches this string
/// seam: plan-85-D made every emission, every parameter/result `location`, and the
/// fused compare-branch expansion carry the typed operand. A non-token value passes
/// through unchanged.
pub(crate) fn realize_abi_token(value: &str) -> Option<&'static str> {
    Some(match value {
        "%sysnr" => "x8",
        "%sysnr_darwin" => "x16",
        "%closure_env" => "x28",
        "%thread" => "x20",
        // Machine-floor scratch pool (`SCRATCH`), AArch64 scratch-bank order.
        "%scratch0" => "x9",
        "%scratch1" => "x10",
        "%scratch2" => "x11",
        "%scratch3" => "x12",
        "%scratch4" => "x13",
        "%scratch5" => "x14",
        "%scratch6" => "x15",
        "%scratch7" => "x16",
        "%scratch8" => "x17",
        "%scratch9" => "x18",
        "%scratch10" => "x20",
        "%scratch11" => "x21",
        "%scratch12" => "x22",
        "%scratch13" => "x23",
        "%scratch14" => "x24",
        "%scratch15" => "x25",
        "%scratch16" => "x26",
        "%scratch17" => "x27",
        "%scratch18" => "x28",
        // FP scratch pool (`FP_SCRATCH`), the caller-saved low `d` bank
        // (plan-34-D).
        "%fscratch0" => "d0",
        "%fscratch1" => "d1",
        "%fscratch2" => "d2",
        "%fscratch3" => "d3",
        "%fscratch4" => "d4",
        "%fscratch5" => "d5",
        "%fscratch6" => "d6",
        "%fscratch7" => "d7",
        // Vector scratch pool (`VEC_SCRATCH`), the NEON lane view of the same
        // low bank (plan-34-D).
        "%vscratch0" => "v0",
        "%vscratch1" => "v1",
        "%vscratch2" => "v2",
        "%vscratch3" => "v3",
        "%vscratch4" => "v4",
        "%vscratch5" => "v5",
        "%vscratch6" => "v6",
        "%vscratch7" => "v7",
        // The SIMD math-kernel constant-pool base (plan-34-D).
        "%mathpool" => "x2",
        // Callee-saved persistent-local pool (`LOCAL`), the AArch64 callee-saved
        // bank the platform emitters hand-assign (bug-387).
        "%local0" => "x19",
        "%local1" => "x20",
        "%local2" => "x21",
        "%local3" => "x22",
        "%local4" => "x23",
        "%local5" => "x24",
        "%local6" => "x25",
        "%local7" => "x26",
        "%local8" => "x27",
        "%local9" => "x28",
        _ => return None,
    })
}

pub(crate) fn link_register() -> Reg {
    LR
}

/// The neutral stack-pointer spelling every backend realizes.
pub(crate) const SP_SPELLING: &str = "sp";

pub(crate) const fn stack_pointer() -> Reg {
    Reg::token(SP_SPELLING)
}

pub(crate) fn syscall_register() -> Reg {
    // The syscall-number role (plan-34-B Phase 3b). One role, four realizations —
    // AArch64/Linux `x8`, riscv64 `a7`, x86-64 `rax`, AArch64/macOS `x16` — so it
    // is named by role, not number. The Phase-3b seam realizes `SYSNR` → `x8`
    // before selection (riscv then remaps `x8` → `a7`), byte-identical to today;
    // its only callers are `linux_{aarch64,riscv64}/code.rs`.
    SYSNR
}

/// The print/write helpers' length argument — MFB argument role 2 (plan-34-D),
/// realized `x2`/`rdx`/… exactly the register the helpers have always read.
pub(crate) fn string_length_register() -> Reg {
    mfb_arg(2)
}

/// The print/write helpers' data-pointer argument — MFB argument role 1 (plan-34-D).
pub(crate) fn string_data_register() -> Reg {
    mfb_arg(1)
}

pub(crate) fn is_callee_saved(register: &str) -> bool {
    matches!(
        register,
        "x19" | "x20" | "x21" | "x22" | "x23" | "x24" | "x25" | "x26" | "x27" | "x28"
    )
}

pub(crate) fn is_stack_pointer(register: &str) -> bool {
    register == SP_SPELLING
}

#[track_caller]
pub(crate) fn label(name: &str) -> CodeInstruction {
    CodeInstruction::new("label").field("name", name)
}

#[track_caller]
pub(crate) fn move_register(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("mov")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

/// The `mov_imm` operand classes — the immediate encoder's width/interpretation
/// tokens, and the whole vocabulary of the instruction's `"type"` attribute.
///
/// These are NOT types (see [`move_immediate`]). They live here, next to the
/// producer, so the optimizer rows that read the attribute back compare against
/// the same definition the writer used rather than a re-typed literal — which is
/// how a lattice goes silently blind if the token ever changes.
pub(crate) const IMMEDIATE_CLASS_INTEGER: &str = "Integer";
/// See [`IMMEDIATE_CLASS_INTEGER`].
pub(crate) const IMMEDIATE_CLASS_BYTE: &str = "Byte";
/// See [`IMMEDIATE_CLASS_INTEGER`].
pub(crate) const IMMEDIATE_CLASS_BOOLEAN: &str = "Boolean";
/// See [`IMMEDIATE_CLASS_INTEGER`].
pub(crate) const IMMEDIATE_CLASS_FIXED: &str = "Fixed";
/// See [`IMMEDIATE_CLASS_INTEGER`].
pub(crate) const IMMEDIATE_CLASS_FLOAT: &str = "Float";
/// See [`IMMEDIATE_CLASS_INTEGER`].
pub(crate) const IMMEDIATE_CLASS_MONEY: &str = "Money";
/// See [`IMMEDIATE_CLASS_INTEGER`]. A `Nothing` immediate is the zero a
/// value-less default materializes into a register.
pub(crate) const IMMEDIATE_CLASS_NOTHING: &str = "Nothing";
/// A union's discriminant. Names no MFBASIC type.
pub(crate) const IMMEDIATE_CLASS_UNION_TAG: &str = "UnionTag";
/// An enum member's ordinal. Names no MFBASIC type.
pub(crate) const IMMEDIATE_CLASS_ENUM_ORDINAL: &str = "EnumOrdinal";

/// The operand class for an immediate whose class is DERIVED from the value's
/// scalar type rather than written as a literal at the emit site.
///
/// plan-111-G Correction G7: three emitters passed `&type_.name()` straight into
/// [`move_immediate`]'s class slot — a default-scalar materialization, a scalar
/// `Const`, and `collections::sum`'s accumulator seed. The
/// `immediate_operand_class_vocabulary_is_closed` test reads only *literal*
/// class arguments, so it could not see them, and its "closed vocabulary of six"
/// claim was false: the committed `.ncode` goldens contain `"type": "Money"` and
/// `"type": "Nothing"`, neither of which is in that six.
///
/// Routing the three through here does two things. The tokens those emitters can
/// produce are now enumerated in one place instead of being whatever `name()`
/// happened to render, and the scan test can require that a non-literal class
/// argument is a call to *this* function — which is what makes "closed" a
/// property rather than a comment.
///
/// The fallback still renders. It is reachable: `native_immediate_value` ends in
/// a pass-through arm, so a `Const` of any type at all can arrive at the second
/// site. Mapping such a type to a fixed token would change the emitted `.ncode`
/// for it, so the fallback reproduces exactly what the three sites did before —
/// and every token an emitter is *known* to produce is named above it.
pub(crate) fn immediate_class(type_: &crate::types::ParameterType) -> Cow<'static, str> {
    use crate::types::ParameterType as P;
    match type_ {
        P::Integer => Cow::Borrowed(IMMEDIATE_CLASS_INTEGER),
        P::Byte => Cow::Borrowed(IMMEDIATE_CLASS_BYTE),
        P::Boolean => Cow::Borrowed(IMMEDIATE_CLASS_BOOLEAN),
        P::Fixed => Cow::Borrowed(IMMEDIATE_CLASS_FIXED),
        P::Float => Cow::Borrowed(IMMEDIATE_CLASS_FLOAT),
        P::Money => Cow::Borrowed(IMMEDIATE_CLASS_MONEY),
        P::Nothing => Cow::Borrowed(IMMEDIATE_CLASS_NOTHING),
        other => other.name(),
    }
}

/// `mov_imm dst, <class>, value` — load an immediate.
///
/// **`operand_class` is NOT a type**, and plan-111-G renamed it to stop it
/// reading like one. It is the immediate encoder's width/interpretation class,
/// and its vocabulary is exactly six tokens — `Integer`, `Byte`, `Boolean`,
/// `Fixed`, `UnionTag`, `EnumOrdinal`. Two of those (`UnionTag`, `EnumOrdinal`)
/// name no MFBASIC type at all; they are a union's discriminant and an enum's
/// ordinal, both encoder concepts. The four that *look* like type names are the
/// coincidence that made plan-111-G's §Phase 1 treat this as a type site.
///
/// Pinned by `immediate_operand_class_vocabulary_is_closed` in
/// `tests/no_type_strings.rs`: if a real type spelling ever reaches this
/// parameter — a `List OF Integer`, a `Map OF …`, a user nominal — that test
/// fails, which is the property the plan actually wants here.
#[track_caller]
pub(crate) fn move_immediate(
    dst: impl Into<Reg>,
    operand_class: &str,
    value: &str,
) -> CodeInstruction {
    CodeInstruction::new("mov_imm")
        .field("dst", reg(dst))
        .field("type", operand_class)
        .field("value", value)
}

#[track_caller]
pub(crate) fn add_immediate(
    dst: impl Into<Reg>,
    src: impl Into<Reg>,
    imm: usize,
) -> CodeInstruction {
    CodeInstruction::new("add_imm")
        .field("dst", reg(dst))
        .field("src", reg(src))
        .field("imm", &imm.to_string())
}

#[track_caller]
pub(crate) fn subtract_immediate(
    dst: impl Into<Reg>,
    src: impl Into<Reg>,
    imm: usize,
) -> CodeInstruction {
    CodeInstruction::new("sub_imm")
        .field("dst", reg(dst))
        .field("src", reg(src))
        .field("imm", &imm.to_string())
}

#[track_caller]
pub(crate) fn add_registers(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("add")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

#[track_caller]
pub(crate) fn add_registers_set_flags(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("adds")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

#[track_caller]
pub(crate) fn subtract_registers(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("sub")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

#[track_caller]
pub(crate) fn subtract_registers_set_flags(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("subs")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

#[track_caller]
pub(crate) fn and_registers(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("and")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

#[track_caller]
pub(crate) fn or_registers(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("orr")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

#[track_caller]
pub(crate) fn exclusive_or_registers(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("eor")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

#[track_caller]
pub(crate) fn bitwise_not(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("mvn")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

#[track_caller]
pub(crate) fn multiply_registers(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("mul")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

#[track_caller]
pub(crate) fn signed_multiply_high_registers(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("smulh")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

#[track_caller]
pub(crate) fn unsigned_multiply_high_registers(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("umulh")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

/// `add_carry dst, carry_out, lhs, rhs, carry_in` (plan-00-G §4) — explicit-carry
/// add: `dst = lhs + rhs + carry_in`, `carry_out` the unsigned carry as a value.
/// The carry is a register, not the flags, so a multi-limb add survives register
/// allocation. Pass `xzr` for `carry_in` on the first limb and for `carry_out`
/// on the last limb.
#[track_caller]
pub(crate) fn add_carry(
    dst: impl Into<Reg>,
    carry_out: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
    carry_in: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("add_carry")
        .field("dst", reg(dst))
        .field("carry_out", reg(carry_out))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
        .field("carry_in", reg(carry_in))
}

/// `rorv dst, src, amount` — rotate `src` right by the low 6 bits of `amount`.
#[track_caller]
pub(crate) fn rotate_right_registers(
    dst: impl Into<Reg>,
    src: impl Into<Reg>,
    amount: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("rorv")
        .field("dst", reg(dst))
        .field("lhs", reg(src))
        .field("rhs", reg(amount))
}

/// `rorv Wd, Wn, Wm` — 32-bit rotate right by the low 5 bits of `amount`; the
/// 32-bit result is zero-extended into the upper half of the destination.
#[track_caller]
pub(crate) fn rotate_right_word_registers(
    dst: impl Into<Reg>,
    src: impl Into<Reg>,
    amount: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("rorv_w")
        .field("dst", reg(dst))
        .field("lhs", reg(src))
        .field("rhs", reg(amount))
}

/// `lslv dst, src, amount` — logical shift `src` left by the low 6 bits of `amount`.
#[track_caller]
pub(crate) fn shift_left_variable(
    dst: impl Into<Reg>,
    src: impl Into<Reg>,
    amount: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("lslv")
        .field("dst", reg(dst))
        .field("lhs", reg(src))
        .field("rhs", reg(amount))
}

/// `lsrv dst, src, amount` — logical shift `src` right by the low 6 bits of `amount`.
#[track_caller]
pub(crate) fn shift_right_variable(
    dst: impl Into<Reg>,
    src: impl Into<Reg>,
    amount: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("lsrv")
        .field("dst", reg(dst))
        .field("lhs", reg(src))
        .field("rhs", reg(amount))
}

/// `asrv dst, src, amount` — arithmetic (sign-filling) shift `src` right by the
/// low 6 bits of `amount`.
#[track_caller]
pub(crate) fn arithmetic_shift_right_variable(
    dst: impl Into<Reg>,
    src: impl Into<Reg>,
    amount: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("asrv")
        .field("dst", reg(dst))
        .field("lhs", reg(src))
        .field("rhs", reg(amount))
}

/// `clz dst, src` — count the leading zero bits of the 64-bit `src`.
#[track_caller]
pub(crate) fn count_leading_zeros(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("clz")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

/// `rbit dst, src` — reverse the bit order of the 64-bit `src`.
#[track_caller]
pub(crate) fn reverse_bits(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("rbit")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

/// `rev Wd, Wn` — reverse the four bytes of the low 32 bits of `src`; the result
/// is zero-extended into the upper half of the destination.
#[track_caller]
pub(crate) fn reverse_bytes_word(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("rev_w")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

/// `rev Xd, Xn` — reverse all eight bytes of the 64-bit `src`.
#[track_caller]
pub(crate) fn reverse_bytes(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("rev_x")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

/// `sxtw Xd, Wn` — sign-extend the low 32 bits of `src` into the 64-bit `dst`.
/// Narrows a C `int` return (AAPCS64 leaves x-bits[63:32] unspecified) so a
/// subsequent 64-bit `cmp`/`b.lt` sign-check is correct (bug-04).
#[track_caller]
pub(crate) fn sign_extend_word(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("sxtw")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

#[track_caller]
pub(crate) fn signed_divide_registers(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("sdiv")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

#[track_caller]
pub(crate) fn unsigned_divide_registers(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("udiv")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

#[track_caller]
pub(crate) fn multiply_subtract_registers(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
    minuend: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("msub")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
        .field("minuend", reg(minuend))
}

#[track_caller]
pub(crate) fn shift_left_immediate(
    dst: impl Into<Reg>,
    src: impl Into<Reg>,
    shift: u8,
) -> CodeInstruction {
    CodeInstruction::new("lsl_imm")
        .field("dst", reg(dst))
        .field("src", reg(src))
        .field("shift", &shift.to_string())
}

#[track_caller]
pub(crate) fn shift_right_immediate(
    dst: impl Into<Reg>,
    src: impl Into<Reg>,
    shift: u8,
) -> CodeInstruction {
    CodeInstruction::new("lsr_imm")
        .field("dst", reg(dst))
        .field("src", reg(src))
        .field("shift", &shift.to_string())
}

#[track_caller]
pub(crate) fn arithmetic_shift_right_immediate(
    dst: impl Into<Reg>,
    src: impl Into<Reg>,
    shift: u8,
) -> CodeInstruction {
    CodeInstruction::new("asr_imm")
        .field("dst", reg(dst))
        .field("src", reg(src))
        .field("shift", &shift.to_string())
}

#[track_caller]
pub(crate) fn subtract_stack(imm: usize) -> CodeInstruction {
    CodeInstruction::new("sub_sp").field("imm", &imm.to_string())
}

#[track_caller]
pub(crate) fn add_stack(imm: usize) -> CodeInstruction {
    CodeInstruction::new("add_sp").field("imm", &imm.to_string())
}

/// plan-169-A §4.2: the instruction field that tells the Win64 encoder that an
/// instruction is a prologue step, for the unwind tables (`.pdata`/`.xdata`):
/// [`UNWIND_ALLOC`] on the `sub_sp` that allocates the frame, [`UNWIND_SAVE`] on
/// a store of a nonvolatile register to `[sp+offset]`, [`UNWIND_PROBE`] on a
/// stack-probe step. The encoder reads the size, register and offset from the
/// instruction's own operands, so the annotation is right after selection and
/// frame finalization rename and shift them. Only a backend whose
/// [`emits_unwind_annotations`](crate::codegen::engine::mir::Backend::emits_unwind_annotations)
/// answers true gets the field — it is serialized into `.ncode` like every
/// field, so every other target's output stays as it was.
pub(crate) const UNWIND_FIELD: &str = "unwind";

/// The [`UNWIND_FIELD`] value of the frame allocation (`sub_sp`).
pub(crate) const UNWIND_ALLOC: &str = "alloc";

/// The [`UNWIND_FIELD`] value of a nonvolatile register's save (`str_u64` of a
/// general register, `str_q` of an `xmm` register, based on `sp`).
pub(crate) const UNWIND_SAVE: &str = "save";

/// The [`UNWIND_FIELD`] value of a stack-probe instruction: part of the
/// prologue, but it moves no `sp` and saves nothing, so it has no unwind code.
pub(crate) const UNWIND_PROBE: &str = "probe";

/// Mark `instruction` as a prologue step `value` (an [`UNWIND_FIELD`] value),
/// when the active backend describes prologues for its unwind tables.
pub(crate) fn annotate_unwind(instruction: CodeInstruction, value: &str) -> CodeInstruction {
    if crate::codegen::engine::mir::try_active_backend()
        .is_some_and(|backend| backend.emits_unwind_annotations())
    {
        instruction.field(UNWIND_FIELD, value)
    } else {
        instruction
    }
}

/// plan-169-C: the instruction field holding the `sp` offset of the frame slot
/// an encoder expansion saves the registers it borrows to, instead of pushing
/// them (`Backend::scratch_slot_bytes`). Written by the frame finalizer on Win64
/// only; every other target's instructions never carry it. Not `scratch`: that
/// is a register field (riscv64's bit-test register, `regalloc::analysis`).
pub(crate) const SCRATCH_FIELD: &str = "scratch_slot";

/// [`subtract_stack`] as a prologue's frame allocation.
#[track_caller]
pub(crate) fn allocate_frame(imm: usize) -> CodeInstruction {
    annotate_unwind(subtract_stack(imm), UNWIND_ALLOC)
}

/// Mark `store` — a store of a nonvolatile register to `[sp+offset]` — as a
/// prologue save.
pub(crate) fn save_nonvolatile(store: CodeInstruction) -> CodeInstruction {
    annotate_unwind(store, UNWIND_SAVE)
}

#[track_caller]
pub(crate) fn compare_immediate(lhs: impl Into<Reg>, rhs: &str) -> CodeInstruction {
    // `rhs` is the immediate compared against, not a register — `cmp_imm`'s `rhs`
    // field is the one register-named field that holds text (see
    // `CodeInstruction::field`).
    CodeInstruction::new("cmp_imm")
        .field("lhs", reg(lhs))
        .field("rhs", rhs)
}

#[track_caller]
pub(crate) fn compare_registers(lhs: impl Into<Reg>, rhs: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("cmp")
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

/// plan-171-D: `dst = (lhs <cc> rhs) ? 1 : 0` — the compare and the `cset` that
/// reads it, built together because `lower_to_mir` must find them adjacent to
/// fuse them into the flagless `set_cc` (riscv64 cannot select one alone; see
/// `mir::assert_flag_readers_fused`). Emit both, in order, with nothing between.
#[track_caller]
pub(crate) fn compare_and_set(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
    cc: crate::arch::ops::CondCode,
) -> [CodeInstruction; 2] {
    crate::optimizer::stats::count_conditional_sets(1);
    [compare_registers(lhs, rhs), conditional_set(dst, cc)]
}

/// [`compare_and_set`] against an immediate (`cmp_imm`; on x86-64 it must fit a
/// sign-extended imm32, on AArch64 the `cmp` immediate forms).
#[track_caller]
pub(crate) fn compare_immediate_and_set(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: &str,
    cc: crate::arch::ops::CondCode,
) -> [CodeInstruction; 2] {
    crate::optimizer::stats::count_conditional_sets(1);
    [compare_immediate(lhs, rhs), conditional_set(dst, cc)]
}

/// plan-171-D: `dst = (lhs <cc> rhs) ? if_true : if_false` — the compare and the
/// `csel` that reads it (see [`compare_and_set`] for why they are one
/// constructor). Neither value may be the zero token: x86-64 has no zero
/// register to `cmov` from.
#[track_caller]
pub(crate) fn compare_and_select(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
    if_true: impl Into<Reg>,
    if_false: impl Into<Reg>,
    cc: crate::arch::ops::CondCode,
) -> [CodeInstruction; 2] {
    crate::optimizer::stats::count_conditional_sets(1);
    [
        compare_registers(lhs, rhs),
        conditional_select(dst, if_true, if_false, cc),
    ]
}

/// [`compare_and_select`] against an immediate.
#[track_caller]
pub(crate) fn compare_immediate_and_select(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: &str,
    if_true: impl Into<Reg>,
    if_false: impl Into<Reg>,
    cc: crate::arch::ops::CondCode,
) -> [CodeInstruction; 2] {
    crate::optimizer::stats::count_conditional_sets(1);
    [
        compare_immediate(lhs, rhs),
        conditional_select(dst, if_true, if_false, cc),
    ]
}

#[track_caller]
fn conditional_set(dst: impl Into<Reg>, cc: crate::arch::ops::CondCode) -> CodeInstruction {
    CodeInstruction::new("cset")
        .field("dst", reg(dst))
        .field("cc", cc.name())
}

#[track_caller]
fn conditional_select(
    dst: impl Into<Reg>,
    if_true: impl Into<Reg>,
    if_false: impl Into<Reg>,
    cc: crate::arch::ops::CondCode,
) -> CodeInstruction {
    CodeInstruction::new("csel")
        .field("dst", reg(dst))
        .field("lhs", reg(if_true))
        .field("rhs", reg(if_false))
        .field("cc", cc.name())
}

#[track_caller]
pub(crate) fn branch_eq(target: &str) -> CodeInstruction {
    CodeInstruction::new("b.eq").field("target", target)
}

#[track_caller]
pub(crate) fn branch_ne(target: &str) -> CodeInstruction {
    CodeInstruction::new("b.ne").field("target", target)
}

#[track_caller]
pub(crate) fn branch_ge(target: &str) -> CodeInstruction {
    CodeInstruction::new("b.ge").field("target", target)
}

#[track_caller]
pub(crate) fn branch_lt(target: &str) -> CodeInstruction {
    CodeInstruction::new("b.lt").field("target", target)
}

#[track_caller]
pub(crate) fn branch_gt(target: &str) -> CodeInstruction {
    CodeInstruction::new("b.gt").field("target", target)
}

#[track_caller]
pub(crate) fn branch_le(target: &str) -> CodeInstruction {
    CodeInstruction::new("b.le").field("target", target)
}

#[track_caller]
pub(crate) fn branch_vs(target: &str) -> CodeInstruction {
    CodeInstruction::new("b.vs").field("target", target)
}

#[track_caller]
pub(crate) fn branch_hi(target: &str) -> CodeInstruction {
    CodeInstruction::new("b.hi").field("target", target)
}

#[track_caller]
pub(crate) fn branch_lo(target: &str) -> CodeInstruction {
    CodeInstruction::new("b.lo").field("target", target)
}

/// `b.mi` — branch if N set. After `fcmp` this is the IEEE float `<` (an
/// unordered NaN clears N, so it falls through to the `false` side; plan-17).
#[track_caller]
pub(crate) fn branch_mi(target: &str) -> CodeInstruction {
    CodeInstruction::new("b.mi").field("target", target)
}

/// `b.ls` — branch if C clear or Z set. After `fcmp` this is the IEEE float
/// `<=` (an unordered NaN has C set and Z clear, so it falls through to the
/// `false` side; plan-17).
#[track_caller]
pub(crate) fn branch_ls(target: &str) -> CodeInstruction {
    CodeInstruction::new("b.ls").field("target", target)
}

#[track_caller]
pub(crate) fn branch(target: &str) -> CodeInstruction {
    CodeInstruction::new("b").field("target", target)
}

/// plan-171-F: `br_table index, scratch, scratch2, case…` — jump to the
/// `index`-th label of `cases`. The caller has already bounds-checked `index`
/// (`0 <= index < cases.len()`); `scratch`/`scratch2` are two fresh registers
/// the expansion writes and nothing reads.
#[track_caller]
pub(crate) fn branch_table(
    index: impl Into<Reg>,
    scratch: impl Into<Reg>,
    scratch2: impl Into<Reg>,
    cases: &[String],
) -> CodeInstruction {
    let mut instruction = CodeInstruction::new("br_table")
        .field("src", reg(index))
        .field("dst", reg(scratch))
        .field("dst2", reg(scratch2));
    for case in cases {
        instruction = instruction.field("case", case.as_str());
    }
    instruction
}

#[track_caller]
pub(crate) fn branch_link(target: &str) -> CodeInstruction {
    CodeInstruction::new("bl").field("target", target)
}

#[track_caller]
pub(crate) fn branch_link_register(register: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("blr").field("register", reg(register))
}

#[track_caller]
pub(crate) fn branch_self() -> CodeInstruction {
    CodeInstruction::new("branch_self")
}

#[track_caller]
pub(crate) fn syscall() -> CodeInstruction {
    CodeInstruction::new("svc")
}

#[track_caller]
pub(crate) fn return_() -> CodeInstruction {
    CodeInstruction::new("ret")
}

#[track_caller]
pub(crate) fn load_u64(
    dst: impl Into<Reg>,
    base: impl Into<Reg>,
    offset: usize,
) -> CodeInstruction {
    CodeInstruction::new("ldr_u64")
        .field("dst", reg(dst))
        .field("base", reg(base))
        .field("offset", &offset.to_string())
}

#[track_caller]
pub(crate) fn load_u32(
    dst: impl Into<Reg>,
    base: impl Into<Reg>,
    offset: usize,
) -> CodeInstruction {
    CodeInstruction::new("ldr_u32")
        .field("dst", reg(dst))
        .field("base", reg(base))
        .field("offset", &offset.to_string())
}

#[track_caller]
pub(crate) fn load_u16(
    dst: impl Into<Reg>,
    base: impl Into<Reg>,
    offset: usize,
) -> CodeInstruction {
    CodeInstruction::new("ldr_u16")
        .field("dst", reg(dst))
        .field("base", reg(base))
        .field("offset", &offset.to_string())
}

#[track_caller]
pub(crate) fn load_u8(dst: impl Into<Reg>, base: impl Into<Reg>, offset: usize) -> CodeInstruction {
    CodeInstruction::new("ldr_u8")
        .field("dst", reg(dst))
        .field("base", reg(base))
        .field("offset", &offset.to_string())
}

#[track_caller]
pub(crate) fn store_u64(
    src: impl Into<Reg>,
    base: impl Into<Reg>,
    offset: usize,
) -> CodeInstruction {
    CodeInstruction::new("str_u64")
        .field("src", reg(src))
        .field("base", reg(base))
        .field("offset", &offset.to_string())
}

/// plan-171-A: the addressing mode of an `stp`/`ldp`. `Offset` leaves the base
/// unchanged; `PreIndex` adds the offset to the base first and accesses there
/// (`[base, #offset]!`); `PostIndex` accesses at the base and then adds the
/// offset (`[base], #offset`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PairAddressing {
    Offset,
    PreIndex,
    PostIndex,
}

impl PairAddressing {
    /// The `addressing` field's spelling.
    pub(crate) fn spelling(self) -> &'static str {
        match self {
            PairAddressing::Offset => "offset",
            PairAddressing::PreIndex => "pre",
            PairAddressing::PostIndex => "post",
        }
    }
}

#[track_caller]
fn pair(
    op: &str,
    roles: [&'static str; 2],
    registers: [Reg; 2],
    base: Reg,
    offset: i64,
    addressing: PairAddressing,
    width: usize,
) -> CodeInstruction {
    CodeInstruction::new(op)
        .field(roles[0], reg(registers[0]))
        .field(roles[1], reg(registers[1]))
        .field("base", reg(base))
        .field("offset", &offset.to_string())
        .field("addressing", addressing.spelling())
        .field("width", &width.to_string())
}

/// `stp first, second, <address>` — store two 64-bit registers, `first` at the
/// lower address (plan-171-A). AArch64 only (`Backend::supports_pair_access`).
#[track_caller]
pub(crate) fn store_pair_u64(
    first: impl Into<Reg>,
    second: impl Into<Reg>,
    base: impl Into<Reg>,
    offset: i64,
    addressing: PairAddressing,
) -> CodeInstruction {
    let registers = [first.into(), second.into()];
    pair(
        "stp",
        ["src", "src2"],
        registers,
        base.into(),
        offset,
        addressing,
        8,
    )
}

/// `ldp first, second, <address>` — load two 64-bit registers, `first` from the
/// lower address (plan-171-A). AArch64 only.
#[track_caller]
pub(crate) fn load_pair_u64(
    first: impl Into<Reg>,
    second: impl Into<Reg>,
    base: impl Into<Reg>,
    offset: i64,
    addressing: PairAddressing,
) -> CodeInstruction {
    let registers = [first.into(), second.into()];
    pair(
        "ldp",
        ["dst", "dst2"],
        registers,
        base.into(),
        offset,
        addressing,
        8,
    )
}

/// `stp q<first>, q<second>, <address>` — store two 128-bit registers (plan-171-A).
/// AArch64 only.
#[track_caller]
pub(crate) fn store_pair_q(
    first: impl Into<Reg>,
    second: impl Into<Reg>,
    base: impl Into<Reg>,
    offset: i64,
    addressing: PairAddressing,
) -> CodeInstruction {
    let registers = [first.into(), second.into()];
    pair(
        "stp",
        ["src", "src2"],
        registers,
        base.into(),
        offset,
        addressing,
        16,
    )
}

/// `ldp q<first>, q<second>, <address>` — load two 128-bit registers (plan-171-A).
/// AArch64 only.
#[track_caller]
pub(crate) fn load_pair_q(
    first: impl Into<Reg>,
    second: impl Into<Reg>,
    base: impl Into<Reg>,
    offset: i64,
    addressing: PairAddressing,
) -> CodeInstruction {
    let registers = [first.into(), second.into()];
    pair(
        "ldp",
        ["dst", "dst2"],
        registers,
        base.into(),
        offset,
        addressing,
        16,
    )
}

#[track_caller]
pub(crate) fn store_u32(
    src: impl Into<Reg>,
    base: impl Into<Reg>,
    offset: usize,
) -> CodeInstruction {
    CodeInstruction::new("str_u32")
        .field("src", reg(src))
        .field("base", reg(base))
        .field("offset", &offset.to_string())
}

/// Store-release: `stlr Xt, [Xn]` (bug-564). AArch64 only, base register only.
///
/// Under the ARMv8 memory model a plain `str` may become visible to another core
/// out of program order. A store-release becomes visible only after every store
/// that precedes it in program order. So a thread that publishes a payload with
/// any store and THEN the gate with this one never shows a reader the gate
/// without the payload. The address must already be in `base`; A64 has no offset
/// form.
#[track_caller]
pub(crate) fn store_release_u64(src: impl Into<Reg>, base: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("stlr_u64")
        .field("src", reg(src))
        .field("base", reg(base))
}

/// plan-183-A: `mrs dst, DCZID_EL0` — the AArch64 data-cache zero ID register. AArch64
/// only.
#[track_caller]
pub(crate) fn read_dczid(dst: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("mrs_dczid").field("dst", reg(dst))
}

/// plan-183-A: `dc zva, base` — zero the `DCZID_EL0` block at the block-aligned
/// `base`. AArch64 only.
#[track_caller]
pub(crate) fn dc_zva(base: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("dc_zva").field("base", reg(base))
}

/// plan-183-A: zero `count` bytes at `base` with `rep stosb`; changes no register.
/// x86-64 only.
#[track_caller]
pub(crate) fn rep_stosb_zero(base: impl Into<Reg>, count: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("rep_stosb_zero")
        .field("base", reg(base))
        .field("src", reg(count))
}

/// Load-acquire: `ldar Xt, [Xn]` (bug-564). AArch64 only, base register only.
/// A load-acquire executes before every load that follows it in program order,
/// so a reader that loads a gate with it and the payload afterwards cannot have
/// the payload load run early, against older memory.
#[track_caller]
pub(crate) fn load_acquire_u64(dst: impl Into<Reg>, base: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("ldar_u64")
        .field("dst", reg(dst))
        .field("base", reg(base))
}

/// Load-acquire of 32 bits: `ldar Wt, [Xn]` (bug-564). See [`load_acquire_u64`].
#[track_caller]
pub(crate) fn load_acquire_u32(dst: impl Into<Reg>, base: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("ldar_u32")
        .field("dst", reg(dst))
        .field("base", reg(base))
}

/// 16-bit store (plan-50-D). Needed by struct-field marshaling for a
/// `CInt16`/`CUInt16` member; `ldr_u16` has always been encodable, this is its
/// missing counterpart.
#[track_caller]
pub(crate) fn store_u16(
    src: impl Into<Reg>,
    base: impl Into<Reg>,
    offset: usize,
) -> CodeInstruction {
    CodeInstruction::new("str_u16")
        .field("src", reg(src))
        .field("base", reg(base))
        .field("offset", &offset.to_string())
}

#[track_caller]
pub(crate) fn store_u8(
    src: impl Into<Reg>,
    base: impl Into<Reg>,
    offset: usize,
) -> CodeInstruction {
    CodeInstruction::new("str_u8")
        .field("src", reg(src))
        .field("base", reg(base))
        .field("offset", &offset.to_string())
}

/// `ldr d<dst>, [<base>, #offset]` — load a 64-bit FP scalar (spill reload).
#[track_caller]
pub(crate) fn load_double(
    dst: impl Into<Reg>,
    base: impl Into<Reg>,
    offset: usize,
) -> CodeInstruction {
    CodeInstruction::new("ldr_d")
        .field("dst", reg(dst))
        .field("base", reg(base))
        .field("offset", &offset.to_string())
}

/// `str d<src>, [<base>, #offset]` — store a 64-bit FP scalar (spill).
#[track_caller]
pub(crate) fn store_double(
    src: impl Into<Reg>,
    base: impl Into<Reg>,
    offset: usize,
) -> CodeInstruction {
    CodeInstruction::new("str_d")
        .field("src", reg(src))
        .field("base", reg(base))
        .field("offset", &offset.to_string())
}

#[track_caller]
pub(crate) fn load_page_address(dst: impl Into<Reg>, symbol: &str) -> CodeInstruction {
    CodeInstruction::new("adrp")
        .field("dst", reg(dst))
        .field("symbol", symbol)
}

#[track_caller]
pub(crate) fn add_page_offset(
    dst: impl Into<Reg>,
    src: impl Into<Reg>,
    symbol: &str,
) -> CodeInstruction {
    CodeInstruction::new("add_pageoff")
        .field("dst", reg(dst))
        .field("src", reg(src))
        .field("symbol", symbol)
}

#[track_caller]
pub(crate) fn float_move_x_from_d(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("fmov_x_from_d")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

#[track_caller]
pub(crate) fn float_move_d_from_x(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("fmov_d_from_x")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

/// `fmov Dd, Dn` — copy one scalar `d`-register into another.
#[track_caller]
pub(crate) fn float_move_d_from_d(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("fmov_d_from_d")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

#[track_caller]
pub(crate) fn float_add_d(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("fadd_d")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

#[track_caller]
pub(crate) fn float_subtract_d(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("fsub_d")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

#[track_caller]
pub(crate) fn float_multiply_d(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("fmul_d")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

#[track_caller]
pub(crate) fn float_divide_d(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("fdiv_d")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

/// `fminnm Dd, Dn, Dm` — scalar double minimum with IEEE number semantics (a
/// finite operand wins over a NaN). Selected for `math::min(Float)` (plan-02 §4).
#[track_caller]
pub(crate) fn float_min_d(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("fminnm_d")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

/// `fmaxnm Dd, Dn, Dm` — scalar double maximum, IEEE number semantics.
/// Selected for `math::max(Float)` (plan-02 §4).
#[track_caller]
pub(crate) fn float_max_d(
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("fmaxnm_d")
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

#[track_caller]
pub(crate) fn float_negate_d(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("fneg_d")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

#[track_caller]
pub(crate) fn float_sqrt_d(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("fsqrt_d")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

/// `fcvt Sd, Dn` — round the double in `src` to binary32 (nearest, ties to even)
/// and leave it in `dst`'s single-precision view. On RISC-V the result is
/// NaN-boxed, as a single in an FP register must be.
#[track_caller]
pub(crate) fn float_convert_s_from_d(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("fcvt_s_from_d")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

/// `fcvt Dd, Sn` — widen the binary32 in `src`'s single-precision view to a
/// double in `dst` (exact). On RISC-V `src` must hold a NaN-boxed single.
#[track_caller]
pub(crate) fn float_convert_d_from_s(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("fcvt_d_from_s")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

/// `fabs Dd, Dn` — scalar double absolute value (clears the sign bit), so the
/// FP-domain finiteness check can fold ±Inf onto a single `fcmp` against +Inf.
#[track_caller]
pub(crate) fn float_abs_d(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("fabs_d")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

#[track_caller]
pub(crate) fn float_compare_d(lhs: impl Into<Reg>, rhs: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("fcmp_d")
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

#[track_caller]
pub(crate) fn float_compare_zero_d(src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("fcmp_zero_d").field("src", reg(src))
}

#[track_caller]
pub(crate) fn signed_convert_to_float_d(
    dst: impl Into<Reg>,
    src: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("scvtf_d_from_x")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

#[track_caller]
pub(crate) fn float_convert_to_signed_x(
    dst: impl Into<Reg>,
    src: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new("fcvtzs_x_from_d")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

#[track_caller]
pub(crate) fn float_floor_to_signed_x(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("fcvtms_x_from_d")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

#[track_caller]
pub(crate) fn float_ceil_to_signed_x(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("fcvtps_x_from_d")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

#[track_caller]
pub(crate) fn float_round_to_signed_x(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("fcvtas_x_from_d")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

// --- NEON vector constructors (plan-01-simd Phase 1) ---
//
// Vector operands are named `v0`..`v31`; the lane arrangement (`.2d` for the
// numeric kernels, `.16b` for the bitwise/select ops) is fixed by each op. The
// base GPR for `ldr_q`/`str_q` and the source GPR for `dup` use the ordinary
// `x*` names.

/// `ldr q<dst>, [<base>, #offset]` — load 128 bits (two i64/f64 lanes).
#[track_caller]
pub(crate) fn vector_load(
    dst: impl Into<Reg>,
    base: impl Into<Reg>,
    offset: usize,
) -> CodeInstruction {
    CodeInstruction::new("ldr_q")
        .field("dst", reg(dst))
        .field("base", reg(base))
        .field("offset", &offset.to_string())
}

/// `str q<src>, [<base>, #offset]` — store 128 bits (two i64/f64 lanes).
#[track_caller]
pub(crate) fn vector_store(
    src: impl Into<Reg>,
    base: impl Into<Reg>,
    offset: usize,
) -> CodeInstruction {
    CodeInstruction::new("str_q")
        .field("src", reg(src))
        .field("base", reg(base))
        .field("offset", &offset.to_string())
}

fn vector_three(
    op: &str,
    dst: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new(op)
        .field("dst", reg(dst))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

fn vector_two(op: &str, dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new(op)
        .field("dst", reg(dst))
        .field("src", reg(src))
}

fn vector_shift(op: &str, dst: impl Into<Reg>, src: impl Into<Reg>, shift: u8) -> CodeInstruction {
    CodeInstruction::new(op)
        .field("dst", reg(dst))
        .field("src", reg(src))
        .field("shift", &shift.to_string())
}

macro_rules! vector_three_same {
    ($name:ident, $op:literal) => {
        pub(crate) fn $name(
            dst: impl Into<Reg>,
            lhs: impl Into<Reg>,
            rhs: impl Into<Reg>,
        ) -> CodeInstruction {
            vector_three($op, dst, lhs, rhs)
        }
    };
}

macro_rules! vector_two_misc {
    ($name:ident, $op:literal) => {
        pub(crate) fn $name(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
            vector_two($op, dst, src)
        }
    };
}

macro_rules! vector_shift_imm {
    ($name:ident, $op:literal) => {
        pub(crate) fn $name(
            dst: impl Into<Reg>,
            src: impl Into<Reg>,
            shift: u8,
        ) -> CodeInstruction {
            vector_shift($op, dst, src, shift)
        }
    };
}

vector_three_same!(vector_fadd, "fadd_v");
vector_three_same!(vector_fsub, "fsub_v");
vector_three_same!(vector_fmul, "fmul_v");
vector_three_same!(vector_fdiv, "fdiv_v");
vector_three_same!(vector_fmla, "fmla_v");
vector_three_same!(vector_fmls, "fmls_v");
vector_three_same!(vector_fmin, "fmin_v");
vector_three_same!(vector_fmax, "fmax_v");
vector_three_same!(vector_fcmgt, "fcmgt_v");
vector_three_same!(vector_fcmge, "fcmge_v");
vector_three_same!(vector_fcmeq, "fcmeq_v");
vector_three_same!(vector_add, "add_v");
vector_three_same!(vector_sub, "sub_v");
vector_three_same!(vector_cmgt, "cmgt_v");
vector_three_same!(vector_cmge, "cmge_v");
vector_three_same!(vector_cmeq, "cmeq_v");
vector_three_same!(vector_and, "and_v");
vector_three_same!(vector_orr, "orr_v");
vector_three_same!(vector_eor, "eor_v");
vector_three_same!(vector_bsl, "bsl_v");
vector_three_same!(vector_bit, "bit_v");

vector_two_misc!(vector_fabs, "fabs_v");
vector_two_misc!(vector_fneg, "fneg_v");
vector_two_misc!(vector_fsqrt, "fsqrt_v");
vector_two_misc!(vector_frintm, "frintm_v");
vector_two_misc!(vector_fcvtzs, "fcvtzs_v");
vector_two_misc!(vector_scvtf, "scvtf_v");
vector_two_misc!(vector_abs, "abs_v");
vector_two_misc!(vector_fcmeq_zero, "fcmeq_zero_v");
vector_two_misc!(vector_fcmlt_zero, "fcmlt_zero_v");
vector_two_misc!(vector_fcmle_zero, "fcmle_zero_v");
// plan-39 K2: `CNT Vd.8B, Vn.8B` (per-byte popcount) and `ADDV Bd, Vn.8B`
// (horizontal add of the low 8 bytes). Both are `(dst, src)`-shaped; the `.8B`
// arrangement lives in the encoder base word.
vector_two_misc!(vector_cnt8b, "cnt8b_v");
vector_two_misc!(vector_addv8b, "addv8b_v");

vector_shift_imm!(vector_shl, "shl_v");
vector_shift_imm!(vector_sshr, "sshr_v");
vector_shift_imm!(vector_ushr, "ushr_v");

/// `dup v<dst>.2d, x<src>` — broadcast a 64-bit GPR into both lanes.
#[track_caller]
pub(crate) fn vector_dup_from_x(dst: impl Into<Reg>, src: impl Into<Reg>) -> CodeInstruction {
    CodeInstruction::new("dup_v_from_x")
        .field("dst", reg(dst))
        .field("src", reg(src))
}

/// `umov x<dst>, v<src>.d[index]` — extract lane `index` (0 or 1) into a GPR.
#[track_caller]
pub(crate) fn vector_extract_to_x(
    dst: impl Into<Reg>,
    src: impl Into<Reg>,
    index: u8,
) -> CodeInstruction {
    CodeInstruction::new("umov_x_from_v")
        .field("dst", reg(dst))
        .field("src", reg(src))
        .field("index", &index.to_string())
}

/// Build one of the four scalar fused-multiply-add ops (one round). All share the
/// `dst`,`addend`,`lhs`,`rhs` field shape; the mnemonic fixes the sign combination
/// (see [`crate::arch::ops::CodeOp`] docs / plan-02 §5):
///   `fmadd_d`  = `addend + lhs*rhs`
///   `fmsub_d`  = `lhs*rhs - addend`
///   `fnmsub_d` = `addend - lhs*rhs`
///   `fnmadd_d` = `-(lhs*rhs) - addend` — encodable and byte-tested, but no
///     builder: the multiply-accumulate recognizer never emits it, because a
///     `-(a*b) - c` source is a three-node shape it does not match (bug-326-A2).
fn float_fma_op(
    mnemonic: &str,
    dst: impl Into<Reg>,
    addend: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    CodeInstruction::new(mnemonic)
        .field("dst", reg(dst))
        .field("addend", reg(addend))
        .field("lhs", reg(lhs))
        .field("rhs", reg(rhs))
}

/// `dst = addend + lhs*rhs`, rounded once.
#[track_caller]
pub(crate) fn float_multiply_add_d(
    dst: impl Into<Reg>,
    addend: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    float_fma_op("fmadd_d", dst, addend, lhs, rhs)
}

/// `dst = lhs*rhs - addend`, rounded once.
#[track_caller]
pub(crate) fn float_multiply_sub_d(
    dst: impl Into<Reg>,
    addend: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    float_fma_op("fmsub_d", dst, addend, lhs, rhs)
}

/// `dst = addend - lhs*rhs`, rounded once.
#[track_caller]
pub(crate) fn float_negate_multiply_sub_d(
    dst: impl Into<Reg>,
    addend: impl Into<Reg>,
    lhs: impl Into<Reg>,
    rhs: impl Into<Reg>,
) -> CodeInstruction {
    float_fma_op("fnmsub_d", dst, addend, lhs, rhs)
}

/// `dst = -(lhs*rhs) - addend`, rounded once. The fourth sign combination of the
/// scalar FMA family; the op and its per-backend encodings are exercised by the
/// byte tests, but the multiply-accumulate recognizer only emits the other three
/// (a `-(a*b) - c` source is a rarer three-node shape), so this builder currently
/// has no caller — kept for completeness / future negated-product fusion.
#[cfg(test)]
mod tests {
    use super::*;

    /// Every role-token `Reg` this module defines renders to a spelling
    /// [`role_token`] recognizes, and back to the same `Reg` (bug-721). A token
    /// missing from `role_token` would make `CodeInstruction::field` refuse its own
    /// rendered text, and `Reg::from(&operand)` panic on a location that holds it.
    #[test]
    fn every_role_token_round_trips() {
        let mut all: Vec<Reg> = vec![
            ZERO,
            LR,
            ARENA,
            SYSNR,
            SYSNR_DARWIN,
            CLOSURE_ENV,
            CURRENT_THREAD,
            MATH_POOL,
            INCOMING_ARGS_BASE,
            OUTGOING_ARGS_BASE,
            stack_pointer(),
            link_register(),
            syscall_register(),
        ];
        all.extend(SCRATCH);
        all.extend(FP_SCRATCH);
        all.extend(VEC_SCRATCH);
        all.extend(LOCAL);
        for register in all {
            let text = register.to_string();
            assert_eq!(
                role_token(&text),
                Some(text.as_str()),
                "{text} is not a role token"
            );
            assert_eq!(
                Reg::from(&register.operand()),
                register,
                "{text} does not round-trip"
            );
        }
    }

    /// A minted register and an ABI role round-trip through their operand form; text
    /// that names no role is refused (bug-721).
    #[test]
    fn a_register_operand_round_trips_and_text_does_not() {
        for register in [Reg::test_vreg(7), mfb_arg(2), c_return(0)] {
            assert_eq!(Reg::from(&register.operand()), register);
        }
        for forged in ["%v9", "x9", "rax"] {
            let refused = std::panic::catch_unwind(|| Reg::from(&Operand::Raw(forged.into())));
            assert!(refused.is_err(), "`{forged}` became a register");
        }
    }

    /// A register-role field refuses text that names no role, whatever it spells
    /// (bug-721): a hand-picked vreg, a physical register.
    #[test]
    fn a_register_field_refuses_text() {
        for forged in ["%v9", "x9", "rax", "d3"] {
            let refused = std::panic::catch_unwind(|| {
                CodeInstruction::new("mov")
                    .field("dst", forged)
                    .field("src", ZERO)
            });
            assert!(refused.is_err(), "register field accepted `{forged}`");
        }
        // A role token's own spelling is a register (its rendered form), and a
        // non-register field takes any text.
        CodeInstruction::new("mov")
            .field("dst", SP_SPELLING)
            .field("src", ZERO);
        CodeInstruction::new("label").field("name", "x9");
        // `cmp_imm`'s `rhs` is the immediate it compares against.
        compare_immediate(ZERO, "0");
        // A register the allocator or a backend chose is typed, so the guard accepts
        // it; `Reg::physical` refuses a name that is no physical register.
        store_u64(Reg::physical("x19"), stack_pointer(), 8);
        store_u64(Reg::physical("rbx"), stack_pointer(), 8);
        for not_physical in ["%v9", "%scratch0", "banana"] {
            assert!(std::panic::catch_unwind(|| Reg::physical(not_physical)).is_err());
        }
    }

    fn get(inst: &CodeInstruction, key: &str) -> Option<String> {
        inst.fields
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.render())
    }

    #[test]
    fn convention_explicit_abi_accessors() {
        // plan-85-A: each accessor yields the expected typed `Operand::Abi`
        // variant and renders to its convention-explicit token spelling.
        assert_eq!(mfb_arg(0).to_string(), "%argMFB0");
        assert_eq!(mfb_arg(7).to_string(), "%argMFB7");
        assert_eq!(mfb_return(0).to_string(), "%retMFB0");
        assert_eq!(mfb_return(3).to_string(), "%retMFB3");
        assert_eq!(c_arg(2).to_string(), "%argC2");
        assert_eq!(c_return(0).to_string(), "%retC0");
        assert_eq!(c_return(1).to_string(), "%retC1");
        assert_eq!(sys_arg(3).to_string(), "%argSys3");
        assert_eq!(sys_return().to_string(), "%retSys");
        assert_eq!(
            mfb_arg(1),
            Operand::abi(AbiConvention::Mfb, AbiRole::Arg, 1)
        );
        assert_eq!(c_return(1), Operand::abi(AbiConvention::C, AbiRole::Ret, 1));
    }

    #[test]
    fn abi_positional_realization_collapses_every_convention() {
        // plan-85-A §2: on the positional ABIs (AArch64 `xN`, RISC-V remaps to
        // `aN`) every convention and role collapses to `x{index}`. Assert that
        // realize_abi_positional matches x{index} across the whole index range and
        // is convention/role-agnostic.
        for index in 0u8..8 {
            assert_eq!(realize_abi_positional(index), format!("x{index}"));
        }
        // The retC / argSys / retSys indices all fall inside x0..x7 and realize the
        // same way (positional), which is why AArch64/RISC-V are byte-identical.
        assert_eq!(realize_abi_positional(0), "x0"); // %retSys / %retC0 / %retMFB0
        assert_eq!(realize_abi_positional(1), "x1"); // %retC1
        assert_eq!(realize_abi_positional(5), "x5"); // %argSys5
    }

    #[test]
    fn register_role_helpers() {
        // plan-85-B/D: arguments are named by the convention-EXPLICIT token
        // (`%argMFB`, the aligned MFB call bank), a typed `Operand::Abi` realized to
        // the AArch64 register positionally by each backend's `Operand::Abi` handler
        // (`realize_abi_positional`) — it never reaches the string `realize_abi_token`
        // seam, which now covers only the neutral no-convention tokens.
        assert_eq!(argument_register(0).unwrap().to_string(), "%argMFB0");
        assert_eq!(argument_register(7).unwrap().to_string(), "%argMFB7");
        assert_eq!(realize_abi_positional(0), "x0");
        assert_eq!(realize_abi_positional(7), "x7");
        assert!(argument_register(8).is_err());
        // bug-08: arguments beyond the register window go through the stack-tail
        // sentinels, resolved to concrete `sp`-relative accesses in the frame.
        assert_eq!(REGISTER_ARGUMENT_COUNT, 8);
        let incoming =
            incoming_stack_arg_load(crate::target::shared::abi::Reg::test_named("x9"), 2);
        assert_eq!(incoming.op.mnemonic(), "ldr_u64");
        assert_eq!(
            get(&incoming, "base").as_deref(),
            Some(INCOMING_ARGS_SPELLING)
        );
        assert_eq!(get(&incoming, "offset").as_deref(), Some("16"));
        assert_eq!(get(&incoming, "dst").as_deref(), Some("x9"));
        let outgoing =
            outgoing_stack_arg_store(crate::target::shared::abi::Reg::test_named("x9"), 0);
        assert_eq!(outgoing.op.mnemonic(), "str_u64");
        assert_eq!(
            get(&outgoing, "base").as_deref(),
            Some(OUTGOING_ARGS_SPELLING)
        );
        assert_eq!(get(&outgoing, "offset").as_deref(), Some("0"));
        assert_eq!(get(&outgoing, "src").as_deref(), Some("x9"));
        // Named ABI registers. The MFB result is a typed convention token realized
        // positionally by each backend's `Operand::Abi` handler (not the string seam).
        assert_eq!(return_register().to_string(), "%retMFB0");
        assert_eq!(realize_abi_positional(0), "x0");
        assert_eq!(
            link_register(),
            crate::target::shared::abi::Reg::test_named("lr")
        );
        assert_eq!(
            stack_pointer(),
            crate::target::shared::abi::Reg::test_named("sp")
        );
        assert_eq!(
            syscall_register(),
            crate::target::shared::abi::Reg::test_named("%sysnr")
        );
        assert_eq!(realize_abi_token("%sysnr"), Some("x8"));
        // The FP scratch pool realizes to the caller-saved low `d` bank, index
        // for index (plan-34-D).
        for (i, token) in FP_SCRATCH_SPELLINGS.iter().enumerate() {
            assert_eq!(*token, format!("%fscratch{i}"));
            let expected = format!("d{i}");
            assert_eq!(realize_abi_token(token), Some(expected.as_str()));
        }
        assert_eq!(string_length_register().to_string(), "%argMFB2");
        assert_eq!(realize_abi_positional(2), "x2");
        assert_eq!(string_data_register().to_string(), "%argMFB1");
        assert_eq!(realize_abi_positional(1), "x1");
        assert!(is_callee_saved("x19"));
        assert!(is_callee_saved("x28"));
        assert!(!is_callee_saved("x0"));
        assert!(is_stack_pointer("sp"));
        assert!(!is_stack_pointer("x0"));
    }

    #[test]
    fn instruction_constructors_carry_op_and_fields() {
        // Each constructor names its op and lays out the expected fields.
        assert_eq!(label("L").op.mnemonic(), "label");
        assert_eq!(get(&label("L"), "name").as_deref(), Some("L"));

        let cases: Vec<(CodeInstruction, &str)> = vec![
            (
                move_register(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                ),
                "mov",
            ),
            (
                move_immediate(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    "Integer",
                    "3",
                ),
                "mov_imm",
            ),
            (
                add_immediate(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    4,
                ),
                "add_imm",
            ),
            (
                subtract_immediate(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    4,
                ),
                "sub_imm",
            ),
            (
                add_registers(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "add",
            ),
            (
                add_registers_set_flags(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "adds",
            ),
            (
                subtract_registers(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "sub",
            ),
            (
                subtract_registers_set_flags(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "subs",
            ),
            (
                and_registers(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "and",
            ),
            (
                or_registers(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "orr",
            ),
            (
                exclusive_or_registers(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "eor",
            ),
            (
                bitwise_not(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                ),
                "mvn",
            ),
            (
                multiply_registers(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "mul",
            ),
            (
                signed_multiply_high_registers(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "smulh",
            ),
            (
                unsigned_multiply_high_registers(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "umulh",
            ),
            (
                add_carry(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                    crate::target::shared::abi::Reg::test_named("x3"),
                    crate::target::shared::abi::Reg::test_named("xzr"),
                ),
                "add_carry",
            ),
            (
                rotate_right_registers(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "rorv",
            ),
            (
                rotate_right_word_registers(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "rorv_w",
            ),
            (
                shift_left_variable(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "lslv",
            ),
            (
                shift_right_variable(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "lsrv",
            ),
            (
                arithmetic_shift_right_variable(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "asrv",
            ),
            (
                count_leading_zeros(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                ),
                "clz",
            ),
            (
                reverse_bits(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                ),
                "rbit",
            ),
            (
                reverse_bytes_word(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                ),
                "rev_w",
            ),
            (
                reverse_bytes(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                ),
                "rev_x",
            ),
            (
                signed_divide_registers(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "sdiv",
            ),
            (
                unsigned_divide_registers(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                ),
                "udiv",
            ),
            (
                multiply_subtract_registers(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    crate::target::shared::abi::Reg::test_named("x2"),
                    crate::target::shared::abi::Reg::test_named("x3"),
                ),
                "msub",
            ),
            (
                shift_left_immediate(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    3,
                ),
                "lsl_imm",
            ),
            (
                shift_right_immediate(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    3,
                ),
                "lsr_imm",
            ),
            (
                arithmetic_shift_right_immediate(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    3,
                ),
                "asr_imm",
            ),
            (subtract_stack(16), "sub_sp"),
            (add_stack(16), "add_sp"),
            (
                compare_immediate(crate::target::shared::abi::Reg::test_named("x0"), "1"),
                "cmp_imm",
            ),
            (
                compare_registers(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                ),
                "cmp",
            ),
            (branch_eq("L"), "b.eq"),
            (branch_ne("L"), "b.ne"),
            (branch_ge("L"), "b.ge"),
            (branch_lt("L"), "b.lt"),
            (branch_gt("L"), "b.gt"),
            (branch_le("L"), "b.le"),
            (branch_vs("L"), "b.vs"),
            (branch_hi("L"), "b.hi"),
            (branch_lo("L"), "b.lo"),
            (branch_mi("L"), "b.mi"),
            (branch_ls("L"), "b.ls"),
            (branch("L"), "b"),
            (branch_link("f"), "bl"),
            (
                branch_link_register(crate::target::shared::abi::Reg::test_named("x0")),
                "blr",
            ),
            (branch_self(), "branch_self"),
            (syscall(), "svc"),
            (return_(), "ret"),
            (
                load_u64(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    8,
                ),
                "ldr_u64",
            ),
            (
                load_u32(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    4,
                ),
                "ldr_u32",
            ),
            (
                load_u16(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    2,
                ),
                "ldr_u16",
            ),
            (
                load_u8(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    1,
                ),
                "ldr_u8",
            ),
            (
                store_u64(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    8,
                ),
                "str_u64",
            ),
            (
                store_u32(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    4,
                ),
                "str_u32",
            ),
            (
                store_u8(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    1,
                ),
                "str_u8",
            ),
            (
                load_double(
                    crate::target::shared::abi::Reg::test_named("d0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    8,
                ),
                "ldr_d",
            ),
            (
                store_double(
                    crate::target::shared::abi::Reg::test_named("d0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                    8,
                ),
                "str_d",
            ),
            (
                load_page_address(crate::target::shared::abi::Reg::test_named("x0"), "g"),
                "adrp",
            ),
            (
                add_page_offset(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("x0"),
                    "g",
                ),
                "add_pageoff",
            ),
            (
                float_move_x_from_d(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("d1"),
                ),
                "fmov_x_from_d",
            ),
            (
                float_move_d_from_x(
                    crate::target::shared::abi::Reg::test_named("d0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                ),
                "fmov_d_from_x",
            ),
            (
                float_move_d_from_d(
                    crate::target::shared::abi::Reg::test_named("d0"),
                    crate::target::shared::abi::Reg::test_named("d1"),
                ),
                "fmov_d_from_d",
            ),
            (
                float_add_d(
                    crate::target::shared::abi::Reg::test_named("d0"),
                    crate::target::shared::abi::Reg::test_named("d1"),
                    crate::target::shared::abi::Reg::test_named("d2"),
                ),
                "fadd_d",
            ),
            (
                float_subtract_d(
                    crate::target::shared::abi::Reg::test_named("d0"),
                    crate::target::shared::abi::Reg::test_named("d1"),
                    crate::target::shared::abi::Reg::test_named("d2"),
                ),
                "fsub_d",
            ),
            (
                float_multiply_d(
                    crate::target::shared::abi::Reg::test_named("d0"),
                    crate::target::shared::abi::Reg::test_named("d1"),
                    crate::target::shared::abi::Reg::test_named("d2"),
                ),
                "fmul_d",
            ),
            (
                float_divide_d(
                    crate::target::shared::abi::Reg::test_named("d0"),
                    crate::target::shared::abi::Reg::test_named("d1"),
                    crate::target::shared::abi::Reg::test_named("d2"),
                ),
                "fdiv_d",
            ),
            (
                float_negate_d(
                    crate::target::shared::abi::Reg::test_named("d0"),
                    crate::target::shared::abi::Reg::test_named("d1"),
                ),
                "fneg_d",
            ),
            (
                float_sqrt_d(
                    crate::target::shared::abi::Reg::test_named("d0"),
                    crate::target::shared::abi::Reg::test_named("d1"),
                ),
                "fsqrt_d",
            ),
            (
                float_abs_d(
                    crate::target::shared::abi::Reg::test_named("d0"),
                    crate::target::shared::abi::Reg::test_named("d1"),
                ),
                "fabs_d",
            ),
            (
                float_compare_d(
                    crate::target::shared::abi::Reg::test_named("d0"),
                    crate::target::shared::abi::Reg::test_named("d1"),
                ),
                "fcmp_d",
            ),
            (
                float_compare_zero_d(crate::target::shared::abi::Reg::test_named("d0")),
                "fcmp_zero_d",
            ),
            (
                signed_convert_to_float_d(
                    crate::target::shared::abi::Reg::test_named("d0"),
                    crate::target::shared::abi::Reg::test_named("x1"),
                ),
                "scvtf_d_from_x",
            ),
            (
                float_convert_to_signed_x(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("d1"),
                ),
                "fcvtzs_x_from_d",
            ),
            (
                float_floor_to_signed_x(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("d1"),
                ),
                "fcvtms_x_from_d",
            ),
            (
                float_ceil_to_signed_x(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("d1"),
                ),
                "fcvtps_x_from_d",
            ),
            (
                float_round_to_signed_x(
                    crate::target::shared::abi::Reg::test_named("x0"),
                    crate::target::shared::abi::Reg::test_named("d1"),
                ),
                "fcvtas_x_from_d",
            ),
            (
                float_multiply_add_d(
                    crate::target::shared::abi::Reg::test_named("d0"),
                    crate::target::shared::abi::Reg::test_named("d1"),
                    crate::target::shared::abi::Reg::test_named("d2"),
                    crate::target::shared::abi::Reg::test_named("d3"),
                ),
                "fmadd_d",
            ),
        ];
        for (inst, mnemonic) in cases {
            assert_eq!(inst.op.mnemonic(), mnemonic);
        }
    }

    #[test]
    fn vector_constructors() {
        // Loads/stores and the macro-generated three-same/two-misc/shift builders.
        assert_eq!(
            vector_load(
                crate::target::shared::abi::Reg::test_named("v0"),
                crate::target::shared::abi::Reg::test_named("x1"),
                16
            )
            .op
            .mnemonic(),
            "ldr_q"
        );
        assert_eq!(
            vector_store(
                crate::target::shared::abi::Reg::test_named("v0"),
                crate::target::shared::abi::Reg::test_named("x1"),
                16
            )
            .op
            .mnemonic(),
            "str_q"
        );
        assert_eq!(
            vector_fadd(
                crate::target::shared::abi::Reg::test_named("v0"),
                crate::target::shared::abi::Reg::test_named("v1"),
                crate::target::shared::abi::Reg::test_named("v2")
            )
            .op
            .mnemonic(),
            "fadd_v"
        );
        assert_eq!(
            vector_bit(
                crate::target::shared::abi::Reg::test_named("v0"),
                crate::target::shared::abi::Reg::test_named("v1"),
                crate::target::shared::abi::Reg::test_named("v2")
            )
            .op
            .mnemonic(),
            "bit_v"
        );
        assert_eq!(
            vector_fabs(
                crate::target::shared::abi::Reg::test_named("v0"),
                crate::target::shared::abi::Reg::test_named("v1")
            )
            .op
            .mnemonic(),
            "fabs_v"
        );
        assert_eq!(
            vector_fcmle_zero(
                crate::target::shared::abi::Reg::test_named("v0"),
                crate::target::shared::abi::Reg::test_named("v1")
            )
            .op
            .mnemonic(),
            "fcmle_zero_v"
        );
        assert_eq!(
            vector_shl(
                crate::target::shared::abi::Reg::test_named("v0"),
                crate::target::shared::abi::Reg::test_named("v1"),
                3
            )
            .op
            .mnemonic(),
            "shl_v"
        );
        assert_eq!(
            vector_sshr(
                crate::target::shared::abi::Reg::test_named("v0"),
                crate::target::shared::abi::Reg::test_named("v1"),
                3
            )
            .op
            .mnemonic(),
            "sshr_v"
        );
        assert_eq!(
            vector_ushr(
                crate::target::shared::abi::Reg::test_named("v0"),
                crate::target::shared::abi::Reg::test_named("v1"),
                3
            )
            .op
            .mnemonic(),
            "ushr_v"
        );
        let dup = vector_dup_from_x(
            crate::target::shared::abi::Reg::test_named("v0"),
            crate::target::shared::abi::Reg::test_named("x1"),
        );
        assert_eq!(dup.op.mnemonic(), "dup_v_from_x");
        assert_eq!(get(&dup, "src").as_deref(), Some("x1"));
        let ext = vector_extract_to_x(
            crate::target::shared::abi::Reg::test_named("x0"),
            crate::target::shared::abi::Reg::test_named("v1"),
            1,
        );
        assert_eq!(ext.op.mnemonic(), "umov_x_from_v");
        assert_eq!(get(&ext, "index").as_deref(), Some("1"));
    }
}
