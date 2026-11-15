# plan-189-C: Shared out-of-line trap stubs — the cross-function remainder

Last updated: 2026-11-11
Effort: medium (1–3h)
Depends on: plan-171-H (per-function shared exits, the raise argument order),
plan-188-C (cold exits), plan-188-D (identical code folding)

The catalog row "Shared out-of-line trap stubs" (Level 1) is `~`. plan-171-H
keeps one copy per function of each raise's tail, `code; message; file;
bl _mfb_make_error_result; bl _mfb_rt_park_error; <exit>`, and each site is its
two location loads plus a branch. The rest of the work is cross-function. The
code, message and file are the same at every site in the module that raises one
error from one source file, yet every function still carries its own copy of
them and of both calls. This plan gives each distinct (code, message, file,
park) one module-level stub `_mfb_rt_raise_<n>`. The site loads its line and
column and calls the stub; the stub loads the rest, builds the error and parks
it. The row becomes `Y`.

References:

- `src/codegen/error/emission/builder_error_emission/raise.rs:emit_error_return`
  (the raise), `emit_error_code_return` (plan-171-H's argument order).
- `src/codegen/error/emission/fail_status.rs:lower_locate_error_helper`,
  `finish_synthesized_error_helper` (the module-level synthesized error helper
  the stub copies).
- `src/codegen/engine/builder/module_finish.rs:lower_relocation_gated_helpers`
  (relocation-gated helper synthesis; the park's gate).
- `src/optimizer/opt2/shared_exit.rs` (plan-171-H), `src/optimizer/opt2/layout.rs`
  (plan-188-C, `ERROR_CONSTRUCTORS`), `src/optimizer/opt2/plans/reglive.rs`
  (`POOL_CLEAN_HELPERS`), `src/optimizer/opt2/checks.rs:dead_edge_raises`,
  `src/optimizer/icf.rs` (plan-188-D).
- `planning/optimizations.md` row "Shared out-of-line trap stubs" and its
  "Declined rows" entry (cross-function remainder).

## Prerequisites

| Must be true | Command | Status |
|---|---|---|
| plan-171-H, plan-188-C, plan-188-D complete | `ls planning/completed/plan-171-H-* planning/completed/plan-188-C-* planning/completed/plan-188-D-*` → three matches | MET (2026-11-11, base `330d3ed748`) |

## 1. Goal

- A Level-1 codegen row, `src/optimizer/raise_stubs.rs`, on every native backend
  (AArch64, x86-64 SysV and Win64, riscv64), off in `--debug` builds and at
  `-O0`. Each raise calls a shared stub that does everything after its location
  loads.
- Every program's output, error code and `Location:` unchanged.

### Non-goals

- No change to `_mfb_make_error_result`, `_mfb_rt_park_error` or the `ErrorLoc`
  format. The source-location compression row stays declined.
- No new `CodeOp` (no tail jump to a symbol, Open Decision 2).

## 2. Current State (measured at `330d3ed748`)

A raise at `-O1` on AArch64 (`examples/sorts`, `mfb build -q -ncode`) is:

```text
mov_imm x1, #line; mov_imm x2, #column        site
mov_imm x3, #code; adrp/add x4, message         per function per error kind
adrp/add x0, file; bl _mfb_make_error_result;   per function per exit
bl _mfb_rt_park_error; <epilogue>
```

x86-64 is the same with `lea` for each address (one instruction). riscv64 has no
shared-exit row, so every site carries the whole sequence, and the code goes
through a register first (`emit_error_code_return`'s register path).

Corpus: macos-aarch64, `KEEP=/tmp/189c/base-mac tools/ncode-census/ncode-census.sh
/tmp/189c/mfb-base macos-aarch64 /tmp/189c/base-mac.tsv` (57 projects, 0
failed). A probe over the kept dumps (`python3 -I /tmp/189c/tool/raises.py
<dumps>`) counts `bl _mfb_make_error_result` copies and the argument loads
directly in front of them:

| | brogue | dungeon | life | sorts | corpus |
|---|---|---|---|---|---|
| machine instructions (no labels) | 449,754 | 682,717 | 75,790 | 606,922 | 19,505,925 |
| `bl _mfb_make_error_result` copies | 2,304 | 1,941 | 233 | 1,590 | 65,620 |
| argument loads in front of them | 15,344 | 10,154 | 1,539 | 8,044 | 389,984 |
| functions with a copy | 111 | 584 | 19 | 540 | 11,288 |

The declined entry's ceiling (0.70–1.11 % of the stream) counted only the
per-kind code+message loads. It assumed a stub would have to be called between
the location loads and `bl _mfb_make_error_result`, and could not take the file.
A stub that *replaces* the `bl _mfb_make_error_result` (and the park) instead
takes the file, the call and the park with it. Each function keeps only the call
per kind and its epilogue.

## 3. Design Overview

**Stub ABI.** Inputs: line in C argument 1, column in C argument 2, exactly
where `_mfb_make_error_result` reads them; for a computed code, the code in C
argument 3 (moved there first, as today). The stub loads a constant code, the
message and the file, calls `_mfb_make_error_result`, then `_mfb_rt_park_error`
when the key parks, and returns. Its frame holds only the return address (plus,
on Win64, the shadow space and `rdi`, which is callee-saved there and is the
message argument). The site's location registers are never written between the
site and the stub's `bl _mfb_make_error_result`, so each error names its own
line and column. The file is a key field, so it is exact too.

**Where.** At lowering, not on the final stream. `emit_error_return` interns
the key in a per-module, thread-local registry (`raise_stubs::intern`) and emits
`bl _mfb_rt_raise_<n>` with its relocation. The allocator sees an ordinary call
whose inputs are physical argument registers, the shape `bl
_mfb_make_error_result` already had. That removes the declined entry's allocator
concern: no call sits between the location loads and the error constructor.
`module_finish::lower_relocation_gated_helpers` synthesizes the stubs that some
relocation names, ahead of the park's gate (the stubs call the park), and closes
the registry. A raise lowered after that point stays inline.

**Interplay.**
- plan-171-H shares from `bl _mfb_rt_raise_<n>` on among a function's sites of
  one key, and the epilogue among all of them.
- plan-188-C: a block calling a stub is cold (`layout::is_cold`).
- plan-188-D: two functions that differed only in their inline raise text may
  now be identical and fold. Stubs never fold with each other (their keys
  differ).
- `plans::reglive`: a stub call reads every register outside the pool, like a
  compiled function. The stub is allocator-built and reads only argument
  registers.
- `opt2::checks::dead_edge_raises` attributes a stub's raise by the stub's
  code (`raise_stubs::raised_code`).

**Debugger.** `breakerror` stops where the park returns, which with the row on
is inside the stub. A `--debug` build turns the row off, as identical code
folding does.

**Gate class:** behaviour-preserving, golden-changing. Every native golden of a
program that raises changes, on every target. `.ast`, `.ir` and `.hex` are
untouched.

**Rejected alternatives**
- *A stub between the location loads and an inline `bl
  _mfb_make_error_result`* (the declined entry's shape): saves only the
  code+message, at most 0.70–1.11 %.
- *A frameless stub ending in a tail jump to `_mfb_make_error_result`*: there is
  no symbol-target `b`/`jmp` op on any backend, so it would need a new `CodeOp`
  and relocation on three encoders, to save two to four instructions per stub
  (Open Decision 2).
- *Rewriting the final stream at module end*: the relocations, the frames
  (Win64 `rdi`) and the shared exits are already fixed by then.

## 4. Detailed Design

- `src/optimizer/raise_stubs.rs`: `RaiseStub { code: Option<String>, message,
  file, parks }`; `begin_module(debug)` (called from
  `lower_module_for_platform` next to the other per-module resets);
  `active`, `intern` (counter `RAISE_STUB_SITES`), `finish_module`, `is_stub`,
  `raised_code`. Symbols `_mfb_rt_raise_<n>` in first-use order.
- `raise.rs`: `emit_error_return` → `emit_stub_raise` when `raise_stub` interns
  a key, else `emit_inline_raise` (the old sequence); then `emit_raise_route`.
  `emit_error_code_return` takes the immediate path wherever the row is active
  (riscv64 included).
- `src/codegen/error/emission/raise_stub.rs:lower_raise_stub`: the stub body
  through `CodeBuilder::for_synthetic_function` and
  `finish_synthesized_error_helper`.
- Catalog row "Shared out-of-line trap stubs" (level 1, stage `codegen`).

## Phases

> **NOTE — keep the checkboxes current** (template rules).

### Phase 1 — the row

- [x] `optimizer::raise_stubs`, the stats counter, the catalog row.
- [x] `raise.rs` split (`emit_inline_raise`, `emit_stub_raise`,
      `emit_raise_location`, `emit_raise_route`); `raise_stub.rs`; the
      `module_finish` gate; `begin_module` in `lower_module_for_platform`.
- [x] `layout::is_cold`, `reglive`, `checks::dead_edge_raises` accept stubs.
- [x] Unit tests (`src/optimizer/raise_stubs/tests.rs`): key sharing and
      every distinguishing field, `-O0`/`--debug` off, a failed module's
      leftovers dropped. `target/release/deps/mfb-* raise_stubs` → `3 passed`.
- [x] rt test: `tests/rt-behavior/functions/raise-stubs-shared` (the same two
      errors from two files, each site's own `file:line:char`), and
      `rt_regalloc_levels_agree::raise_stubs_agree_at_every_level` (-O0..-O3).
- [x] `cargo test --release --bin mfb` → `6648 passed; 0 failed; 5 ignored`
      (first build); with Correction 2's rule `6651 passed; 0 failed; 5 ignored`.
- [x] (added, Correction 2) `opt2::shared_exit`: a raise's kept copy leaves
      for a success exit's; branches to a label on a lone `b` are threaded.
- [x] (added) `tests/common::outside_inline_error_exits` recognises a raise
      through a parking stub; `rt_codegen_forms` fib test corrected (Correction 3).

Commit: 326402c935, 8bb41a4986, dc18b2180a, b13556221a, bd89e8398f

### Phase 2 — goldens, gates, runtime proof, benchmark

- [x] Classify the artifact-gate diffs (§Corrections 1, 2), regenerate with
      `regen-native-goldens.sh`, gate to 0: `bash scripts/artifact-gate.sh
      <final mfb> all` → `1805 tests, 2036 build(s), 2546 golden(s) checked,
      0 diff(s)`.
- [x] `bash scripts/test-accept.sh <final mfb> /tmp/189c/accept` →
      `acceptance tests passed (1841 test(s) ran)`. Targeted:
      `rt_codegen_forms` 28 passed, `rt_regalloc_levels_agree` 17,
      `rt_scope_drop_leaks` 156, `codegen_return_interior_temp_drop` 5,
      `codegen_for_each_item_drop` 5, `codegen_string_return_freshness` 11,
      `codegen_helper_scratch_release` 12, `codegen_parked_error_source_free` 4,
      `codegen_shared_cleanup_helpers` 2, `codegen_stack_slot_promotion` 5,
      `file_size_budget` 35, `scripts_index_is_complete` 2 (the integration tests
      re-run against the final compiler with `MFB_TEST_EXE`, same counts).
      `bash scripts/test-fast.sh` → `test-fast: ok` (fmt, check, build, skips,
      tests).
- [x] Runtime on hardware with the final compiler
      (`scripts/linux-runtime-proof.sh`): 2226 linux-aarch64 glibc, full,
      `955 passed, 5 failed, 1 not run`; 2232 linux-riscv64 glibc, full,
      `959 passed, 1 failed, 1 not run`. Every failure and not-run is one the
      base compiler `330d3ed748` shares on the same box (`FILTER=libsnd`,
      `ping`, `tls-poll-list`, `libsnd-open-file-info`: base fails or cannot
      build the same fixtures). 2227 linux-x86_64 musl, `FILTER=rt-error`
      `165 passed, 0 failed`, `FILTER=rt-behavior/functions` `39 passed, 0
      failed`. Windows (192.168.1.206): unreachable during the session; run
      in the batch gate 2026-11-14 (merge f1dd943eb0), see Summary.
- [x] Benchmark A/B (Correction 5).
- [x] x86-64 and riscv64 corpus censuses (optimizations.md row).

Commit: a5b7320cfe (goldens)

### Phase 3 — docs

- [x] `mfb spec architecture native` (the row, the cold constructors, the
      shared-exit sentence), `mfb spec tooling debugger` (`--debug` keeps raises
      inline), `.ai/codegen-invariants.md`.
- [x] `planning/optimizations.md`: row → `Y`, the declined entry removed, the
      count sentence (`awk … planning/optimizations.md` → `93 13 5 195`).

Commit: (this plan's docs commit)

## Open Decisions

1. **A stub is made at the first raise of its key, not when it pays.** A stub
   costs about eleven instructions (AArch64: frame 4, loads 5, two calls). A key
   used by one function and one exit saves about seven there, so a small
   program can grow. Measured with the final compiler: 5 of the 57 corpus
   projects grow, by 2–30 instructions, all `tests/byte-identity` fixtures (bits
   +14, general +5, io +2, money +30 on 5,645 (+0.53 %), os +9). 51 shrink, one
   is unchanged, and the corpus drops 2.03 % (`census.py --diff
   /tmp/189c/base-mac.tsv /tmp/189c/new3-mac.tsv --all-scopes`). With the first
   build, before Correction 2, 12 projects grew (up to +35). Deciding per key
   would need the module's use counts before its functions lower, or
   re-lowering. Inlining a stub back after allocation is unsound (Win64 `rdi`,
   `.ai/codegen-invariants.md`). **Choice: always make the stub.**
2. **No tail jump.** A frameless stub (`loads; b _mfb_make_error_result`) would
   save the 4-instruction frame per stub, and the park would stay at the site.
   It needs a symbol-target unconditional branch on three encoders. 2,126 stubs
   × 4 = 8,504 instructions corpus-wide, 0.04 %. **Choice: framed stub that also
   parks.**
3. **`--debug` turns the row off** (the debugger's `breakerror` stop stays in
   the raiser), as identical code folding does. **Choice: off.**

## Corrections

1. **(2026-11-11) Golden classification.** `bash scripts/artifact-gate.sh
   target/release/mfb all` at the row's first build: `213 diff(s)`, all `.ncode`,
   `.ncodesum` and one `.mir` (`control_flow_if.macos-aarch64.mir`, the
   pre-allocation dump that now names the stub), 48 fixtures on every target.
   No `.ast`/`.ir`/`.hex`/`.nobj` moved. Inspected `rt-behavior/control-flow/
   control-flow-if` (macos-aarch64 `-ncode` against its golden): the only
   removed instructions are each kind's `mov_imm x3` and `adrp/add x4`, the
   kept copy's file, `bl _mfb_make_error_result` and `bl _mfb_rt_park_error`;
   the added ones are three `bl _mfb_rt_raise_<n>` and three stub functions.
   That is the row's shape. This small fixture grows (18 out, 46 in; Open
   Decision 1).
2. **(2026-11-11) The stubs cost plan-171-H a shared epilogue; repaired in
   `shared_exit`.** `rt_codegen_forms::shared_exits` failed: `risky` in
   `tests/rt-behavior/functions/many-exits` had 7 `ret`s at `-O1`, 6 at base
   `330d3ed748`. Inspected (`-ncode`, macos-aarch64): every raise now ends
   `bl _mfb_rt_raise_<n>; <epilogue>`. A raise kind's kept copy is
   `bl _mfb_rt_raise_1; shared_exit_2: ldr lr; add sp; ret`. In the next round
   its epilogue ties with the last success exit's at depth 3, the later end (the
   raise) is kept, and the success exit never leaves, so both copies stayed. At
   base the raise's copy was `bl park; <epilogue>` with no label between, so it
   left for the success exit. Three changes in `opt2::shared_exit`:
   - "directly follows a call" looks through `shared_exit_` labels
     (`exit_shape`);
   - among tails of one depth, a raise's run (behind a call to an error helper
     or a stub, `follows_error_call`) never keeps the copy when another tail can;
   - `thread_shared_labels`: a branch to a `shared_exit_` label that labels a
     lone `b X` goes to `X`, and the label goes. The second change made a raise's
     kept copy leave after other raises had come to its label, a jump to a jump
     (`fib`: `b shared_exit_0` → `shared_exit_0: b shared_exit_2`).
   A first version preferred any tail that "stays anyway". That failed
   `shared_exit::tests::a_skipped_exit_inverts_its_test` (`b.lo`) and
   `a_test_that_skips_more_than_the_run_keeps_it`: it made a success exit right
   after a call (`ok: bl _g; <epilogue>`) leave for an error exit's copy, a `b`
   on a hot return. The raise-only rule passes both. `risky` is now 6 `ret`s,
   168 instructions (base 182). Unit tests
   `a_raise_behind_a_shared_label_leaves_for_a_success_exit`,
   `a_raise_behind_another_label_keeps_its_copy`,
   `a_shared_label_on_a_lone_branch_is_jumped_over`;
   `target/release/deps/mfb-* shared_exit raise_stubs opt2::layout` → `47 passed`.
3. **(2026-11-11) `rt_codegen_forms::fib_keeps_its_returns_and_branches_to_the_shared_exit_on_failure`
   was already failing at base.** `MFB_TEST_EXE=/tmp/189c/mfb-base
   target/release/deps/rt_codegen_forms-* fib_keeps` → `FAILED` ("the second
   call's failure test"). Since bug-838 (`1339b1cd95`) a failed call stamps its
   own call-site location through `_mfb_rt_locate_error`. Each failure test now
   branches to a moved cold exit (`cbnz x0, cold_exit_N`) that holds that site's
   location loads, never straight to a `shared_exit_` label. The test is
   corrected to that contract. Both failure tests branch to `cold_exit_`, the
   two share one `bl _mfb_rt_locate_error`, and the last return's run may carry
   a `shared_exit_` label (raises branch to its epilogue). The fall-through
   path still holds no `b`. It passes with the base compiler and with the row
   (`MFB_TEST_EXE=…`), so it is not loosened to fit the change.
4. **(2026-11-11) Collateral: a broad `pkill`.** While restarting my own
   `test-accept.sh` and census runs after a compiler change, I ran `pkill -f
   "test-accept.sh"` and `pkill -f "ncode-census.sh"`. On this shared machine
   that also matches other sessions' runs of those scripts, so a concurrent
   session's acceptance or census run may have been killed. Reported to the
   parent; kill by task ID or PID only.
5. **(2026-11-11) Benchmark: no row-attributable slowdown; the shared host was
   too loaded for a clean geomean.** Interleaved A/B of the `-O1` language
   benchmark (base `330d3ed748` vs the final compiler; scratch builds under
   `/tmp/189c/bench`, `ab.sh 3` base-first, then 2 rounds new-first;
   `--run 10` each; row min-of-mins, `/tmp/189c/bench/cmp.py`). Load average at
   round starts was 92–106 in the first run and 140–167 in the second
   (`ab/load.txt`, `ab2/load.txt`). Geomean new/base: **1.0096** (512 rows) and
   **1.0107**. The rows > 10 % slower differ between the two runs (nbody_rec,
   fib, ed25519 in the first; math tan/cos/simd/pow in the second). A base row
   can move 2× between rounds (`map (Record-Fixed) get` base 0.698–1.537 ms,
   new 1.514–1.521). Evidence that the row's code is not the cause:
   - **Hot code is unchanged.** `/tmp/189c/tool/hotdiff.py` drops every block
     that is cold by structure: it calls an error helper or a stub, is a pad
     or cold exit, or ends in a cold block. In `nbodyBodies` the only changed
     instructions are raise sequences (−48 make/park calls and their loads,
     +30 stub calls). `test_ld_distinct` and `collections::distinct$String`:
     hot text identical. `fib`: hot part identical (41 instructions).
   - **fib:** standalone `fib(35)`, both compilers 0.05–0.06 s.
   - **nbody_rec padding** (`/tmp/189c/pad`, the row's loop behind a padding
     function of K statements, K = 0..7, both compilers, min of 2×10 runs):
     42.5–45.7 ms throughout, the same under both compilers at each K
     (`sweep.txt`).
   - **`list (Dynamic) distinct`**, the one row > 10 % slower in both runs
     (3.6 → 4.57 ms): the padded standalone loop (`/tmp/189c/padd`) runs 3.41
     or 3.55 ms by K alone, and the mode swaps between compilers with K (K=1:
     base 3.552, new 3.416; K=2: base 3.409, new 3.554).
   Benchmark binary: 11,346,220 → 10,933,420 bytes (−3.64 %).

## Summary

Landed: the Level-1 codegen row "Shared out-of-line trap stubs"
(`src/optimizer/raise_stubs.rs`, catalog row, `RAISE_STUB_SITES`), on every
native backend. On AArch64 and x86-64 it comes with a refinement of plan-171-H's
shared exits (Correction 2). Measured corpus effect (`ncode-census.sh`, base
`330d3ed748`):

| target | before | after | change |
|---|---|---|---|
| macos-aarch64 (57 projects) | 21,173,086 | 20,743,494 | −2.03 % |
| linux-x86_64 (57) | 22,046,389 | 21,787,516 | −1.17 % |
| linux-riscv64 (45 buildable) | 7,434,034 | 6,955,286 | −6.44 % |

Not done: the Windows hardware run (192.168.1.206 unreachable for the whole
session). Win64 code is checked only as text: the windows-x86_64 goldens
(artifact gate) and the inspected stub (`sub rsp, 56` with its unwind note,
`rdi` saved and restored). No Win64 executable built by this change has run, so
the stub's `.pdata`/unwind and its raises are unproven on Windows. To do when
the box is back: the rt-error fixtures and `raise-stubs-shared` built
`--target windows-x86_64` and run on 192.168.1.206 against their goldens, plus
plan-169-C's attach-and-backtrace check on an `-O1` build.

Done 2026-11-14 in the batch gate (merge f1dd943eb0, box 206):

- Every runnable fixture (937, the rt-error set and `raise-stubs-shared`
  among them) built by main's compiler (4b207f29e1) and the merged one at
  `-O1` and `-O2` and run: output and exit code identical main vs merged
  for all 3748 executables; 894 of 937 match their golden with either
  compiler. The 43 misses miss the same way with main's compiler and are the
  box, not the code: 22 spawn a Unix program ("Child process could not be
  spawned"), 9 write an absolute `/tmp/...` path the box lacks ("Filesystem
  path does not exist"), 12 differ in output only (TLS, time zone, `argv[0]`
  and similar); `raise-stubs-shared` and every rt-error fixture
  but `rt-error/threads/thread-fs-nofollow-symlink-rt` (a symlink the box's
  non-admin account cannot create) match.
- plan-169-C's check: 20 gdb attaches to `examples/debug` built `--debug` at
  `-O1` and `-O2` by both compilers, 80 of 80 reach `_main`, then
  `KERNEL32!BaseThreadInitThunk`, `ntdll!RtlUserThreadStart` and the
  terminating `0x0`. That does not cross a stub: `--debug` turns the row off
  (`raise_stubs::enabled`). So, inside the stubs: a non-debug `-O1`
  `raise-stubs-shared`, its two code-77050002 stubs found by their
  `mov r9d, 77050002` (RVAs `0xcb7b`, `0xcc97`, each inside its own `.pdata`
  record, 0x31 bytes), dynamic-base bit cleared in a copy so it loads at
  `0x140000000`, gdb breakpoints on both. Three stops, each `bt` unwinds out
  of the stub to the raising function and on through `_main`, kernel32,
  ntdll and `0x0`, and every raise still prints its own file, line and
  column (`divA … src/a.mfb:8:12`, `divA2 … src/a.mfb:18:16`,
  `divB … src/b.mfb:5:12`).
