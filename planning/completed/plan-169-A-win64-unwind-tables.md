# plan-169-A: Win64 unwind tables (.pdata/.xdata) and constant-size prologues

Last updated: 2026-11-01
Overall Effort: x-large (1d–3d across A, B, C)
Effort: large (3h–1d)
Depends on: nothing

A Windows x86-64 executable tells the operating system and every debugger how to
walk its stack through **unwind tables**: one `RUNTIME_FUNCTION` entry per
function in `.pdata`, each pointing at an `UNWIND_INFO` record in `.xdata` that
describes the function's prologue (how far it moved `rsp`, which nonvolatile
registers it saved and where). MFBASIC writes none. Without them gdb (and Windows
itself: exception dispatch, Windows Error Reporting stacks, ETW profilers) cannot
find a frame's return address. `mfb man debug backtraces` documents the symptom,
measured on box 206: at a breakpoint gdb names the function and its caller, and
every frame past that is `??` at a random address.

plan-169 makes a Windows backtrace walk all the way to `_main`. This sub-plan
writes the tables for every function that has a frame, and first makes every
prologue describable: today a frame larger than 48 KiB has a prologue too long
for `UNWIND_INFO` to express. The outcome: on box 206, a breakpoint in any
MFBASIC function gives a backtrace that reaches `_main` and continues into the
Windows thread-start frames (`kernel32!BaseThreadInitThunk`,
`ntdll!RtlUserThreadStart`) with no `??` frame, and `llvm-objdump
--unwind-info` decodes an entry for every function that moves `rsp`.

Sub-plans B and C remove the two remaining places where `rsp` moves outside a
prologue (mid-body call windows; encoder scratch pushes). Until they land, a stop
*inside* one of those short windows still unwinds wrongly; a stop anywhere else,
and every breakpoint, unwinds correctly after A.

References:

- Microsoft, "x64 exception handling" (`RUNTIME_FUNCTION`, `UNWIND_INFO`,
  `UNWIND_CODE`, the epilogue rules) and "x64 prolog and epilog".
- `src/codegen/engine/util/vreg_frame.rs:finalize_frame`, `push_frame_allocation`:
  the shared prologue/epilogue builder.
- `src/arch/x86_64/backend.rs:Win64Backend` (`stack_probe_page_bytes`).
- `src/arch/encode_plan.rs:encode_plan`, `src/arch/x86_64/encode/emitter.rs`.
- `src/arch/image.rs:EncodedImage`.
- `src/os/windows/link/mod.rs:write_executable`, `src/os/windows/link/pe.rs:write_image`,
  `ImportDirectories`.
- `mfb spec linker windows-x86_64` (PE headers, sections, the probe sentence),
  `mfb man debug backtraces`.

## Prerequisites

| Must be true | Command | Status |
|---|---|---|
| Host llvm-objdump decodes COFF unwind info | `objdump --help \| grep -c unwind-info` → ≥ 1 | MET (2026-11-01: 2) |
| Windows box 206 answers and has w64devkit gdb | `ssh test@192.168.1.206 "C:\Users\test\w64devkit\bin\gdb.exe --version"` → `GNU gdb …` | MET (2026-11-01: `GNU gdb (GDB) 17.2`) |
| The `mfb man debug` harness runs on Windows | `bash scripts/man-debug-examples.sh target/release/mfb windows` → `0 failed` | MET (2026-10-03: 8 passed, 0 failed); 2026-11-01 re-run in Phase 4 |
| Open Decisions 1 and 2 are resolved (Phase 3 builds on both) | read §Open Decisions → each says DECIDED | MET (2026-11-01: both taken as recommended under the owner's execute-end-to-end directive; Correction 1) |

Everything below assumes these hold. (B and C point here for prerequisites.)

> **NOTE: the Status column is a snapshot; the Command column is the truth.**
> Re-run every command before you continue, and again before you decide to
> stop. If you stop, report the status of *all* prerequisites.

## 1. Goal

- Every linked `windows-x86_64` executable carries `.pdata` and `.xdata`
  sections and data directory `[3]` (Exception) pointing at `.pdata`, with one
  `RUNTIME_FUNCTION` per function whose code moves `rsp`, sorted by address,
  whose `UNWIND_INFO` exactly describes that function's prologue.
- Every Win64 prologue fits `UNWIND_INFO`: at most 255 bytes long and at most 255
  unwind-code slots, whatever the frame size.
- On box 206, gdb's backtrace at a breakpoint in any MFBASIC function reaches
  `_main`, and every frame past it is in a Windows system DLL (`kernel32`,
  `ntdll`): no `??` frame anywhere. `_main` is not the outermost frame: Windows
  calls the PE entry point from `BaseThreadInitThunk`, whose own `.pdata` lets a
  correct unwind continue past `_main`.

### Non-goals (explicit constraints)

- No change to any non-Windows target's code, `.ncode`, or linked output.
- No PDB, no CodeView debug directory, no change to the COFF symbol table plan-166
  writes.
- No change to the MFBASIC internal calling convention or register allocation.
  The tables describe what the code does; they do not restrict it.
- No exception handlers (`UNW_FLAG_EHANDLER`/`UHANDLER`), no chained unwind info,
  no frame-pointer (`UWOP_SET_FPREG`) frames: every MFBASIC frame is
  fixed-size and `rsp`-relative.
- Not this sub-plan: mid-body `rsp` changes (B: call windows, C: encoder pushes).

## 2. Current State

**Prologue and epilogue, one builder.** `finalize_frame` allocates the frame with
`push_frame_allocation`, then saves each callee-saved register with a store at a
fixed `rsp` offset (`save_callee_saved`), inserted at the top of the body. Each
`ret` becomes: restores (reverse order), `add rsp, total`, `ret`. Measured shape on
Windows (objdump of the `examples/debug` and brogue `.exe`):

```
sub    $0x108,%rsp
mov    %r12,0x20(%rsp)
mov    %r14,0x28(%rsp)
movups %xmm6,0x30(%rsp)      (float-heavy functions; 16-aligned slots)
...
mov    0x20(%rsp),%r12       (restores)
add    $0x108,%rsp
ret
```

No `push`, no frame pointer. This maps one-to-one onto `UWOP_ALLOC_SMALL/LARGE`,
`UWOP_SAVE_NONVOL` and `UWOP_SAVE_XMM128`, and the `add rsp, imm32; ret`
epilogue is the form the Windows unwinder recognizes.

**Large frames.** Only the Win64 backend probes (`Win64Backend::stack_probe_page_bytes`
→ `WIN64_STACK_PROBE_PAGE` = 4096; every other backend returns 0).
`push_frame_allocation` emits, per whole page, `sub rsp, 4096` and
`mov qword [rsp], 0`, then `sub rsp, remainder`: 19 bytes per page, measured. A
frame of 13+ pages makes a prologue over 255 bytes, which `UNWIND_INFO`'s u8
`SizeOfProlog` and u8 code offsets cannot express.

**Hand-built frames.** Functions that build their own `CodeFrame` instead of
calling `finalize_frame`, Windows-reachable: `src/target/win_x86_64/app/mod.rs`
(the window procedure and key injection: save all 8 GPR nonvolatiles),
`src/codegen/runtime/canvas/mod.rs` (`_mfb_rt_canvas_graphics_entry`: saves
`r15, rbp`), `src/codegen/runtime/thread/runtime_helpers.rs`
(`_mfb_rt_thread_trampoline`: saves `r15, rbx, r13`),
`src/codegen/engine/function/entry.rs` (`_main`: `sub rsp, 8; sub rsp, 0x2180`),
`src/codegen/builtins/tls/gen_shared.rs`.

**Function extents.** `encode_plan` lays functions out contiguously, one symbol
per function at its start offset, with no padding (plan-166-A §2, verified
property). Linker-appended import thunks (`jmp [rip+iat]`) follow `image.text`;
they move no register and need no entry.

**PE today.** `write_image` writes data directories `[1]` Import, `[2]`
Resource, `[5]` BaseReloc, `[12]` IAT (`ImportDirectories`), every other one zero.
Sections: `.text`, `.rdata`, `.data`, `.idata`, `.rsrc`, `.reloc`, `.mfbnote`,
`.mfbsign`.

### Measured populations

| What | Count | Command |
|---|---|---|
| Windows function instances surveyed | 2645 in 26 fixtures, plus brogue 249, dungeon 555 | `p169-census.sh` (Appendix) (builds every `tests/byte-identity/*` for `--target windows-x86_64 --debug`, objdumps), then `p169-frames.py` (Appendix) |
| Fixtures the census failed to build for Windows | 2 (`audio`, `link-const-pins`). `audio` HAS a Windows golden (`audio_codegen_cover_rt.windows-x86_64.ncodesum`), so the artifact gate covers it although the census does not: treat `audio` as possibly affected in every predicted diff set below | same; `ls tests/byte-identity/{audio,link-const-pins}/golden \| grep -c windows` → 1 |
| Prologues over 255 bytes | 2 in the fixtures; 2 in brogue (802 and 745 bytes, 42 and 39 probe steps) | `p169-frames.py` (Appendix) "prologue > 255 bytes" |
| Largest frame seen | 170200 bytes (brogue `buildDungeonFeatureCatalog`) | same, "max alloc" |
| Frameless functions (no `rsp` change in prologue) | brogue 3 of 249; dungeon 23 of 555 | same, "frameless" |
| Save sets seen | `(r12,r14)`, `(r12)`, none; plus the four hand-built sets above; `xmm6`–`xmm10` (`movups`) | same, "save sets" |
| Epilogue shape | 22491 `add rsp, imm` immediately followed by `ret`; no `lea rsp`/`mov rsp` | `awk` over the census objdumps (prev line `addq …, %rsp`, count `retq`) |
| Windows `.ncodesum` goldens | 32 | `find tests -name '*windows-x86_64*.ncodesum' \| wc -l` |
| Fixtures with a frame > 4096 bytes (upper bound, `--debug` build) | 21 of 26 | census "max alloc" > 4096 |

### Verified properties

- **The Windows unwinder recognizes the epilogue.** `add rsp, imm32` followed by
  `ret` is the documented epilogue form; the restores before it are ordinary body
  loads (the slots still hold the saved values). Read `finalize_frame`'s `Ret`
  rewrite; census above.
- **XMM save slots are 16-aligned offsets.** `finalize_frame` aligns a 128-bit
  save slot to 16 (`is_simd128_callee_saved`), and `outgoing_bytes` is 16-aligned,
  so `UWOP_SAVE_XMM128` (offset scaled by 16) can encode it. Census offsets:
  0x30, 0x40, …
- **The probe's stored zero carries no meaning.** `push_frame_allocation` stores
  zero only to touch each page; frame slots that must start zero are zeroed
  explicitly in the body (`movq $0x0, 0x70(%rsp)` in the census). UNVERIFIED that
  no slot is ever read before being written: Phase 1 task.
- **Which registers a prologue scratch may use.** UNVERIFIED that `r10` and `r11`
  carry no incoming value at function entry (`rax`, `rdi`, `rsi` do:
  `_mfb_ifn_canvas_5FpolylineScan` reads `rax` at entry). `regmodel.rs` cannot
  settle it: `r10`/`r11` are allocatable and caller-saved
  (`WIN64_INT_ALLOCATABLE`, `INT_CALLER_SAVED`), so the argument banks say
  nothing about them. The risk is a runtime helper with a bespoke register
  convention that receives a value in `r10`/`r11`. Phase 1 task.

## 3. Design Overview

1. **Constant-size Win64 probe.** A frame larger than one page is probed by a
   loop that walks a scratch register down a page at a time and touches each
   page, **without moving `rsp`**, then allocates the whole frame with one
   `sub rsp, N`. The prologue becomes a fixed-size probe plus one allocation plus
   the saves: at most ~35 + 8×8 + 10×9 bytes, under 255 for every save set seen.
2. **Prologue annotations.** Every instruction that is part of a prologue
   carries an `unwind` field naming what it does: `alloc=<bytes>`,
   `save=<reg>@<offset>`, `savexmm=<reg>@<offset>`. `finalize_frame` sets them;
   the five hand-built frames set them through the same helpers.
3. **Encoder records.** The x86-64 encoder, encoding a function, records each
   annotated instruction's end offset (from the function start) and its op into
   a new `EncodedImage.unwind: Vec<EncodedUnwind>`. Other encoders leave it empty.
4. **PE emission.** `write_executable` turns the records into `UNWIND_INFO`
   blobs in `.xdata` and sorted `RUNTIME_FUNCTION`s in `.pdata`, sets data
   directory `[3]`.
5. **The unannotated-frame guard lives in the encoder.** On Win64, the x86-64
   encoder rejects (error naming the function) any `rsp`-decrementing
   instruction in a function's prologue run that carries no `unwind`
   annotation: the guard against a hand-built frame nobody annotated. A
   linker-side byte check ("function begins with `sub rsp`") cannot serve:
   after Phase 1 a large frame begins with `mov r11, rsp`, and `_main` may begin
   with other instructions. B and C widen the guard to every body `rsp` change
   that is not an epilogue (B: windows; C: pushes).

**Correctness risk** concentrates in the unwind-code encoding (reverse order,
the ALLOC_SMALL/LARGE thresholds, slot counts, the even-count padding). A wrong
code makes the unwinder read the wrong return address, silently. Phase 3 tests it
against llvm-objdump's decoder and the real unwinder on box 206.

**Design uncertainty** is in the probe rewrite: whether a loop that touches pages
below `rsp` before allocating is safe on Windows. It is what MSVC's `__chkstk`
does (it probes below `rsp`, then the caller allocates), and Windows commits a
stack page when any access hits its guard page in descending order. Phase 1
proves it by running brogue's 170 KB frame on box 206.

**Byte-identity is NOT this plan's gate.** Expected to change: every Windows
`.exe` (new sections and directory); Windows `.ncode` of every function with a
frame larger than one page (Phase 1, the probe); Windows `.ncode` of every
function with a prologue (Phase 2, the `unwind` field, which is serialized into
`.ncode` like every instruction field). Expected unchanged: every non-Windows
`.ncode` and linked output. A diff outside the expected set is a bug to root-cause (objdump one
fixture), never a reason to abandon the design.

**Rejected alternatives:**

- *Derive unwind info in the linker by pattern-matching prologue bytes.* The
  body stores spill registers to `[rsp+X]` with the same instructions
  (`movq %rdi, 0xb0(%rsp)`), and the internal convention clobbers `rbx`/`rdi`/`rsi`
  unsaved, so the bytes cannot tell a save from a spill. Codegen knows.
- *A `__chkstk`-style call.* Needs a runtime helper and a call in every big
  prologue; the inline loop is the same size and self-contained.
- *Unwind tables only for `--debug` builds.* Windows uses them for exception
  dispatch, crash reports and every stack-walking tool, whatever the build; MSVC
  always emits them. Open Decision 1.
- *A frame pointer (`UWOP_SET_FPREG`).* Would let `rsp` move freely in bodies, but
  `rbp` is an allocatable register in MFBASIC's convention
  (`_mfb_rt_canvas_canvas_vulkanDrawScene` uses it as a temporary); reserving it
  changes register allocation for every Windows function.

## 4. Detailed Design

### 4.1 The probe (`push_frame_allocation`, Win64 only)

For `total > page` (page = 4096):

```
mov   r11, rsp
mov   r10, <total rounded down to whole pages / 4096>   ; page count
probe:
sub   r11, 4096
mov   qword [r11], 0          ; touch (commits the guard page)
dec   r10
jnz   probe
sub   rsp, <total>            ; unwind: alloc=<total>
```

Pages are touched in descending order, exactly as today; only `rsp` stays put
until the single `sub`. `r10`/`r11` must be free at entry (Verified properties,
Phase 1 task). The loop needs labels unique per function; use the existing local
label mechanism. Frames of one page or less keep today's single `sub`.

### 4.2 Annotation

`CodeInstruction` gains nothing structural: the annotation is an ordinary
instruction field `unwind` (string), so `.ncode` dumps show it. Because every
field is serialized into `.ncode`, and `finalize_frame` is shared by every
backend, **the annotation is added only when the active backend is Win64**
(gate it the way `push_frame_allocation` gates the probe, on the active
backend; e.g. a backend method `emits_unwind_annotations()` that only
`Win64Backend` answers `true`). Annotating unconditionally would change every
non-Windows `.ncodesum`. On Win64, `finalize_frame`
annotates the `sub rsp, total` (`alloc=<total>`) and each `save_callee_saved`
store (`save=r12@32`, `savexmm=xmm6@48`). The probe instructions are not
annotated (they do not move `rsp`). A hand-built frame annotates its own
`subtract_stack` and saves with the same helper (`abi::annotate_unwind(…)`).
`_main`'s two `sub`s are two `alloc` ops.

### 4.3 Encoder record

```rust
pub(crate) struct EncodedUnwind {
    pub(crate) function: String,          // the function's text symbol
    pub(crate) ops: Vec<(u8, UnwindOp)>,  // end offset from function start, op
}
pub(crate) enum UnwindOp { Alloc(u32), SaveNonvol { reg: u8, offset: u32 }, SaveXmm128 { reg: u8, offset: u32 } }
```

The encoder errors if an annotated instruction ends past byte 255 of its
function (the prologue-size limit), naming the function. It also enforces the
§3 item 5 guard: on Win64, an `rsp`-decrementing instruction in the prologue run
without an `unwind` field is an error naming the function. The encoder needs to
know it is encoding for Win64 for this; pass it the way the encoder learns other
per-target facts, not by sniffing the code.

### 4.4 `UNWIND_INFO` and `.pdata`

Per record: `Version=1`, `Flags=0`, `SizeOfProlog` = the last op's end offset,
`FrameRegister=0`, codes in **descending** offset order:

- `Alloc(n)`: n ≤ 128 → `UWOP_ALLOC_SMALL` (OpInfo = n/8 − 1, 1 slot);
  n ≤ 512 KiB − 8 → `UWOP_ALLOC_LARGE` OpInfo 0, next slot n/8 (2 slots); else
  OpInfo 1, next two slots n (3 slots).
- `SaveNonvol`: offset/8 ≤ 0xFFFF → `UWOP_SAVE_NONVOL` (2 slots), else
  `UWOP_SAVE_NONVOL_FAR` (3 slots).
- `SaveXmm128`: offset/16 ≤ 0xFFFF → `UWOP_SAVE_XMM128` (2 slots), else `_FAR`.
- `CountOfCodes` = slots used; pad the code array to an even slot count.

Each `UNWIND_INFO` is 4-byte aligned in `.xdata`. `.pdata` holds 12-byte
`RUNTIME_FUNCTION { BeginAddress, EndAddress, UnwindInfoAddress }` (RVAs), one
per record, sorted by `BeginAddress`; `EndAddress` is the next function's start
(or `image.text.len()`). Functions with no record get no entry (leaf rule).
Sections: `.xdata` and `.pdata`, both `INITIALIZED_DATA | READ`, placed after
`.reloc` and before `.mfbnote` (Open Decision 2). Data directory `[3]` =
(`.pdata` RVA, size).

## Compatibility / Format Impact

- **Windows `.exe`**: two new sections, data directory `[3]` set, `SizeOfImage`
  and later sections' RVAs move. `mfb info` finds `.mfbnote`/`.mfbsign` by name,
  so it is unaffected (Phase 3 checks).
- **Windows `.ncode`**: large-frame prologues change shape; every prologue
  instruction gains an `unwind` field.
- **Everything else**: unchanged.

## Phases

> **NOTE: keep the checkboxes current as you go.** Tick `- [x]` in the same
> commit as the work. Use `- [~]` for partial work, and mark moot tasks
> `- [x] ~~text~~ (moot: <evidence>)`. Fill each `Commit:` line when the phase
> lands. **An unticked box means NOT DONE.**

### Phase 1: Constant-size probe (uncertainty first)

- [x] Verify `r10`/`r11` carry no value at function entry on Win64. The
      register model cannot prove it (both are allocatable and caller-saved).
      Check the callers instead: grep every runtime-helper call site and
      hand-built call sequence for a value placed in `r10`/`r11` before the call
      (`grep -rn '"r10"\|"r11"\|physical("r1[01]")' src --include='*.rs'`, plus
      the helper-call lowering in `src/codegen/runtime`), and any callee
      documented as reading them at entry. Record the evidence here. If either
      can carry a value into a function whose frame exceeds one page, pick a
      register that cannot, and say which.
      Evidence (2026-11-01): measured on the code rather than the call sites. A
      forward may-be-undefined dataflow over every function of the
      `windows-x86_64 -ncode` of the 27 byte-identity fixtures plus brogue,
      dungeon and debug (`/tmp/169a/r1011.py`, CFG from labels/branches, a `bl`
      defines every caller-saved register) finds **0 of 3242 functions** that
      read `r10` or `r11` before writing them on some path from entry (157 of
      them have a frame > 4096). The same script with `rcx`/`rax` flags 2686, so
      it sees incoming registers. The only routes in are the argument banks
      (`CALL_ARGS_WIN64` = rcx rdx r8 r9 rdi rsi rax rbp), the pinned `r15`
      (arena), `rbx` (`%thread`), `r13` (`%closure_env`); `r10`/`r11` are
      `SCRATCH[5]`/`[6]` and allocatable, and nothing stages a callee input in
      them. Kept `r10`/`r11`.
- [x] Verify no frame slot is read before it is written (the probe's stored zero
      is not relied on): grep `finalize_frame` callers for zero-initialized slot
      assumptions; record the evidence.
      Evidence: moot as a risk, because the new probe stores the same zero at the
      same addresses. The old sequence stored at `rsp_entry - i*4096` after its
      i-th `sub rsp, 4096`; the loop stores at `r11 = rsp_entry - i*4096`, i = 1
      .. pages. Frame contents after the prologue are byte-for-byte what they
      were, so nothing that relied (or did not) on them can change. The
      artifact-gate classifier (Phase 2 artifact task) confirms the stream is
      otherwise identical.
- [x] `src/codegen/engine/util/vreg_frame.rs:push_frame_allocation`: emit the §4.1
      loop when `page != 0 && total > page`. (Counter decremented with
      `sub_imm` + `cmp_imm 0` + `b.ne`; label `frame_stack_probe`, one per
      function — the encoder's label table is per function.)
- [x] Tests: a frame-shape unit test in `vreg_frame.rs` (Win64, total = 3 pages +
      100: one `sub rsp, total`, the loop, no `rsp` change before it).
      `src/codegen/engine/util/vreg_frame/tests/win64.rs` (3 tests, incl. no other
      backend probes or annotates): `cargo test --bin mfb vreg_frame::tests::win64`
      → 3 passed.

Acceptance: brogue's 170 KB frame runs on Windows, and every Windows prologue is
at most 255 bytes. **MET** (2026-11-01):
  - Largest prologue: the encoder now refuses any prologue step past byte 255,
    so every `.exe` that links satisfies it; measured `SizeOfProlog` maxima
    (`objdump --unwind-info <exe> | awk '/Size of prolog/{if($4>m)m=$4}
    END{print m}'`): brogue 70, dungeon 149, canvas-demo 149 (the 149 is an
    xmm6–xmm15 save set). brogue's largest frame: `UOP_AllocLarge 23021` (184168
    bytes), prologue 70 bytes (was 802).
  - Box 206: base and new `brogue.exe dig 1 1` both exit 0 with identical stdout
    (814 lines, SHA-256 `4BD92539…E6FA5968` for both, `Get-FileHash`).
  - Artifact gate: see Phase 2's artifact task (gated once, Correction 4).
  Check: `p169-frames.py` (Appendix) (re-created from this plan if `/tmp` was cleared)
  over a brogue Windows objdump → `max prologue bytes` ≤ 255 (est. 2 min).
  Check: copy brogue's `.exe` to box 206, `brogue.exe dig 1 1` → normal output,
  exit 0 (the deepest-frame path). (est. 2 min)
  Check: `bash scripts/artifact-gate.sh target/release/mfb all` → diffs only in
  `*.windows-x86_64.ncodesum` goldens of fixtures with a frame > 4096; for each,
  objdump one function and confirm the only change is the probe (est. 5 min). Re-pin
  only those sums, with the proof in the commit (AGENTS.md golden rule).
Commit: 63ffca98c (phases 1-3), 5250f3e80 (probe scratch from the backend), 6dc8658bd (size budget); goldens 2aa1d68e0

### Phase 2: Annotations and encoder records

- [x] `src/target/shared/abi.rs`: an `unwind` field helper.
      `vreg_frame.rs:finalize_frame`: annotate the allocation and every save,
      **on Win64 only** (§4.2). `abi::UNWIND_FIELD`, `annotate_unwind`,
      `allocate_frame`, `save_nonvolatile`; gated on the new
      `Backend::emits_unwind_annotations` (only `Win64Backend` answers true).
      Values are `alloc` / `save` / `probe` (Correction 2).
- [x] The five hand-built Windows frames (§2) annotate their allocation and saves.
      The population was 15 functions, not 5 (Correction 3): `_main` (console and
      app), `_mfb_macapp_program` (the same entry code), the thread trampoline,
      the canvas graphics and Vulkan-builder thread entries (`emit_thread_entry`),
      and the eleven hand-built app-mode frames in `win_x86_64/app/{mod,keys,
      window}.rs` (worker, wndproc, editproc, finish, term scroll/resize, canvas
      blit, display rate, key inject, window sync), whose bug-698 nonvolatile
      saves (`preserve_win64_nonvolatile`) are annotated too. `tls/gen_shared.rs`
      allocates no frame at its start (a body window, plan-169-B).
- [x] `src/arch/image.rs`: `EncodedUnwind`, `UnwindOp`,
      `EncodedImage.unwind`; `encode_plan.rs` sets it empty; every test
      literal gets `unwind: Vec::new()` (count them with
      `grep -rn "debug_symbols: false" src | wc -l`, the field added last time).
      31 `false` literals plus the `true`/`debug` ones: 39 test literals and the
      `encode_plan` one (`grep -rn "unwind: Vec::new()" src | wc -l` → 40 before
      `encode_plan` took `unwind_records`).
- [x] `src/arch/x86_64/encode/`: record ops per function (§4.3); error past
      byte 255; on Win64, error on an unannotated `rsp`-decrementing prologue
      instruction (§3 item 5). Recorded in the shared driver
      (`encode_plan::encode_plan_with_unwind`, reached only through the new
      `x86_64::encode::encode_win64`, which `win_x86_64` calls), with the x86-64
      encoder supplying `unwind_register`. The prologue run is the one
      contiguous run of annotated instructions; it may follow a shrink-wrapped
      early exit (Correction 5).
- [x] Tests: encoder tests that a `finalize_frame` function yields
      `[(7, Alloc), (15, Save r12 @32), …]` with the real byte offsets, that a
      frameless function yields none, and that the unannotated-prologue guard
      fires (a hand-built `sub rsp` with no `unwind` field, Win64), and does not
      fire for linux-x86_64. `src/arch/x86_64/encode/tests/unwind.rs` (4 tests:
      small frame `[(7, Alloc 136), (15, Save r12 @32), (23, Save r14 @40)]`,
      xmm saves, 3-page frame, frameless leaf, the guard on Win64 and not on
      linux, a stray annotation): `cargo test --bin mfb
      x86_64::encode::tests::unwind` → 4 passed.
- [x] Artifact gate: `bash scripts/artifact-gate.sh target/release/mfb all` →
      diffs only in `*.windows-x86_64.ncodesum` goldens (expected: nearly all of
      them, from the `unwind` field; `audio` included). For one fixture, diff the
      `.ncode` and confirm the only change is added `unwind` fields. Re-pin only
      the Windows sums, with that proof in the commit. Any non-Windows diff is a
      bug: the annotation leaked past the Win64 gate.
      Result (phases 1, 2 and the entry fix together, Correction 4): `artifact-gate
      [all]: 1740 tests, 1971 build(s), 2472 golden(s) checked, 42 diff(s)`, every
      one a `*.windows-x86_64[.app].ncodesum`, no other target. Classified by
      `/tmp/169a/normcmp.py` (base 92976e289 vs new `-ncode`, function by function,
      after undoing exactly the three intended changes: drop `unwind` fields,
      re-expand the probe loop into the old page-by-page sequence, restore the
      entry's second `add_sp 16`, label suffixes renumbered in the two entry
      functions): all 42 golden fixtures plus brogue/dungeon/debug/canvas-demo
      leave **0 residual differences** (20115 `unwind` fields, 419 probe loops,
      46 entry fixes). Re-pinned the 42 sums; re-run → `0 diff(s)`.

Acceptance: every function of brogue that moves `rsp` in its prologue has a
record whose ops match its disassembly. **MET**: the test below, plus
`/tmp/169a/xcheck.py` over the `--debug` Windows `.exe` (decodes `objdump
--unwind-info`, recomputes each prologue from `objdump -d`, compares offsets,
ops, sizes, registers, `SizeOfProlog` and `EndAddress`): brogue 157 of 157
functions that `sub rsp` match; dungeon 769/769, canvas-demo 1351/1351, regex
138/138, audio 79/79, app-window-surface (app mode) 44/44, debug 75/75. The one
function per image with no entry, `_mfb_arena_fill_zero`, moves `rsp` only with
encoder `push`/`pop` scratch (plan-169-C's scope).
  Check: a test in `src/arch/x86_64/encode/tests.rs` that encodes a
  multi-function plan (small frame, xmm saves, 3-page frame) and asserts each
  record (est. 3 min). (`win64_records_every_framed_prologue_with_its_byte_offsets`.)
Commit: 63ffca98c, 5250f3e80; goldens 2aa1d68e0

### Phase 3: `.pdata` / `.xdata`

- [x] `src/os/windows/link/pe.rs`: `ImportDirectories.exception`; data directory
      `[3]`; `UNWIND_INFO` and `RUNTIME_FUNCTION` encoders (§4.4). The encoders
      are a new `src/os/windows/link/unwind.rs` (`UnwindTables`, `unwind_info`),
      keeping `link/mod.rs` under the size budget; they also refuse an
      allocation or save offset the scaled codes cannot express.
- [x] `src/os/windows/link/mod.rs:write_executable`: build both sections from
      `image.unwind`, place them (§4.4). `.xdata` then `.pdata` chain off
      `.reloc`; `.mfbnote` (and `.mfbsign`) chain off `.pdata`. An image with no
      record gets neither section and a zero directory `[3]`.
- [x] Tests in `src/os/windows/link/mod.rs`: decode the emitted `.pdata`/`.xdata`
      and check sort order, extents, every slot of an ALLOC_SMALL, ALLOC_LARGE
      (both forms), SAVE_NONVOL, SAVE_XMM128 record, and even padding. `src/cli/info/tests.rs` PE cases still pass.
      `src/os/windows/link/tests/unwind.rs` (4 tests; also the `_FAR` forms and
      a misaligned offset): `cargo test --bin mfb os::windows` → 66 passed;
      `cargo test --bin mfb cli::info` → 32 passed.

Acceptance: llvm's decoder agrees with the records.
  Check: `objdump --unwind-info examples/debug/build/debug.exe` (Windows build) →
  one entry per framed function, each with the ops its disassembly shows (est. 2 min).
  **MET**: `python3 /tmp/169a/xcheck.py` over the `--debug -O0` Windows
  `debug.exe` → 77 functions, 76 move `rsp`, 75 entries, 75 checked, all match;
  the 76th is `_mfb_arena_fill_zero` (push/pop only, plan-169-C). Sample decode:
  `isPrime` → `0x17: UOP_SaveNonVol R14 [0x0028]`, `0x0f: UOP_SaveNonVol R12
  [0x0020]`, `0x07: UOP_AllocLarge 31`; `_main` → `0x0e: UOP_AllocLarge 500`,
  `0x07: UOP_AllocSmall 8`.
Commit: 63ffca98c

### Phase 4: Proof on Windows, docs

- [x] Box 206: `gdb -batch -ex 'break _mfb_fn_isPrime' -ex run -ex bt` on the
      `--debug -O0` example → frames `isPrime`, `countPrimes`, `runRound`,
      `runRounds`, `main`, `_main`, then only `kernel32`/`ntdll` frames
      (`BaseThreadInitThunk`, `RtlUserThreadStart`), no `??`. Record the
      transcript. gdb stops a walk at the PE entry unless `set backtrace
      past-entry on`, so the proof sets it. Transcript (2026-11-01, `debug.exe`
      built `--debug -O0` at 5250f3e80's code, gdb 17.2):
      ```
      #0  0x00007ff637011dd3 in _mfb_fn_isPrime ()
      #1  0x00007ff637012440 in _mfb_fn_countPrimes ()
      #2  0x00007ff6370128e6 in _mfb_fn_runRound ()
      #3  0x00007ff637016b63 in _mfb_fn_runRounds ()
      #4  0x00007ff637023446 in _mfb_fn_main ()
      #5  0x00007ff637011438 in _main ()
      #6  0x00007ffba877dda7 in KERNEL32!BaseThreadInitThunk () from C:\Windows\System32\kernel32.dll
      #7  0x00007ffba8cdee4c in ntdll!RtlUserThreadStart () from C:\Windows\SYSTEM32\ntdll.dll
      #8  0x0000000000000000 in ?? ()
      ```
      `#8` is the null return address that ends every Windows thread's stack, not
      an unwind failure: a w64devkit-gcc C program on the same box prints the same
      `0x0000000000000000 in ?? ()` after `ntdll!RtlUserThreadStart` (its frames
      `leaf`, `main`, `__tmainCRTStartup`, `mainCRTStartup`,
      `BaseThreadInitThunk`, `RtlUserThreadStart`, then `0x0`). The base compiler
      (92976e289) gives `#2 0x00000000816c0040 in ?? ()` and ten more `??`. The
      first attempt with the tables reached `_main` and then read a `0x0` return
      address: the entry's stray `add rsp, 16` (Correction 6), fixed in 91671ee62.
      A second walker, dbghelp `StackWalk64` (the Windows x64 unwinder over
      `.pdata`/`.xdata`) from a w64devkit-gcc debugger (`walk.c`: CreateProcess
      under DEBUG_ONLY_THIS_PROCESS, int3 after `isPrime`'s prologue, walk at the
      breakpoint exception) gives `debug_new+0x1dd3, +0x2440, +0x28e6, +0x6b63,
      +0x13446, +0x1438, kernel32!BaseThreadInitThunk+0x17,
      ntdll!RtlUserThreadStart+0x2c` (the same frames as gdb); for the base
      `.exe` it stops at frame #1 `??+0x5fa4fffab8 (no .pdata entry)`.
- [x] Box 206: the same at a breakpoint in a runtime helper reached through a
      hand-built frame (`_mfb_rt_thread_trampoline` via `debug 1 1000 1`): the
      chain reaches the trampoline, then only `kernel32`/`ntdll` frames, no `??`.
      `gdb … -ex "run 1 1000 1"` with the breakpoint at `isPrime` stops on thread
      5: `isPrime`, `countPrimes`, `runRound`, `roundWorker`,
      `_mfb_rt_thread_trampoline`, `KERNEL32!BaseThreadInitThunk`,
      `ntdll!RtlUserThreadStart`, then the terminating `0x0`. `StackWalk64` on the
      same stop: `+0x1dd3, +0x2440, +0x28e6, +0x29fa, +0x3a93d,
      kernel32!BaseThreadInitThunk+0x17, ntdll!RtlUserThreadStart+0x2c`.
- [x] `src/docs/spec/linker/10_windows-x86_64.md`: data directory `[3]`, the
      `.pdata`/`.xdata` sections and their order, the probe sentence (§4.1).
      Also `memory/06_native-calling-convention.md`'s probe sentence and
      `.ai/arch-abi.md` (the Win64 probe section and a new "Every Win64 frame
      must describe its prologue" entry).
- [x] Added: `bash scripts/man-debug-examples.sh target/release/mfb windows` →
      `8 passed, 0 failed` (2026-11-01, Prerequisite 3 re-run on the new code).
- [x] Added: rt-behavior fixtures base vs new on box 206. The 10 rt-behavior
      fixtures with a Windows golden plus every `rt-behavior/{thread,threads,
      regex,regalloc}` fixture (49 built; `thread-link-worker-rt` builds with
      neither compiler on this host), each run with empty stdin, stdout+stderr
      hashed with `Thread: 0x…` normalized as `test-accept.sh` does, exit code
      compared: 46 identical on the first pass; the other three
      (`bug221_transfer_accept_named_args`, `func_thread_transfer_valid`,
      `thread-dual-cancel`) alternate between the same two outputs under the
      base compiler as well (5–6 reruns each), a pre-existing race, not a
      difference.

`mfb man debug backtraces` is not changed here: its Windows caveat stays true
for stops inside mid-body windows until C, which rewrites the page.

Acceptance: the breakpoint backtrace on Windows reaches `_main` (or the thread
trampoline) and continues only through system-DLL frames, with no `??`.
**MET** (transcripts above; the one `0x0` after `RtlUserThreadStart` is the
end of every Windows stack, shown identically for a gcc-built program).
  Check: the 206 transcript above (est. 3 min).
Commit: 1de0b74b8 (docs, transcripts); entry fix 91671ee62

## Validation Plan

- Tests: Phase 1 frame test, Phase 2 encoder tests, Phase 3 PE decode tests.
- Runtime proof: Phase 1 brogue run and Phase 4 gdb transcripts on box 206.
- Byte-identity: non-Windows `.ncode` and linked outputs unchanged (artifact gate
  diffs confined to Windows goldens, each root-caused).
- Doc sync: Phase 4.
- Final gate: in plan-169-C.

Gate record (2026-11-01, at 6dc8658bd's code):

- [x] `bash scripts/test-fast.sh --test codegen_win64_entry_stack_balance --test
      codegen_win64_entry_seed_scratch --test codegen_win64_app_resource_path
      --test codegen_win64_fp_callee_saved --test codegen_win64_host_paths --test
      codegen_canvas_thread_entry_saves_rbp --test codegen_thread_c_return_x86_64
      --test app_special_keys --test cli_process_windows_build --test
      cli_win_app_term_fidelity --test cli_windows_console_utf8 --test
      cli_windows_winsock_startup --test rt_codegen_forms --test
      rt_regalloc_levels_agree --test file_size_budget` → `test-fast: ok` (fmt,
      check, build, skips, tests; `cargo test --bin mfb` part: 6374 passed, 0
      failed). The first run (at 91671ee62) failed 33 unit tests and
      `architecture_guards`; fixed in 5250f3e80. After 6dc8658bd: `cargo fmt
      --all -- --check` clean, `cargo test --bin mfb thread` 185 passed,
      `file_size_budget` 35 passed (its one over-budget file,
      `src/arch/aarch64/decode/tests.rs` 1078, is pre-existing at 92976e289).
- [x] `bash scripts/artifact-gate.sh target/release/mfb all` → `1740 tests, 1971
      build(s), 2472 golden(s) checked, 0 diff(s)`.
- [x] `bash scripts/test-accept.sh target/release/mfb /tmp/169a/accept-out` →
      `acceptance tests passed (1775 test(s) ran)`.
- [x] Box 206: Phase 1 brogue run, Phase 4 gdb/StackWalk64 transcripts, the
      rt-behavior base-vs-new run (Phase 4), `man-debug-examples.sh … windows` 8/0.
- [x] Census (`p169-census.sh` re-run): run by plan-169-C (2026-11-01, at its
      0f7e5f5c8's code; owner directive to close plan-169), with the Appendix's
      scripts under `/tmp/169c` (`MFB=… OUT=… bash /tmp/169c/p169-census.sh`; the
      27 byte-identity fixtures that build `--debug` for Windows — `link-const-pins`
      fails with both compilers — plus brogue, dungeon and life). Start compiler
      (17d85cc73, A+B) vs new (A+B+C): `p169-bodyrsp.py` over the 27 → 2428
      functions both; push/pop **23380 → 0**; functions with a body `rsp` change
      103 → 89, the 89 all one probed prologue's `sub rsp` the probe reads as body
      (it stops at the leading `mov %rsp, %r11`, Correction 7; checked: every one
      starts with that `mov` and has exactly one such `sub`). `p169-windows.py`
      over all 30 → `('push', 'no-call') 6649`, `('sub', 'no-call') 19` → **no
      window of any kind**. `xcheck.py` over the 30 `.exe`s → 3424 functions move
      `rsp`; entries 3394 (30 bad, `_mfb_arena_fill_zero` in each) → **3424, 0
      bad**.
- [~] Benchmark: deferred to the parent's batch gate (owner directive
      2026-10-31).

## Open Decisions

1. **DECIDED (2026-11-01): always emit.** **Always emit unwind tables** *(recommended)*, or only for `--debug` builds.
   Windows' own exception dispatch, crash reports and profilers read them in
   every build, and they carry no names. Cost: every Windows `.exe` grows by
   12 bytes per framed function plus its `UNWIND_INFO`.
2. **DECIDED (2026-11-01): separate sections after `.reloc`.** **Section placement**: after `.reloc`, before `.mfbnote` *(recommended)*, or
   folded into `.rdata`. Separate sections keep `.rdata`'s layout (and data symbol
   RVAs) unchanged.

## Corrections

1. **Prerequisite 4 (Open Decisions) was NOT MET at the start.** The owner's
   directive (2026-10-31, relayed by the parent session: execute plan-169-A end to
   end) was taken as the go-ahead, and both decisions were taken as the plan
   recommends: tables in every build, `.xdata`/`.pdata` as their own sections
   after `.reloc`. Either is a small change to reverse (`UnwindTables::build` and
   the section chain in `write_executable`).
2. **The annotation carries no operands (§4.2).** The plan's `save=r12@32` form
   would have to name the register when the instruction is built, and the
   hand-built frames name tokens there (`arena_base`, `%thread`,
   `%closure_env`), which only selection realizes (to `r15`/`rbx`/`r13`). The
   field is therefore `alloc` / `save` / `probe`, and the encoder reads the size,
   register and offset from the instruction's own `imm`/`src`/`offset` after
   selection and frame finalization: one source of truth, nothing to drift. The
   probe instructions are marked `probe` (no unwind code) so the run is
   contiguous through the loop.
3. **Hand-built frames: 15 functions, not 5.** Measured: functions whose first
   instruction after the entry label is an unannotated `sub_sp`, over the
   `windows-x86_64 -ncode` of every fixture with a Windows golden and four
   examples (`/tmp/169a/leadsub2.py`). Besides the plan's five, the eleven
   app-mode frames in `win_x86_64/app/` (incl. the bug-698 nonvolatile saves of
   `wndproc`/`key_inject`) and the app-mode `_main`/`_mfb_macapp_program`.
   `tls/gen_shared.rs` has no such frame. No function moves `rsp` with anything
   but `sub_sp`/`add_sp` (`grep '"dst": "rsp"'` over the same dumps → 0).
4. **Gated once, at the end (owner directive 2026-10-31).** Phases 1 and 2 and the
   entry fix (Correction 6) moved the same 42 Windows sums, so the artifact gate
   and the re-pin ran once over all three, with a classifier that undoes each
   intended change and proves nothing else moved (Phase 2, artifact task).
   Phases 1 and 2 also landed in one commit: both edit `push_frame_allocation`.
5. **Shrink-wrapped prologues.** The prologue is not always at the function
   start: `_mfb_rt_io_io_readKey` allocates its frame after an early mode-check
   exit (index 9). The encoder's first rule ("leading annotated run") rejected it.
   The run is now the one contiguous run of annotated instructions wherever it
   starts; the unwind codes still describe it exactly, since each code carries
   its own offset and the unwinder applies only those at or before the stopped
   instruction (and the early exit moves no `rsp`). The unannotated-frame guard
   is: no `sub_sp` as the first instruction ahead of any annotation; an `rsp`
   change after the run is a mid-body window (plan-169-B).
6. **A real bug the plan needed fixed (found by Phase 4): `_main` freed the
   Windows start-time buffer twice.** `win_x86_64`'s `emit_arena_start_time`
   added `add_stack(16)` itself, and the entry frees the buffer again after the
   console/network setup (the hook's documented contract), so `rsp` sat 16 bytes
   above `_main`'s frame from there on, including at the call to `main`. With
   correct tables gdb's walk still stopped at `_main` with a `0x0` return address
   (box 206). Fixed in `win_x86_64/code.rs` (the hook leaves the buffer to the
   entry); guarded by `tests/codegen/codegen_win64_entry_stack_balance.rs`
   (net `sub_sp`/`add_sp` between the prologue and `bl main` is 0; it was +16 at
   92976e289: `sub 16, add 16, sub 32, add 32, add 16` in the base `_main`).
7. **The `max prologue bytes` check (Phase 1) is measured from the unwind info.**
   The Appendix's `p169-frames.py` stops at the first instruction that is not a
   `sub rsp`/save, so it reads a probing prologue (`mov %rsp,%r11` first) as 0
   bytes. `SizeOfProlog` from `objdump --unwind-info` is the exact quantity, and
   the encoder enforces ≤ 255 for every linked image.
8. **Recording lives in the shared driver.** §4.3 put it in the x86-64 encoder; it
   is in `encode_plan` (one walk already knows each instruction's end offset),
   enabled only by `x86_64::encode::encode_win64`, with the ISA-specific part
   (register numbers) behind `InstructionEncoder::unwind_register`.

## Summary

The tables are standard and the prologue shape already matches them; the risk is
in encoding the unwind codes exactly, which Phase 3 checks against two
independent decoders. The one codegen change is the Win64 large-frame probe,
needed because today's probe sequence cannot be described.

## Appendix: census probes

One-off probes used for the measured populations of all three sub-plans. Save
them under `/tmp` to re-run; they are not repository scripts.

### `p169-census.sh`

```sh
#!/bin/bash
# plan-169 census: build every tests/byte-identity fixture for windows-x86_64 with
# --debug (for symbols) and run the frame and body-rsp censuses over each.
repo=/Users/justinzaun/Development/mfb
mfb=$repo/target/release/mfb
out=/tmp/p169-census; rm -rf $out; mkdir -p $out
for d in $repo/tests/byte-identity/*/; do
  n=$(basename $d)
  w=$out/$n; cp -R $d $w; rm -rf $w/golden $w/build
  (cd $w && $mfb build -q --debug --target windows-x86_64 . >/dev/null 2>&1) || { echo "BUILD FAILED $n"; continue; }
  exe=$(ls $w/build/*.exe 2>/dev/null | head -1)
  [ -n "$exe" ] && objdump -d --no-show-raw-insn "$exe" > $out/$n.dis
done
python3 /tmp/p169-frames.py $out/*.dis > $out/frames.txt
python3 /tmp/p169-bodyrsp.py $out/*.dis > $out/body.txt
```

### `p169-frames.py`

```python
"""plan-169 census: per function in a windows-x86_64 objdump, the prologue's
total rsp allocation, its byte length (through the last `sub rsp` / probe /
nonvolatile save), the number of `sub rsp` steps, and the registers saved.
One-off probe. Usage: python3 p169-frames.py <objdump -d output>..."""
import re, sys, collections

NONVOL = {"rbx", "rbp", "rdi", "rsi", "r12", "r13", "r14", "r15"}
for path in sys.argv[1:]:
    funcs = []
    cur = None
    for line in open(path):
        m = re.match(r"^([0-9a-f]+) <([^>]+)>:", line)
        if m:
            cur = {"name": m.group(2), "start": int(m.group(1), 16), "ins": []}
            funcs.append(cur)
            continue
        m = re.match(r"^\s*([0-9a-f]+):\s+(\S+)\s*(.*)$", line)
        if m and cur is not None:
            cur["ins"].append((int(m.group(1), 16), m.group(2), m.group(3).split("#")[0].strip()))
    stats = []
    for f in funcs:
        alloc = 0; steps = 0; end = f["start"]; saves = []; xmm = 0
        for i, (addr, op, args) in enumerate(f["ins"]):
            nxt = f["ins"][i + 1][0] if i + 1 < len(f["ins"]) else addr
            if op == "subq" and args.endswith("%rsp"):
                alloc += int(re.search(r"\$0x([0-9a-f]+)", args).group(1), 16); steps += 1; end = nxt
            elif op == "movq" and args.startswith("$0x0, (%rsp)"):
                end = nxt
            elif op == "movq" and re.match(r"%(\w+), 0x[0-9a-f]+\(%rsp\)", args) and re.match(r"%(\w+)", args).group(1) in NONVOL:
                saves.append(re.match(r"%(\w+)", args).group(1)); end = nxt
            elif op in ("movdqu", "movaps", "movups") and "%rsp" in args and re.search(r"%xmm(\d+)", args) and int(re.search(r"%xmm(\d+)", args).group(1)) >= 6:
                xmm += 1; end = nxt
            else:
                break
        stats.append((f["name"], alloc, end - f["start"], steps, tuple(saves), xmm))
    frameless = [s for s in stats if s[1] == 0]
    over = [s for s in stats if s[2] > 255]
    print(f"{path}: {len(stats)} functions; frameless {len(frameless)}; "
          f"max alloc {max(s[1] for s in stats)}; max prologue bytes {max(s[2] for s in stats)}; "
          f"prologue > 255 bytes: {len(over)}; xmm6+ saves: {sum(s[5] for s in stats)}")
    print("   save sets:", collections.Counter(s[4] for s in stats).most_common(5))
    for s in sorted(stats, key=lambda s: -s[2])[:3]:
        print("   largest:", s[0], "alloc", s[1], "prologue bytes", s[2], "steps", s[3])
```

### `p169-bodyrsp.py`

```python
"""plan-169 census: functions that change rsp outside their prologue (the leading
sub/probe run) and their epilogues (`add rsp` immediately followed by `ret`).
Windows x64 unwinding assumes rsp is fixed in the body unless a frame register
is established. One-off probe. Usage: python3 p169-bodyrsp.py <objdump -d>..."""
import re, sys
for path in sys.argv[1:]:
    funcs = []; cur = None
    for line in open(path):
        m = re.match(r"^([0-9a-f]+) <([^>]+)>:", line)
        if m:
            cur = [m.group(2), []]; funcs.append(cur); continue
        m = re.match(r"^\s*[0-9a-f]+:\s+(\S+)\s*(.*)$", line)
        if m and cur:
            cur[1].append((m.group(1), m.group(2).split("#")[0].strip()))
    bad = []; pushpop = 0
    for name, ins in funcs:
        i = 0
        while i < len(ins) and (ins[i][0] == "subq" and ins[i][1].endswith("%rsp") or ins[i][1].startswith("$0x0, (%rsp)")):
            i += 1
        body = ins[i:]
        n = 0
        for j, (op, args) in enumerate(body):
            if op in ("subq", "addq") and args.endswith(", %rsp"):
                if op == "addq" and j + 1 < len(body) and body[j + 1][0] == "retq":
                    continue
                n += 1
            if op in ("pushq", "popq"):
                pushpop += 1
        if n:
            bad.append((name, n))
    print(f"{path}: {len(funcs)} functions, {len(bad)} with rsp changes in the body ({sum(n for _, n in bad)} instructions); push/pop: {pushpop}")
    for name, n in sorted(bad, key=lambda b: -b[1])[:6]:
        print("   ", name, n)
```

### `p169-windows.py`

```python
"""plan-169: classify mid-body rsp-changing windows (sub rsp .. add rsp, and
push .. pop) in windows-x86_64 objdumps by whether a call happens inside the
window. One-off probe. Usage: python3 p169-windows.py <objdump -d>..."""
import re, sys, glob, collections
stats = collections.Counter(); names_call = set(); names_nocall = set()
for path in sys.argv[1:]:
    funcs = []; cur = None
    for line in open(path):
        m = re.match(r"^([0-9a-f]+) <([^>]+)>:", line)
        if m:
            cur = [m.group(2), []]; funcs.append(cur); continue
        m = re.match(r"^\s*[0-9a-f]+:\s+(\S+)\s*(.*)$", line)
        if m and cur:
            cur[1].append((m.group(1), m.group(2).split("#")[0].strip()))
    for name, ins in funcs:
        i = 0
        while i < len(ins) and ((ins[i][0] == "subq" and ins[i][1].endswith("%rsp")) or ins[i][1].startswith("$0x0, (%rsp)")):
            i += 1
        depth = 0; called = False; start_kind = None
        for j in range(i, len(ins)):
            op, a = ins[j]
            opens = (op == "subq" and a.endswith(", %rsp")) or op == "pushq"
            closes = (op == "addq" and a.endswith(", %rsp") and not (j + 1 < len(ins) and ins[j + 1][0] == "retq")) or op == "popq"
            if opens:
                if depth == 0:
                    called = False; start_kind = "push" if op == "pushq" else "sub"
                depth += 1
            elif closes and depth > 0:
                depth -= 1
                if depth == 0:
                    key = (start_kind, "call" if called else "no-call")
                    stats[key] += 1
                    (names_call if called else names_nocall).add(re.sub(r"\$own\d+", "", name))
            elif op.startswith("call") and depth > 0:
                called = True
for k, v in sorted(stats.items()):
    print(k, v)
print("distinct functions with a window spanning a call:", len(names_call))
print("distinct functions with only call-free windows:", len(names_nocall - names_call))
print("examples (call):", sorted(names_call)[:12])
```

