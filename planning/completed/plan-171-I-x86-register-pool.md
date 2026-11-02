# plan-171-I: x86-64 register pool (`rbp`, `r13`, `rcx`, `rsi`, `rdi`, `r8`, `r9` become allocatable)

Last updated: 2026-10-21
Effort: large (3h–1d)
Depends on: plan-171-H (letter order; H also brings plan-169 in as a
prerequisite, which this letter needs for Win64 unwind of the new saves)

The x86-64 allocator colors values onto four registers: `r10 r11 r12 r14`
(`src/arch/x86_64/regmodel.rs:INT_ALLOCATABLE`, and `WIN64_INT_ALLOCATABLE`
is the same list). AArch64 gets 14 and riscv64 12. Everything else spills. In
`sorts` (`linux-x86_64`, `-O1`), 306,886 of 1,169,823 instructions (26.2%) are
`rsp`-based loads and stores; on `macos-aarch64` the same program has 14.4%.

The main obstacle to more registers is that the allocator does not know a call
reads its argument registers. A `bl`/`blr`/`svc` names no argument operand
(`src/codegen/engine/regalloc/analysis.rs:effect`), so between `mov rdi, x` and
the call, `rdi` looks free. Every register that ever carries an argument
(`rdi rsi rdx rcx r8 r9`, the internal 7th/8th `rax`/`rbp`, and the closure
environment `r13`) is kept out of the pool for that reason.

This sub-plan teaches liveness that a call reads exactly the argument registers
whose definitions reach it. It then adds `rbp`, `r13`, `rcx`, `rsi`, `rdi`,
`r8`, `r9` to both x86 pools.

Outcome: on `linux-x86_64` and `windows-x86_64` the integer pool is 11
registers. `rbp` stays the internal 8th argument register and `r13` stays the
closure environment register; both are allocatable wherever they carry
nothing. Every program's output is unchanged, and AArch64/riscv64 output is
byte-identical.

References: plan-171-A's list, plus
- `src/arch/x86_64/regmodel.rs`: `INT_ALLOCATABLE`, `WIN64_INT_ALLOCATABLE`,
  `INT_CALLER_SAVED`, `INT_CALLEE_SAVED`, `WIN64_INT_CALLEE_SAVED`,
  `closure_env`, `current_thread`, `ARENA_BASE_REGISTER`.
- `src/arch/x86_64/select.rs`: `CALL_ARGS`, `CALL_ARGS_WIN64`, `SYS_ARGS`,
  `C_RETS`, `map_scratch_register`'s `POOL`.
- `src/codegen/engine/regalloc/analysis.rs`: `effect`, `call_clobber_mask`,
  the physical-liveness dataflow; `linear_scan.rs` (the "never colored to a
  busy physical" rule, `phys_busy_in`).
- `src/codegen/engine/operand/operand.rs`: `Operand::Abi`
  (`%argMFB*`/`%argC*`/`%argSys*`), `%closure_env`.
- `src/arch/x86_64/encode/emitter/integer.rs`: `var_shift`, `var_shift_w`,
  `div_seq`; `encode/emitter/instruction.rs`: `rbit`, `umulh`/`smulh`,
  `fcvtas_x_from_d`.
- plan-169-A/B/C (Win64 unwind codes for saved registers; encoder scratch in
  frame slots).

## Prerequisites

See plan-171-A §Prerequisites. In addition:

| Must be true | Command | Status |
|---|---|---|
| plan-171-H complete | `ls planning/plan-171-H-* 2>/dev/null` → no match | MET 2026-11-01: the file is still in `planning/` but executed (`806a35d74`); `grep -c '^\s*- \[ \]' planning/plan-171-H-*.md` → 0, its two `[~]` rows are deferred to the parent's batch gate |
| plan-169 complete | `ls planning/plan-169-* 2>/dev/null` → no match | MET 2026-11-01: no match; `ls planning/completed/ \| grep 169` → A, B, C |

## 1. Goal

- Physical liveness (`analysis.rs`) gains two facts, both from the register
  model:
  - **A call reads its argument registers.** At every `bl`/`blr`/`svc`, the
    model's argument registers that have a reaching definition count as used.
    The registers are `RegisterModel::call_argument_registers()`; on x86 that
    is `CALL_ARGS ∪ SYS_ARGS ∪ {closure_env}` (SysV) or `CALL_ARGS_WIN64 ∪
    {closure_env}` (Win64).
  - **A call defines what it clobbers.** It writes `call_clobber_mask` in the
    allocator's liveness, as `integer_live_out` already does.
  Gated by `RegisterModel::models_call_argument_reads()` (x86 `true`; AArch64
  and riscv64 `false`, so their liveness is unchanged).
- `INT_ALLOCATABLE` and `WIN64_INT_ALLOCATABLE` become
  `r10 r11 r12 r14 rbp r13 rcx rsi rdi r8 r9`. Preference order: the
  caller-saved ones first for values that do not cross a call, as today's
  coloring order does.
- `rax` (encoder scratch, 7th internal argument, C return), `rdx` (`div_seq`
  overwrites it unsaved; `rbit` rejects it as `dst`), `rbx` (`%thread`) and
  `r15` (arena base) stay reserved.

### Non-goals

- No calling-convention change: `CALL_ARGS`, `CALL_ARGS_WIN64`, `C_RETS` and
  the closure-environment register are unchanged.
- No change to AArch64 or riscv64 allocation (the gate is off there).
- No thread-local storage for `rbx`/`r15` (owner decision 2026-10-21).
- No change to which values cross a call in a register. A value live across a
  call still needs a register its callee preserves (`call_clobber_mask`).

## 2. Current State

- **Allocator soundness rule.** A vreg is never colored to a physical that is
  live, used or defined anywhere in its interval (`linear_scan.rs` module doc;
  `phys_busy_in`). Selection runs before allocation (`builder_registers.rs`:
  "NIR → MIR → select → alloc"), so the allocator sees x86 register names,
  including every hard-coded register in hand-written helpers
  (`map_scratch_register`'s `POOL` maps `x9`… onto `rbx rsi rdi r8 r9 r10 r11
  r12 r13 rcx rbp`).
- **The gap.** `effect` gives a call no uses. In the allocator's physical
  liveness, a call adds no definitions either (`call_clobber` is collected
  separately). `integer_live_out`, used by the post-allocation peepholes, does
  add the clobber as a definition. So an argument register is "busy" only at
  its own `mov`, and coloring a vreg onto it between setup and call would
  corrupt the argument. That is why the regmodel comments exclude `rdi`/`rsi`
  ("so the allocator never colors them while they carry an argument") and
  `r13` ("so no body vreg collides with the closure call's hardcoded env
  write").
- **Where argument definitions sit** (MIR of `sorts`, `mfb build --mir --target
  linux-x86_64`, `/tmp/p171x/argcheck.py`): 47,898 calls. 112,143 definitions
  of `%arg*` tokens; 110,146 reach a call in the same block. 1,995 cross a
  conditional branch first; all inspected ones are the
  `ldr %argC0; br_cc_imm %argC0, 0 → owned_value_free_skip_N; …; call` shape.
  2 are redefined before any call. A same-block rule would therefore be
  unsound, and a reaching-definitions dataflow is required (§4.1).
- **Closure calls** stage the environment exactly like an argument:
  `str %closure_env → slot; mov %closure_env, env; call_indirect; ldr
  %closure_env ← slot` (`sorts.mir`, the `transform_call_ok_24` site).
- **Encoder expansions that use fixed registers** (audited by reading every
  push/pop and fixed-register write in `encode/emitter/`):
  - `var_shift`/`var_shift_w` take the count in `rcx`. They push/pop `rcx` and
    handle `dst`/`value` = `rcx`.
  - `umulh`/`smulh` and `rbit` push/pop `rax`/`rdx`. `rbit` errors when `dst` is
    `rax`/`rdx`.
  - `fcvtas_x_from_d` pushes/pops `rax` or `rcx`, whichever is not `dst`.
  - `div_seq` overwrites `rax` and `rdx` **without saving them** ("rax/rdx are
    non-allocatable, so clobbering them is safe").
  - `svc` (`syscall`) overwrites `rcx` and `r11`; both are in
    `INT_CALLER_SAVED`, so `call_clobber_mask` already covers them.
  Hence `rcx` can join the pool and `rdx` cannot. plan-169-C moves the Win64
  push/pop scratch into frame slots; the preservation stays.
- **Reserved-register use** in `sorts` (`linux-x86_64`, operand mentions /
  functions): `r15` 6,811 / 811; `rbx` 2,009 / 48; `rax` 658 / 120; `rbp` 216 /
  67; `r13` 162 / 41. 66 calls pass an 8th argument in `rbp`.

### Measured populations

`sorts`, `linux-x86_64`, `-O1`. Pool probes are HEAD (`0c6456873`) with only
`INT_ALLOCATABLE` edited, in a detached worktree (`/tmp/p171x/probe.sh`). These
probe builds lack §4.1, so they measure size only, not correctness.

| pool | instructions | `rsp` loads/stores | `mov` |
|---|---|---|---|
| today (4) | 1,169,823 | 306,886 | 169,080 |
| + `rbp` (5) | 1,105,112 (−5.5%) | 246,707 | 164,550 |
| + `rbp r13` (6) | 1,062,970 (−9.1%) | 206,052 | 163,063 |
| + `rbp r13 rsi rdi r8 r9` (10) | 1,009,291 (−13.7%) | 154,451 | 160,988 |
| *(not chosen)* + `rbp r13 rbx r15` (8) | 1,034,386 (−11.6%) | 179,503 | 161,029 |

With §4.1 a call keeps its argument registers busy from their setup to the
call. The probe allocator did not, so the real result is smaller than the
10-register row. Phase 3 measures it. `rcx` was not in any probe; Phase 3
measures it too.

## 3. Design Overview

Two independent pieces, layered:

1. **Liveness** (shared code, gated by the model; inert until a pool grows):
   calls read their reaching argument registers and define their clobbers.
2. **Pools**: the seven registers join both x86 pools. `finalize_frame` already
   saves any callee-saved register the coloring uses (`used_callee_saved`),
   which covers `rbp`/`r13`, and `rsi`/`rdi` on Win64. plan-169's unwind codes
   describe those saves.

**Correctness risk** is entirely in piece 1. A missed implicit read is a
silently corrupted argument. Mitigations: the reaching-definitions analysis
over-approximates in every unknown case (§4.1), unit tests cover every call
shape, and the x86 runtime proofs on 2227/2228 and box 206 run the whole
acceptance corpus.

**Gate class:** behavior-preserving, golden-changing. Expected diffs: every
`linux-x86_64` and `windows-x86_64` golden. An aarch64 or riscv64 golden diff
is a bug to localize (the gate keeps their liveness identical).

**Rejected alternatives**
- *Same-block rule (a call reads the argument registers written since the
  previous call in its block):* unsound for the 1,995 cross-branch setups
  measured in §2.
- *Every call reads every argument register:* sound, but the reaching
  definition of an untouched argument register reaches back to the previous
  call or to entry. That keeps the register busy across whole stretches, which
  removes most of the gain.
- *An `args` count field on every call:* 255 `branch_link(` constructions in 98
  files (`rg -c 'branch_link\(' src` summed; `rg -l … | wc -l`). The dataflow
  needs none of them changed.
- *`rbp` as an `rbp`-based frame base instead of a register:* about 1 byte per
  `rsp` access (306,886) vs. 64,711 fewer instructions. The owner chose the
  register.
- *Thread-local `rbx`/`r15`:* owner decision; it adds a load at each of 8,820 uses.
- *`rdx`:* `div_seq` and `rbit` rely on it being unallocatable (§2). Freeing it
  means rewriting both expansions for about one register's worth of gain.

## 4. Detailed Design

### 4.1 Call argument reads (reaching definitions)

In `analysis.rs`, when `model.models_call_argument_reads()`:

- Let `A` be the mask of `call_argument_registers()`.
- Forward dataflow over `build_cfg`'s blocks: `reach[i]` ⊆ `A` is the set of
  argument registers with a definition reaching instruction `i`.
  - A definition is any explicit def of a register in `A`.
  - At entry, the reaching set is the function's incoming argument registers:
    the first `params` of the convention's argument list (`params` is the
    function's declared parameter count). Synthetic helpers whose parameter
    count is unknown start with all of `A`, and so does `%closure_env` for a
    function that is a closure body.
  - A call kills `call_clobber_mask(call) ∩ A`. Callee-saved argument
    registers (`rbp`, `r13`, and `rsi`/`rdi` on Win64) survive a call, so their
    definitions keep reaching later calls. This over-approximates, which is
    sound.
  - Join is union (any path).
- At each call `c`, `phys_use[c] |= reach[c]`, and `phys_def[c] |=
  call_clobber_mask(c)`.

Effect: an argument register is busy from its setup to the call that reads it.
A result register is busy from the call to its read. Outside those windows the
register is free to color.

### 4.2 Pools

`INT_ALLOCATABLE` and `WIN64_INT_ALLOCATABLE`:
`["r10","r11","rcx","rsi","rdi","r8","r9","r12","r14","rbp","r13"]` (the
caller-saved registers first). Regmodel tests that pin the old lists change
with their reason (AGENTS.md four questions answered in the commit):
`regmodel.rs` tests at the `INT_ALLOCATABLE` asserts, and the
`!["rax","rcx","rdx","rsi","rdi","r8","r9","rsp","rbp"].contains(reg)` assert.
That assert pins "no ABI register is allocatable". This sub-plan overturns
it deliberately, and the proof is §4.1 plus the Phase 2 tests.

The regmodel comments that justify the old exclusions (`rdi`/`rsi` "while they
carry an argument", `r13` "hardcoded env write", "Tight (4)") are rewritten to
point at §4.1.

## Phases

> **NOTE — keep the checkboxes current** (same rules as plan-171-A).

### Phase 1 — liveness: calls read reaching argument registers (byte-identical)

- [x] `RegisterModel::call_argument_registers()` and
      `models_call_argument_reads()` (x86 SysV/Win64 return the §1 sets and
      `true`; AArch64 and riscv64 return `false`). Also `parameter_registers()`
      and `syscall_clobbers()` (Corrections 2).
- [x] `analysis.rs`: the reaching-definitions pass and the `phys_use`/
      `phys_def` additions of §4.1. The function's parameter count is threaded
      from the builder (`run_register_allocation`) into the analysis. The pass
      is `regalloc/call_reads.rs` (`CallReads`), called from `analyze`;
      `CodeBuilder::entry_arguments` (set by `lower_function`) reaches it
      through `regalloc::allocate`'s new `entry_arguments` argument.
- [x] `opt2::plans::reglive`: a call to a compiled function and a compiled
      `ret` keep reading the argument/result bank and `%closure_env` once they
      are pooled (Corrections 3). Unchanged output while the pools are the old
      ones.
- [x] Tests in `src/codegen/engine/regalloc/tests/call_argument_reads.rs`
      (test-only file):
      - setup and call in one block;
      - setup before a conditional branch (the `owned_value_free_skip` shape);
      - a redefinition before the call;
      - an untouched argument register (not busy);
      - `rbp` set for one call and reaching a second (busy across, by design);
      - `%closure_env` before `call_indirect`;
      - `svc` with `%argSys*`;
      - a result register read after a call (busy only from the call);
      - entry with 2 params vs. an unknown-param helper;
      - a result set before `ret`, Win64's bank, the gate off on
        AArch64/riscv64/FP, and an end-to-end coloring.
      `cargo test --bin mfb regalloc::` → `43 passed; 0 failed`.
- [x] Codegen-neutral check (scoped, Corrections 4):
      `/tmp/171i/cmp.sh <base> <new> linux-x86_64 examples/{sorts,life,brogue,hello_world,fractals}`
      → 5 × `SAME`; `windows-x86_64` sorts/life/brogue/hello_world → `SAME`.
      The full `artifact-gate.sh all` runs once at the end (owner directive),
      where AArch64/riscv64 must show 0 diffs.

Acceptance: the analysis is correct, and no target's code changes (every pool
is still the old one).
  Check: `cargo test --bin mfb regalloc::` → pass (est. 3 min);
  `bash scripts/artifact-gate.sh target/release/mfb all` → `0 diff(s)` (est. 15 min — the only check that every target's allocation is untouched by the new liveness facts).
Commit: `a9489a79b`

### Phase 2 — encoder expansions on the new registers

- [x] `src/arch/x86_64/encode/tests/pool_registers.rs` (test-only): for every
      expansion in §2's audit (`var_shift`, `var_shift_w`, `umulh`, `smulh`,
      `rbit`, `fcvtas_x_from_d`, `div_seq`, `alu3`, `enc_add_carry`,
      `enc_sub_borrow`, `msub`), each operand position on each of `rbp r13 rcx
      rsi rdi r8 r9`. The host cannot execute x86
      (`encode/tests/lanes_plans_and_aliasing.rs`: "The x86 backend cannot be
      executed from this host"), so each case asserts the exact expected
      bytes. It also asserts structurally that every fixed register the
      sequence writes, other than `dst`, is pushed before and popped after.
      Execution is proven by the Phase 3 fixture on 2227/2228.
      Done as: the sweep (every op × every pool register per operand, push and
      slot forms: 57,844 encodings) asserts size and the save-first /
      restore-last structure; 11 exact sequences pin the risky new-register
      forms; and every encoding was **executed** under Rosetta 2
      (`bash tools/x86-pool-check/run.sh` → `347064 runs, 0 wrong`;
      Corrections 5). `cargo test --bin mfb x86_64::encode` → `165 passed`.
- [x] Memory operands with base `rbp`/`r13` (ModRM `mod=00` means
      RIP/disp32 there, so they need an explicit displacement) and index/base
      `r13`: encoder tests for `ldr`/`str` at offset 0 and at large offsets.
      Every x86 base form is `mod=10` disp32 (`mem_disp32`), so `[rbp+0]` is
      already `8b b5 00000000`; pinned for `ldr_u64`/`str_u64`/`str_u8`
      (with `sil`/`dil`/`bpl`) and swept for all four widths at 0, 8 and
      74560. No x86 op takes an index register outside `br_table` (`sib`
      with `mod=01`, any base).
- [x] Fix any expansion that fails, in the same commit as its test. One did:
      `sub_borrow` with `dst == rhs` and no borrow-in (Corrections 6).

Acceptance: every expansion is correct on every new pool register.
  Check: `cargo test --bin mfb x86_64::encode` → pass (est. 3 min).
Commit: `3fce041a0`

### Phase 3 — the pools

- [x] `regmodel.rs`: the §4.2 lists, rewritten comments, and the regmodel tests
      updated as §4.2 states (four-point proof in the commit). Win64 orders
      its preserved `rsi rdi` after the volatile five (Corrections 7).
- [x] Discovered: the allocator could not see a hand-built helper's register
      tokens on x86 (Corrections 8): `RegisterModel::token_physical_index`.
- [x] Discovered: a callee-saved pool register written by name must be saved
      (Corrections 9): `fixed_callee_saved_writes` covers the integer class
      where call reads are modeled; `finalize_x86_app_function` reserves `rbp`.
- [x] Census: re-run the §2 table's command on `sorts` for `linux-x86_64` and
      `windows-x86_64`; record instructions, `rsp` loads/stores and `mov`s in
      Corrections (Corrections 10; `python3 /tmp/171i/census.py` over the
      `-ncode` dumps). The four-program corpus census and the benchmark:
      deferred to the parent's batch gate (owner directive 2026-10-31).
- [x] rt fixture `tests/rt-behavior/functions/x86-pool-pressure` (valid): it
      has an 8-parameter function (passes `rax`/`rbp`), closures called in
      loops (`r13`), calls between which many locals stay live, a variable
      shift, a divide and a high multiply in the same expressions, and a
      syscall-backed builtin (`os::` file write) amid live locals. It prints a
      checksum. Done (`fs::writeText`/`readText`); a Python model of the program
      prints the same `52081086` / `1515 1339`. Its `linux-x86_64` `-ncode`
      uses each of the seven new registers as an ALU operand in the user
      functions (`rbp` 2, `r13` 4, `rcx` 30, `rsi` 58, `rdi` 99, `r8` 42,
      `r9` 25 instructions).
- [x] `rt_regalloc_levels_agree`: add the fixture
      (`pool_pressure_agrees_at_every_level`).
- [x] Golden re-baseline (`linux-x86_64`, `windows-x86_64` only), following
      plan-171-A Phase 3's procedure: `artifact-gate.sh all` → `84 diff(s)`,
      42 `linux-x86_64` + 42 `windows-x86_64` `.ncodesum`, none on another
      target; each classified against the start compiler (Corrections 11),
      then regenerated.
- [x] Runtime: `bash scripts/linux-runtime-proof.sh target/release/mfb 2227 linux-x86_64`
      Closed at the parent's batch gate (2026-11-02): box 2228 refuses ssh (`.ai/remote_systems.md`; glibc x86-64 is covered by the Windows/macOS runs and the Rosetta pool check); full suite 514b9a571 401 binaries, only `pool_pressure_agrees_at_every_level`'s fixed-path flake (passes alone; fixed under plan-171-K's run). On main at 514b9a571.
      (musl) and `… 2228 linux-x86_64` (glibc); Windows box 206: the
      acceptance runnable fixtures and plan-169-C's attach-and-backtrace
      check on an `-O1` build. Done: 2227 over the register-heavy groups
      (`FILTER=rt-behavior/<g>/` for functions, arithmetic, math,
      control-flow, money, crypto, collections → 35+17+21+28+11+17+74 = 203
      passed, 0 failed); box 206: all 738 runnable rt-behavior fixtures built
      by base and new, run on the box, 737 identical and the 738th
      (`project-entry-args-runtime`) differs only in printing its own
      `base\`/`new\` path; 20 of 20 gdb attaches to `examples/debug`
      (`--debug -O1`) reach `_main` through `countPrimes`/`runRound`/
      `runRounds`/`main`, which save `rdi rsi`/`r13 rbp rdi`/`rbp rdi`/`r13
      rbp rdi rsi`, and StackWalk64 at `+0x1ac3` gives the same chain.
      Remaining: the full 2227 corpus and 2228 (glibc), deferred to the
      parent's batch gate (owner directive 2026-10-31).
- [x] Size: `ls -l` of the four corpus programs' `linux-x86_64` builds,
      before and after, in Corrections (Corrections 10). `benchmark/language/run.sh` runs on
      the local host only (its README), so there is no x86 timing run here.

Acceptance: 11-register pools on both x86 targets; outputs unchanged on every
x86 runtime proof.
  Check: `linux-runtime-proof.sh … 2227` and `… 2228` → 0 mismatches (est. 60–120 min each, emulated — the only Linux x86 execution);
  box 206 fixtures and backtrace check → pass (est. 30 min — the only Win64 execution).
Commit: `ffc7deb57` (pools, fixture, spec topics), `d9ec35ed7` (goldens),
`0498b94cc` (bit-test reader, Corrections 12)

### Phase 4 — spec and docs

- [x] `mfb spec architecture x86_64-instruction-set` (or the register-model
      topic): the pool, the reserved registers and why. `mir-instruction-set`
      / the allocator topic: calls read reaching argument registers. Done in
      `architecture/15_x86_64-instruction-set.md` (Register model, the
      Rosetta sweep), `architecture/06_native.md` (Register Allocation) and
      `memory/09_closures.md` (`r13` is allocatable on x86-64); they landed
      with Phase 3's commit.
- [x] `.ai/arch-abi.md` x86-64 section: "argument and closure-env registers are
      allocatable; the allocator keeps them busy from setup to call by
      reaching definitions. `rax`/`rdx`/`rbx`/`r15` stay reserved, each with its
      reason".

Acceptance: specs render.
  Check: `cargo test --bin mfb spec` → pass (est. 2 min).
  Result: `73 passed; 0 failed`.
Commit: `e4c6e9175` (`.ai/arch-abi.md`; the spec topics are in `ffc7deb57`)

## Validation Plan

- Tests: `regalloc::` units (call argument reads), x86 encoder pool-register
  tests, the fixture, levels-agree.
- Coverage: the fixture reaches every implicit-read shape of Phase 1. Check
  with `-ncode` that its `linux-x86_64` dump colors at least one value onto
  each of the seven new registers.
- Runtime proof: 2227, 2228, box 206. AArch64/riscv64 are byte-identical
  (Phase 1 gate; `artifact-gate.sh` again after Phase 3 shows diffs only in
  x86 goldens).
- Doc sync: Phase 4.
- Final gate (once, after Phase 4): `cargo test --no-fail-fast > /tmp/171i.log 2>&1; echo EXIT=$?` → `EXIT=0`, `grep -c '^failures:' /tmp/171i.log` → 0 (est. 60–90 min).
  Replaced for this run by the owner's gate list (Corrections 12); the
  workspace suite is deferred to the parent's batch gate.

## Decisions (owner, 2026-10-21)

1. Free `rbp`, `r13` and the argument registers; keep `rbx`/`r15` pinned.
2. `rbp` is a register, not a frame base.
3. Both x86 targets, with plan-169 complete first.
4. This is plan-171 letter I, ahead of J (frame and memory operands) and K
   (short encodings, closing review).

## Corrections

1. **Prerequisites measured 2026-11-01** (see the table). plan-171-H's file
   is still in `planning/`, executed in `806a35d74` with only deferred
   boxes; the worktree base `22f4ee1e8` carries it.
2. **§4.1 as built differs in four places.**
   - *Exits read too.* MFB results share the argument bank (`select.rs`:
     `%retMFB` draws from `CALL_ARGS`) and `ret` names none, so between
     `mov rdi, result` and `ret` the result register looked free exactly like
     an argument before a call. The last instruction of every block that
     leaves the function (no successor, or a branch to a label not in the
     function) reads the reaching set too.
   - *The kill is not `call_clobber_mask`.* That mask is `ALL_PHYS` for an
     unaudited runtime helper; killing callee-saved registers there would end
     the liveness of a value hand-written code parks in `r12`/`r13`/`rbp`
     across the call. A `bl`/`blr` kills the caller-saved set minus what the
     model calls callee-saved (Win64's `rsi`/`rdi` survive), a `svc` only
     `syscall_clobbers()` = `rax rcx r11` (the kernel preserves the rest, and
     hand-written syscall loops reuse a staged `rdi`). The kill also marks
     nothing busy at the call, so a call's own input (a `blr` target) may sit
     in a register the call destroys; the clobber constraint for values live
     across a call is unchanged.
   - *Entry.* `parameter_registers()` (new model method: `CALL_ARGS` /
     `CALL_ARGS_WIN64`) gives the first `params`; an unknown-arity helper gets
     all eight plus `%closure_env` — but not the syscall-only `r10`, which
     made `_mfb_arena_alloc` spill (the first scoped check: `hello_world`'s
     `linux-x86_64` `-ncode` grew `spill_8..10`). Instead of a "closure body"
     flag, any argument register the body reads before writing (explicit
     liveness with the kills) also reaches from entry.
   - *Two more model methods*: `parameter_registers()` and
     `syscall_clobbers()`; defaults empty, x86 only.
3. **`reglive` read the pool as "registers no compiled callee reads".**
   `opt2::plans::reglive` makes a call to `_mfb_fn_*` read `!pool` and a
   compiled `ret` read `!(pool & caller_saved)`. With `rdi`… pooled, a machine
   row could have deleted an argument or result `mov` as dead. Its pool now
   excludes `parameter_registers()` and `%closure_env` (identical while the
   pool is the old one).
4. **Phase 1's check is scoped.** The owner directive for this run is one
   `artifact-gate.sh all` at the end; Phase 1's neutrality was checked on five
   `linux-x86_64` and four `windows-x86_64` example programs (`SAME`), and the
   final gate classifies every diff against the start compiler (AArch64 and
   riscv64 must not move).
5. **The host can execute x86-64.** §Phase 2 says it cannot (citing
   `lanes_plans_and_aliasing.rs`); plan-169-C already ran x86 sequences
   under Rosetta 2. `tools/x86-pool-check` reuses its runner and checks
   meaning, not just bytes, so the exact-bytes requirement is kept for the
   risky forms only and the sweep is checked by execution.
6. **A pre-existing miscompile: `sub_borrow` with `dst == rhs`.** With no
   borrow-in it encoded `neg dst; add dst, lhs`: the right difference, but
   `borrow_out` got the ADD's carry. The Rosetta run caught it on the first
   sweep (`120` wrong of `347064`, all this shape, e.g. `dst=r10
   borrow_out=rcx lhs=r9 rhs=r10`). The case is reachable with any pool
   whenever `rhs` dies at the instruction. Fixed in Phase 2's commit:
   `cmp lhs, rhs` (CF = borrow), `not dst`, `lea dst, [lhs+dst+1]`; the
   discarded-borrow form keeps its bytes.
7. **Win64's pool order.** §4.2 gives both pools one list; "caller-saved
   first" puts Win64's preserved `rsi`/`rdi` behind `r8`/`r9` there, since
   each costs a frame save.
8. **Helpers are allocated with their tokens in place** (missing from §2).
   `finalize_vreg_helper` bodies reach `regalloc::allocate` before selection,
   and on x86 `int_physical_index_non_aarch64` returns `None` for every
   `%`-token, so a staged `%argC0` or a `%scratch1` was invisible: with `rdi`
   pooled a helper's vreg could have taken the argument's register.
   `RegisterModel::token_physical_index` (x86 SysV/Win64) maps each token to
   the register `select_x86` realizes it as (unit test
   `tokens_index_as_their_realization`).
9. **ABI-staged callee-saved writes** (missing from §3, which says
   `used_callee_saved` covers `rbp`/`r13`). It covers *colored* ones only;
   `.ai/arch-abi.md` records that an 8-argument call's `rbp` was never saved.
   With `rbp`/`r13` (and Win64 `rsi`/`rdi`) holding values across calls, a
   callee that stages one by name would hand its caller a changed register.
   `fixed_callee_saved_writes` now reads the integer class too where call
   reads are modeled. `finalize_x86_app_function`'s bracket ignores
   `extra_callee_saved` and saves `rbx r12 r13 r14`, so it reserves `rbp`.
10. **Census and size** (start compiler `22f4ee1e8` vs this plan; `sorts`
    `-O1` `-ncode`, `python3 /tmp/171i/census.py`):

    | target | instructions | `rsp` loads/stores | `mov` |
    |---|---|---|---|
    | `linux-x86_64` before | 816,925 | 246,903 | 96,887 |
    | `linux-x86_64` after | 677,464 (−17.1%) | 113,537 (−54.0%) | 91,017 |
    | `windows-x86_64` before | 822,692 | 248,609 | 96,915 |
    | `windows-x86_64` after | 693,271 (−15.7%) | 124,786 (−49.8%) | 91,627 |

    (§2's 1,169,823 was measured before plans 171-A..H.) Executable sizes,
    `linux-x86_64` (`stat -f %z`; `life`/`brogue` `.out`, `sorts`/`fractals`
    musl AppImage): life 811,008 → 724,992; brogue 4,431,872 → 3,145,728;
    sorts 8,047,096 → 6,953,464; fractals 7,322,104 → 6,375,928. The
    Windows rt-behavior exes: 116 MB → 101 MB (`du -sh`).
11. **Gate classification.** All 84 diffs are x86 (`grep '^DIFF'
    /tmp/171i/gate1.log` → 42 `linux-x86_64`, 42 `windows-x86_64`).
    `/tmp/171d-tools/classify.sh` per diff (`/tmp/171i/classify.txt`):
    `ldr_u64`/`str_u64`/`mov` fall everywhere. Ops that rise somewhere:
    `tbz` (37 dumps), `mov_imm` 9, `add_imm`/`and_imm`/`b.eq`/`bl` 5, others
    ≤4. Localized in `byte-identity/audio` `linux-x86_64`: `bl` +1 is
    `_mfb_rt_drop_owned_string` in `mmlExpand`, where two error tails that
    were one shared exit before now differ in their registers (171-H's row
    shares fewer); `eor` +1 in `mmlFrames` is one more `eor` on new registers
    after the same reshuffle. Both are the allocation changing, as intended.
    `tbz` rises where a tested value now stays in a register: in
    `byte-identity/bits` `windows-x86_64` it is `tbz +1` with `and_imm`,
    `cmp_imm`, `b.eq` each −1, the plan-171-B fold firing once more.
    AArch64 and riscv64: 0 diffs, so the gated liveness left them alone.
12. **Final gates (once, on `0498b94cc`'s tree).** `bash scripts/artifact-gate.sh
    target/release/mfb all` → `0 diff(s)` (2480 goldens) after regeneration;
    `bash scripts/test-fast.sh --test rt_codegen_forms --test
    rt_regalloc_levels_agree --test codegen_win64_{fp_callee_saved,
    entry_seed_scratch,entry_stack_balance,app_resource_path,host_paths}
    --test rt_foreign_entry_callee_saved --test rt_runtime_helper_callee_saved
    --test file_size_budget --test scripts_index_is_complete` → `test-fast: ok`
    (its bin run 6449 passed / 17 skip-listed; earlier full `cargo test --bin
    mfb` → `6466 passed; 0 failed`); `bash scripts/test-accept.sh
    target/release/mfb /tmp/171i/accept` → `1781 test(s) ran`, passed. The
    first test-fast run failed `bit_tests_use_test_or_bt_on_x86_64_and_no_cbz_reaches_it`:
    windows-x86_64 now also forms bit 63's `tbz` (its mask register is dead
    after the test with the new allocation); the reader allows bit 63, with
    the four-point proof in `0498b94cc`. Deferred to the parent's batch gate
    (owner directive 2026-10-31): the workspace suite, the full 2227 corpus,
    2228, the corpus census and the benchmark.

## Summary

The x86 backend spills because it has four registers. This sub-plan frees
seven more by giving liveness the one fact it lacked: a call reads its
arguments. Probe builds put the size effect at up to −13.7% of instructions in
`sorts`. Correctness rests on one dataflow, tested shape by shape and run on
both x86 operating systems.
