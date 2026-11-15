//! plan-176-O: the x86-64 encoder's integer, move, memory, jump, shift and divide sequences.
//! `Encoder`, the REX/ModRM/SIB helpers and the `InstructionEncoder` impl live in
//! `encode/emitter/mod.rs`.

use super::*;
use crate::arch::carry_flag::CarryFlag;

/// Three-operand ALU (`dst = lhs OP rhs`): `mov dst,lhs` (if needed) then the
/// register-form ALU `dst OP= rhs`. `opcode` is the `MR` reg-form opcode.
pub(super) fn alu3(instruction: &CodeInstruction, opcode: u8) -> Result<Encoded, String> {
    let dst = gpr(instruction, "dst")?;
    let lhs = gpr(instruction, "lhs")?;
    let rhs = gpr(instruction, "rhs")?;
    if is_zero_token(lhs) {
        // `dst = 0 OP rhs`. AArch64 freely sources `xzr` — most importantly
        // `sub d, xzr, r` to negate — but x86 has no zero register, so the two-
        // operand form `mov dst,<zero>; OP dst,rhs` would compute `rhs OP rhs`
        // whenever `dst == rhs` (the in-place negate). Synthesize the result
        // directly, guarding that aliasing.
        let bytes = match opcode {
            0x29 => {
                // sub: dst = 0 - rhs = -rhs (neg is in-place, so seed dst=rhs).
                let mut b = if dst == rhs {
                    Vec::new()
                } else {
                    enc_mov(dst, rhs)
                };
                b.extend_from_slice(&enc_neg(dst));
                b
            }
            // add / or / xor with zero: dst = rhs.
            0x01 | 0x09 | 0x31 => {
                if dst == rhs {
                    Vec::new()
                } else {
                    enc_mov(dst, rhs)
                }
            }
            // and with zero: dst = 0.
            0x21 => alu_rr(0x31, dst, dst),
            other => {
                return Err(format!(
                    "x86-64 alu3 with a zero lhs and opcode {other:#x} is unsupported"
                ))
            }
        };
        return Ok(Encoded::plain(bytes));
    }
    if is_zero_token(rhs) {
        return Err("x86-64 alu3 with a zero-token rhs is not yet handled".to_string());
    }
    if dst == lhs {
        // dst already holds lhs: operate in place.
        return Ok(Encoded::plain(alu_rr(opcode, dst, rhs)));
    }
    if dst == rhs {
        // dst holds rhs; `mov dst,lhs` would clobber it (giving `lhs OP lhs`).
        let bytes = if instruction.op == crate::arch::ops::CodeOp::Subs {
            // plan-191-B: `subs` must leave the flags of `lhs - rhs` (its `b.vs`
            // reads OF, a reused compare CF/ZF/SF), which `neg; add` does not:
            // `neg MIN` already overflows, and the add's carry is not the
            // borrow. Swap so `dst` holds lhs and `lhs` holds rhs, subtract with
            // the exact flags, then restore `lhs = (lhs - rhs) + rhs` with a
            // flag-free `lea`.
            let mut b = alu_rr(0x87, dst, lhs); // xchg dst, lhs
            b.extend_from_slice(&alu_rr(0x29, dst, lhs)); // sub dst, lhs
            b.extend(
                super::memory_forms::lea_add(lhs, lhs, dst)
                    .ok_or("x86-64 subs: lhs and dst are both rsp")?,
            );
            b
        } else if opcode == 0x29 {
            // sub is not commutative: dst = lhs - rhs = -(rhs) + lhs.
            let mut b = enc_neg(dst);
            b.extend_from_slice(&alu_rr(0x01, dst, lhs));
            b
        } else {
            // add/and/or/xor commute: `rhs OP lhs == lhs OP rhs`.
            alu_rr(opcode, dst, lhs)
        };
        return Ok(Encoded::plain(bytes));
    }
    // plan-171-J §4.3: the neutral `add` writes no flags, so `lea` (which
    // writes none either) does it in one instruction; `adds` keeps the `add`.
    if instruction.op == crate::arch::ops::CodeOp::Add {
        if let Some(bytes) = super::memory_forms::lea_add(dst, lhs, rhs) {
            return Ok(Encoded::plain(bytes));
        }
    }
    let mut bytes = enc_mov(dst, lhs);
    bytes.extend_from_slice(&alu_rr(opcode, dst, rhs));
    Ok(Encoded::plain(bytes))
}

/// plan-171-C: `and_imm`/`orr_imm`/`eor_imm dst, src, #imm` — `mov dst, src`
/// (unless they are one register), then `and`/`or`/`xor r/m64, imm32`
/// (`81 /digit`), whose immediate the CPU sign-extends to 64 bits. A value that
/// is not a sign-extended `i32` is refused: the producer asks
/// `Backend::logical_immediate_encodable` first, and the encoder takes no
/// scratch register to materialize one (x86-64 has none free). The zero token
/// names no x86 register, so it is refused as the source too.
pub(super) fn logical_immediate(
    instruction: &CodeInstruction,
    digit: u8,
) -> Result<Encoded, String> {
    let mnemonic = instruction.op.mnemonic();
    let dst = gpr(instruction, "dst")?;
    let src = gpr(instruction, "src")?;
    if is_zero_token(dst) || is_zero_token(src) {
        return Err(format!(
            "x86-64 {mnemonic} names the zero token; x86-64 has no zero register"
        ));
    }
    let value = immediate(field(instruction, "imm")?)?;
    let imm = i32::try_from(value as i64).map_err(|_| {
        format!(
            "x86-64 {mnemonic} immediate {value:#x} is not a sign-extended imm32; its \
             producer must ask Backend::logical_immediate_encodable first"
        )
    })?;
    let mut bytes = if dst == src {
        Vec::new()
    } else {
        enc_mov(dst, src)
    };
    bytes.extend_from_slice(&enc_alu_imm32(digit, dst, imm));
    Ok(Encoded::plain(bytes))
}

/// `neg r/m64` — REX.W + 0xF7 /3, two's-complement negate in place. `/3` names
/// the NEG operation in the F7 group, so the ModRM reg field is the constant 3
/// (not a register) and only REX.B can extend the `rm` target.
fn enc_neg(target: u8) -> Vec<u8> {
    vec![
        rex(true, false, false, target >= 8),
        0xF7,
        modrm(0b11, 3, target),
    ]
}

/// `mov dst, src` — REX.W 0x89 /r (MR form: rm := reg).
pub(super) fn enc_mov(dst: u8, src: u8) -> Vec<u8> {
    vec![
        rex(true, src >= 8, false, dst >= 8),
        0x89,
        modrm(0b11, src, dst),
    ]
}

/// `dst = value`, in the shortest exact encoding (plan-171-K): `mov r32,
/// imm32` (`B8+rd id`, REX.B only for r8–r15; 5–6 bytes) for `0..=u32::MAX`,
/// because a 32-bit register write zero-extends; `mov r/m64, simm32` (REX.W
/// `C7 /0 id`, 7 bytes) for a value the CPU sign-extends from 32 bits; else
/// `movabs` (REX.W `B8+rd io`, 10 bytes). Never `xor r, r`: that writes EFLAGS,
/// and `mov_imm` is flag-preserving (`opt2::plans::mark::flag_preserving`).
pub(super) fn enc_mov_imm64(dst: u8, value: u64) -> Vec<u8> {
    if let Ok(low) = u32::try_from(value) {
        let mut bytes = Vec::with_capacity(6);
        if dst >= 8 {
            bytes.push(rex(false, false, false, true));
        }
        bytes.push(0xB8 + (dst & 7));
        bytes.extend_from_slice(&low.to_le_bytes());
        return bytes;
    }
    if let Ok(signed) = i32::try_from(value as i64) {
        let mut bytes = vec![rex(true, false, false, dst >= 8), 0xC7, modrm(0b11, 0, dst)];
        bytes.extend_from_slice(&signed.to_le_bytes());
        return bytes;
    }
    let mut bytes = vec![rex(true, false, false, dst >= 8), 0xB8 + (dst & 7)];
    bytes.extend_from_slice(&value.to_le_bytes());
    bytes
}

/// `imul dst, src` — two-operand signed multiply, REX.W 0x0F 0xAF /r (RM form:
/// reg := reg * rm), so `dst` is the reg field and `src` the rm field.
pub(super) fn enc_imul_rr(dst: u8, src: u8) -> Vec<u8> {
    vec![
        rex(true, dst >= 8, false, src >= 8),
        0x0F,
        0xAF,
        modrm(0b11, dst, src),
    ]
}

/// `OP r/m64, imm` group-1. `digit` selects the operation (0=ADD, 2=ADC,
/// 3=SBB, 4=AND, 1=OR, 6=XOR, 5=SUB, 7=CMP). plan-171-K: `83 /digit ib` (4
/// bytes) when the value fits a sign-extended `i8`, else `81 /digit id` (7
/// bytes). Both sign-extend their immediate to 64 bits and set the same flags,
/// so the result is the same; sizes are measured by encoding (`sizing`), so a
/// value-dependent size needs no relaxation (plan-171-B Phase 1: nothing
/// requires the fixed size).
pub(super) fn enc_alu_imm32(digit: u8, rm: u8, imm: i32) -> Vec<u8> {
    let prefix = rex(true, false, false, rm >= 8);
    if let Ok(short) = i8::try_from(imm) {
        return vec![prefix, 0x83, modrm(0b11, digit, rm), short as u8];
    }
    let mut bytes = vec![prefix, 0x81, modrm(0b11, digit, rm)];
    bytes.extend_from_slice(&imm.to_le_bytes());
    bytes
}

/// `test r, r` — REX.W 85 /r (plan-171-B): the flags of `cmp r, 0` (ZF, SF, PF
/// from `r`; CF = OF = 0) in 3 bytes. The encoding of every compare with zero.
pub(super) fn enc_test_self(r: u8) -> Vec<u8> {
    vec![rex(true, r >= 8, false, r >= 8), 0x85, modrm(0b11, r, r)]
}

/// `bt r/m64, 0` — REX.W 0F BA /4 ib. Sets CF = bit 0 of `rm` WITHOUT modifying
/// the register. For the {0,1} carry-in domain CF == rm, exactly like the old
/// `add rm,-1` trick but non-destructively (so a carry_in whose interval extends
/// past the op, or aliases lhs, is not corrupted).
fn enc_bt_imm0(rm: u8) -> Vec<u8> {
    vec![
        rex(true, false, false, rm >= 8),
        0x0F,
        0xBA,
        modrm(0b11, 4, rm),
        0x00,
    ]
}

#[derive(Clone, Copy)]
pub(super) enum MemWidth {
    U64,
    U32,
    U16,
    U8,
}

pub(super) fn mem_load(instruction: &CodeInstruction, width: MemWidth) -> Result<Encoded, String> {
    let dst = gpr(instruction, "dst")?;
    let base = gpr(instruction, "base")?;
    let disp = checked_disp32(immediate(field(instruction, "offset")?)?)?;
    let mut bytes = Vec::new();
    match width {
        MemWidth::U64 => {
            // mov r64, [base+disp32] : REX.W 0x8B /r
            bytes.push(rex(true, dst >= 8, false, base >= 8));
            bytes.push(0x8B);
            bytes.extend_from_slice(&mem_disp32(dst, base, disp));
        }
        MemWidth::U32 => {
            // mov r32, [base+disp32] : 0x8B /r (no REX.W → zero-extends to 64).
            if dst >= 8 || base >= 8 {
                bytes.push(rex(false, dst >= 8, false, base >= 8));
            }
            bytes.push(0x8B);
            bytes.extend_from_slice(&mem_disp32(dst, base, disp));
        }
        MemWidth::U16 => {
            // movzx r64, word [base+disp32] : REX.W 0x0F 0xB7 /r
            bytes.push(rex(true, dst >= 8, false, base >= 8));
            bytes.push(0x0F);
            bytes.push(0xB7);
            bytes.extend_from_slice(&mem_disp32(dst, base, disp));
        }
        MemWidth::U8 => {
            // movzx r64, byte [base+disp32] : REX.W 0x0F 0xB6 /r
            bytes.push(rex(true, dst >= 8, false, base >= 8));
            bytes.push(0x0F);
            bytes.push(0xB6);
            bytes.extend_from_slice(&mem_disp32(dst, base, disp));
        }
    }
    Ok(Encoded::plain(bytes))
}

pub(super) fn mem_store(instruction: &CodeInstruction, width: MemWidth) -> Result<Encoded, String> {
    let src = gpr(instruction, "src")?;
    let base = gpr(instruction, "base")?;
    let disp = checked_disp32(immediate(field(instruction, "offset")?)?)?;
    // A zero-token store source (`abi::ZERO`, spelled `xzr`) — what AArch64 writes
    // as `str xzr, [..]` to zero arena/record fields — stores an IMMEDIATE zero
    // (`mov r/m, 0`) rather than a pinned zero register. x86 has no zero register,
    // and the immediate form frees `r14` from being reserved to hold 0, so it can
    // join the allocatable pool (plan-34-C: the extra GPR the machine-floor scratch
    // needs to virtualize). `/0` is the ModRM.reg extension for the `C7`/`C6` group.
    if is_zero_token(src) {
        let mut bytes = Vec::new();
        match width {
            MemWidth::U64 => {
                bytes.push(rex(true, false, false, base >= 8));
                bytes.push(0xC7); // mov r/m64, imm32 (sign-extended)
                bytes.extend_from_slice(&mem_disp32(0, base, disp));
                bytes.extend_from_slice(&0i32.to_le_bytes());
            }
            MemWidth::U32 => {
                if base >= 8 {
                    bytes.push(rex(false, false, false, true));
                }
                bytes.push(0xC7); // mov r/m32, imm32
                bytes.extend_from_slice(&mem_disp32(0, base, disp));
                bytes.extend_from_slice(&0i32.to_le_bytes());
            }
            MemWidth::U16 => {
                // bug-294: `mov r/m16, imm16` -- 0x66 selects the 16-bit operand
                // size, and the immediate narrows to 16 bits with it.
                bytes.push(0x66);
                if base >= 8 {
                    bytes.push(rex(false, false, false, true));
                }
                bytes.push(0xC7);
                bytes.extend_from_slice(&mem_disp32(0, base, disp));
                bytes.extend_from_slice(&0i16.to_le_bytes());
            }
            MemWidth::U8 => {
                if base >= 8 {
                    bytes.push(rex(false, false, false, true));
                }
                bytes.push(0xC6); // mov r/m8, imm8
                bytes.extend_from_slice(&mem_disp32(0, base, disp));
                bytes.push(0);
            }
        }
        return Ok(Encoded::plain(bytes));
    }
    let mut bytes = Vec::new();
    match width {
        MemWidth::U64 => {
            // mov [base+disp32], r64 : REX.W 0x89 /r
            bytes.push(rex(true, src >= 8, false, base >= 8));
            bytes.push(0x89);
            bytes.extend_from_slice(&mem_disp32(src, base, disp));
        }
        MemWidth::U32 => {
            // mov [base+disp32], r32 : 0x89 /r
            if src >= 8 || base >= 8 {
                bytes.push(rex(false, src >= 8, false, base >= 8));
            }
            bytes.push(0x89);
            bytes.extend_from_slice(&mem_disp32(src, base, disp));
        }
        MemWidth::U16 => {
            // bug-294: `mov r/m16, r16` -- 0x66 operand-size prefix + the same
            // 0x89 /r form the 32-bit store uses. plan-50-D wired the dispatch
            // here but left both U16 arms erroring, on the mistaken premise that
            // no mnemonic reached them; `ops.rs` maps `CodeOp::StrU16` to
            // `"str_u16"`, so it always did. The prefix precedes any REX.
            bytes.push(0x66);
            if src >= 8 || base >= 8 {
                bytes.push(rex(false, src >= 8, false, base >= 8));
            }
            bytes.push(0x89);
            bytes.extend_from_slice(&mem_disp32(src, base, disp));
        }
        MemWidth::U8 => {
            // mov [base+disp32], r8 : 0x88 /r. A REX prefix (even empty 0x40) is
            // required to address spl/sil/dil/bpl as byte registers; emit REX
            // whenever src is one of rsp/rbp/rsi/rdi or an extended register.
            let need_rex = src >= 8 || base >= 8 || (4..=7).contains(&src);
            if need_rex {
                bytes.push(rex(false, src >= 8, false, base >= 8));
            }
            bytes.push(0x88);
            bytes.extend_from_slice(&mem_disp32(src, base, disp));
        }
    }
    Ok(Encoded::plain(bytes))
}

#[derive(Clone, Copy)]
pub(super) enum JccKind {
    Jmp,
    Je,
    Jne,
    Jge,
    Jl,
    Jg,
    Jle,
    Ja,
    Jb,
    Jo,
    Jno,
    Js,
    Jns,
    Jbe,
    Jae,
    Jp,
    Jnp,
}

/// A label branch: `jmp`/`jcc` in the form its `form` field names
/// (plan-171-K). Short, `EB cb` / `7x cb` (2 bytes, rel8); otherwise — the
/// field absent or `long` — `E9 cd` / `0F 8x cd` (rel32). Only
/// `relax_x86_branches` sets `short`, after proving the target in reach.
pub(super) fn jmp_label(instruction: &CodeInstruction, kind: JccKind) -> Result<Encoded, String> {
    let target = field(instruction, "target")?.into_owned();
    let short = instruction
        .get(crate::arch::encode_plan::FORM_FIELD)
        .is_some_and(|form| form == crate::arch::encode_plan::FORM_SHORT);
    let (bytes, disp_field_offset) = if short {
        let near_bytes = near_branch(kind).0;
        // jmp rel8 : EB cb; jcc rel8 : 7x cb (the rel32 `0F 8x` opcode less 0x10).
        let opcode = match near_bytes[0] {
            0xE9 => 0xEB,
            _ => near_bytes[1] - 0x10,
        };
        (vec![opcode, 0], 1)
    } else {
        near_branch(kind)
    };
    Ok(Encoded {
        bytes,
        side_effect: SideEffect::LabelBranch {
            disp_field_offset,
            target,
            short,
        },
    })
}

/// The rel32 form of a label branch, with the displacement field's offset.
fn near_branch(kind: JccKind) -> (Vec<u8>, usize) {
    match kind {
        // jmp rel32 : E9 cd  (5 bytes, disp at 1)
        JccKind::Jmp => (vec![0xE9, 0, 0, 0, 0], 1),
        // jcc rel32 : 0F 8x cd  (6 bytes, disp at 2)
        other => {
            let cc = match other {
                JccKind::Je => 0x84,
                JccKind::Jne => 0x85,
                JccKind::Jge => 0x8D,
                JccKind::Jl => 0x8C,
                JccKind::Jg => 0x8F,
                JccKind::Jle => 0x8E,
                JccKind::Ja => 0x87,
                JccKind::Jb => 0x82,
                JccKind::Jo => 0x80,
                JccKind::Jno => 0x81,
                JccKind::Js => 0x88,
                JccKind::Jns => 0x89,
                JccKind::Jbe => 0x86,
                JccKind::Jae => 0x83,
                JccKind::Jp => 0x8A,
                JccKind::Jnp => 0x8B,
                JccKind::Jmp => unreachable!(),
            };
            (vec![0x0F, cc, 0, 0, 0, 0], 2)
        }
    }
}

/// plan-171-F: `br_table src, dst, dst2, case…` — a fixed 20-byte dispatch,
/// then one 5-byte `jmp rel32 case` per entry:
///
/// ```text
/// lea dst2, [src + src*4 + 0]   ; 5 bytes (index × entry size)
/// lea dst,  [rip + 8]           ; 7 bytes (the table, 8 bytes past its end)
/// lea dst,  [dst + dst2 + 0]    ; 5 bytes
/// jmp dst                       ; 3 bytes (REX always present)
/// T: jmp rel32 case0; …
/// ```
///
/// `lea` writes no flags, so the op is flag-free like its AArch64 and riscv64
/// forms. `src` is read before either scratch is written, so either may alias
/// it; the two scratches must differ. The `disp8 0` forms keep every size fixed
/// (an `rbp`/`r13` base would otherwise need one, others not).
pub(super) fn br_table(instruction: &CodeInstruction) -> Result<Encoded, String> {
    let src = gpr(instruction, "src")?;
    let dst = gpr(instruction, "dst")?;
    let dst2 = gpr(instruction, "dst2")?;
    for (role, r) in [("src", src), ("dst", dst), ("dst2", dst2)] {
        if r == 4 || is_zero_token(r) {
            return Err(format!(
                "x86 br_table {role} must be a general-purpose register other than rsp"
            ));
        }
    }
    if dst == dst2 {
        return Err("x86 br_table needs two distinct scratch registers".to_string());
    }
    let mut bytes = vec![
        rex(true, dst2 >= 8, src >= 8, src >= 8),
        0x8D,
        modrm(0b01, dst2, 0b100),
        sib(2, src, src),
        0,
    ];
    bytes.extend([
        rex(true, dst >= 8, false, false),
        0x8D,
        modrm(0b00, dst, 0b101),
    ]);
    bytes.extend(8i32.to_le_bytes());
    bytes.extend([
        rex(true, dst >= 8, dst2 >= 8, dst >= 8),
        0x8D,
        modrm(0b01, dst, 0b100),
        sib(0, dst2, dst),
        0,
    ]);
    bytes.extend([
        rex(false, false, false, dst >= 8),
        0xFF,
        modrm(0b11, 4, dst),
    ]);
    debug_assert_eq!(bytes.len(), 20);
    let mut branches = Vec::new();
    for (_, value) in instruction.fields.iter().filter(|(key, _)| *key == "case") {
        branches.push((bytes.len() + 1, value.render()));
        bytes.extend([0xE9, 0, 0, 0, 0]);
    }
    if branches.is_empty() {
        return Err("x86 br_table has no case".to_string());
    }
    Ok(Encoded {
        bytes,
        side_effect: SideEffect::LabelBranches(branches),
    })
}

/// plan-171-B: `tbz`/`tbnz register, #bit, label` — branch when bit `bit` of
/// `register` is clear / set. Bits 0–30 test with `test r/m64, imm32` (REX.W F7
/// /0 id; the immediate `1 << bit` sign-extends to itself) and `je`/`jne`; bits
/// 31–63 copy the bit into CF with `bt r/m64, imm8` (REX.W 0F BA /4 ib) and
/// branch with `jae`/`jb` (CF clear / set). Both write EFLAGS, which the forming
/// row (`optimizer::opt2::cbranch`) proves dead first.
pub(super) fn bit_test_branch(instruction: &CodeInstruction) -> Result<Encoded, String> {
    let r = gpr(instruction, "register")?;
    if is_zero_token(r) || r == 4 {
        return Err(format!(
            "x86-64 {} needs a general-purpose register",
            instruction.op.mnemonic()
        ));
    }
    let bit = immediate(field(instruction, "bit")?)?;
    if bit > 63 {
        return Err(format!(
            "x86-64 {} bit {bit} is outside 0..=63",
            instruction.op.mnemonic()
        ));
    }
    let set = instruction.op == crate::arch::ops::CodeOp::Tbnz;
    let (mut bytes, kind) = if bit <= 30 {
        let mut test = vec![rex(true, false, false, r >= 8), 0xF7, modrm(0b11, 0, r)];
        test.extend_from_slice(&(1u32 << bit).to_le_bytes());
        (test, if set { JccKind::Jne } else { JccKind::Je })
    } else {
        let bt = vec![
            rex(true, false, false, r >= 8),
            0x0F,
            0xBA,
            modrm(0b11, 4, r),
            bit as u8,
        ];
        (bt, if set { JccKind::Jb } else { JccKind::Jae })
    };
    let jump = jmp_label(instruction, kind)?;
    let SideEffect::LabelBranch {
        disp_field_offset,
        target,
        short,
    } = jump.side_effect
    else {
        unreachable!("jmp_label always records a label branch")
    };
    let disp_field_offset = bytes.len() + disp_field_offset;
    bytes.extend(jump.bytes);
    Ok(Encoded {
        bytes,
        side_effect: SideEffect::LabelBranch {
            disp_field_offset,
            target,
            short,
        },
    })
}

/// Variable shift/rotate by CL: `mov rcx, amount ; mov dst, value ; shift dst,cl`.
/// `digit` is the group-2 /digit (1=ROR, 4=SHL, 5=SHR, 7=SAR). Field convention
/// (abi.rs): `dst`, `lhs` = value, `rhs` = amount.
///
/// rcx is not in the allocatable pool, but ABI-staging and the residual scratch
/// mapping (map_scratch_register uses rcx) can leave a live caller value there
/// across this expansion; the shift-count staging (`mov rcx, amount`) would
/// destroy it. Preserve rcx with push/pop (except when dst==rcx — then rcx is the
/// result carrier). When `value` itself was mapped onto rcx, `mov rcx,amount`
/// overwrites it, so read the preserved copy back from the stack.
pub(super) fn var_shift(instruction: &CodeInstruction, digit: u8) -> Result<Encoded, String> {
    let dst = gpr(instruction, "dst")?;
    let value = gpr(instruction, "lhs")?;
    let amount = gpr(instruction, "rhs")?;
    // rcx is the architectural shift count, so when `dst` is coloured onto rcx it
    // cannot also carry the result directly. plan-85: Win64's aligned MFB result
    // bank starts at rcx (`%retMFB0`=rcx), so a variable-shifted result legitimately
    // lands here — do the shift in a scratch register distinct from rcx/value/amount
    // (preserved via push/pop so a live foreign value survives), then move the result
    // into rcx. (bug-284 C6 previously rejected this; the fixpoint's context-sensitive
    // colouring avoided it, but the direct-realization path (plan-85) can produce it.)
    let spill = Spill::of(instruction)?;
    if dst == 1 {
        let scratch = free_shift_scratch(value, amount);
        let mut bytes = Vec::new();
        spill.save(&mut bytes, scratch, 0);
        // mov scratch, value  (reads `value` before `mov rcx,amount` clobbers
        // rcx, which matters when value aliased rcx).
        bytes.extend_from_slice(&enc_mov(scratch, value));
        bytes.extend_from_slice(&enc_mov(1, amount)); // mov rcx, amount
        bytes.push(rex(true, false, false, false)); // D3 /digit : shift scratch, CL.
        bytes.push(0xD3);
        bytes.push(modrm(0b11, digit, scratch));
        bytes.extend_from_slice(&enc_mov(1, scratch)); // mov rcx, scratch (the result)
        spill.restore(&mut bytes, scratch, 0);
        return Ok(Encoded::plain(bytes));
    }
    // `dst` is not rcx here (that case returned above), so rcx is always saved.
    let mut bytes = Vec::new();
    spill.save(&mut bytes, 1, 0); // rcx (preserve foreign/residual value)
    bytes.extend_from_slice(&enc_mov(1, amount)); // mov rcx, amount
    if dst != value {
        if value == 1 {
            // `value` aliased rcx and was just overwritten by the count; reload
            // the preserved copy (from [rsp] in the push form). mov dst, [..] :
            // REX.W 8B /r.
            bytes.extend(spill.reload(dst, 0, 0, true));
        } else {
            bytes.extend_from_slice(&enc_mov(dst, value)); // mov dst, value
        }
    }
    // D3 /digit : shift r/m64, CL
    bytes.push(rex(true, false, false, dst >= 8));
    bytes.push(0xD3);
    bytes.push(modrm(0b11, digit, dst));
    spill.restore(&mut bytes, 1, 0); // rcx
    Ok(Encoded::plain(bytes))
}

/// The register a shift into rcx runs in: the first of rax, rdx and rbx that is
/// neither the value nor the count (rcx itself is the count register). At most two
/// of those three are excluded, so one is always free -- and it is never an
/// extended register, so its push/pop and its moves need no REX prefix of their own.
fn free_shift_scratch(value: u8, amount: u8) -> u8 {
    (0u8..4)
        .find(|&r| r != 1 && r != value && r != amount)
        .expect("rax, rdx and rbx are three candidates and value and amount remove at most two")
}

/// 32-bit variable shift/rotate by CL: `mov ecx,amount ; mov edst,evalue ;
/// shift edst,cl`. The 32-bit ops zero-extend into the full 64-bit register, so
/// the result matches AArch64's `rorv_w` (upper 32 bits cleared).
///
/// Same rcx-preservation as `var_shift` (see there): rcx may hold a live foreign
/// value across this expansion, and `value` may alias rcx and be overwritten by
/// the shift-count staging.
pub(super) fn var_shift_w(instruction: &CodeInstruction, digit: u8) -> Result<Encoded, String> {
    let dst = gpr(instruction, "dst")?;
    let value = gpr(instruction, "lhs")?;
    let amount = gpr(instruction, "rhs")?;
    // mov r32, r32 : 89 /r (rm = dst, reg = src), REX only for r8–r15.
    let mov32 = |d: u8, s: u8| -> Vec<u8> {
        let mut b = Vec::new();
        if d >= 8 || s >= 8 {
            b.push(rex(false, s >= 8, false, d >= 8));
        }
        b.push(0x89);
        b.push(modrm(0b11, s, d));
        b
    };
    // plan-85: a variable-shifted result may land on rcx (Win64's aligned MFB result
    // bank starts at rcx). Shift in a scratch distinct from rcx/value/amount and move
    // the result into rcx — same expansion as the 64-bit `var_shift` (see there).
    let spill = Spill::of(instruction)?;
    if dst == 1 {
        let scratch = free_shift_scratch(value, amount);
        let mut bytes = Vec::new();
        spill.save(&mut bytes, scratch, 0);
        bytes.extend_from_slice(&mov32(scratch, value)); // mov escratch, evalue
        bytes.extend_from_slice(&mov32(1, amount)); // mov ecx, amount
        bytes.push(0xD3); // shift r/m32, CL
        bytes.push(modrm(0b11, digit, scratch));
        bytes.extend_from_slice(&mov32(1, scratch)); // mov ecx, escratch (result)
        spill.restore(&mut bytes, scratch, 0);
        return Ok(Encoded::plain(bytes));
    }
    // `dst` is not rcx here (that case returned above), so rcx is always saved.
    let mut bytes = Vec::new();
    spill.save(&mut bytes, 1, 0); // rcx (preserve foreign/residual value)
    bytes.extend_from_slice(&mov32(1, amount)); // mov ecx, amount
    if dst != value {
        if value == 1 {
            // `value` aliased rcx, now overwritten by the count; reload the
            // preserved copy. mov r32, [..] : 8B /r (zero-extends to 64 bits),
            // REX.R for r8–r15 (`dst` is the ModRM reg field; a REX.B here would
            // turn the `[rsp]` base into `[r12]`).
            bytes.extend(spill.reload(dst, 0, 0, false));
        } else {
            bytes.extend_from_slice(&mov32(dst, value)); // mov edst, evalue
        }
    }
    // D3 /digit : shift r/m32, CL — no REX.W; REX.B only for r8–r15.
    if dst >= 8 {
        bytes.push(rex(false, false, false, true));
    }
    bytes.push(0xD3);
    bytes.push(modrm(0b11, digit, dst));
    spill.restore(&mut bytes, 1, 0); // rcx
    Ok(Encoded::plain(bytes))
}

/// Immediate shift: `mov dst,src (if needed) ; shift dst, imm8`. Field convention
/// (abi.rs): `dst`, `src`, `shift`.
pub(super) fn shift_imm(instruction: &CodeInstruction, digit: u8) -> Result<Encoded, String> {
    let dst = gpr(instruction, "dst")?;
    let src = gpr(instruction, "src")?;
    let amount = shift(field(instruction, "shift")?)?;
    let mut bytes = if dst == src {
        Vec::new()
    } else {
        enc_mov(dst, src)
    };
    // C1 /digit ib : shift r/m64, imm8
    bytes.push(rex(true, false, false, dst >= 8));
    bytes.push(0xC1);
    bytes.push(modrm(0b11, digit, dst));
    bytes.push(amount);
    Ok(Encoded::plain(bytes))
}

/// `udiv`/`sdiv`: `mov rax,lhs ; (xor rdx,rdx | cqo) ; div/idiv rhs ; mov dst,rax`.
/// rax/rdx are non-allocatable, so clobbering them is safe.
pub(super) fn div_seq(instruction: &CodeInstruction, signed: bool) -> Result<Encoded, String> {
    let dst = gpr(instruction, "dst")?;
    let lhs = gpr(instruction, "lhs")?;
    let rhs = gpr(instruction, "rhs")?;
    let ext = if signed { 7 } else { 6 }; // idiv : F7 /7 ; div : F7 /6
                                          // The instruction reserves rax (quotient / low dividend) and rdx (remainder /
                                          // high dividend), so a divisor mapped onto either would be destroyed by the
                                          // `mov rax,lhs` / `xor rdx,rdx` (or `cqo`) setup before `div` reads it. When
                                          // that aliasing happens (`map_scratch_register` freely uses rax/rcx/rdx),
                                          // stage the divisor in an 8-byte stack slot and divide from memory instead.
    let rhs_aliases = rhs == 0 || rhs == 2; // rax / rdx
                                            // `div` overwrites rax with the quotient. When the dividend register IS rax
                                            // (x0 — the raw draw in math::rand's `raw mod range`) and the quotient is asked
                                            // for elsewhere, the caller's rax value would be destroyed even though it is
                                            // still live (the following `msub` reads x0 as the minuend). Save rax across
                                            // the div and restore it so x0 survives. (For a non-rax dividend, `mov rax,lhs`
                                            // leaves the source register intact, so no preservation is needed.)
    let preserve_dividend = lhs == 0 && dst != 0;
    // plan-169-C: on Win64 the saved dividend and the staged divisor live in the
    // frame slot (qwords 0 and 1) instead of below a moved `rsp`.
    let spill = Spill::of(instruction)?;
    let (dividend_slot, divisor_slot) = (spill.slot_disp(0), spill.slot_disp(1));
    let mut bytes = Vec::new();
    if let (true, Some(disp)) = (preserve_dividend, dividend_slot) {
        bytes.extend(store_rsp(0, disp));
    } else if preserve_dividend {
        bytes.extend_from_slice(&enc_alu_imm32(5, 4, 8)); // sub rsp, 8
        bytes.push(rex(true, false, false, false)); // mov [rsp], rax
        bytes.push(0x89);
        bytes.push(modrm(0b00, 0, 4));
        bytes.push(0x24);
    }
    if let (true, Some(disp)) = (rhs_aliases, divisor_slot) {
        bytes.extend(store_rsp(rhs, disp));
    } else if rhs_aliases {
        // sub rsp,8 ; mov [rsp],rhs   — save the divisor before rax/rdx are set.
        bytes.extend_from_slice(&enc_alu_imm32(5, 4, 8)); // sub rsp, 8
                                                          // mov [rsp], rhs : REX.W 89 /r, modrm mod=00 rm=100 (SIB base=rsp).
        bytes.push(rex(true, rhs >= 8, false, false));
        bytes.push(0x89);
        bytes.push(modrm(0b00, rhs, 4));
        bytes.push(0x24); // SIB: base=rsp(100), index=none(100)
    }
    bytes.extend_from_slice(&enc_mov(0, lhs)); // mov rax, lhs
    if signed {
        bytes.push(rex(true, false, false, false));
        bytes.push(0x99); // cqo : sign-extend rax into rdx:rax
    } else {
        bytes.extend_from_slice(&alu_rr(0x31, 2, 2)); // xor rdx, rdx
    }
    if let (true, Some(disp)) = (rhs_aliases, divisor_slot) {
        // div/idiv qword [rsp+slot]
        bytes.push(rex(true, false, false, false));
        bytes.push(0xF7);
        bytes.extend(mem_rsp(ext, disp));
    } else if rhs_aliases {
        // div/idiv qword [rsp] : F7 /ext with a [rsp] memory operand (SIB, base=rsp)
        bytes.push(rex(true, false, false, false));
        bytes.push(0xF7);
        bytes.push(modrm(0b00, ext, 4)); // mod=00, rm=100 → SIB follows
        bytes.push(0x24); // SIB: base=rsp(100), index=none(100)
    } else {
        // div/idiv r/m64 : F7 /ext
        bytes.push(rex(true, false, false, rhs >= 8));
        bytes.push(0xF7);
        bytes.push(modrm(0b11, ext, rhs));
    }
    bytes.extend_from_slice(&enc_mov(dst, 0)); // mov dst, rax (quotient)
    if rhs_aliases && divisor_slot.is_none() {
        bytes.extend_from_slice(&enc_alu_imm32(0, 4, 8)); // add rsp, 8 (pop divisor)
    }
    if let (true, Some(disp)) = (preserve_dividend, dividend_slot) {
        bytes.extend(load_rsp(0, disp, true)); // mov rax, [rsp+slot]
    } else if preserve_dividend {
        bytes.push(rex(true, false, false, false)); // mov rax, [rsp]
        bytes.push(0x8B);
        bytes.push(modrm(0b00, 0, 4));
        bytes.push(0x24);
        bytes.extend_from_slice(&enc_alu_imm32(0, 4, 8)); // add rsp, 8
    }
    Ok(Encoded::plain(bytes))
}

/// `setcc cl-style → carry_out (0/1)`: `setc r/m8 ; movzx carry_out, r/m8`.
/// We materialize into the destination's byte register: `xor carry_out,carry_out`
/// would clear flags, so instead use `setcc` then `movzx`. `setcc` writes only
/// the low byte; `movzx r64, r/m8` zero-extends.
fn enc_setcc_to(reg_out: u8, cc: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    // setcc r/m8 : 0F 9x /0 ; needs REX to address spl/sil/dil/bpl/r8b..
    let need_rex = reg_out >= 8 || (4..=7).contains(&reg_out);
    if need_rex {
        bytes.push(rex(false, false, false, reg_out >= 8));
    }
    bytes.push(0x0F);
    bytes.push(cc);
    bytes.push(modrm(0b11, 0, reg_out));
    // movzx r64, r/m8 : REX.W 0F B6 /r (reg := zero-extend rm8)
    bytes.push(rex(true, reg_out >= 8, false, reg_out >= 8));
    bytes.push(0x0F);
    bytes.push(0xB6);
    bytes.push(modrm(0b11, reg_out, reg_out));
    bytes
}

/// The low nibble of the `setcc` (`0F 9x`) and `cmovcc` (`0F 4x`) opcodes for a
/// [`crate::arch::ops::CondCode`] read after `cmp lhs, rhs` — the same mapping
/// the `b.<cond>` → `jcc` arms use (`lt` → `l`, `lo` → `b`, `hs` → `ae`, …).
fn x86_condition_nibble(cc: crate::arch::ops::CondCode) -> u8 {
    use crate::arch::ops::CondCode;
    match cc {
        CondCode::Lo => 0x2,
        CondCode::Hs => 0x3,
        CondCode::Eq => 0x4,
        CondCode::Ne => 0x5,
        CondCode::Ls => 0x6,
        CondCode::Hi => 0x7,
        CondCode::Lt => 0xC,
        CondCode::Ge => 0xD,
        CondCode::Le => 0xE,
        CondCode::Gt => 0xF,
    }
}

/// `cmovcc dst, src` — REX.W 0F 4x /r (RM form: reg := rm when cc holds).
fn enc_cmov(nibble: u8, dst: u8, src: u8) -> Vec<u8> {
    vec![
        rex(true, dst >= 8, false, src >= 8),
        0x0F,
        0x40 | nibble,
        modrm(0b11, dst, src),
    ]
}

/// plan-171-D: `cset dst, cc` → `setcc dst8; movzx dst, dst8`, and
/// `csel dst, lhs, rhs, cc` (`lhs` when `cc` holds, else `rhs`) → `cmovcc`. None
/// of `setcc`, `movzx`, `mov` or `cmovcc` writes EFLAGS, so every form reads the
/// flags of the compare before it. The select's aliasing cases are decided here,
/// on the allocated registers: `dst == rhs` is `cmovcc dst, lhs`; `dst == lhs`
/// is `cmov!cc dst, rhs`; otherwise `mov dst, rhs; cmovcc dst, lhs`. x86 has no
/// zero register and zeroing one would write the flags, so the zero token is
/// refused in every field (a producer bug: put the zero in a register).
pub(super) fn enc_conditional_set_select(instruction: &CodeInstruction) -> Result<Encoded, String> {
    let mnemonic = instruction.op.mnemonic();
    let text = field(instruction, "cc")?;
    let cc = crate::arch::ops::CondCode::parse(&text)
        .ok_or_else(|| format!("x86-64 {mnemonic}: unknown condition '{text}'"))?;
    let dst = gpr(instruction, "dst")?;
    let mut registers = vec![dst];
    if instruction.op == crate::arch::ops::CodeOp::Csel {
        registers.push(gpr(instruction, "lhs")?);
        registers.push(gpr(instruction, "rhs")?);
    }
    if registers.iter().any(|register| is_zero_token(*register)) {
        return Err(format!(
            "x86-64 {mnemonic} with a zero-token operand is not encodable without writing \
             the flags"
        ));
    }
    if instruction.op == crate::arch::ops::CodeOp::Cset {
        return Ok(Encoded::plain(enc_setcc_to(
            dst,
            0x90 | x86_condition_nibble(cc),
        )));
    }
    let (if_true, if_false) = (registers[1], registers[2]);
    let bytes = if if_true == if_false {
        if dst == if_true {
            Vec::new()
        } else {
            enc_mov(dst, if_true)
        }
    } else if dst == if_false {
        enc_cmov(x86_condition_nibble(cc), dst, if_true)
    } else if dst == if_true {
        enc_cmov(x86_condition_nibble(cc.invert()), dst, if_false)
    } else {
        let mut bytes = enc_mov(dst, if_false);
        bytes.extend_from_slice(&enc_cmov(x86_condition_nibble(cc), dst, if_true));
        bytes
    };
    Ok(Encoded::plain(bytes))
}

/// `add_carry`: `dst = lhs + rhs + carry_in`, `carry_out` = CF as 0/1.
///
/// No carry-in (carry_in is the zero token): `mov dst,lhs ; add dst,rhs`.
/// Carry-in register: set CF from carry_in (0/1) with `bt carry_in, 0` (CF = bit0
/// of carry_in, which for the {0,1} domain equals carry_in), then
/// `mov dst,lhs ; adc dst,rhs`. Finally `setc carry_out`.
///
/// `bt` is used instead of the old `add carry_in,-1`: both set CF = carry_in, but
/// `bt` does NOT modify carry_in, so if the allocator's pure-USE model of carry_in
/// is violated (its interval extends past the op, or it aliases lhs) the register
/// is not corrupted.
///
/// To keep dst/lhs/rhs distinct, we move lhs into dst first; rhs is read after.
/// If carry_in aliases dst/lhs/rhs the CF read must happen before dst is
/// overwritten — we read carry_in into CF first.
///
/// plan-190-C: a [`CarryFlag`] marker that reads the flag takes the `adc` path
/// with no `bt` (CF is the previous step's carry; `mov` writes no flag); one
/// that leaves the carry in the flag needs CF = the carry-out after the op, so
/// a zero `rhs` with no carry-in still emits `add dst, 0`. `setc`/`movzx` only
/// for a register `carry_out`, which the marker's check keeps apart from
/// leaving it in the flag.
pub(super) fn enc_add_carry(instruction: &CodeInstruction) -> Result<Encoded, String> {
    let marker = CarryFlag::of(instruction)?;
    let from_flag = marker.is_some_and(CarryFlag::reads_flag);
    let dst = gpr(instruction, "dst")?;
    let carry_out = gpr(instruction, "carry_out")?;
    let lhs = gpr(instruction, "lhs")?;
    let rhs = gpr(instruction, "rhs")?;
    let carry_in = gpr(instruction, "carry_in")?;
    // bug-397: a zero-token `lhs` is symmetric to `rhs` here because add commutes.
    // Normalize the single zero into `rhs` so the guarded zero path below handles
    // it, rather than letting `enc_mov(dst, lhs)` encode sentinel 16 as r8. Both
    // operands zero → the result is `carry_in` alone; unproduced, so reject loudly.
    let (lhs, rhs) = if is_zero_token(lhs) {
        if is_zero_token(rhs) {
            return Err(
                "x86-64 add_carry with both operands the zero token is not handled".to_string(),
            );
        }
        (rhs, lhs)
    } else {
        (lhs, rhs)
    };
    // A zero-token (`abi::ZERO` → "xzr") rhs must contribute exactly 0. `reg`
    // maps it to sentinel 16, which `alu_rr` would encode as `r8` (REX.R + reg 0),
    // folding the caller's leftover `r8` into the sum — this corrupted the PCG64
    // high state word on x86 (bug-154). Route zero-token rhs through the immediate
    // form (add nothing / `adc dst,0`) instead.
    let rhs_zero = is_zero_token(rhs);
    let carry_wanted = !is_zero_token(carry_out) || marker.is_some_and(CarryFlag::writes_flag);
    let mut bytes = Vec::new();
    if !from_flag && is_zero_token(carry_in) {
        // dst = lhs + rhs + 0
        if rhs_zero {
            // dst = lhs: a plain move (nothing to add).
            if dst != lhs {
                bytes.extend_from_slice(&enc_mov(dst, lhs));
            }
            // plan-190-C: the carry of `lhs + 0` is 0, but `mov` writes no flag —
            // without `add dst, 0` (CF = 0) the `setc` below would read the CF
            // the previous instruction left.
            if carry_wanted {
                bytes.extend_from_slice(&enc_alu_imm32(0, dst, 0)); // add dst, 0
            }
        } else if dst == rhs {
            // dst already holds rhs; add lhs in place (add commutes) so the
            // `mov dst,lhs` cannot clobber rhs before it is read (mirrors alu3).
            bytes.extend_from_slice(&alu_rr(0x01, dst, lhs));
        } else {
            if dst != lhs {
                bytes.extend_from_slice(&enc_mov(dst, lhs));
            }
            bytes.extend_from_slice(&alu_rr(0x01, dst, rhs)); // add dst, rhs
        }
    } else {
        if !from_flag {
            // Set CF = carry_in (domain {0,1}) without modifying carry_in: bt carry_in, 0.
            bytes.extend_from_slice(&enc_bt_imm0(carry_in)); // CF = bit0(carry_in)
        }
        if rhs_zero {
            // dst = lhs + 0 + CF : mov dst,lhs ; adc dst,0 (imm form: 0x81 /2).
            if dst != lhs {
                bytes.extend_from_slice(&enc_mov(dst, lhs));
            }
            bytes.extend_from_slice(&enc_alu_imm32(2, dst, 0)); // adc dst, 0
        } else if dst == rhs {
            // dst holds rhs; adc lhs in place (adc commutes over lhs/rhs).
            bytes.extend_from_slice(&alu_rr(0x11, dst, lhs));
        } else {
            if dst != lhs {
                bytes.extend_from_slice(&enc_mov(dst, lhs));
            }
            // adc dst, rhs : 0x11 /r (MR form)
            bytes.extend_from_slice(&alu_rr(0x11, dst, rhs));
        }
    }
    // A carry_out of the zero token ("discard the carry", the last-limb
    // convention) must emit no setcc at all: `enc_setcc_to(16, ...)` computes
    // `16 & 7 == 0` with REX.B and would store the carry into r8 (a SysV arg
    // register outside the allocatable pool) instead of discarding it (bug-123).
    if !is_zero_token(carry_out) {
        // setc carry_out ; movzx carry_out, carry_out  (0x92 = SETB/SETC)
        bytes.extend_from_slice(&enc_setcc_to(carry_out, 0x92));
    }
    Ok(Encoded::plain(bytes))
}

/// `sub_borrow`: `dst = lhs - rhs - borrow_in`, `borrow_out` = CF (borrow) as 0/1.
/// Field convention (abi.rs): `dst`, `borrow_out`, `lhs`, `rhs`, `borrow_in`.
///
/// No borrow-in (zero token): `mov dst,lhs ; sub dst,rhs`. Borrow-in register:
/// set CF = borrow_in via `bt borrow_in,0` (non-destructive; CF = bit0 = borrow_in
/// for the {0,1} domain), then `mov dst,lhs ; sbb dst,rhs`. On x86 a subtract sets
/// CF iff there was a borrow, so `setc borrow_out`.
///
/// plan-190-C: a [`CarryFlag`] marker that reads the flag takes the `sbb` path
/// with no `bt`; one that leaves the borrow in the flag needs CF = the borrow,
/// so `dst == rhs` with no borrow-in takes the `cmp; not; lea` form, never
/// `neg; add`.
pub(super) fn enc_sub_borrow(instruction: &CodeInstruction) -> Result<Encoded, String> {
    let marker = CarryFlag::of(instruction)?;
    let from_flag = marker.is_some_and(CarryFlag::reads_flag);
    let dst = gpr(instruction, "dst")?;
    let borrow_out = gpr(instruction, "borrow_out")?;
    let lhs = gpr(instruction, "lhs")?;
    let rhs = gpr(instruction, "rhs")?;
    let borrow_in = gpr(instruction, "borrow_in")?;
    // bug-397: a zero-token `lhs` ("dst = 0 - rhs - borrow") does NOT commute like
    // add_carry's, and has no scratch-free x86 form that preserves the borrow flag
    // (zeroing a scratch via `xor` would clobber CF). Sentinel 16 would otherwise
    // reach `enc_mov` and encode as r8. Unproduced today — reject loudly rather
    // than emit wrong bytes (mirrors the dst==rhs register-borrow guard below).
    if is_zero_token(lhs) {
        return Err("x86-64 sub_borrow with a zero-token lhs is not handled".to_string());
    }
    // A zero-token rhs must subtract exactly 0 — sentinel 16 would otherwise
    // encode as `r8` (bug-154, symmetric with enc_add_carry). Latent today: no
    // shared caller passes `xzr` as sub_borrow's rhs.
    let rhs_zero = is_zero_token(rhs);
    let borrow_wanted = !is_zero_token(borrow_out) || marker.is_some_and(CarryFlag::writes_flag);
    let mut bytes = Vec::new();
    if !from_flag && is_zero_token(borrow_in) {
        // dst = lhs - rhs - 0
        if rhs_zero {
            // dst = lhs (nothing to subtract).
            if dst != lhs {
                bytes.extend_from_slice(&enc_mov(dst, lhs));
            }
            // plan-190-C: no borrow, but `mov` writes no flag — `sub dst, 0`
            // (CF = 0) keeps the `setc` below from reading a stale CF.
            if borrow_wanted {
                bytes.extend_from_slice(&enc_alu_imm32(5, dst, 0)); // sub dst, 0
            }
        } else if dst == rhs && borrow_wanted {
            // dst holds rhs and the borrow is wanted. `neg dst; add dst, lhs`
            // gives the difference but the ADD's carry, not the subtraction's
            // borrow (plan-171-I: wrong for any lhs, rhs where neither is 0).
            // `cmp lhs, rhs` sets CF = borrow without writing either; then
            // `dst = lhs + ~rhs + 1` through `not` and `lea`, which leave the
            // flags alone.
            bytes.extend_from_slice(&alu_rr(0x39, lhs, rhs)); // cmp lhs, rhs
            bytes.push(rex(true, false, false, dst >= 8)); // not dst
            bytes.push(0xF7);
            bytes.push(modrm(0b11, 2, dst));
            // lea dst, [lhs + dst*1 + 1]
            bytes.push(rex(true, dst >= 8, dst >= 8, lhs >= 8));
            bytes.push(0x8D);
            bytes.push(modrm(0b01, dst, 0b100));
            bytes.push(sib(0, dst, lhs));
            bytes.push(1);
        } else if dst == rhs {
            // dst holds rhs and the borrow is discarded: `dst = lhs - rhs =
            // -(rhs) + lhs` (sub does not commute), mirroring alu3's dst==rhs
            // guard.
            bytes.extend_from_slice(&enc_neg(dst));
            bytes.extend_from_slice(&alu_rr(0x01, dst, lhs)); // add dst, lhs
        } else {
            if dst != lhs {
                bytes.extend_from_slice(&enc_mov(dst, lhs));
            }
            bytes.extend_from_slice(&alu_rr(0x29, dst, rhs)); // sub dst, rhs
        }
    } else if rhs_zero {
        // dst = lhs - 0 - borrow : bt borrow,0 ; mov dst,lhs ; sbb dst,0.
        if !from_flag {
            bytes.extend_from_slice(&enc_bt_imm0(borrow_in));
        }
        if dst != lhs {
            bytes.extend_from_slice(&enc_mov(dst, lhs));
        }
        bytes.extend_from_slice(&enc_alu_imm32(3, dst, 0)); // sbb dst, 0
    } else if dst == rhs {
        // dst = lhs - rhs - borrow with dst aliasing rhs has no scratch-free
        // 2-op form (neg would clobber CF = borrow_in); no current caller emits
        // it. Reject rather than emit wrong bytes (alu3 rejects its gaps too).
        return Err(
            "x86-64 sub_borrow with dst aliasing rhs and a register borrow-in is not handled"
                .to_string(),
        );
    } else {
        if !from_flag {
            bytes.extend_from_slice(&enc_bt_imm0(borrow_in)); // bt borrow_in,0 → CF=borrow_in (non-destructive)
        }
        if dst != lhs {
            bytes.extend_from_slice(&enc_mov(dst, lhs));
        }
        // sbb dst, rhs : 0x19 /r (MR form)
        bytes.extend_from_slice(&alu_rr(0x19, dst, rhs));
    }
    // A borrow_out of the zero token discards the borrow: emit no setcc, else
    // the byte target `16 & 7 == 0` with REX.B would corrupt r8 (bug-123).
    if !is_zero_token(borrow_out) {
        // setc borrow_out (CF set on borrow) ; movzx
        bytes.extend_from_slice(&enc_setcc_to(borrow_out, 0x92));
    }
    Ok(Encoded::plain(bytes))
}
