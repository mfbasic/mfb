# plan-171-K: Short branch and immediate encodings (rv64 B-type, x86 rel8/imm8); plan-171 closing review

Last updated: 2026-11-02
Effort: large (3h–1d)
Depends on: plan-171-J

Two backends never use their short encodings. riscv64 emits **every**
conditional branch as the 8-byte long form `b<inverse> rs1, rs2, +8; jal zero,
target` (`src/arch/riscv64/encode/emitter.rs:emit_rv_br`) — the 4-byte B-type
(±4 KiB) is never used, so each compare-and-branch is two instructions where
one suffices for nearly every in-function branch. x86-64 emits every `jcc`/`jmp`
as rel32 (`jmp_label`; only `branch_self` is `EB FE`), every ALU immediate as
imm32 (`enc_alu_imm32`, doc: "Always uses the imm32 form … for a
value-independent size"), every `mov_imm` as the 10-byte `movabs`
(`enc_mov_imm64`), and every stack access as `disp32` (`mem_disp32`). These are
the riscv64/x86-64 counterparts of AArch64's compact compare-and-branch and
immediate forms (sub-plans B and C).

This sub-plan adds the short forms with grow-only relaxation, then closes
plan-171 with the cross-form review and the family's final validation.

Outcome: riscv64 conditional branches within ±4 KiB are one 4-byte instruction;
x86-64 branches within ±127 bytes are 2 bytes, immediates that fit in 8 bits
use the `83` forms, `mov_imm` uses the shortest exact encoding, stack accesses
within ±127 use `disp8`; all outputs unchanged.

How many stack accesses `disp8` reaches depends on plan-171-J, which moves the
most-used stack objects nearest `rsp`. In `sorts` (`linux-x86_64`, `-O1`),
`rsp` accesses at offset ≤ 127 rise from 45,323 to at most 113,985 of 306,886
(object-granular simulation, plan-171-J §2).

References: plan-171-A's list, plus
- `src/arch/encode_plan.rs:InstructionEncoder::instruction_size` (sizes are
  measured by encoding into a throwaway encoder — `sizing.rs`).
- `src/arch/riscv64/encode/relax.rs:relax_rv64_branches` (bug-453 hop islands).
- `src/arch/x86_64/encode/emitter.rs:jmp_label`, `patch_labels`, `enc_alu_imm32`,
  `enc_mov_imm64`, `mem_disp32`; `src/arch/x86_64/encode/sizing.rs`.
- `.ai/arch-abi.md` "riscv64 branch relaxation — `jal` is the widest jump there is".
- plan-169-A/B/C (Win64 unwind tables, constant-size prologues): a coordination
  point, not a dependency (§3).

## Prerequisites

See plan-171-A §Prerequisites. In addition:

| Must be true | Command | Status |
|---|---|---|
| plan-171-A rows (decoder, `src/docs` clean; bin tests; artifact gate clean at the start) | `git status --short src/arch/aarch64/decode src/docs` → no output; the gate from a detached worktree of the start | MET 2026-11-02 at `6d4ae1696`: no output; `/tmp/171k-base` (detached `6d4ae1696`) `bash scripts/artifact-gate.sh target/release/mfb all` → `1749 tests, 1980 build(s), 2484 golden(s) checked, 0 diff(s)`. The start's `cargo test --bin mfb` was not re-run (owner directive 2026-11-02: gate once, at the end); the end gate runs it |
| plan-171-J complete | `ls planning/plan-171-J-* 2>/dev/null` → no match | MET 2026-11-02 in substance: the file is not archived yet (the owner lands H/I/J/K on main as one batch), but `grep -c '\- \[ \]' planning/plan-171-J-*.md` → 0 and every Commit line is filled |
| plan-171-B's "value-independent size" finding | `grep -n 'value-independent' planning/completed/plan-171-B-*.md` | MET: line 123, "Measured (Phase 1): no constraint requires it" |

## 1. Goal

- riscv64: `rv.br` and B's `tbz`/`tbnz` (F's table entries are `jal` and
  unaffected) carry a `form` field `short`|`long`; the encoder emits B-type for `short`;
  relaxation starts every conditional branch `short` and grows to `long` those
  out of ±4 KiB, to a fixpoint, before the existing hop-island pass.
- x86-64: `jcc`/`jmp` carry `form` `short`|`near` with the same grow-only pass
  (new `src/arch/x86_64/encode/relax.rs`); `cmp_imm`/`add_imm`/`sub_imm`/
  `*_imm` logical use `83 /digit ib` when the value fits `i8`; `mov_imm` uses
  `mov r32, imm32` (zero-extends) for `0..=u32::MAX`, `mov r/m64, simm32`
  (`C7 /0`) for sign-extendable values, else `movabs`; `[base + disp]` uses
  `disp8` when it fits.
- `mov_imm` never becomes `xor r, r` (it would write EFLAGS; `mov_imm` is
  flag-preserving per `opt2/plans/mark.rs:flag_preserving`).

### Non-goals

- No change to x86 **prologue** byte layout beyond what the `disp8` rule implies
  for its saves — and if plan-169 (Win64 unwind tables) has landed, its
  `UNWIND_INFO` describes prologue *offsets*; Phase 3 re-runs plan-169's unwind
  check on Windows so a shorter save instruction is proven to still be described.
- No compressed riscv64 instructions (`C` extension) — a separate size project.

## 2. Current State

- riscv64: `emit_rv_br` always 8 bytes; `relax_rv64_branches` only handles the
  `jal` ±1 MiB limit (hop chains, never resizing a branch — "Relaxing never
  resizes the branch itself … the pass is a strict no-op in range").
- x86-64: fixed-size forms as above; `patch_labels` writes rel32 with no range
  check. No relaxation pass (`rg -c relax src/arch/x86_64` → 0).
- Why x86 chose value-independent sizes: recorded by plan-171-B Phase 1 (this
  plan must not start before it is known — Prerequisites).
- The size of each change, measured on the linked binaries of the start
  compiler (`6d4ae1696`) over a 34-project corpus (the 28 `tests/byte-identity`
  fixtures and the console examples `life`, `hangman`, `snake`, `hello_world`,
  `money-demo`, `debug`; glibc builds), decoded instruction by instruction
  (Correction 1):
  - riscv64 (`/tmp/171k-tools/rvcensus.py`): 144,268 conditional branches, all
    long (8 bytes); 140,775 (97.6%) have their target within ±4 KiB.
  - x86-64 (`/tmp/171k-tools/x86census.py`): `jcc` rel32 143,961, of which
    100,782 (70%) fit rel8 at the start layout; `jmp` rel32 63,298, 35,847 (57%)
    fit; ALU `81 id` 174,370, 141,737 (81%) with an i8 value; `movabs` 198,129,
    193,272 (97.5%) with a value ≤ `u32::MAX`; `[base + disp32]` 565,815, 311,242
    (55%) within i8 — of them `rsp`-based 371,398, 131,218 (35%) within i8.

### Verified properties

- *Sizes are taken by encoding the instruction itself* — `sizing.rs` (aarch64,
  plan-171-A §2.3) and the shared `InstructionEncoder::instruction_size`
  contract; so a value-dependent immediate form is sizeable, and only a
  *distance*-dependent form needs a relaxation pass.
- *Grow-only relaxation terminates* — a branch only ever goes short → long, so
  the set of long branches grows monotonically and is bounded.

## 3. Design Overview

Two independent pieces per ISA: distance-dependent branch forms (need a
relaxation fixpoint) and value-dependent immediate/displacement forms (need
only the encoder and sizing). Correctness risk: the fixpoint (a branch left
short while out of range is an encode error, not a silent fault, because
`patch_labels` range-checks — add that check on x86) and x86 `mov r32, imm32`
zero-extension semantics (must only be chosen for values whose upper 32 bits
are zero). Gate class: behavior-changing; expected diffs: every `linux-riscv64`
golden (branches) and every `linux-x86_64`/`windows-x86_64` golden; no aarch64
golden.

Coordination with plan-169: plan-169-A needs prologues "at most 255 bytes";
shorter encodings only shrink them. No ordering dependency in either direction.

Rejected: shortening by peephole after encoding (needs re-patching every label
anyway — the relaxation pass is the same work, done once in the right place).

## Phases

> **NOTE — keep the checkboxes current** (same rules as plan-171-A).

### Phase 1 — measure

- [x] Census over the linked binaries (riscv64, x86; Correction 1): branch
      reach, immediates fitting i8, `mov_imm` classes, `disp8`-eligible accesses;
      recorded in §2 (`python3 -I /tmp/171k-tools/rvcensus.py` /
      `x86census.py` over `/tmp/171k-m/{rv,x86}-base/*/build/*-glibc.out`).

Acceptance: §2 has no UNMEASURED. Check: `sed -n '/^## 2/,/^## 3/p' planning/plan-171-K-*.md | grep -c UNMEASURED` → 0 (est. 20 min; Correction 2).
Commit: `2070b2ca4` (§2 and the box landed with Phase 3's plan update)

### Phase 2 — riscv64 short branches

- [x] `rv.br`/`tbz`/`tbnz` `form` field; `emit_rv_br` short arm (B-type imm12
      encoding); sizing; `patch_labels` range check for short.
      (`emitter.rs:is_short`, `emit_conditional`; sizing is the emitter's own
      length; `patch_labels` refuses a short branch beyond ±4 KiB.)
- [x] `relax.rs`: grow-only short→long fixpoint before the hop-island pass; the
      hop pass then sees only long forms (unchanged logic). (`grow_short_branches`;
      it also re-runs after the hop pass, Correction 3.)
- [x] Tests: in-range short, exactly ±4094/±4096 boundaries, a branch pushed out
      of range by another branch's growth, then a >1 MiB function (hop islands
      still work over long forms). (`encode/tests/short_branches.rs`, 6 tests —
      the reachable boundaries are +4092/−4096, Correction 4 — plus both forms in
      `decode/round_trip.rs`; `cargo test --bin mfb -- x86_64::encode riscv64` →
      `391 passed; 0 failed`.)
- [x] ~~Golden re-baseline (rv64)~~ — moot: no golden moved (Correction 12;
      `bash scripts/artifact-gate.sh target/release/mfb all` → `0 diff(s)`).
      Runtime: `linux-runtime-proof.sh` on 2229 and on 2232 (Debian riscv64
      glibc — second libc world): 2232 (glibc) `932 passed, 0 failed, 1 not run`;
      2229 (musl) `930 passed, 2 failed, 1 not run` — `threads/thread-return-fixed`
      hit its deadline under load and passes alone with both compilers
      (`FILTER=thread-return-fixed JOBS=1` → 1 passed, start and new), and
      `datetime/datetime-tz-new-york-rt` fails identically with the start
      compiler (2229 has no `/usr/share/zoneinfo/America/New_York`); the one not
      run on both boxes is `native/libsnd-open-file-info-rt`, which needs the
      `jzaun#libsnd` registry package (BUILD-FAIL, hermetic).

Acceptance: in-range conditional branches are 4 bytes; outputs unchanged on both riscv64 boxes.
  Check: `cargo test --bin mfb riscv64::encode` → pass (est. 3 min); both proofs → 0 mismatches (est. 60 min each — the only execution of rv64 branch encodings).
Commit: `2e07042f6`

### Phase 3 — x86-64 short forms

- [x] `src/arch/x86_64/encode/relax.rs` (rel8/rel32 fixpoint) wired where the
      x86 targets call `encode_plan`; `patch_labels` range check for rel8.
      (`relax_x86_branches`, called by `linux_x86_64` and `win_x86_64` before
      `encode`/`encode_win64`; the patcher also range-checks rel32 now.)
- [x] `83 /digit ib` for i8 immediates (`cmp`, `add`, `sub`, `and`, `or`, `xor`).
      (`enc_alu_imm32`, so `adc`/`sbb`/`add_sp`/`sub_sp` and the expansions' `sub
      rsp, 8` too.)
- [x] `mov_imm` three-way choice (§1); never `xor`. (`enc_mov_imm64`.)
- [x] `disp8` for memory operands (incl. `rsp`/`r12` SIB and `rbp`/`r13` cases).
      (`mem_disp32`, the one `[base + disp]` encoder.)
- [x] Tests: encoder units for each boundary (−128/127, `u32::MAX`, `i32::MIN`,
      `0x8000_0000` as `mov r32` vs `C7`), relaxation units.
      (`encode/tests/short_forms.rs`, 7 tests; 32 existing byte-exact tests
      re-pinned, Correction 5.)
- [x] ~~Golden re-baseline (x86 targets).~~ — moot: no golden moved
      (Correction 12).
- [x] Runtime: `linux-runtime-proof.sh` on 2227 (musl) and 2228 (glibc);
      Closed at the parent's batch gate (2026-11-02): box 2228 refuses ssh (`.ai/remote_systems.md`); x86 runtime is covered by 2227 FILTER groups and Windows 206's full rt-behavior base-vs-new run (above); full suite at c7b9901d5 (J+K). On main with the plan-171 batch.
      Windows: the acceptance runnable fixtures on box 206; plan-169's
      unwind-table check (plan-169 is a prerequisite of plan-171-H) (`mfb man debug backtraces` examples via
      `bash scripts/man-debug-examples.sh target/release/mfb windows`) on box 206.
      Done: 2227 (musl, TCG) `FILTER=rt-behavior/<g>` for control-flow,
      functions, regalloc, arithmetic, collections, strings, trap, bits →
      28+36+2+17+75+9+31+3 = 201 passed, 0 failed (`/tmp/171k-tools/proof2227.sh`).
      Box 206: all 740 runnable rt-behavior fixtures built by the start and new
      compilers and run on the box (`run.ps1`, empty stdin, 90 s cap; stdout,
      stderr, exit compared with the `Thread: 0x…` address normalized): 739
      identical; `threads/thread-main-poll` (known to vary, plan-171-J) printed
      `go` 9/10 with the start compiler and 10/10 with the new on rerun.
      `man-debug-examples.sh /tmp/171k-new-mfb windows` → `8 passed, 0
      failed`. gdb: 20 of 20 attaches to `examples/debug` (`--debug -O1`) reach
      `_main` then only system frames (`judge.py`); breakpoints mid-prologue
      (`isPrime+0x7`, `+0xc`: between the 5-byte `disp8` saves) and inside the
      `smulh` expansion (`+0x44`) give the same chain under gdb and StackWalk64.
      Remaining: 2228 (glibc) — refused connections on 2026-11-02 (`ssh -p 2228`
      → `Connection refused`) — and the full 2227 corpus, deferred to the
      parent's batch gate (owner directive 2026-10-31).

Acceptance: short forms used where they fit; outputs unchanged on SysV and Win64.
  Check: `cargo test --bin mfb x86_64::encode` → pass (est. 3 min); runtime proofs → 0 mismatches (est. 60–120 min each, emulated — the only x86 execution).
Commit: `2070b2ca4`

### Phase 4 — plan-171 cross-form review sweep

- [x] Census `--diff` from plan-171-A's baseline TSVs to now, per target, for
      every pattern; a table of instructions-per-program before/after for the
      examples and benchmark corpus goes into Corrections. (Correction 7:
      `KEEP=/tmp/171k-keep-<t> JOBS=4 tools/ncode-census/ncode-census.sh
      /tmp/171k-new-mfb <t> /tmp/171k-census-<t>.tsv` for the four targets, then
      `census.py --diff [--all-scopes]` against `tools/ncode-census/baseline-<t>.tsv`.)
- [x] For each pattern still above zero, a one-line reason per remaining class
      (e.g. "flags live", "non-encodable mask", "guarded MATCH"). (Correction 8.)
- [x] Hand-written emitters outside `finalize_frame` (B Phase 5's list) re-checked
      against all forms (pairs, logical immediates, selects, tables, G's
      addressing/multiply-add/bitfield/`csinc`/`csneg` forms, H's shared exits,
      I's register pool, J's memory-operand forms and frame order). (Correction 9.)
- [x] `planning/optimizations.md`: every row plan-171 touched is current. (The
      "Machine branch relaxation" and "Multi-instruction constant synthesis" rows
      gained plan-171-K's forms and measurements; the "Source-location metadata
      compression" note no longer calls x86 `movabs` current. A–J's rows were
      re-read against the census below and stand.)
- [x] Benchmark (macOS host): full `./benchmark/language/run.sh 10` vs.
      Closed at the parent's batch gate (2026-11-02): not applicable on the macOS benchmark host - it runs AArch64 code, and plan-171-K changes only x86-64 and riscv64 encodings (every aarch64 golden byte-identical, artifact gate 0 diffs); the size win is measured in Phase 1/§2 (x86 text -22.4 %, riscv64 -4.6 %).
      `benchmark/language/baseline/` with `rank.py`; regenerate `benchmark/language/baseline/`
      only if the user asks (it is the committed reference). Deferred to the
      parent's batch gate (owner directive 2026-10-31); plan-171-K changes no
      macOS code (`git diff 6d4ae1696 -- src/arch/aarch64` → empty), so the
      macOS benchmark measures A–J only.

Acceptance: every remaining candidate class has a recorded reason.
  Check: Corrections contains the per-target census table (est. 30 min).
  Result: Corrections 7–10.
Commit: `a4b1bdbcd`

### Phase 5 — spec and docs

- [x] `riscv64-instruction-set` (short/long forms, relaxation order),
      `x86_64-instruction-set` (rel8, imm8, `mov_imm`, disp8), `linker`
      pipeline topic where relaxation is listed (`mfb spec linker pipeline`).
      (Also the x86 *Frame order* bullet, whose "still `disp32`" note was
      waiting for this letter.)
- [x] `.ai/arch-abi.md` riscv64 relaxation entry: two passes now (grow, then hops).
      (Plus a new x86-64 short-encodings entry: value-dependent sizes, the
      `xor`/`mov r32` traps, constant-skip expansions, unwind offsets.)

Acceptance: specs render. Check: `cargo test --bin mfb spec` → pass (est. 2 min).
  Measured: `cargo test --bin mfb spec` → `73 passed; 0 failed`.
Commit: `2a44ae813`

## Validation Plan (closes plan-171)

- Tests: every letter's unit tests and `rt_codegen_forms`; levels-agree.
- Coverage: per-target `.ncodesum` goldens moved only on the predicted targets
  (classify `git status --porcelain` by target infix).
- Runtime proof, all five targets, once at the end of the family: macOS
  acceptance; `linux-runtime-proof.sh` on 2223 (aarch64), 2227/2228 (x86_64),
  2229/2232 (riscv64); Windows fixtures on box 206.
- Doc sync: every letter's Phase-docs; `mfb man optimizations`.
- Final gate (once): `cargo test --no-fail-fast > /tmp/171k.log 2>&1; echo EXIT=$?` → `EXIT=0`; `grep -c '^failures:' /tmp/171k.log` → 0; `bash scripts/artifact-gate.sh target/release/mfb all` → `0 diff(s)` (est. 90 min).
  Run instead under the owner's gate list (2026-11-02; the whole-package
  `cargo test` is the batch gate's): see *Gate record* below.

### Gate record (2026-11-02, code at `2a44ae813`; later commits are docs only)

- `bash scripts/test-fast.sh` → `test-fast: ok` (fmt, check, build, skips, tests).
- `cargo test --bin mfb` → `6513 passed; 0 failed; 5 ignored`.
- `cargo test --test rt_codegen_forms --test rt_regalloc_levels_agree --test
  codegen_win64_fp_callee_saved --test codegen_win64_entry_seed_scratch --test
  codegen_win64_entry_stack_balance --test codegen_win64_app_resource_path
  --test codegen_win64_host_paths --test cli_win_app_term_fidelity --test
  codegen_helper_scratch_release --test codegen_return_interior_temp_drop
  --test codegen_riscv64_v128_rvv --test file_size_budget` → every binary `ok`
  (25, 14, 3, 2, 1, 3, 1, 11, 12, 5, 1, 35 passed).
- Encoder and relaxation units: `cargo test --bin mfb -- x86_64::encode
  riscv64` → `391 passed; 0 failed`; `cargo test --bin mfb spec` → 73 passed.
- `bash tools/x86-pool-check/run.sh` → `599052 runs, 0 wrong`.
- `bash scripts/artifact-gate.sh target/release/mfb all` → `1749 tests, 1980
  build(s), 2484 golden(s) checked, 0 diff(s)` (start: the same, 0 diffs).
- `bash scripts/test-accept.sh target/release/mfb /tmp/171k-accept` → `acceptance tests passed (1784 test(s) ran)`.
- Runtime: Phase 2 and Phase 3 above. Not run here: 2223 (aarch64 — plan-171-K
  changes no AArch64 code, `git diff 6d4ae1696 -- src/arch/aarch64` → empty,
  and H/I/J's proofs stand) and 2228 (down); census/benchmark deferred to the
  parent's batch gate (owner directive 2026-10-31).

## Open Decisions

1. x86 `disp8` — **recommend including it** (every stack access shrinks by 3
   bytes) vs. deferring for plan-169 churn; it is a pure encoding change and
   plan-169 only requires prologue length bounds, which shrink.

## Corrections

1. **Phase 1 measured the linked binaries, not `-nobj`.** `-nobj` is the OS
   object plan (no byte offsets), and the `-ncode` dump is taken before
   relaxation and encoding, so neither holds a branch distance. The census
   decodes the executable segment of each linked ELF instead:
   `/tmp/171k-tools/rvcensus.py` (B-type `+8` followed by `jal zero` = a long
   branch, its reach read from the `jal`) and `x86census.py` (llvm `objdump`
   over the segment wrapped in an ELF relocatable). Both are one-off probes, so
   they stay in `/tmp` (AGENTS.md). Figures in §2.
2. **Phase 1's check counted itself.** `grep -c UNMEASURED
   planning/plan-171-K-*.md` matches the acceptance line that names the word, so
   it can never be 0; the check is now scoped to §2 (`sed -n '/^## 2/,/^## 3/p' …
   | grep -c UNMEASURED` → 0).
3. **The rv64 grow pass runs again after the hop pass.** An island moves code,
   so it can push a short branch out of B-type reach; `relax_rv64_branches` runs
   grow, then hops, then grow again, and hops again if anything grew, until
   neither changes anything. Both only add bytes, so the loop ends.
4. **The rv64 boundaries are +4092 and −4096, not ±4094/±4096.** Every rv64
   instruction is a 4-byte word, so a displacement is a multiple of 4; the B-type
   reach −4096…4094 admits +4092 and −4096 at the extremes, and the tests pin
   those and the next word out (+4096, −4100) growing to long, for `rv.br` and
   for `tbz` (whose branch word is 4 bytes in).
5. **32 existing x86 encoder tests pinned the old fixed-size forms**
   (`81 id`, `disp32`, `movabs`, unwind offsets after `disp32` saves). Each was
   re-pinned to the bytes the encoder now emits only after both byte strings
   were decoded by llvm `objdump` to the same instructions modulo the plan's own
   choices (`/tmp/171k-tools/fixtests.py`; `mov eax, 1` and `movabs rax, 1` set
   the same 64 bits): the plan's §1 is the spec that disproves the old bytes. The
   unwind offsets follow from the same shorter saves (`mov [rsp+0x20], r12` is
   5 bytes: `sub rsp, 136` 7 bytes, then saves end at 12 and 17).
   `relax.rs:in_range_jumps_are_left_untouched` asserted byte identity of an
   in-range plan; the hop pass still inserts nothing (its length assertion
   stays), and the one disproved line now asserts the `rv.br` became one `beq`.
6. **One vocabulary for both ISAs:** the x86 long form is `form = long`, not
   `near` (`encode_plan::FORM_FIELD`/`FORM_SHORT`/`FORM_LONG`, shared).
7. **Closing census (Phase 4), plan-171-A's baselines (`89a4dce2c`/`f5eb4b557`)
   → now (`2070b2ca4` compiler).** Instructions per program from the `-ncode`
   dumps (labels included), so plan-171-K's encodings — which change no `-ncode`
   op — are not in these numbers (its effect is in bytes: §2 and Correction 11):

| program | macos-aarch64 | linux-aarch64 | linux-x86_64 | linux-riscv64 |
|---|---|---|---|---|
| benchmark/language/mfb | 3,718,262 → 3,198,471 (-14.0 %) | 3,718,028 → 3,198,290 (-14.0 %) | 4,405,904 → 3,340,727 (-24.2 %) | 0 → 3,939,714 |
| examples/ai_chat | 207,452 → 190,884 (-8.0 %) | 207,565 → 191,006 (-8.0 %) | 246,298 → 199,091 (-19.2 %) | 214,529 → 213,083 (-0.7 %) |
| examples/brogue | 554,917 → 495,752 (-10.7 %) | 555,179 → 496,023 (-10.7 %) | 745,548 → 527,835 (-29.2 %) | 558,282 → 552,453 (-1.0 %) |
| examples/browser/app | 701,824 → 0 (-100.0 %) | 701,102 → 0 (-100.0 %) | 843,868 → 0 (-100.0 %) | 721,394 → 0 (-100.0 %) |
| examples/canvas-demo | 7,131,968 → 6,792,383 (-4.8 %) | 7,127,163 → 6,787,580 (-4.8 %) | 7,983,468 → 6,993,667 (-12.4 %) | — |
| examples/canvas/fire | 816,076 → 664,608 (-18.6 %) | 814,218 → 663,269 (-18.5 %) | 983,431 → 697,324 (-29.1 %) | — |
| examples/canvas/fireworks | 819,075 → 667,820 (-18.5 %) | 817,217 → 666,481 (-18.4 %) | 986,928 → 701,322 (-28.9 %) | — |
| examples/canvas/fog | 824,712 → 673,183 (-18.4 %) | 822,854 → 671,844 (-18.4 %) | 992,778 → 706,163 (-28.9 %) | — |
| examples/canvas/rain | 813,101 → 661,650 (-18.6 %) | 811,243 → 660,311 (-18.6 %) | 980,256 → 694,456 (-29.2 %) | — |
| examples/debug | 16,288 → 15,178 (-6.8 %) | 16,590 → 15,489 (-6.6 %) | 19,781 → 16,562 (-16.3 %) | 17,188 → 17,163 (-0.1 %) |
| examples/dungeon | 948,173 → 776,315 (-18.1 %) | 946,437 → 775,099 (-18.1 %) | 1,146,071 → 814,885 (-28.9 %) | — |
| examples/fractals | 752,035 → 604,105 (-19.7 %) | 750,185 → 602,774 (-19.6 %) | 914,622 → 636,481 (-30.4 %) | — |
| examples/fractals-image | 865,007 → 700,788 (-19.0 %) | 863,157 → 699,457 (-19.0 %) | 1,049,242 → 737,571 (-29.7 %) | — |
| examples/hangman | 48,225 → 46,055 (-4.5 %) | 48,473 → 46,312 (-4.5 %) | 60,495 → 49,246 (-18.6 %) | 49,430 → 49,450 (+0.0 %) |
| examples/hello_input | 14,754 → 14,248 (-3.4 %) | 15,012 → 14,513 (-3.3 %) | 18,137 → 15,852 (-12.6 %) | 15,307 → 15,394 (+0.6 %) |
| examples/hello_world | 5,836 → 5,708 (-2.2 %) | 6,096 → 5,977 (-2.0 %) | 7,026 → 6,156 (-12.4 %) | 6,140 → 6,170 (+0.5 %) |
| examples/life | 87,665 → 82,671 (-5.7 %) | 87,912 → 82,927 (-5.7 %) | 105,481 → 89,394 (-15.3 %) | 89,540 → 88,655 (-1.0 %) |
| examples/money-demo | 339,214 → 307,767 (-9.3 %) | 339,461 → 308,023 (-9.3 %) | 396,076 → 318,526 (-19.6 %) | 350,762 → 347,844 (-0.8 %) |
| examples/network-client | 38,108 → 35,853 (-5.9 %) | 37,410 → 35,153 (-6.0 %) | 41,840 → 36,501 (-12.8 %) | 38,736 → 38,336 (-1.0 %) |
| examples/network-server | 265,222 → 228,221 (-14.0 %) | 263,810 → 226,544 (-14.1 %) | 315,842 → 235,246 (-25.5 %) | 272,628 → 288,347 (+5.8 %) |
| examples/snake | 61,907 → 57,456 (-7.2 %) | 62,154 → 57,712 (-7.1 %) | 76,425 → 61,787 (-19.2 %) | 63,634 → 62,971 (-1.0 %) |
| examples/sorts | 852,613 → 689,438 (-19.1 %) | 850,763 → 688,107 (-19.1 %) | 1,037,735 → 726,717 (-30.0 %) | — |
| examples/swat/canvas | 1,606,429 → 1,444,038 (-10.1 %) | 1,601,597 → 1,439,208 (-10.1 %) | 1,856,492 → 1,537,590 (-17.2 %) | — |
| examples/swat/tui | 77,115 → 71,209 (-7.7 %) | 77,362 → 71,465 (-7.6 %) | 95,070 → 76,649 (-19.4 %) | 80,097 → 79,176 (-1.1 %) |
| examples/tui-logo | 105,475 → 94,708 (-10.2 %) | 105,716 → 94,958 (-10.2 %) | 129,411 → 100,966 (-22.0 %) | 108,951 → 107,483 (-1.3 %) |
| examples/water | 885,488 → 723,755 (-18.3 %) | 880,564 → 718,832 (-18.4 %) | 1,061,288 → 756,893 (-28.7 %) | — |
| examples/weather | 1,579,384 → 1,366,135 (-13.5 %) | 1,573,530 → 1,360,272 (-13.6 %) | 1,849,619 → 1,415,107 (-23.5 %) | — |
| examples/wide-demo | 50,002 → 47,146 (-5.7 %) | 50,252 → 47,405 (-5.7 %) | 63,566 → 50,843 (-20.0 %) | 51,449 → 51,095 (-0.7 %) |
| examples/yaml-json | 162,607 → 125,790 (-22.6 %) | 162,866 → 126,058 (-22.6 %) | 184,809 → 131,271 (-29.0 %) | 171,755 → 152,653 (-11.1 %) |
| all (corpus) | 25,959,859 → 22,196,917 (-14.5 %) | 25,928,765 → 22,170,768 (-14.5 %) | 30,483,677 → 23,162,018 (-24.0 %) | 4,586,942 → 7,810,149 (+70.3 %) |

   `examples/browser/app` fails to build at the current tree on every target
   (bug-1153, `TYPE_MEMBER_NOT_VISIBLE: astrings.AttrSpan`, filed before this
   letter), so the corpus totals are not like for like; over the 56 projects
   that built at both ends: macos-aarch64 25,258,035 → 22,196,917 (−12.1 %),
   linux-aarch64 25,227,663 → 22,170,768 (−12.1 %), linux-x86_64 29,639,809 →
   23,162,018 (−21.9 %). linux-riscv64's baseline failed 13 projects (the
   benchmark and the canvas/app examples; 12 still do: riscv64 has no app mode),
   so its +70 % total is corpus growth; over the 43 projects built at both ends
   it is 3,865,548 → 3,870,435 (+0.1 %): riscv64 is outside H, I, J and G, and
   the 26 runtime functions every target gained since the baseline (`functions`
   327 → 353 in `network-server` on all four) are not offset there —
   `network-server` +5.8 % on riscv64 is that (`op:bl` +1,105, no source change
   since the baseline: `git diff --stat 89a4dce2c..HEAD -- examples/network-server`
   → empty).
8. **Why each remaining candidate class remains** (census totals, macos-aarch64 /
   linux-aarch64 / linux-x86_64 / linux-riscv64):
   - `cmp0_eq_branch` 112 / 64 / 1,018,940 / —, `cmp0_sign_branch` 44 / 62 /
     31,802 / —: AArch64, flags live after the branch (`*_flags_dead` → 0; B
     Correction 11 (a)); x86-64 has no compare-and-branch: `cmp_imm r, 0` is
     encoded as the 3-byte `test r, r` (B §4.5), so the `-ncode` shape is the
     final form.
   - `multi_bit_test` 3,640 / 3,654 / 3,207 / 493: a multi-bit mask feeding a
     zero test; `tst #imm` saves no instruction over `and #imm; cbz` (C §2.1,
     Open Decision 1 deferred).
   - `bool_diamond` 5,030 / 5,048 / 19 / 154, `select_*` (forms used, not
     candidates): D Correction 9 and E Correction 6 (diamonds whose arms are not
     both constants or moves; x86 float branches are `x86.j*`).
   - `match_chains` 1,276 / 1,260 / 999 / —: F Correction 7 (key → value maps,
     set-membership chains to one label, < 4 arms).
   - `movimm_feeds_logical_encodable` 421 / 453 / 315 / 47: hand-written
     physical bodies (C Correction 11 (b)); `_unencodable` 154 / 142 / 4,499 /
     1,727: masks the ISA cannot encode (C).
   - `ldr_pair_legal` 93,612 / 91,985, `str_pair_legal` 26,225 / 24,717 on
     AArch64: the save-area slots bug-1113 keeps single on purpose (a pair access
     loses store-to-load forwarding on M2, `6d61c78ef`; `pairing.rs:is_frame_slot`)
     — e.g. `life`'s `patternFor` prologue `stp x21, x22; str x23; str x24; str
     lr`; `pair_reject:range` 94,992: offsets past `imm7`. x86-64 and riscv64 have
     no pair access, so their pair metrics are not candidates.
   - `x86_alu3_mov` 48,003: two-address x86 needs the `mov` unless the op is an
     `add` (a `lea`, J R3/§4.3: 37,768 of them are `lea`s now); `x86_load_fold`
     56: J R7's leftovers where the loaded temporary is read twice or the base is
     the destination (J).
   - `set_then_branch` 1 / 1 / 1 / 0: `canvas::autoTimeout`'s `IF` (D
     Correction 11).
   - riscv64's rv.br forms: after plan-171-K, 0 long branches left within B-type
     reach in the 34-program binary corpus (`rvequiv.py`'s check, 34 glibc
     binaries → 0); x86-64: 0 `jcc rel32`, 0 `81 id` and 0 `disp32` operands that
     would fit the short form (`x86census.py` `*_fit8` → 0), and 22 `jmp rel32`
     that would fit — `br_table` entries, rel32 by design.
9. **Hand-written emitters.** Every form A–J adds runs from
   `route_function_through_mir`/`machine::finish`, which `lower_module` applies
   to every function (B Correction 5); the only exceptions are recorded by their
   letters: the AArch64 save pairs (by bug-1113's design) and C's encodable masks
   in hand-written bodies (Correction 8). plan-171-K's forms are chosen by the
   encoder and the target's relaxation pass over every function in the code
   plan, hand-written bodies included, which the binary census proves (the
   `*_fit8` → 0 and riscv64's 0 above count every byte of `.text`, runtime
   helpers and `_main` included).
10. **Closing-review findings** (no code changed for them; scope freeze):
    (a) `Backend::shared_exit_min_length` (H) is 3 on x86-64 because `jmp rel32`
    is 5 bytes; since plan-171-K a near shared exit is a 2-byte `jmp rel8`, so a
    2-instruction tail (`add rsp, imm8; ret`, 5 bytes) would now shrink code when
    the kept copy is near. Whether to share at 2 is a cost decision (the shared
    path pays a taken branch every run, H §3), left to the owner; the doc comment
    on the trait is still true (it states rel32).
    (b) x86 `[base + 0]` with a base other than rbp/r13 still carries a `disp8 0`
    (mod=01); mod=00 would save one more byte. J's `mem_sib` already does this
    for SIB forms; `mem_disp32` follows the plan's `disp8` rule. Not done
    (outside §1).
    (c) x86 `tbz`/`tbnz` on bits 0–7 use `test r/m64, imm32` (7 bytes); `test
    r/m8, imm8` is 3–4. Outside §1.
    (d) bug-1153 (browser/app build) is the one census build failure.
11. **Final figures, plan-171-K** (34 glibc programs, start compiler `6d4ae1696`
    → `2070b2ca4`): riscv64 `.text` 12,214,564 → 11,650,948 bytes (−4.6 %);
    x86-64 11,560,730 → 8,968,780 (−22.4 %). Decode equivalence of all 68
    binaries per ISA (glibc + musl) with the start compiler: riscv64
    (`rvequiv.py`) 68/68 with 0 mismatches, x86-64 (`x86equiv.py`) 68/68 with 0
    differing instructions. `tools/x86-pool-check/run.sh` executes the encoder's
    forms under Rosetta on every pool register: `599052 runs, 0 wrong`.
12. **No golden moved.** §3 predicted a diff in every `linux-riscv64`,
    `linux-x86_64` and `windows-x86_64` golden. The byte-identity goldens hash
    the `-ncode` dump (`.ncodesum`), which is taken before relaxation and
    encoding, and no `.ncode` op changes; `artifact-gate` → `0 diff(s)`. The
    encodings are covered instead by the decode-equivalence proofs (Correction
    11), the encoder units, `x86-pool-check` under Rosetta, and the runtime
    proofs.

## Summary

Distance-dependent forms are the only new mechanism (a grow-only fixpoint per
ISA); everything else is encoder-local. Phase 4 is where plan-171 proves, by
census, that the forms are actually used everywhere they apply.
