# plan-169-C: Win64 encoder scratch in frame slots, and plan-169 closeout

Last updated: 2026-11-01
Effort: large (3h–1d, including the final suite)
Depends on: plan-169-B

The x86-64 encoder expands several single instructions into short sequences that
need a temporary register, and it preserves that register with `push`/`pop`:
the high-half multiply behind overflow checks (`umulh`/`smulh`: `push rax;
push rdx; …; pop rdx; pop rax`), bit reversal (`rbit`), the ties-away float
conversion (`fcvtas_x_from_d`), the packed f64↔i64 conversions (`fcvtzs_v`,
`scvtf_v`), and variable shifts into `rcx` (`var_shift`, `var_shift_w`). Each
`push` moves `rsp` for a few instructions. A debugger or profiler stop inside one
of those windows, or a divide fault raised there, unwinds frame `#0` with the
wrong `rsp` and loses the chain. In hot arithmetic (every overflow-checked
multiply) these windows are common.

This sub-plan makes the encoder save its scratch to a **reserved slot in the
frame** on Win64 instead, so `rsp` never moves in a body. Then it closes plan-169:
documentation and the full suite. The outcome: on box 206, twenty consecutive
gdb attaches to a busy program all give backtraces that reach `_main`.

References: plan-169-A, plan-169-B, `src/arch/x86_64/encode/emitter.rs`.

## Prerequisites

The prerequisites are stated in plan-169-A. In addition:

| Must be true | Command | Status |
|---|---|---|
| plan-169-B is complete | `ls planning/plan-169-B-*` → no match (archived) | MET in substance (2026-11-01, Correction 1): `grep -c '^- \[ \]' planning/plan-169-B-*.md` → 0; merged into this base (17d85cc73) |

## 1. Goal

- On Win64 no function changes `rsp` outside its prologue and epilogues: the
  census reports 0 `push` windows and 0 `sub` windows.
- Twenty attaches on box 206 to `debug 3000 20000` (the `--debug -O0` example)
  each give a backtrace that reaches `_main` with only `kernel32`/`ntdll` frames
  past it and no `??` (plan-169-A §1: `_main` is not the outermost frame).
- The full suite passes once.

### Non-goals (explicit constraints)

- linux-x86_64 keeps its encoding (SysV has no unwind-table requirement in this
  plan): the slot form is Win64 only. linux-x86_64 `.ncode` unchanged.
- No change to arithmetic results or error behavior.

## 2. Current State

Encoder sites that `push`/`pop`, all in `src/arch/x86_64/encode/emitter.rs`
(`grep -n "push rax\|0x50 + \|push rcx\|enc_push_reg(scratch)" src/arch/x86_64/encode/emitter.rs`
→ 9 hits), by match arm or function:

| Site | Pushes | Max qwords live |
|---|---|---|
| `"rbit"` arm | `rax`, `rdx` | 2 |
| `"umulh" \| "smulh"` arm | `rax`, `rdx` (each skipped when it is `dst`) | 2 |
| `"fcvtas_x_from_d"` arm | `rax` or `rcx` (whichever is not `dst`) | 1 |
| `"fcvtzs_v"` arm | `rax`, `rdx` | 2 |
| `"scvtf_v"` arm | `rax`, `rdx` | 2 |
| `fn var_shift`, `dst == rcx` path | scratch | 1 |
| `fn var_shift`, other path | `rcx` | 1 |
| `fn var_shift_w`, `dst == rcx` path | scratch | 1 |
| `fn var_shift_w`, other path | `rcx` | 1 |

So a 16-byte slot covers every site. The encoder sees one instruction at a time
and knows nothing about the frame.

**Reads through `rsp` inside a window.** At least one site reads its own saved
value back through `rsp` while the push is live: `var_shift`'s non-`rcx` path,
when `value` is `rcx`, reloads the preserved `rcx` from `[rsp]` (`mov dst,
[rsp]`, comment "reload the preserved copy from [rsp]"; `var_shift_w` has the
same form). In the slot form that read must become `[rsp+slot]`. Phase 1 lists
every `rsp`-relative read inside a push window, at every site.

**Hand-built functions.** `_main` (`src/codegen/engine/function/entry.rs`), the
app-mode functions (`src/target/win_x86_64/app/mod.rs`), and the hand-built
trampolines (plan-169-A §2) do not pass through `finalize_frame`, so §3 step 1
never annotates them. Any pushing op they contain would keep its `push`.

### Measured populations

| What | Count | Command |
|---|---|---|
| Call-free `push` windows on Windows | 8730 | `p169-windows.py` (plan-169-A Appendix) (plan-169-A census + brogue, dungeon, life) |
| `push`/`pop` instructions in the 26-fixture census | 16582 | `p169-bodyrsp.py` (plan-169-A Appendix) "push/pop" |
| Encoder `push`/`pop` sites | 9 | the grep above |
| Frameless functions that would need a frame to hold a slot | dungeon 23 of 555, brogue 3 of 249 (upper bound: only those that use a pushing instruction) | `p169-frames.py` (plan-169-A Appendix) "frameless" |

### Verified properties

- UNVERIFIED: which frameless functions use a pushing instruction (they gain a
  small frame). Phase 1 measures it.
- UNVERIFIED: which hand-built Windows functions use a pushing instruction.
  Phase 1 measures it.

## 3. Design Overview

1. `finalize_frame` (Win64) scans the body for instructions the encoder expands
   with a scratch push (a fixed list of ops, owned next to the encoder), and if
   any exist reserves a 16-byte scratch slot (two qwords) in the frame and
   annotates each such instruction with `scratch=<offset>`.
2. The encoder, when an instruction carries `scratch=`, saves and restores the
   temporary with `mov [rsp+offset], reg` / `mov reg, [rsp+offset]` instead of
   `push`/`pop`. Without the field (every non-Win64 target) it encodes as today.
3. A function that was frameless but uses such an instruction gets a minimal
   frame (it now moves `rsp` in a prologue, and A's tables describe it).
4. A hand-built Win64 function that uses such an instruction reserves the slot
   in its own frame and annotates the instruction itself, through the same
   helper `finalize_frame` uses.
5. **Guard.** On Win64, the encoder errors (naming the function) on a pushing
   instruction with no `scratch=` field. This completes the plan-169-A/B guard:
   after C, any body `rsp` change other than an epilogue is an error on Win64,
   so a function nobody annotated cannot reach the image. Without it, a missed
   hand-built function would keep its `push` and the census would be the only
   thing to notice.

**Correctness risk**: the slot must not alias a live slot (it is reserved, not
reused), the restore must come back to the same register, and every read of a
saved value through `[rsp]` inside a window (§2) must be redirected to the slot;
the encoder tests cover each of the 9 sites. Expected diffs: Windows `.ncode` of every function
using a pushing instruction (most functions with an overflow-checked multiply).

## Phases

> **NOTE: keep the checkboxes current as you go.** Tick `- [x]` in the same
> commit as the work. Use `- [~]` for partial work, and mark moot tasks
> `- [x] ~~text~~ (moot: <evidence>)`. Fill each `Commit:` line when the phase
> lands. **An unticked box means NOT DONE.**

### Phase 1: The pushing-op list

- [x] List the code ops whose encoding reaches each of the 9 sites (read each
      site's match arm); put the list beside the encoder as a function
      (`needs_scratch_slot(op)`). The sites are 12, not 9 (Correction 2):
      `src/arch/x86_64/encode/emitter/scratch.rs:scratch_slot_bytes(op)` (bytes,
      not a bool: 8 for `fcvtas_x_from_d` and the variable shifts `rorv`/`lslv`/
      `lsrv`/`asrv`/`rorv_w`; 16 for `rbit`, `umulh`/`smulh`, `fcvtzs_v`/
      `scvtf_v`, `udiv`/`sdiv`; 24 for `rep_stosb_zero`), and
      `stack_form_moves_rsp(instruction)`, the register-aware form the guard uses
      (a `udiv`/`sdiv` pushes only when its dividend is rax with the quotient
      elsewhere, or its divisor is rax/rdx).
- [x] Measure which frameless Windows functions use one; record the count.
      `python3 /tmp/169c/pushops.py` over the windows `-ncode` of the 62 corpus
      programs (`/tmp/169c/ncode-corpus.sh`: byte-identity fixtures, Windows-golden
      fixtures, examples) at 17d85cc73: 1316 functions hold a listed op, **1**
      frameless: `_mfb_arena_fill_zero` (`rep_stosb_zero`), the function 169-A found
      without a `.pdata` entry. After Phase 2: 0 frameless (it gets a 32-byte frame).
- [x] Measure which hand-built Windows functions use one; record each with its
      source site. Same probe, functions whose listed op carries no slot after
      Phase 2: **3** — `_main` and `_mfb_macapp_program` (`udiv r10, rsi, r9`:
      `emit_mkstemps`'s `unsigned_divide_registers(mfb_arg(1), mfb_arg(2),
      mfb_arg(3))`, `win_x86_64/code.rs`) and `_mfb_winapp_wndproc` (`sdiv`s from
      `win_x86_64/app/mouse.rs`'s `signed_divide_registers`, plus a `udiv rdi, rbx,
      rsi`). Every one divides fixed registers clear of rax/rdx, so its expansion
      pushes nothing (`stack_form_moves_rsp` false); none needs a slot (Phase 2).
- [x] List every `rsp`-relative access inside a push window, per site (the
      `var_shift`/`var_shift_w` `[rsp]` reload is one); record it here.
      Four: `var_shift` and `var_shift_w` (non-rcx path, `value == rcx`: `mov dst,
      [rsp]`); `umulh`/`smulh` with `rhs == rax` (`sub rsp, 8; mov [rsp], rhs; …;
      mul qword [rsp]; add rsp, 8`); `div_seq` (`sub rsp, 8; mov [rsp], rax` for the
      dividend, `sub rsp, 8; mov [rsp], rhs; …; div qword [rsp]` for an aliasing
      divisor, `mov rax, [rsp]` back). `rep_stosb_zero` moves its operands through
      the stack by push/pop (`push base; push count; pop rcx; pop rdi`).

Acceptance: the list covers every site. **MET.**
  Check: a test that encodes each listed op without a slot on Win64 and finds a
  `push` (est. 2 min). `encode::tests::scratch::every_listed_op_pushes_without_a_slot_and_saves_to_it_with_one`
  (all 14 ops: push or `sub rsp` first without a slot, `mov [rsp+16], r` first
  with one). Every `push`/`pop`/`sub rsp` byte the x86-64 emitter can produce
  outside `sub_sp`/`add_sp` is in those 12 sites (`grep -n
  "0x50\|0x58\|enc_alu_imm32(5, 4\|enc_push_reg" src/arch/x86_64/encode/emitter/*.rs`).
Commit: 0f7e5f5c8 (with Phase 2)

### Phase 2: Slots

- [x] `vreg_frame.rs`: reserve the slot and annotate (Win64).
      `finalize_frame_of`: `scratch_slot_bytes(instructions)` (the most any one
      instruction needs, via the new `Backend::scratch_slot_bytes`, 0 except
      `Win64Backend`) goes above the locals (and above any access past
      `local_stack_size`); the frame total includes it, so a frameless leaf gets a
      frame; after `machine::finish`, `annotate_scratch(instructions, offset)`
      writes `scratch_slot=<offset>` (Correction 3: not `scratch=`) on each listed
      op.
- [x] `emitter.rs`: the 9 sites use the slot when annotated, including every
      in-window `rsp`-relative access from Phase 1. All 12 (`Spill::{Push,Slot}`
      in `emitter/scratch.rs`): saves/restores become `mov [rsp+slot+8*i], r` /
      `mov r, [rsp+slot+8*i]` (disp8 when it fits); the `[rsp]` reloads read the
      slot; `div_seq` stages dividend and divisor in qwords 0 and 1 and divides
      from `[rsp+slot+8]`; `umulh` with `rhs == rax` multiplies in place (`mul lhs`,
      rax already holding rhs) instead of staging; `rep_stosb_zero` takes rdi/rcx
      from the register or, when the operand is rax/rcx/rdi, from its slot copy.
      The push form is byte-for-byte unchanged except the bug of Correction 4.
- [x] ~~The hand-built functions from Phase 1 reserve and annotate their slot.~~
      (moot: the 3 hand-built functions' listed ops are `udiv`/`sdiv` on fixed
      registers clear of rax/rdx, whose expansion pushes nothing — Phase 1; the
      guard below would reject one that did, by name, and every corpus program
      builds: `/tmp/169c/exebuild.sh` → 89 built, the same 6 as at the base fail
      for reasons unrelated to codegen. `annotate_scratch` is the helper such a
      frame would call, `.ai/arch-abi.md`.)
- [x] `emitter.rs`: on Win64, a pushing instruction without `scratch=` is an
      error naming the function (§3 step 5). In the shared driver's Win64 body
      check (`encode_plan.rs:prologue_run_length`) through the new
      `InstructionEncoder::moves_sp_without_scratch_slot` (x86-64: no
      `scratch_slot` field and `stack_form_moves_rsp`): "function '…' has a
      'umulh' (instruction N) with no frame scratch slot …".
- [x] Tests: each site's slot form decodes to the same arithmetic (encoder tests
      comparing results on sample operands via the existing x86 test harness),
      including `var_shift`/`var_shift_w` with `value == rcx` (the `[rsp]`
      reload); and the guard fires on Win64 and not on linux-x86_64.
      There is no in-tree x86 execution harness (the encoder tests are byte-exact),
      so: byte-exact tests in `src/arch/x86_64/encode/tests/scratch.rs` (4 tests:
      the listed-op sweep, a division clear of rax/rdx ignoring its slot, 7
      push/slot byte pairs incl. the `lslv`/`rorv_w` rcx reloads, the staged
      divisor and `rep_stosb_zero`, a disp32 slot; the guard on Win64 and the push
      form on linux) and `vreg_frame/tests/win64.rs:a_win64_body_with_a_borrowing_op_reserves_and_names_a_scratch_slot`
      (frameless leaf → 16-byte frame, `scratch_slot=0`; framed → above the
      locals; no other backend). The arithmetic was proved by a Rosetta
      differential (`/tmp/169c/rosetta/diff.c`+`run.S`, x86-64 under Rosetta on
      this Mac): every listed op over 9 GPRs (4 xmm) per operand, slot 16 and
      4096, push form vs slot form, 4 random register states each → `54112 runs,
      0 differ` (all 16 GPRs incl. rsp, all 16 xmm, and the zeroed buffer); a
      planted one-instruction difference is caught (`8 runs, 8 differ`). `cargo
      test --release --bin mfb -- encode::tests::scratch vreg_frame::tests::win64`
      → 8 passed.

Acceptance: no Windows `push` window remains. **MET.**
  Check: `p169-windows.py` (plan-169-A Appendix) over a fresh Windows census →
  `('push', 'no-call') 0` (est. 5 min). The census (`/tmp/169c/p169-census.sh`,
  the 27 building byte-identity fixtures `--debug`, plus brogue, dungeon, life):
  new → no `('push', …)` or `('sub', …)` row at all, `distinct functions with
  only call-free windows: 0`, `p169-bodyrsp.py` push/pop total **0**; the start
  compiler (17d85cc73) → `('push', 'no-call') 6649`, `('sub', 'no-call') 19` (the
  staged `umulh`/`div_seq` operands), push/pop total 43154.
Commit: 0f7e5f5c8, clippy d61f8a506

### Phase 3: Proof and docs

- [x] Box 206: twenty gdb attaches to `debug 3000 20000` (`--debug -O0`), each
      `bt` reaching `_main` with only `kernel32`/`ntdll` frames past it and no
      `??`. Record the count. `attach20.ps1` (`C:\Users\test\p169c`: start the
      `.exe`, then 20 × `gdb -batch -p <pid> -ex "set backtrace past-entry on" -ex
      "thread apply 1 bt"`), judged by `/tmp/169c/dbg/judge.py`: **20 of 20** reach
      `_main`, then `KERNEL32!BaseThreadInitThunk`, `ntdll!RtlUserThreadStart` and
      the terminating `0x0` (plan-169-A Phase 4), frame `#0` `isPrime` every time.
      The start compiler's `.exe` also gives 20 of 20 (Correction 5), so the
      discriminating proof stops **inside** an expansion: a breakpoint on the
      instruction between the saves and the restores, gdb `bt` and dbghelp
      `StackWalk64` (169-A's `walk.exe`) on the same stop (`win.ps1`):
      ```
      base isPrime+0xf0 (imul inside push rax/push rdx):
        #0 _mfb_fn_isPrime  #1 0x0000000000bfd5f8 in ??  #2 0x0000000120000000 in ??
        #3 _mfb_fn_countPrimes … #7 _main, KERNEL32, ntdll, 0x0
        StackWalk64: #1 ??+0x885f7fd348 (no .pdata entry), #2 ??+0x20fbca00000 (no .pdata entry)
      new isPrime+0xfe (imul between the slot stores and loads):
        #0 _mfb_fn_isPrime #1 _mfb_fn_countPrimes #2 _mfb_fn_runRound #3 _mfb_fn_runRounds
        #4 _mfb_fn_main #5 _main #6 KERNEL32!BaseThreadInitThunk #7 ntdll!RtlUserThreadStart #8 0x0
        StackWalk64: +0x1e3c, +0x23de, +0x2884, +0x6b01, +0x135a4, +0x1400,
                     kernel32!BaseThreadInitThunk+0x17, ntdll!RtlUserThreadStart+0x2c
      base _mfb_arena_fill_zero+0x11 (rep stosb): #0 _mfb_arena_fill_zero #1 0x0 in ??
        StackWalk64: #0 debug_base+0x1f7d5 (no .pdata entry), and nothing more
      new _mfb_arena_fill_zero+0x24 (rep stosb): #0 _mfb_arena_fill_zero #1 _mfb_arena_free
        #2 _mfb_rt_drop_owned_string #3 _mfb_fn_main #4 _main #5 KERNEL32 #6 ntdll #7 0x0
        StackWalk64: +0x1fb14, +0x1f554, +0x4253a, +0x126fc, +0x1400, kernel32, ntdll
      ```
      Unwind cross-check (169-A's `/tmp/169a/xcheck.py`) over the 30 census
      `.exe`s: new → 3424 functions move `rsp`, **3424** entries, 0 bad; start
      compiler → 3394 entries, 30 bad (`_mfb_arena_fill_zero` in each). `debug.exe`
      alone: `functions 77, moving rsp 76, entries 76, checked 76, bad 0`.
- [x] Update `mfb man debug backtraces`: remove "Windows: only the innermost
      frames", show the full Windows chain, and make the Windows attach script
      print the full `bt` (not `bt 1`). Re-run
      `bash scripts/man-debug-examples.sh target/release/mfb windows` → all pass.
      `src/docs/man/debug-external/02_backtraces.md` (the topic is `mfb man
      debug-external backtraces`): the chain ends at `_main` on Windows too, a
      paragraph on `set backtrace past-entry on`, `frame 2`, the attach sample from
      box 206. `man-debug-examples.sh … windows` → `8 passed, 0 failed`
      (2026-11-01, at 0f7e5f5c8's code). The profiler page's `bt 1` samples frame
      `#0` by design and stays.
- [x] `mfb spec linker windows-x86_64`: frames are fixed; encoder scratch uses a
      frame slot on Win64. `src/docs/spec/linker/10_windows-x86_64.md` (the list,
      the slot above the locals, the `scratch_slot` field, the build error), and
      `.ai/arch-abi.md` (extend the list when adding a pushing expansion).
- [x] Artifact gate: diffs only in Windows `.ncodesum` goldens; one objdump per
      fixture confirms the slot form; re-pin with proof. `bash
      scripts/artifact-gate.sh target/release/mfb all` → `1741 tests, 1972
      build(s), 2474 golden(s) checked, 42 diff(s)`, every one a
      `windows-x86_64[.app]` sum. Each classified against 17d85cc73 by
      `/tmp/169c/classify.sh` (builds both `-ncode`s exactly as the gate does) →
      `/tmp/169c/normcmp.py`, which undoes exactly the intended change (drop the
      `scratch_slot` field; let the frame grow by the slot: `stackSize`, the frame's
      `sub_sp`/`add_sp`, incoming-argument offsets by the same delta; a frameless
      function may gain one `sub_sp`/`add_sp` pair): **42 of 42 residual 0**
      (7442 `scratch_slot` fields, 1303 frames grown, 42 frameless functions given
      a frame — `_mfb_arena_fill_zero` in each program). The `-ncode` is the
      objdump-equivalent here (it is what the encoder reads); the slot form's
      machine code is checked on `debug.exe` above. Re-pinned the 42 sums
      (`/tmp/169c/regen.sh`, 8b6ebcdd7 with the 4-point proof); re-run → `1741 tests,
      1972 build(s), 2474 golden(s) checked, 0 diff(s)`.

Acceptance: 20 of 20 attaches reach `_main` with only system-DLL frames past
it. **MET** (and the in-expansion stops above, which fail at the base).
  Check: the 206 loop (est. 5 min).
Commit: 41eaf641d (docs); goldens 8b6ebcdd7; transcripts in the plan commit after bdd1858ac

### Phase 4: plan-169 closeout (full suite, once)

- [x] `rustup run 1.96.0 cargo fmt --all --check` → clean;
      `cargo clippy --all-targets` → exit 0. Both at d61f8a506 (clippy's two new
      warnings in the slot forms fixed there; the rest are pre-existing, none in a
      file this plan added).
- [x] Byte-identity of non-Windows output: the plan-166-A identity loop
      restricted to `macos-aarch64 linux-aarch64 linux-x86_64 linux-riscv64`
      against a release build of plan-169's base commit → no diff. Against this
      plan's start (17d85cc73, which holds A and B; Correction 8), over the whole
      62-program corpus × 4 targets (`/tmp/169c/ident.sh`: each `build/` compared
      byte for byte): **350 SAME, 0 DIFF, 0 exit-code mismatch**, 30 that build
      with neither compiler (`NOBUILD`, the examples and fixtures that fail at the
      base too). The artifact gate agrees: its 42 diffs were all
      `windows-x86_64`.
- [x] ~~Full suite once: `cargo test --no-fail-fast > /tmp/plan169-run.log 2>&1;
      echo EXIT=$?` → `EXIT=0`, `grep -c '^failures:'` → 0 (est. ~85 min,
      measured for plan-166 on this host; the only check that covers every runtime
      test's executable).~~ (moot by owner directive — Correction 8; the gate set
      that replaces it is recorded below, all green.)
- [x] Archive `plan-169-C` (A and B are archived as they complete). A, B and C
      moved to `planning/completed/` in the last commit of this plan (B and A had
      not been archived; every box of all three is resolved).

Acceptance: every check in this phase passes as stated. **MET.**
Commit: the plan commit after bdd1858ac; archive in the commit after it

## Validation Plan

- Tests: Phase 1–2 encoder and frame tests.
- Runtime proof: Phase 3's 20-attach loop on box 206.
- Doc sync: Phase 3 (`mfb man debug backtraces`, spec).
- Final gate: Phase 4.

Gate record (2026-11-01, at bdd1858ac's code; the goldens at 8b6ebcdd7):

- [x] `bash scripts/test-fast.sh` → `test-fast: ok` (fmt, check, build, skips,
      tests: 14 suites, 7115 passed, 0 failed). The first run failed one unit
      test, `integer_edges::a_32_bit_rotate_of_rcx_into_an_extended_register_reloads_the_saved_copy`,
      which pinned the bug of Correction 4 (corrected in bdd1858ac).
- [x] `cargo test --release --bin mfb` → 6419 passed, 0 failed, 5 ignored.
- [x] Targeted: `cargo test --release --test codegen_win64_entry_stack_balance
      --test codegen_win64_entry_seed_scratch --test codegen_win64_app_resource_path
      --test codegen_win64_fp_callee_saved --test codegen_win64_host_paths --test
      rt_codegen_forms --test rt_regalloc_levels_agree --test file_size_budget
      --test cli_process_windows_build --test cli_windows_console_utf8 --test
      cli_windows_winsock_startup --test codegen_canvas_thread_entry_saves_rbp
      --test codegen_thread_c_return_x86_64` → all 13 ok (rt_codegen_forms 22,
      rt_regalloc_levels_agree 9, file_size_budget 35). The encoder/PE/unwind
      tests are unit tests in the `--bin mfb` run.
- [x] `bash scripts/artifact-gate.sh target/release/mfb all` → `1741 tests, 1972
      build(s), 2474 golden(s) checked, 0 diff(s)` after the re-pin (Phase 3).
- [x] `bash scripts/test-accept.sh target/release/mfb /tmp/169c/accept-out` →
      `acceptance tests passed (1776 test(s) ran)`.
- [x] Box 206: Phase 3's 20-attach loop and in-expansion gdb/StackWalk64 stops,
      `man-debug-examples.sh … windows` 8/0, and rt-behavior base vs new: the
      279 programs plan-169-B ran plus every `arithmetic`/`math`/`vector`/
      `conversions` fixture (332 listed, 330 build with both compilers;
      `/tmp/169c/rt/b.sh`, `runall.ps1`: empty stdin, 20 s cap, stdout+stderr+exit
      compared with `Thread: 0x…` normalized) → 327 identical on the first pass;
      `threads/bug221_transfer_accept_named_args`, `thread-transfer-bidirectional-rt`
      and `thread-worker-state-send-rt` vary run to run under both compilers
      (`rerun.ps1`, 6 runs each: the modal output is the base's; 25 runs of
      `thread-transfer-bidirectional-rt`: base 21/3/1, new 20/4/1 over the same
      three outputs), and `tcp/tcp-poll-list-rt` times out under both.
- [x] Census: plan-169-A's `p169-census.sh` re-run, recorded in plan-169-A's
      gate record (push/pop 23380 → 0, no window of any kind, every `rsp`-moving
      function has a `.pdata` entry).
- [~] Benchmark: deferred to the parent's batch gate (owner directive
      2026-10-31). `_mfb_arena_fill_zero` now allocates a 32-byte frame per call,
      and each slot save is a 5-byte `mov` for a 1-byte `push`.

## Open Decisions

- None beyond plan-169-A's.

## Corrections

1. **Prerequisite (plan-169-B complete) read as met although B is not archived.**
   Every box of B is resolved (`grep -c '^- \[ \]'` → 0), its two `[~]` are the
   parent's batch gate by owner directive (2026-10-31), and the parent merged it
   into this base (17d85cc73) and directed this plan to build on it.
2. **12 encoder sites, not 9, and up to 24 bytes, not 16** (`grep -n
   "0x50\|0x58\|enc_alu_imm32(5, 4\|enc_push_reg"
   src/arch/x86_64/encode/emitter/*.rs`). §2 missed `div_seq`'s two `sub rsp, 8`
   windows (a dividend on rax kept, an aliasing divisor staged — the "divide
   fault raised there" case), `umulh`'s own `sub rsp, 8` staging of an `rhs` on
   rax (a third live qword), and `rep_stosb_zero` (plan-183-A, after this plan was
   written: five pushes, three live — the push/pop `_mfb_arena_fill_zero` plan-169-A
   found without a `.pdata` entry). The slot form stages `umulh`'s rhs nowhere (it
   multiplies rax in place), so the most any op needs is 24 bytes
   (`rep_stosb_zero`'s rax, rcx, rdi); the slot is sized per function by the list
   (8, 16 or 24 bytes, the frame rounded to 16 as before).
3. **The field is `scratch_slot`, not `scratch`.** `scratch` is a register field
   (riscv64's bit-test register, `regalloc::analysis::DEF_FIELDS`), so
   `CodeInstruction::field` panicked on the offset text (bug-721's guard) and the
   allocator would have read it as a register.
4. **A real bug the plan needed fixed: the 32-bit variable shift's `[rsp]` reload
   into r8–r15 read `[r12]`.** `var_shift_w`'s `mov r32, [rsp]` set REX.B for an
   extended `dst`; `dst` is the ModRM reg field (REX.R), and REX.B extends the SIB
   base, so `41 8B 0C 24` is `mov ecx, [r12]` (objdump), not `mov r9d, [rsp]`.
   Reached when a `rorv_w`'s value sits in rcx (the residual scratch mapping) and
   its result in r8–r15, on every x86-64 target; no golden holds the shape (the
   artifact gate moved no linux sum). Fixed in 0f7e5f5c8 (both forms emit REX.R);
   the coverage test that pinned the wrong bytes is corrected with its 4-point
   proof in bdd1858ac.
5. **The 20-attach check does not discriminate.** The start compiler's `.exe`
   also gives 20 of 20 (`attach-base.txt`): an expansion is a few instructions of
   the hot loop, so a random attach rarely lands in one. Phase 3 adds the
   discriminating proof, a breakpoint inside an expansion (`isPrime`'s `smulh`,
   `_mfb_arena_fill_zero`'s `rep stosb`), which breaks at the base and walks to
   `_main` now, under gdb and `StackWalk64`.
6. **Hand-built functions need no slot today, and the guard is register-aware.**
   Reservation in `finalize_frame` is per op (registers are not chosen yet), but
   the encoder guard asks whether this instruction's push form would move `rsp`
   (`stack_form_moves_rsp`): a `udiv`/`sdiv` clear of rax/rdx pushes nothing.
   The 3 hand-built functions holding a listed op hold only such divisions
   (Phase 1), so they keep their frames; one that ever pushes fails the build by
   name.
7. **No in-tree x86 execution harness exists**, so the "same arithmetic" proof is
   a Rosetta differential under `/tmp/169c/rosetta` (Phase 2), beside byte-exact
   committed tests.
8. **Phase 4's full suite is replaced by the parent's gate set** (owner
   directive: never `cargo test --workspace`/`scripts/test-full.sh`; gate once at
   the end): `test-fast`, `cargo test --bin mfb`, the targeted Win64/PE/encoder
   suites, `file_size_budget`, the artifact gate and the acceptance suite, plus
   the box-206 runs. The plan-166-A identity loop runs over the whole 62-program
   corpus rather than two examples.

## Summary

Small in code (9 encoder sites and one reservation), broad in effect (most
Windows functions' `.ncode` changes). After it, `rsp` is fixed in every Windows
function body, so the unwind tables from A are correct at every instruction,
which is what lets the backtraces page drop its Windows caveat.
