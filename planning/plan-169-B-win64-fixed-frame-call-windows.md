# plan-169-B: Win64 fixed frames — hoist mid-body call windows into the frame

Last updated: 2026-11-01
Effort: large (3h–1d)
Depends on: plan-169-A

Windows unwinding assumes `rsp` does not move outside a function's prologue and
epilogue. Many Windows runtime helpers break that rule: around each call into a
Windows API they open a **call window** (`sub rsp, K` … `call` … `add rsp, K`)
to make room for the shadow space and stack arguments. While the program is
stopped inside that call (blocked in `ReadFile`, `WriteFile`, `Sleep`, a socket
wait), the helper's frame is `K` bytes larger than its unwind info says, so the
unwinder reads a wrong return address and the backtrace breaks at the helper.
That is exactly where a stuck or I/O-bound program spends its time.

This sub-plan removes every call window on Windows by folding the window's bytes
into the helper's fixed frame, mechanically, in `finalize_frame`. The outcome:
attached to a Windows program blocked inside a Win32 call, gdb's backtrace
passes through the runtime helper, reaches `_main`, and continues only through
`kernel32`/`ntdll` frames (plan-169-A §1: `_main` is not the outermost frame).

References: plan-169-A (prerequisites, unwind model), `mfb spec linker
windows-x86_64`, `src/codegen/engine/util/vreg_frame.rs:finalize_frame`
(`adjust_stack_instruction_offsets`, `max_outgoing_arg_offset`,
`resolve_stack_arg_sentinels`).

## Prerequisites

The prerequisites are stated in plan-169-A. In addition:

| Must be true | Command | Status |
|---|---|---|
| plan-169-A is complete | `ls planning/plan-169-A-*` → no match (archived) | MET in substance (2026-11-01): `grep -c '^- \[ \]' planning/plan-169-A-win64-unwind-tables.md` → 0; its only open boxes are the census/benchmark `[~]` deferred to the parent's batch gate, and it is merged into this base (8d11cd4c9) but not yet archived (Correction 1) |

## 1. Goal

- No Windows function changes `rsp` between its prologue and its epilogues
  except through encoder scratch pushes (C's scope): the census reports 0
  `sub`-windows.
- On box 206, a backtrace taken while the program is blocked in a Win32 call made
  by a runtime helper reaches `_main`, with only system-DLL frames past it and
  no `??`.

### Non-goals (explicit constraints)

- No change to non-Windows targets (the pass runs only for the Win64 backend).
- No change to what each helper does or to the Win64 calling convention at the
  call: the callee still sees its shadow space and stack arguments at the same
  offsets from its own `rsp`.
- Not this sub-plan: encoder `push`/`pop` scratch (C).

## 2. Current State

The call windows are open-coded where each helper is built, for example
`src/target/win_x86_64/code.rs` (`emit_ioctl_fionbio` and the `SHADOW_FRAME`
uses), `src/target/win_x86_64/app/mod.rs`, and the shared builtins with Windows
paths (`process/gen_windows.rs`, `audio/gen_windows_io.rs`,
`tls/gen_schannel*.rs`, `crypto/*`). Inside a window the code addresses the
caller-side frame at `[rsp + K + x]` (comments such as "loaded from `fd_offset`
BEFORE the frame adjust" show authors compensating by hand). Most of these helpers'
frames are built by `finalize_frame` (their prologue is the standard
`sub; mov r12; mov r14` shape, e.g. `_mfb_rt_os_os_sleep`).

### Measured populations

| What | Count | Command |
|---|---|---|
| Call-spanning `sub rsp` windows | 2139 | `p169-windows.py` (plan-169-A Appendix) over the plan-169-A census objdumps + brogue, dungeon, life |
| Distinct functions with such a window | 123 | same, "distinct functions with a window spanning a call" |
| Call-free `sub rsp` windows | 2 | same |
| `subtract_stack`/`add_stack` call sites, all targets | 345 | `grep -rn "abi::subtract_stack(\|abi::add_stack(" src --include='*.rs' \| grep -v "/tests\|vreg_frame.rs" \| wc -l` |

### Verified properties

- UNVERIFIED: every window is **structurally simple**: one `sub rsp, K` and one
  `add rsp, K` on every path through it, properly nested, no label inside that is
  reached from outside, no branch out of it. Phase 1 measures this. It decides
  whether the pass can be mechanical.
- UNVERIFIED: every window size `K` is a multiple of 16. Deleting a window of
  `K ≡ 8 (mod 16)` flips the alignment of `rsp` at every call inside it. At
  least one such window exists: `emit_finish` in `src/target/win_x86_64/app/mod.rs`
  opens `subtract_stack(0x28)` (`grep -rn "subtract_stack(0x28)" src`). Phase 1
  measures it; an odd-8 window is not simple.
- Windows nest. `Win64Backend::emit_arena_start_time`
  (`src/target/win_x86_64/code.rs`) opens a 16-byte buffer window
  (`subtract_stack(16)`, the FILETIME out-buffer at `[rsp+0]`) and, inside it,
  `call_external` opens its `SHADOW_FRAME` (0x20) window. Read
  `emit_arena_start_time` and `call_external`. That one is in `_main`
  (hand-built), but the shape (a data-buffer window around a call that opens
  its own shadow window) is what §3 must handle in any function.
- UNVERIFIED: all 123 functions get their frame from `finalize_frame`. Those that
  do not (hand-built) need the same rewrite by hand. Phase 1 lists them.

## 3. Design Overview

A Win64-only pass in `finalize_frame`, run before the frame size is fixed:

1. Find every window: a `subtract_stack(K)` in the body and its matching
   `add_stack(K)`, with its nesting depth. At any instruction, the open windows
   form a stack `K_1` (outermost) … `K_n` (innermost); their **depth sum** is
   `S = K_1 + … + K_n`, exactly how far `rsp` sits below the body `rsp` there.
2. Reserve `W = max S` over all instructions (the deepest nesting, *not* the
   largest single `K`) at the bottom of the frame (the same place the outgoing
   stack-argument tail lives; take the max of both). With `max K` instead, a
   nested pair such as `emit_arena_start_time`'s (16-byte buffer around a 0x20
   shadow window) would put the outer buffer inside the inner callee's shadow
   space, which the callee may overwrite.
3. Delete each window's `sub`/`add` pair, keeping the windows' original stacked
   layout at the frame bottom: the innermost open window at `[rsp+0..K_n)`, the
   next outward above it, and so on. An `rsp`-relative access at offset `d`,
   made while windows of depth sum `S` are open, addressed `body_rsp − S + d`
   before the pass. Body `rsp` moves down by `W`, so the access becomes
   `d + W − S`, whichever window (or the frame above them all) it lands in.
   - At the deepest point (`S = W`) every offset is unchanged, so the callee
     sees `[rsp+0..K_n)` as its shadow and argument area, exactly as before.
   - In a shallower window (`S < W`) offsets move up by `W − S`, and the
     window's bytes sit at the same depth below body `rsp` as before.
   - Outside windows (`S = 0`) accesses receive the normal body shift `W`.
   This covers `rsp` address arithmetic too (`mov rcx, rsp; add rcx, X`), which
   `adjust_stack_instruction_offsets` already rewrites; it now needs the
   per-instruction `S`.
4. ~~A call inside a shallower window now runs with `rsp` `W − S` bytes lower than
   before. The callee still finds its shadow space at `[rsp+0..0x20)` and its
   stack arguments where the caller stored them (the stores are rewritten by the
   same rule), so the call contract holds.~~ **False (Correction 6):** the
   stores move up by `W − S` but the callee reads `[rsp+0x20..]` of the new,
   lower `rsp`. As built, each window `w` has a fixed base `B(w)` = the height of
   the windows nested inside it (0 when none), interior accesses map `d → B(w) + d`
   (past `K_w` into the enclosing window at `d − K_w`), so a window that encloses
   none sits at `rsp+0` and its calls keep their contract; a window larger than
   0x20 that both encloses windows and calls directly is refused. `W` is still
   the deepest depth sum. `W` is a multiple of 16 when every
   `K` is (step 5), so alignment holds.
5. Refuse (§Design uncertainty) any window with `K % 16 ≠ 0`: deleting it changes
   call-site alignment. Rewrite those at source (e.g. `emit_finish`'s 0x28 frame
   is really a hand-built function frame and moves into its prologue).

**Correctness risk** is in the offset rewrite: a missed or double-shifted access
corrupts a helper's data, silently. Every Windows `.ncode` golden that contains a
window changes (expected), so the gate is behavioral: the Windows runtime tests
and the `man debug` harness on box 206, plus a unit test per access form.

**Design uncertainty** is whether every window is structurally simple (§2). Phase
1 measures it first. Windows that are not simple are rewritten at their source
site to use the frame's outgoing area directly, and the pass refuses (build
error naming the function) any window it cannot prove simple.

## Phases

> **NOTE: keep the checkboxes current as you go.** Tick `- [x]` in the same
> commit as the work. Use `- [~]` for partial work, and mark moot tasks
> `- [x] ~~text~~ (moot: <evidence>)`. Fill each `Commit:` line when the phase
> lands. **An unticked box means NOT DONE.**

### Phase 1: Audit the windows (uncertainty first)

- [x] A test-only analysis over every Windows `CodeFunction` the corpus lowers
      (reuse the codegen corpus tests' plans): report windows that are not
      structurally simple, and functions with windows whose frame is hand-built.
      Record both lists here. Done as a one-off probe over the final `.ncode`
      (Correction 2): `/tmp/169b/ncode-corpus.sh <mfb> <out>` (`mfb build -q
      -ncode -target windows-x86_64` of the 28 `tests/byte-identity` fixtures,
      the 42 fixtures with a Windows golden and every `examples/*` project; 62
      dumps, the rest do not build for Windows at the base either: `audio`,
      `browser`, `canvas`, `swat`, `yaml-json`, `link-const-pins`) then
      `python3 /tmp/169b/audit.py /tmp/169b/start/*.ncode` at 8d11cd4c9:
      **not simple: none** (`nonsimple: 0`: every window one `sub_sp K`/`add_sp K`
      pair, nested in instruction order, no branch across a window boundary, no
      `ret` inside). **Hand-built frames with a window: three** — `_main` and
      `_mfb_macapp_program` (`codegen/engine/function/entry/mod.rs:lower_program_entry`,
      `frame.stackSize` 0) and `_mfb_rt_thread_trampoline`
      (`codegen/runtime/thread/runtime_helpers.rs:lower_thread_trampoline`, its own
      `allocate_frame`; found by its windows surviving the first build of the
      pass, `audit.py` over `/tmp/169b/new`). The app-mode hand-built frames
      (`win_x86_64/app/`) have none (`audit.py` over the 9 app-mode dumps).
- [x] Report every window with `K % 16 ≠ 0` and its source site
      (`emit_finish`'s `subtract_stack(0x28)` is one). **None** (`odd K: []`).
      `emit_finish`'s 0x28 is no longer a window: plan-169-A made it the
      function's own `allocate_frame(0x28)` (`win_x86_64/app/mod.rs:emit_finish`).
- [x] Report the maximum nesting depth seen and every function where it exceeds
      1, with the window sizes at each level. Maximum depth **2**: `_main` and
      `_mfb_macapp_program` (16 then 32: the start-time buffer around the console
      setup's shadow window; 16 then 448: the same buffer around the Winsock
      `WSADATA` window; 64 then 80: the cleanup-audit report's 64-byte window
      around `GetStdHandle`/`WriteFile`'s 80), `_mfb_rt_fs_fs_writeBytesAtomic`
      and `_mfb_rt_fs_fs_writeTextAtomic` (96 then 32).
- [x] Re-measure the 123 / 2139 counts from the final code (not `--debug` builds).
      Same probe, same 62 dumps: **3848** windows, every one spanning a call
      (`windows: {'call': 3848}`, nested windows counted each), in **146**
      distinct functions (`distinct functions with a window: 146`); 0 call-free.

Acceptance: both lists recorded, each entry with its source site. **MET** (above).
  Check: the analysis test prints the lists (est. 5 min).
Commit: 426bb9050

### Phase 2: The pass

- [x] `vreg_frame.rs`: the window-hoisting pass (§3), Win64 only, refusing an
      unprovable window with an error naming the function.
      `src/codegen/engine/util/vreg_frame/call_windows.rs`: `window_bytes` measures
      `W` (the deepest depth sum) and proves every window simple; `finalize_frame`
      makes the frame bottom `max(outgoing tail, W)`, shifts the body as before
      (which skips window interiors), then `hoist` deletes the pairs and rebases
      each interior access `d → B(w) + d` (§3 step 4 as corrected; a bare
      `mov reg, rsp` becomes `add reg, rsp, B(w)` when `B(w) > 0`). Gated on `Backend::emits_unwind_annotations` (Win64
      only). The refusal is the encoder's (Correction 3): an unprovable window is
      left in place and the encoder's guard (next task) fails the build naming the
      function.
- [x] Rewrite at source every non-simple window and hand-built frame from Phase 1.
      One shape is refused under the corrected layout (Correction 6):
      `fs::writeTextAtomic`/`writeBytesAtomic`'s 0x60 `emit_mkstemps` window
      enclosed `emit_random_bytes`'s 0x20 shadow window and also called
      `CreateFileW` with three stack arguments. Rewritten at source
      (`win_x86_64/code.rs`): `emit_mkstemps` calls `BCryptGenRandom` directly
      through the new `emit_bcrypt_gen_random`, since its window's `[0x00..0x20)`
      is already shadow space; `emit_random_bytes` keeps its own window around the
      same helper. The three hand-built frames are folded by the same
      pass rather than rewritten one by one (Correction 4):
      `call_windows::hoist_hand_built`, run over every function in
      `lower_module_for_platform` after the MIR round-trip on Win64, grows the
      frame's last annotated allocation by `W`, moves every later `rsp`-relative
      access outside the windows (the prologue's saves after that allocation
      included) up by `W`, frees `W` more in each epilogue, and rebases the window
      interiors. A function with no window is unchanged.
- [x] Widen plan-169-A's encoder guard: on Win64, any `rsp`-changing body
      instruction that is not an epilogue `add rsp, imm; ret` and not an encoder
      scratch push (C's scope) is an error naming the function.
      `encode_plan.rs:prologue_run_length`: past the prologue run (from the start in
      a frameless function), a `sub_sp`, an `add_sp` not directly before `ret`, or
      any instruction whose `dst` is `sp`/`rsp` → "function '…' moves the stack
      pointer in its body (instruction N, '…')". Every corpus program still builds
      for Windows (`/tmp/169b/exebuild.sh`: 89 built, the same 6 as at the base
      fail for reasons unrelated to codegen).
- [x] Tests in `vreg_frame.rs`: an access below `K`, at `K`, above `K`, `rsp`
      address arithmetic, two windows of different `K`, nested windows
      (the `emit_arena_start_time` shape: a 16-byte buffer window whose address
      is taken, around a call that opens a 0x20 shadow window, with a read of
      the buffer after the inner window closes; assert `W` is the depth sum and
      the buffer does not overlap `[rsp+0..0x20)`), and both refusals (an
      unprovable window; a `K % 16 ≠ 0` window).
      `src/codegen/engine/util/vreg_frame/tests/call_windows.rs` (8 tests: the
      forms above — the two-window test now pins the 0x30 window's fifth argument
      at `[rsp+0x20]` under a 0x60 frame bottom — the refusal of Correction 6's
      shape, a hand-built frame, other backends untouched) and
      `src/arch/x86_64/encode/tests/unwind.rs:win64_rejects_a_stack_pointer_move_in_the_body`;
      `cargo test --bin mfb -- call_windows win64_rejects vreg_frame` → 31 passed.

Acceptance: no Windows function keeps a `sub rsp` window. **MET.**
  Check: `p169-windows.py` (plan-169-A Appendix) over a fresh Windows census → `('sub', 'call') 0`,
  `('sub', 'no-call') 0` (est. 5 min). Run over `objdump -d` of the 62 corpus
  `.exe`s (`/tmp/169b/exebuild.sh`): no window of any kind (`distinct functions
  with a window spanning a call: 0`, no `('sub', …)` or `('push', …)` row); the
  same probe over the base compiler's `.exe`s prints `('sub', 'call') 239`. In
  `.ncode`, `audit.py` over the 62 new dumps → `windows: {}` (re-run after
  Correction 6's fix: still `windows: {}`, and `/tmp/169b/exebuild.sh` → 89
  built, no "moves the stack pointer" error).
Commit: 426bb9050 (pass, guard, tests); goldens cf6046857; Correction 6 fix in
the commit after them (hash recorded in the next)

### Phase 3: Behavior on Windows

- [x] Run every Windows runtime test the suite has (`cargo test` targets that
      execute on box 206, and `scripts/man-debug-examples.sh … windows`) → pass.
      `bash scripts/man-debug-examples.sh target/release/mfb windows` →
      `8 passed, 0 failed` (2026-11-01, at b844f28a3's code). The runtime suites
      that honor `MFB_TEST_REMOTE` (`grep -rln "remote::" tests/runtime`: 8) run on
      the box: `MFB_TEST_REMOTE=windows-x86_64,test@192.168.1.206 cargo test
      --release --test rt_arena_grow_in_place --test rt_arena_reservation --test
      rt_global_list_of_res_reassigned --test rt_arena_zeroing --test
      rt_thread_limit --test rt_arena_regions --test rt_worker_arena_release --test
      rt_arena_large_block_reuse` → 21 passed, 0 failed. And (Added, as
      plan-169-A did) every rt-behavior fixture of `io os fs thread threads
      process tcp udp term crypto datetime regex regalloc` plus every fixture with
      a Windows golden — 279 programs, `/tmp/169b/rt/b.sh` builds each with the
      start compiler (8d11cd4c9) and the new one — run on box 206 with empty
      stdin and a 20 s cap (`runall.ps1`), stdout, stderr and exit code compared
      with `Thread: 0x…` normalized. **First run (426bb9050): 28 differed** — the
      bug of Correction 6. **After the fix (b844f28a3): 0 differ** except
      `threads/func_thread_transfer_valid`, whose output alternates under the
      base compiler as well (6 reruns each, `rerun.ps1`: lengths 95/95/95/95/95/95
      base, 95×5 and 96 new — the race plan-169-A recorded), and
      `tcp/tcp-poll-list-rt`, which times out under both.
- [x] Box 206: a program blocked in `os::sleep(60000)`; attach gdb, `bt` → the
      chain passes `_mfb_rt_os_os_sleep`, reaches `_main`, then only
      `kernel32`/`ntdll` frames, no `??`. Record it. **Correction 7:** on the main
      thread `os::sleep` calls `SleepEx` with no window (the base walks through
      it too), so the proof uses two blocked programs whose blocking call sits in
      a window at the base: a worker thread in `os::sleep(60000)` (the
      cancellable wait) and the main thread in `io::input` (`ReadFile` on the
      console). `attach.ps1` starts the `.exe`, waits 3 s, runs `gdb -batch -p
      <pid> -ex "set backtrace past-entry on" -ex "thread apply all bt"`; gdb 17.2,
      `--debug` builds at b844f28a3. Worker sleeping, main in `thread::waitFor`:
      ```
      Thread 2:
      #0  ntdll!ZwWaitForAlertByThreadId ()
      #1  ntdll!RtlSleepConditionVariableSRW ()
      #2  SleepConditionVariableSRW () from KernelBase.dll
      #3  0x00007ff655f33f9b in _mfb_rt_os_os_sleep ()
      #4  0x00007ff655f217d9 in _mfb_fn_nap ()
      #5  0x00007ff655f371b3 in _mfb_rt_thread_trampoline ()
      #6  KERNEL32!BaseThreadInitThunk ()
      #7  ntdll!RtlUserThreadStart ()
      #8  0x0000000000000000 in ?? ()
      Thread 1:
      #0-#2 (the same three system frames)
      #3  0x00007ff655f35992 in _mfb_rt_thread_thread_waitFor ()
      #4  0x00007ff655f21ce4 in _mfb_fn_main ()
      #5  0x00007ff655f21164 in _main ()
      #6  KERNEL32!BaseThreadInitThunk ()
      #7  ntdll!RtlUserThreadStart ()
      #8  0x0000000000000000 in ?? ()
      ```
      Main thread in `io::input`:
      ```
      #0  ntdll!ZwReadFile ()
      #1  ReadFile () from KernelBase.dll
      #2  0x00007ff7d9bba68e in _mfb_rt_stdin_next_byte ()
      #3  0x00007ff7d9bcab7d in _mfb_rt_io_io_input ()
      #4  0x00007ff7d9bb2997 in _mfb_fn_main ()
      #5  0x00007ff7d9bb2885 in _main ()
      #6  KERNEL32!BaseThreadInitThunk ()
      #7  ntdll!RtlUserThreadStart ()
      #8  0x0000000000000000 in ?? ()
      ```
      (`#8` is the null return address that ends every Windows stack, plan-169-A
      Phase 4.) The base compiler's builds break at the window: the worker reads
      `#4 0x00000271fcf61850 in ?? ()` and four more `??` after
      `_mfb_rt_os_os_sleep`, the reader `#3 0x00000000000001f7 in ?? ()` after
      `_mfb_rt_stdin_next_byte`. A second walker, dbghelp `StackWalk64`
      (`attachwalk.c`: `DebugActiveProcess`, walk every thread but the break-in
      one), gives the same frames — worker `+0x13f9b, +0x17d9, +0x171b3,
      kernel32!BaseThreadInitThunk+0x17, ntdll!RtlUserThreadStart+0x2c`; reader
      `+0xa68e, +0x1ab7d, +0x2997, +0x2885`, then the same two — and for the base
      `.exe`s stops at `??+0x1635d38ae90 (no .pdata entry)` and
      `??+0x1f7 (no .pdata entry)`.
- [x] Artifact gate: diffs only in Windows `.ncodesum` goldens of fixtures with a
      window; objdump one function per fixture to confirm the change is the hoist;
      re-pin those sums with the proof in the commit. `bash
      scripts/artifact-gate.sh target/release/mfb all` → 42 diffs, every one a
      `windows-x86_64` sum (every Windows program has `_main`'s windows); each
      classified by `-ncode` op counts against 8d11cd4c9: only equal numbers of
      `sub_sp`/`add_sp` removed. Per function, `/tmp/169b/predict.py` (an
      independent implementation of §3's rule over the base dumps) reproduces the
      new streams of all 826 windowed functions in 62 programs except depth-0
      resolved outgoing-argument stores (correctly unshifted) and the
      `emit_mkstemps` source rewrite. Re-pinned in cf6046857 and, after the fix,
      61ee4bbbe; then the gate → `0 diff(s)`.

Acceptance: the blocked-in-Win32 backtrace reaches `_main`, with only
system-DLL frames past it. **MET** (transcripts above).
  Check: the 206 transcript (est. 5 min).
Commit: 426bb9050, b844f28a3 (fix); goldens cf6046857, 61ee4bbbe; transcripts in the commit after 61ee4bbbe

## Validation Plan

- Tests: Phase 2 unit tests; Phase 3 Windows runtime and harness runs.
- Runtime proof: Phase 3 transcript.
- Doc sync: `mfb spec linker windows-x86_64` (frames are fixed: no `rsp` change
  outside prologue/epilogue except C's scope; nested call windows are laid out
  at the frame bottom by depth sum).
- Final gate: in plan-169-C.

Gate record (2026-11-01, at 61ee4bbbe's code; plans/docs only after it):

- [x] `bash scripts/test-fast.sh` → `test-fast: ok` (fmt, check, build, skips,
      tests: 14 suites, 7108 passed, 0 failed).
- [x] `cargo test --release --bin mfb` → 6412 passed, 0 failed, 5 ignored.
- [x] Targeted: `cargo test --release --test codegen_win64_entry_stack_balance
      --test codegen_win64_entry_seed_scratch --test codegen_win64_app_resource_path
      --test codegen_win64_fp_callee_saved --test codegen_win64_host_paths --test
      rt_codegen_forms --test rt_regalloc_levels_agree --test file_size_budget
      --test cli_process_windows_build --test cli_windows_console_utf8 --test
      cli_windows_winsock_startup --test codegen_canvas_thread_entry_saves_rbp
      --test codegen_thread_c_return_x86_64` → every suite ok (file_size_budget 35
      passed, rt_codegen_forms 22, rt_regalloc_levels_agree 9). The PE/unwind
      encoder tests are unit tests (`arch::x86_64::encode::tests::unwind`, in the
      `--bin mfb` run).
- [x] `bash scripts/artifact-gate.sh target/release/mfb all` → `1741 tests, 1972
      build(s), 2474 golden(s) checked, 0 diff(s)` after the re-pin (Phase 3).
- [x] `bash scripts/test-accept.sh target/release/mfb /tmp/169b/accept-out2` →
      `acceptance tests passed (1776 test(s) ran)`.
- [x] Box 206: Phase 3's gdb and StackWalk64 transcripts, the 279-fixture
      base-vs-new run, `man-debug-examples.sh … windows` 8/0, the 8 remote runtime
      suites 21/0.
- [~] Census (`p169-census.sh` re-run): deferred to the parent's batch gate
      (owner directive 2026-10-31). (Phase 2's acceptance census ran on the 62
      corpus programs above.)
- [~] Benchmark: deferred to the parent's batch gate (owner directive
      2026-10-31).

## Open Decisions

- None beyond plan-169-A's.

## Corrections

1. **Prerequisite (plan-169-A complete) read as met although 169-A is not
   archived.** Its every box is resolved, its two `[~]` (census, benchmark) are the
   parent's batch gate by owner directive (2026-10-31), and the parent merged it
   into this base (8d11cd4c9) and directed this plan to build on it.
2. **The Phase 1 audit is a probe over the final `.ncode`, not a test.** Every
   property it measures (pairing, nesting, branches across a boundary, `K % 16`)
   is what the pass itself proves for every function it lowers, on every build, so
   a committed analysis test would duplicate `call_windows::measure`; the probe
   (`/tmp/169b/audit.py`) recorded the corpus lists once. A window that ever
   fails the proof fails the build (Correction 3).
3. **The refusal is the encoder's build error.** `finalize_frame` has no function
   name and returns no `Result`; a window it cannot prove is left in place, and
   `encode_plan_with_unwind`'s widened guard rejects the function by name. Both
   halves are tested (`a_window_branched_out_of_is_left_for_the_encoder_to_reject`,
   `a_window_not_a_multiple_of_16_is_left_for_the_encoder_to_reject`,
   `win64_rejects_a_stack_pointer_move_in_the_body`).
4. **Hand-built frames are folded mechanically, not rewritten at source.** Three
   have windows (Phase 1), all with an annotated prologue (plan-169-A), so the
   same rule applies with the window bytes added to the last allocation. Growing
   that allocation, rather than adding a second `sub rsp, W` after the saves,
   keeps the Win64 canonical order (allocate, then save) so each save's
   `UWOP_SAVE_NONVOL` offset is relative to the final `rsp`. Side effect on the
   trampoline: at the base its saves sat at `[rsp+8..0x20)`, inside the shadow
   space of its depth-0 calls (`bl _mfb_fn___mfb_init_globals…`,
   `bl _mfb_rt_thread_finish`), which a callee may overwrite; they now sit above
   the 0x20 window bytes.
5. **Frame sizes grow only where `W` exceeds the outgoing tail.** Most helpers'
   windows are the 0x20 shadow window, equal to the shadow space every calling
   frame already reserves, so their frames keep their size; e.g. `io::print`
   grows 152 → 200, `report_thread_error` 552 → 600 (`predict.py`, Phase 3).
7. **The `os::sleep` proof program does not exercise a window on the main
   thread.** `_mfb_rt_os_os_sleep` calls `SleepEx` outside any window there
   (`objdump -d` of the base `.exe`: the `callq` at `+0xed` has no `sub rsp`
   before it), and gdb walked it at the base too. Its cancellable worker-thread
   path waits inside a 0x50 window, and `io::input`'s `ReadFile` sits in one, so
   Phase 3's proof attaches to those (both fail at the base, pass now).

## Summary

The work is one mechanical rewrite in the frame finalizer plus whatever windows
the audit finds that it cannot prove simple. The risk is silent data corruption
from a wrong offset, so the gates are behavioral (Windows runtime tests, a real
blocked-call backtrace), and every changed golden is root-caused.
