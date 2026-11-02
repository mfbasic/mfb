# plan-171-H: Shared function exits (AArch64 and x86-64)

Last updated: 2026-11-01
Effort: large (3h–1d)
Depends on: plan-171-G (letter order; the row runs last in plan-171-A's
machine hook, after A's epilogue pairing has fixed the exit sequences) and
plan-169 (Win64 unwind tables, which must describe the exits this row moves)

`finalize_frame` writes a full epilogue (one restore per callee-saved
register, then `add sp`) in front of **every** `ret`, and a function has many.
`sorts` has 11791 `ret`s in 1133 functions (`/tmp/p171h/tool/exits.py`, §2).
Most of them are error exits: a fallible operation that fails ends in
`bl _mfb_rt_park_error; <epilogue>; ret`, and 6481 of the `sorts` exits have
exactly that shape (`/tmp/p171h/tool/tails3.py`). Inside one function every
epilogue is the same text. So all but one copy can become a single `b` to a
shared copy, and repeated error exits can also share their `bl`.

Outcome: on `macos-aarch64`, `linux-aarch64`, `linux-x86_64` and
`windows-x86_64` at `-O1` and above, including `--debug` builds, each function
keeps one copy of each distinct exit sequence. Every other exit with the same
sequence is one `b`/`jmp` to it, and every other error exit calling the same
helper is one branch to a shared call. `-O0` and riscv64 output are
byte-identical to the start of this sub-plan, and every program's output is
unchanged.

References: plan-171-A's list, plus
- `src/codegen/engine/util/vreg_frame.rs:finalize_frame`, `restore_callee_saved`
  (the per-`ret` epilogue), plan-171-A §4.3 (paired restores, post-index fold).
- `src/codegen/error/emission/park_error_helper.rs` (the shared park; why its
  callers end in `bl; epilogue; ret`).
- `src/debugger/backtrace/mod.rs:state_at` (`Effect::Leave` handling),
  `src/debugger/arm64/mod.rs` (`Effect::of` for branches),
  `src/debugger/breakpoints/errors.rs` (`breakerror`'s `back` address).
- plan-169-A/B (Win64 `.pdata`/`.xdata` and fixed frames): the exit form
  Windows' unwinder must recognize.
- `src/arch/x86_64/regmodel.rs:STACK_POINTER` (`rsp`, the x86 spelling of the
  stack base in the post-frame stream).
- `planning/optimizations.md` rows "Tail merging (cross jumping)",
  "Prologue / epilogue optimization".
- `mfb spec tooling debugger`; `mfb man debug`.

## Prerequisites

See plan-171-A §Prerequisites. In addition:

| Must be true | Command | Status |
|---|---|---|
| plan-171-G complete | `ls planning/completed/plan-171-G-* 2>/dev/null` → a match | MET (2026-11-01, worktree `opts-171H` at `52c01279a`: `planning/completed/plan-171-G-aarch64-addressing-and-arithmetic-forms.md`) |
| plan-169 complete (Win64 unwind tables and fixed frames) | `ls planning/plan-169-* 2>/dev/null` → no match | MET (2026-11-01, `52c01279a`: no match; A/B/C are in `planning/completed/`) |

Everything below assumes A–G have landed. In particular
`optimizer::opt2::machine::finish` exists and runs after A's epilogue pairing.

## 1. Goal

- One Level-1 machine row, "Shared function exits", in
  `src/optimizer/opt2/shared_exit.rs`, called **last** in `machine::finish`,
  gated `level_enabled(1)` and `active_backend().supports_shared_exits()`
  (AArch64 and x86-64 `true`, riscv64 `false`).
- Per function, exits are grouped by their exact instruction text
  (`source` ignored). In each group of two or more, one canonical copy stays,
  every other copy becomes `b` to it, and the most frequent helper call
  directly in front of the exits is shared too (§4).

### Non-goals

- No change to any value, trap, error code or error origin. The `ErrorLoc` a
  raise reports is built before the shared `bl` and passed in `x3`, so it still
  names the raising site.
- No change to `-O0` output or to riscv64 (out of the owner's scope).
- No change to the Win64 unwind tables' format (plan-169's subject). An
  exit moved by this row is still inside its function's `.pdata` range, and
  keeps the instruction text plan-169's unwinder rules accept (§2).
- No merging of anything but an exit sequence (the run of epilogue
  restores, `add sp` and `ret`) plus at most one directly preceding `bl`.
  General cross-jumping of body code stays the open L3 catalog row.
- No tail calls (owner decision 2026-10-21; plan-171-G §3 records the census).

## 2. Current State

- `finalize_frame` emits, before every `ret`, one `restore_callee_saved` load
  per register in reverse, then `add sp, total` (plan-171-A §2.1, point 5).
  After A, that becomes paired `ldp`s, with the `add sp` folded into a
  post-index `ldp` on small frames. Either way the epilogue proper is the
  same text at every `ret` of one function. Some exits also reload result
  registers from the stack (`ldr x0..x3, [sp, #k]`) directly before it; those
  reloads vary per exit (§2 Verified properties).
- Error exits: `park_error_helper.rs` makes the park one shared function
  (`_mfb_rt_park_error`) that "returns to the function that raised it". Every
  raising site therefore ends `bl _mfb_rt_park_error`, then that function's
  epilogue and `ret`.
- Labels are function-scoped. Every `-ncode` function opens with `label entry`
  (`grep -m2 '"name": "entry"' sorts.ncode` → two functions). `rg -n
  'shared_exit' src` → 0, so the label prefix `shared_exit_` is free.
- The debugger's frame walk scans the function linearly up to the pc and
  resets to the body state only on `Effect::Leave` that leaves the function
  (`ret`, or a branch outside `[start, end)`): `state_at`, `Effect::Leave`
  arm. An in-function `b` is not a leave, and a merged exit site runs no
  epilogue instruction before its `b`. So the scan's state at every pc
  equals the state the code is really in. A unit test proves it (Phase 2).
- `breakerror` reads the park's return address (`Raise::back`) to run to the
  raiser. `mfb dbg`'s own tests build `--debug -O0`
  (`tests/cli/cli_dbg/session_launch_and_list.rs:build_debug`), so this row
  never reaches them.
- **x86-64 exits** have the same shape after frame lowering: `ldr_u64 reg,
  [rsp, #k]` restores (plus `ldr_q` for `xmm6`–`xmm15` on Win64), `add_sp`,
  `ret`. The `-ncode` stream spells the base `rsp`. Measured on `sorts`
  (`linux-x86_64`, `-O1`) with the §Phase 1 prototype's `isrest` accepting
  base `rsp`: 37,240 of 1,169,823 instructions saved (3.18%,
  `/tmp/p171x/hmerge_x86.py`). x86 has no `mfb dbg` backend
  (`src/debugger/` has `arm64` and `riscv64` only), so the debugger notes below
  are AArch64-only.
- **Win64 unwinding** (after plan-169): the Windows x64 unwinder treats a pc as
  inside an epilogue only when the code from the pc is `add rsp` / `lea rsp`,
  then pops, then `ret`/`jmp`. Elsewhere it applies the prologue's unwind
  codes. A shared exit is the same instruction text, so every pc in it
  classifies exactly as it did in the copy it replaced. The `jmp` to a shared
  exit is body code where the prologue's codes already apply. Phase 2 re-runs
  plan-169's attach-and-backtrace check to prove it.
- No AArch64 unwind tables are emitted: `__unwind_info` is a placeholder
  section name in `src/os/macos/link/commands.rs`, and no `.eh_frame` is
  written (`rg -li 'eh_frame|compact_unwind|__unwind_info|debug_frame|UNWIND_INFO' src`
  → only `src/os/macos/link/{mod,commands}.rs`, the placeholder). There is
  nothing to keep in step with moved epilogues.

### Measured populations

Corpus, compiler and method as plan-171-G §2 (`macos-aarch64`, `-O1`, four
example programs, scratch builds). Prototype in Phase 1.

| | brogue | dungeon | life | sorts |
|---|---|---|---|---|
| functions | 243 | 1038 | 202 | 1133 |
| `ret`s | 1885 | 10945 | 1596 | 11791 |
| exits `bl _mfb_rt_park_error; restores; ret` | 815 | 5593 | 599 | 6481 |
| instructions saved, today's epilogues | 10916 (1.99%) | 66875 (6.15%) | 7607 (5.15%) | 70919 (6.83%) |
| **post-G (`52c01279a`), machine instructions (labels excluded)** | 504637 | 880819 | 80396 | 792348 |
| post-G `ret`s | 1105 | 8113 | 498 | 8090 |
| post-G, saved by one round of §4 as built (`census.py` `exit_tails_saved`) | 41362 (8.20%) | 144479 (16.40%) | 4620 (5.75%) | 136981 (17.29%) |
| **after this plan** (rounds to a fixed point + Phase 4's argument order), machine instructions | 455035 (−9.83%) | 701069 (−20.41%) | 74414 (−7.44%) | 622685 (−21.41%) |
| after this plan, `ret`s | 155 | 777 | 74 | 751 |
| **after Correction 11** (success exits stay, skipped exits invert), machine instructions, against the row off (504495 / 880294 / 80395 / 791850) | 455159 (−9.78%) | 711224 (−19.21%) | 76083 (−5.36%) | 630817 (−20.34%) |

x86-64, same programs and compilers, machine instructions post-G → after
(`exit_tails_saved` one-round model in brackets):

| | brogue | dungeon | life | sorts |
|---|---|---|---|---|
| `linux-x86_64` | 699976 → 652509 (−6.78%) [39766] | 1074168 → 904843 (−15.76%) [136566] | 98106 → 92626 (−5.59%) [4154] | 974248 → 816927 (−16.15%) [127125] |
| `windows-x86_64` | 700364 → 652922 (−6.77%) [39741] | 1082395 → 910610 (−15.87%) [138521] | 98855 → 93405 (−5.51%) [4124] | 983059 → 822694 (−16.31%) [129551] |
| `linux-x86_64`, after Correction 11 (row off → on) | 699976 → 652536 (−6.78%) | 1074166 → 915233 (−14.80%) | 98106 → 94478 (−3.70%) | 974246 → 825402 (−15.28%) |
| `windows-x86_64`, after Correction 11 (row off → on) | 700364 → 652924 (−6.77%) | 1082393 → 921257 (−14.89%) | 98855 → 95227 (−3.67%) | 983057 → 831440 (−15.42%) |

The first savings row is measured on today's dumps
(`/tmp/p171h/tool/hmerge.py`). The second row replays the same dumps with
plan-171-A §4.3's pairing rules applied to each epilogue: adjacent 8-byte
restores in one `ldp`, `ldr q` restores paired, and `add sp` folded when the
frame is ≤ 504 bytes with the save area at offset 0
(`/tmp/p171h/tool/hmerge_postA.py`); it was a model of A's output, and the
rows below it replace it with measurements (Phase 1, Correction 1). The
post-G rows: `bash /tmp/171h/tool/corpus.sh <mfb> <label>` (`mfb build -q
-ncode -target <t>` of scratch copies of the four examples), then
`python3 -I tools/ncode-census/census.py <dump>` for `instructions`,
`op:label`, `exit_rets` and `exit_tails_saved`; "after" is the same with the
plan's compiler. The model of 2026-10-21 (exits only, before A) predicted
4.11% on `sorts`; the measured saving is 21.41%, because §4 as built shares
every repeated tail, error construction and cleanup-pad exits included
(Correction 2), and Phase 4 orders the raise arguments so sites share more.

Variants weighed while planning (same corpus):
- Merging only the error exits: 37828 in `sorts` (`tails3.py`), a subset of
  the row above.
- Converting the shared exits to tail calls under the safe frame-escape rule:
  148 more in `sorts` (`tailfn.py`). Rejected by the owner.

### Verified properties

- *Most exits in a function share one text.* `finalize_frame` builds one
  restore list and emits it before each `ret` (read: `finalize_frame`,
  `restore_callee_saved`). The share of `ret`s in their function's largest
  group is 100% / 98.56% / 100% / 99.39% (brogue / dungeon / life / sorts).
  19 functions in `sorts` and 38 in `dungeon` have two or more groups, because
  §4 step 1's run also takes in result reloads (`ldr x0..x3, [sp, #k]`) that
  sit directly before the epilogue and differ per exit. Inspected in `sorts`:
  one group ends `ldr x1/x0/x2/x3; ldr lr; add sp; ret`, another
  `ldr lr; add sp; ret`. Grouping by exact text keeps that correct; each text
  is its own group (`/tmp/p171h/tool/groups.py`).
- *Every committed aarch64 `.ncode` golden has functions with ≥ 2 exits*
  (5–10 per golden, `groups.py` over `find tests -name '*.ncode'`), so all
  seven are expected to change.
- *An exit sequence holds no pc-relative instruction.* Restores are
  `sp`-based loads, `add sp`, `ret`; the shared `bl` is resolved by symbol. A
  copy behaves the same at any address.
- *Origin of a raised error is unaffected.* The park reads code, message and
  `ErrorLoc` from registers set before the `bl`
  (`builder_error_emission.rs:emit_park_error_block_from_registers`). The
  shared `bl` receives each site's own registers.

## 3. Design Overview

One post-frame rewrite per function, after every other machine row, so it sees
the final exit text (A's pairs, B's branches). Nothing upstream changes: no
builder, no frame code, no allocator.

**Correctness risk** is in two places, both unit-tested:
- the canonical copy must stay reachable by fall-through from its own block;
- a call is shared only when the `bl` is directly adjacent to the exit (no label
  between), so no branch lands between the `bl` and the epilogue.

**Debug-experience change (owner decision):** at `-O1`+ a stop inside a
shared exit reports the canonical copy's source line. This covers stepping
over a `RETURN` and `breakerror` running to the raiser. The printed error
origin stays exact. `--debug -O0` is unchanged; the man and spec pages say so.

**Gate class:** behavior-preserving, golden-changing. Expected diffs: every
aarch64 and x86-64 golden with a function that has two or more identical
exits. That is all seven committed aarch64 `.ncode` goldens (§2) and the
aarch64, `linux-x86_64` and `windows-x86_64` `.ncodesum` families. A
`linux-riscv64` golden diff is a bug to localize.

**Rejected alternatives**
- *One epilogue block built by `finalize_frame` itself* (emit the epilogue once
  and rewrite each `ret` to `b`). That would be Level 0, changing `-O0`
  output and the debugger's `-O0` contract. The owner chose `-O1`+.
- *Tail calls through the shared exit:* 148 instructions in `sorts`
  (§2), against a frame-escape proof whose failure corrupts memory.
- *Error exits only:* a subset (§2); the owner chose all identical exits.
- *riscv64:* owner scope.
- *x86-64 Linux only, Windows later:* the owner chose one design for both
  x86 targets, with plan-169 as a prerequisite instead of a follow-up.

## 4. Detailed Design

`shared_exit::share_exits(instructions)`, in each function:

1. **Find exits.** For each `ret` at index `r`, the exit starts at the
   earliest `s ≤ r` such that every instruction in `s..r` is an epilogue
   instruction: an `ldr*`/`ldp*` whose base is the stack pointer (`sp`, or
   the backend's `STACK_POINTER`, `rsp` on x86-64; any index mode), or
   `add_sp`. A label stops the run.
2. **Group** exits by the text of `s..=r` (op and fields, `source` ignored).
   Skip groups of one member, and skip groups whose sequence is `ret` alone
   (a `b` saves nothing there).
3. **Call subgroup.** Among a group's members, take those whose
   instruction `s−1` is a `bl` (directly adjacent). Pick the target `X` with the
   most such members; ties go to the lexicographically smallest symbol. It is
   a subgroup only with ≥ 2 members.
4. **Canonical copy.** If there is a call subgroup, it is the last member (by
   index) whose `s−1` is `bl X`. Otherwise it is the last member. Insert
   `label shared_exit_<n>` at its `s`. With a call subgroup, also insert
   `label shared_exit_call_<n>` immediately before its `bl X`. `n` counts
   groups within the function, so labels stay unique.
5. **Rewrite other members.** A call-subgroup member: replace `bl X` through
   `ret` with `b shared_exit_call_<n>`. Any other member: replace `s..=r` with
   `b shared_exit_<n>`. The `b` takes the replaced first instruction's
   `source`.
6. Count rewritten members into `stats::SHARED_EXITS`.

The canonical copy is never removed and keeps its own fall-through
predecessor. Every rewritten member ended in `ret`, so no instruction after it
was its successor. The new labels are reached only by the new branches. `b` has
a ±128 MiB range, so no relaxation is involved.

## Phases

> **NOTE — keep the checkboxes current** (same rules as plan-171-A).

### Phase 1 — census pattern and post-G baseline

- [x] Add an `exits` pattern to `tools/ncode-census/census.py`. Per function it
      counts `ret`s, groups and instructions saved by §4. Landed as
      `exit_tails` (metrics `exit_rets`, `exit_tails_shared`,
      `exit_tails_saved`, README row): the one-round trie model of §4 as built
      (Correction 2). `python3 -I tools/ncode-census/census.py
      /tmp/171h/sorts/sorts.ncode` → `exit_rets 8090`, `exit_tails_saved
      136981`. Prototype that produced §2's first measured row:
      ```python
      import json, sys, collections
      def funcs(p):
          fs = []; cur = None
          for l in open(p):
              s = l.strip()
              if s.startswith('"instructions"'): cur = []; fs.append(cur)
              elif s.startswith('{ "op"') and cur is not None: cur.append(json.loads(s.rstrip(',')))
          return fs
      def isrest(x): return ((x['op'].startswith('ldr') or x['op'].startswith('ldp')) and x.get('base') in ('sp', 'rsp')) or x['op'] == 'add_sp'
      def key(xs): return json.dumps([{k: v for k, v in x.items() if k != 'source'} for x in xs])
      for p in sys.argv[1:]:
          saved = n = 0
          for I in funcs(p):
              n += len(I); exits = []
              for i, x in enumerate(I):
                  if x['op'] == 'ret':
                      j = i
                      while j > 0 and isrest(I[j-1]): j -= 1
                      exits.append((j, i))
              groups = collections.defaultdict(list)
              for j, i in exits: groups[key(I[j:i+1])].append((j, i))
              for k, g in groups.items():
                  L = len(json.loads(k))
                  if len(g) < 2: continue
                  saved += (len(g) - 1) * (L - 1)
                  calls = collections.Counter(I[j-1]['target'] for j, i in g if j > 0 and I[j-1]['op'] == 'bl')
                  if calls:
                      t, c = calls.most_common(1)[0]
                      if c >= 2: saved += c - 1
          print(p.split('/')[-1], 'instrs', n, 'saved', saved, f'{100*saved/n:.2f}%')
      ```
- [x] Run it for `macos-aarch64`, `linux-x86_64` and `windows-x86_64` on the
      post-G tree. Record the measured "after A" row in §2, replacing the
      model, note the model's error, and add the x86 rows. Done for the four
      §2 programs (`/tmp/171h/corpus-table.txt`); the full corpus census is the
      parent's batch gate (owner directive 2026-10-31).

Acceptance: §2's second savings row is measured.
  Check: `grep -cE 'mod[e]lled' planning/plan-171-H-*.md` → 0 (est. 20 min — corpus build).
Commit: 11be171f6 (census `exit_tails`)

### Phase 2 — the row (Level 1)

- [x] `src/optimizer/opt2/shared_exit.rs`: `share_exits` (§4).
      `Backend::supports_shared_exits` with its three impls. Called last in
      `optimizer::opt2::machine::finish`. Built as the generalized §4 of
      Correction 2 (trie of tails ending in `ret` or `b`, rounds to a fixed
      point); the backend method is `Backend::shared_exit_min_length`
      (`Some(2)` AArch64, `Some(3)` x86-64 SysV and Win64, `None` riscv64;
      Correction 3).
- [x] `src/optimizer/opt2/shared_exit/tests/mod.rs` (`cargo test --bin mfb
      opt2::shared_exit` → 15 passed; the call-subgroup cases are the
      per-target shared runs of Correction 2, plus `b`-ended tails, prologue
      steps, the backend minimum, nested runs and the `source` field):
      - two and five identical exits;
      - a call subgroup of two targets with unequal counts;
      - a tie between call targets;
      - a label between `bl` and epilogue (call not shared, epilogue shared);
      - a label inside the restore run;
      - a group of `ret` alone (untouched);
      - two distinct exit texts in one function (two groups);
      - canonical copy last vs. first in the function;
      - `-O0` untouched.
- [x] `src/debugger/backtrace/tests/shared_exits.rs` (the tests are a
      directory now): `state_at` on an assembled function
      with merged exits. The pc is (a) after a `b shared_exit_0` in a later
      block, (b) inside the shared epilogue between two `ldp`s, and (c) at the
      shared `bl`. Each yields the CFA and `lr` slot of the unmerged layout.
      `cargo test --bin mfb debugger::backtrace` → 33 passed (3 new).
- [x] Catalog row "Shared function exits" (level 1, stage `machine`) and
      `stats::SHARED_EXITS`. `planning/optimizations.md`: "Tail merging (cross
      jumping)" `~` with the landing note (function exits only, Level 1,
      AArch64 and x86-64; owner decision 2026-10-21), and a line under "Prologue /
      epilogue optimization". Also the three folded-in rows (Phase 4).
- [x] rt fixtures: `tests/rt-behavior/functions/many-exits` (valid): a function
      with eight `RETURN`s on different paths and one with six fallible
      operations whose errors are caught and printed (code and origin line per
      site). `tests/rt-error/functions/many-exits-uncaught`: an uncaught raise
      from the fourth of six sites, whose expected stderr names that site's
      line. These prove the origin survives sharing. `risky` raises four
      error kinds from six sites; the uncaught fixture's fourth site is line
      19, column 16 (`Location: src/main.mfb:19:16` in its golden
      `build.log`, at -O0 and -O1 alike).
- [x] `tests/runtime/rt_codegen_forms.rs::shared_exits`: in the fixture's
      aarch64 `-O1` dump, the eight-`RETURN` function has one `ret` per
      distinct exit text and `b shared_exit_` branches. At `-O0` it has eight
      `ret`s. The `linux-x86_64` and `windows-x86_64` dumps show the same
      sharing; the `linux-riscv64` dump contains no `shared_exit_` label.
      With rounds to a fixed point `pick` has one `ret` and ≥ 7 branches on
      all four targets. `cargo test --release --test rt_codegen_forms
      shared_exits` → 1 passed.
- [x] `rt_regalloc_levels_agree`: add both fixtures.
      `shared_exits_agree_at_every_level` and
      `an_uncaught_raise_through_a_shared_exit_names_its_own_site_at_every_level`:
      `cargo test --release --test rt_regalloc_levels_agree -- shared_exits
      an_uncaught` → 2 passed.
- [x] Golden re-baseline (aarch64 and x86-64), following plan-171-A Phase 3's
      procedure. Proof is the `-ncode` diff of ONE fixture per target showing
      only exit rewrites (`census.py --diff`, `exits` pattern).
      Start compiler (`/tmp/171h-base` at `52c01279a`): `artifact-gate.sh …
      all` → `1741 tests, 1972 build(s), 2474 golden(s) checked, 0 diff(s)`.
      This plan's compiler before regeneration: 177 diffs — 175 `-ncode`
      dumps (39 each `macos-aarch64`/`linux-aarch64`/`linux-x86_64`, 37
      `windows-x86_64`, 14 app-mode dumps, **0 `linux-riscv64`**) and 2
      `macos-aarch64.mir`. Every `-ncode` diff classified against the start
      compiler (`/tmp/171d-tools/classify.sh`, `/tmp/171h/classify3.txt`): all
      175 have `b` up and `ret` down; the only other ops that rise are the
      combined forms of Correction 8 (`add_shift` in 18 dumps, `str_u8_idx`
      17, `str_u64_idx` 15, `ldr_u64_idx` 8, `madd` 8, `ldr_u8_idx` 4, `tbz`
      2), each with its parts falling. The `.mir` dumps hold post-frame
      helpers and the raise argument order (control-flow-if: `mov %argC3, %v`
      ×10 → `mov_imm %argC3` ×10, `ret` −12, `b shared_exit_*` +21). One
      fixture per target through the census (`census.py --diff`,
      `tests/byte-identity/strings`, `/tmp/171h/proof/strings-diff.txt`):
      `macos-aarch64` instructions 14779 → 12837, `exit_rets` 118 → 38,
      `exit_tails_saved` 1671 → 1; `linux-aarch64` 15053 → 13101; `linux-x86_64`
      17965 → 16032, `exit_rets` 118 → 37; `windows-x86_64` 18260 → 16347,
      `exit_rets` 117 → 36. Regenerated with `/tmp/171h/tool/regen.sh` (build
      the named dump, `cp` or `shasum -a 256`), then `artifact-gate.sh
      /tmp/171h/mfb-final all` → `1743 tests, 1974 build(s), 2478 golden(s)
      checked, 0 diff(s)`.
- [x] Runtime: `bash scripts/test-accept.sh target/release/mfb /tmp/171h-accept`
      on macOS; `bash scripts/linux-runtime-proof.sh target/release/mfb 2223 linux-aarch64`;
      `linux-runtime-proof.sh … 2227 linux-x86_64`; both fixtures on Windows
      box 206.
  - [x] macOS: `bash scripts/test-accept.sh /tmp/171h/mfb-final
        /tmp/171h-accept` → `acceptance tests passed (1778 test(s) ran)` (every
        rt-error fixture's `Location:` pinned in its `build.log`).
  - [x] Both fixtures on box 206 (`-O1`, `windows-x86_64`): `many-exits`
        prints the golden's lines (sites 0–5 at `src/main.mfb:36:16` …
        `51:28`), `many-exits-uncaught` prints `Location: src/main.mfb:19:16`
        and exits 255 (`$LASTEXITCODE`).
  - [~] `linux-runtime-proof.sh` on 2223 and 2227: deferred to the parent's
        batch gate (owner directive 2026-10-31).
- [x] Win64 unwinding: re-run plan-169-C's attach-and-backtrace check (its
      box and command, recorded in `planning/completed/plan-169-C-*.md`) on an
      `-O1` build. Every backtrace reaches `_main`. `examples/debug` built
      `--debug -O1 -target windows-x86_64` by this plan's compiler and the
      start compiler, `attach20.ps1` on box 206 (`C:\Users\test\p171h`),
      judged by `/tmp/169c/dbg/judge.py`: new **20 of 20** reach `_main` then
      only system frames (frame #0 `isPrime` 18, `ZwWriteFile` 2), start 20 of
      20. Discriminating stops inside `isPrime`'s shared copy (`win.ps1`,
      gdb `bt` + dbghelp `StackWalk64`): `+0x210` (the shared restores, reached
      by `jmp` from `RETURN TRUE` and the raise sites), `+0x220` (`add rsp`
      before `ret`) and `+0x16f` (the shared `RETURN` value move): each gives
      `isPrime, countPrimes, runRound, runRounds, main, _main,
      KERNEL32!BaseThreadInitThunk, ntdll!RtlUserThreadStart, 0x0`, and
      StackWalk64 `+0x1c65/+0x1c75/+0x1bc4, +0x1dd9, +0x207c, +0x54a4, +0xd817,
      +0x1400, kernel32, ntdll`.
- [x] Deferred to the parent's batch gate (owner directive 2026-10-31).
      Done at the parent's batch gate (2026-11-02): benchmark = Correction 11's interleaved A/B (preH / H / fix, 3 rounds x --run 10, min-of-mins: geomean 0.9710 over 469 rows vs preH; fib 46.65 -> 39.00 ms), corpus sizes in §2; boxes 2226 (924-926 passed, env-only failures), 2227 FILTER functions/rt-error/control-flow/trap 145/0, Windows 206 12/12 targeted; full suite 514b9a571 401 binaries (only the x86-pool-pressure fixed-path flake). On main at 514b9a571.
      Benchmark (macOS host): `./benchmark/language/run.sh 10` vs.
      `benchmark/language/baseline/mfb-O1.log` with `rank.py`; record rows and
      binary sizes of the four corpus programs (`ls -l`) before/after in
      Corrections. No baseline regeneration.

Acceptance: identical exits are shared at `-O1` on aarch64 and x86-64; outputs,
error origins and Win64 backtraces are unchanged.
  Check: `cargo test --bin mfb opt2::shared_exit debugger::backtrace` → pass (est. 3 min);
  `cargo test --release --test rt_codegen_forms shared_exits` → pass (est. 2 min);
  `linux-runtime-proof.sh … 2223 linux-aarch64` → 0 mismatches (est. 25 min — the only check that executes Linux aarch64 code);
  `linux-runtime-proof.sh … 2227 linux-x86_64` → 0 mismatches (est. 60–120 min, emulated — the only Linux x86 execution);
  the plan-169-C backtrace check → every trace reaches `_main` (the only proof the Win64 unwinder accepts shared exits).
Commit: db7c56c76 (row), 0dec4835e (raise order), 022939153 (fixtures, tests), cd6776db9 + 2c128904a (reglive, Correction 8), 5d1625ca9 + 45d972ddf (test reads, Correction 9), 26981a459 (file-size split), 5a79f1b0c (goldens); Correction 11: 6c62a06e5 (rule, units, spec), ff636069c (rt_codegen_forms, levels-agree), 575c5d35c (goldens)

### Phase 3 — spec and docs

- [x] `mfb spec tooling debugger` and `src/docs/man/debug/` (stepping and
      `breakerror` pages). At `-O1` and above, a stop in a shared exit, including
      `breakerror`'s run to the raiser, reports the shared copy's line. The
      printed error origin is exact. `--debug -O0` keeps every line exact. Run
      `.ai/man-content.md`'s rules for the man page; render both. The
      debugger reports addresses, not lines (`F: … +0x…`), so the pages say
      the stop shows the shared copy's *address* and `show error` the exact
      line (Correction 5). Spec: a paragraph after the ICF one in
      `10_debugger.md`; man: `debug/package.md` ("Build for debugging") and
      `debug/02_breakpoints.md` (`breakerror`); no banned word
      (`scripts/man-census.sh --banned-list`). Rendered: `mfb man debug | grep
      -c -i shared` → 2, `mfb man debug breakpoints | grep -c -i shared` → 1,
      `mfb spec tooling debugger | grep -c "Shared function exits"` → 1.
- [x] `mfb spec architecture aarch64-instruction-set` and
      `x86_64-instruction-set` (or the frame topic that describes epilogues):
      exits may be shared at `-O1`+; on Win64 a shared exit keeps the
      unwinder's epilogue form. The frame topic: `mfb spec memory
      native-calling-convention` ("Stack Frame, Prologue, and Epilogue"), and
      the row's mechanism next to the other machine rows in `mfb spec
      architecture native` (each `grep -c "Shared function exits"` → 1).
- [x] `.ai/codegen-invariants.md`: "after the machine hook, a function may have
      fewer `ret`s than exits; code that counts or patches epilogues must look
      for `shared_exit_` labels". Section "After the machine hook a function
      may have fewer `ret`s than exits", with the raise-argument order and the
      `in_tail` rule for address-dependent instructions.

Acceptance: the pages render with the new text.
  Check: `cargo test --bin mfb spec` → pass (est. 2 min); `target/release/mfb man debug | grep -c 'shared'` → ≥ 1.
Commit: 0a4797376

### Phase 4 — folded-in rows: shared trap stubs, error-path dedup, location compression

Added 2026-11-01 (owner task, step 4: "171-H (shared function exits; fold in
shared trap stubs, error-path dedup, source-location compression)").

**Measured current state** (start compiler `52c01279a`, `macos-aarch64`,
`sorts`, `/tmp/171h/sorts/sorts.ncode`): a raise site is twelve
instructions, `mov_imm x8, code; mov x3, x8; mov_imm x1, line; mov_imm x2,
col; adrp/add x4, message; adrp/add x0, file; bl _mfb_make_error_result;
bl _mfb_rt_park_error`, then the exit (`epilogue; ret`, or the cleanup-pad
moves and `b error_return_pad_N`). 11,198 `bl _mfb_make_error_result` in 747
functions (`grep -c`). Only the first four instructions differ between two
sites of one function; the message differs only between error kinds.

**Design.**
- *Error-path deduplication* is the row itself once a tail may end in `b`
  (Correction 2): every equivalent error tail of a function, the cleanup-pad
  exits included, keeps one copy. Per-site identity stays in the site's own
  location loads in front of the shared part — no site-ID argument, no table.
- *Shared trap stubs, in-function*: where the row runs (`shared_exit::
  min_length()` is `Some`) at Level 1, `emit_error_code_return` loads a
  constant code straight into its argument register **after** line and column
  (`mov_imm x1, line; mov_imm x2, col; mov_imm x3, code; message; file`),
  from the most site-specific argument to the least. The row then keeps one
  copy per function of `code; message; file; bl; bl; exit` per error kind, and
  each site is two location loads and a branch. A code held in a register
  keeps the old order (it may sit in an argument register the location loads
  overwrite). `-O0` and riscv64 keep the old order byte for byte.
- *Cross-function trap stubs* and *source-location compression*: measured
  after the above, declined (below).

- [x] `src/codegen/error/emission/builder_error_emission.rs`:
      `emit_error_code_return` / `emit_error_return` (`RaisedCode`), gated on
      `level_enabled(1)` and `shared_exit::min_length().is_some()`. `bl
      _mfb_make_error_result` copies in `sorts` 11,198 → 1,657 (`grep -c`);
      `opt2::checks::dead_edge_raises` finds the code immediate anywhere in its
      window, so the reorder changes nothing there.
- [x] Error-path deduplication: tails ending in `b` (unit test
      `tails_ending_in_a_branch_are_shared_too`), rounds to a fixed point
      (`calls_in_front_of_the_epilogue_are_shared_per_target`: the two kinds'
      copies end in one epilogue). Origins: the Phase 2 fixtures (every site's
      line and column printed at `-O0`..`-O3`, the uncaught one's `Location:`).
- [x] Cross-function shared trap stubs — declined, measured: after the
      above, what a stub shared across functions could still remove is each
      function's per-kind `mov_imm x3; adrp x4; add x4` chain (3 → one `bl`):
      2,525 / 3,132 / 259 / 2,684 chains over 6 / 13 / 5 / 13 distinct
      (code, message) pairs in brogue / dungeon / life / sorts
      (`python3 /tmp/171h/tool/locs2.py macos-aarch64 …`), so at most 2 ×
      chains = 0.70–1.11 % of the post-row stream before the stubs' own
      instructions, and only with a call between the location loads and
      `bl _mfb_make_error_result`. The file argument is per function, so a
      stub that also made the call would have to follow the file load and
      saves nothing. Recorded in `planning/optimizations.md` (row `~`, Declined
      rows table).
- [x] Source-location metadata compression — declined, measured: a site's
      location is two immediates. AArch64 has no one-instruction packed form
      (`movz`+`movk` is two); a site-ID table saves 4 bytes per site and costs
      8 per distinct location: brogue 2,819 sites / 383 locations (+8.2 KB,
      0.45 % of code), dungeon 5,267 / 2,494 (+1.1 KB), life 332 / 119
      (+0.4 KB), sorts 4,720 / 2,270 (+0.7 KB) (`locs2.py`), against an error
      helper ABI split (riscv64 keeps its form) and a dependent load per raise.
      `planning/optimizations.md` row `D`, with the measurement.

Acceptance: every raise of a function sharing an error kind is two location
loads and a branch at `-O1` on AArch64 and x86-64, every `Location:` exact.
  Check: `cargo test --release --test rt_regalloc_levels_agree -- shared_exits
  an_uncaught` → 2 passed; `grep -c '"bl", "target": "_mfb_make_error_result"'`
  on the `sorts` dump → 1,657 (start 11,198).
Commit: 0dec4835e (raise order), db7c56c76 (`b`-ended tails, rounds); declines recorded in this plan's commit

## Validation Plan

- Tests: `opt2::shared_exit` units, `debugger::backtrace` unit, `rt_codegen_forms`,
  both fixtures, levels-agree.
- Coverage: every function with ≥ 2 exits passes through the row at `-O1`.
  Check that `mfb build -vv` reports a non-zero `SHARED_EXITS` count on the
  fixture before trusting a green gate.
- Runtime proof: macOS acceptance; `linux-runtime-proof.sh` on 2223
  (aarch64) and 2227 (x86_64); Windows fixtures on box 206; the plan-169-C
  backtrace check.
- Doc sync: Phase 3.
- Final gate (once, after Phase 3): `cargo test --no-fail-fast > /tmp/171h.log 2>&1; echo EXIT=$?` → `EXIT=0`, `grep -c '^failures:' /tmp/171h.log` → 0 (est. 60–90 min; includes `artifact_gate_all` and `cli_dbg`).
  Run as the owner's 2026-10-31 split: here `scripts/test-fast.sh` with the
  targeted binaries, `artifact-gate.sh all` and a full `test-accept.sh`; the
  whole-workspace suite is the parent's batch gate.

## Decisions (owner, 2026-10-21)

1. Identical exit merging is part of plan-171, as its own letter H.
2. It covers every identical exit, not only error exits.
3. AArch64 and x86-64 (Linux and Windows, with plan-169 first), `-O1` and
   above. x86-64 was added on 2026-10-21 with the x86 letters I and J.
4. `--debug` builds are merged too, and the debugger docs state the line
   effect.
5. Tail calls are not in plan-171.

## Corrections

1. **§2's second savings row was a model; replaced by measurements**
   (Phase 1). The post-G dumps and this plan's compiler's, four programs ×
   three targets (`/tmp/171h/corpus-table.txt`): `macos-aarch64` machine
   instructions −7.44 % (life) to −21.41 % (sorts), x86-64 −5.51 % to
   −16.31 %. The model said 1.17–4.11 %; it counted only the epilogue plus one
   `bl` (§4 as first written).
2. **§4 generalized: tails, a trie, `b`-ended tails, rounds.** Prototyping §4
   on `sorts` (`/tmp/171h/tool/trie.py`): exits only (§4 steps 1–5) 36,527 +
   3,643 call instructions (5.07 %); the longest common run in front of every
   `ret`, of any instruction, 65,005 (8.20 %). The same argument as §4's
   ("every rewritten member ended in `ret`, so no instruction after it was its
   successor") holds for any run with no label and no block end inside, so the
   row shares the longest common run (`shared_exit.rs` module doc: a trie read
   back from the end, canonical copy = greatest share depth then latest end).
   Error exits through a cleanup pad end in `b error_return_pad_N`, not
   `ret` (seen in `/tmp/171h/n-macos-aarch64/sorts.ncode`), so a tail may end
   in `b` too — the "Error-path deduplication" row. One round leaves one full
   copy per distinct shared run (each error kind's copy ends in the same
   epilogue), so rounds repeat until one shares nothing; a new label cuts its
   copy's tail, so no round removes a branch target. Prologue steps never join
   a tail (`sub_sp`, a pre-index access, a Win64 `unwind` annotation).
3. **`supports_shared_exits` → `shared_exit_min_length`.** x86-64 `jmp rel32`
   is 5 bytes, as long as `add rsp, imm8; ret`, so x86-64 shares runs of 3+
   only; AArch64 2+; riscv64 `None`. No default, like `compare_branch_forms`.
4. **The raise order moves (Phase 4).** The builder's argument order decided
   how much of an error tail is common; a constant code now loads after the
   location where the row runs. `-O0` and riscv64 unchanged.
5. **The debugger shows addresses, not lines.** §3 says a stop in a shared
   exit "reports the canonical copy's source line". `mfb dbg` reports `F:
   <function>+0x<offset>` and `show error` prints the `ErrorLoc`; the docs say
   the stop shows the shared copy's address and `show error` stays exact.
6. **Coverage boundary.** `machine::finish` runs only where `finalize_frame`
   does; hand-written helpers that build their own frame (`_mfb_winapp_wndproc`,
   `_mfb_winapp_key_inject`) keep their exits — the residual `exit_tails_saved`
   95 on `windows-x86_64` `sorts` (`census.py --top exit_tails_saved`).
7. **Win64 check uses `--debug -O1`.** plan-169-C's breakpoints name
   functions, which only a `--debug` build keeps; `--debug` builds share exits
   too (Decision 4), so the check runs on the same code as `-O1`.
8. **A raise no longer kills a pool temporary; reglive had leaned on it.**
   Classifying the gate's diffs (`/tmp/171h/classify.txt`, op deltas against
   the start compiler, `/tmp/171d-tools/classify.sh`) found 12 dumps with an
   op count *rising* besides `b`/`label`. Localized in
   `tests/rt-behavior/math/multiply-add-forms` (`/tmp/171d-tools/fndiff.py`):
   `_mfb_fn_main` lost a `csneg` (`csel +1 csneg -1`). `opt2::plans::reglive`
   treats `bl` to any runtime helper as reading every register; the old raise
   order wrote its code through a pool temporary (`mov_imm x8; mov x3, x8`),
   which happened to kill `x8` before the call, and Phase 4's order does not,
   so the negation's temporary stayed live into the raise. Fix (`cd6776db9`,
   `2c128904a`): `_mfb_make_error_result`, `_mfb_rt_park_error` and
   `_mfb_build_error_loc` — built by the allocator, inputs in argument,
   result and pinned registers only — read every register outside the pool,
   like a compiled function; applied only where the raise order moved, after
   the next gate showed three `linux-riscv64` dumps changing (`and_imm`,
   `rv.br` → `tbz`) with the rule unconditional. With it the combine row forms
   more than before in error-heavy code (`add_shift`, `madd`, `*_idx` up, their
   parts down): the expected effect of the error paths no longer reading
   everything.
9. **Two existing tests read one exit as "up to the next `ret`".**
   `vreg_frame::tests::pairs::every_return_gets_the_same_epilogue` and
   `builtins_codegen::canvas::the_skip_reports_false_and_the_publish_reports_true`
   failed in `cargo test --bin mfb` (6437 passed, 2 failed). Both read a
   default-level stream in which this plan's row now, by design, ends all but
   one copy of an exit with `b shared_exit_N`. Each kept its assertion and
   now reads `-O0` (the frame test also asserts the `-O1` branch); 4-point
   proofs in `5d1625ca9` and `45d972ddf`.
10. **File-size budget.** The raise order took
    `builder_error_emission.rs` to 1008 code lines (`cargo test --test
    file_size_budget`: `NEW code 1008 > 1000`); the raise tail moved to
    `builder_error_emission/raise.rs` (`26981a459`, output identical).
11. **Shared success exits cost the hot path a taken branch; they stay in
    place, and a skipped exit inverts its test** (`6c62a06e5`). The parent's
    A/B (macOS M2, 3 interleaved rounds × `--run 10` of the `-O1` language
    benchmark, row min-of-mins) found `recurse fib` +25 %, `tree treewalk`
    +30 %, `list (Fixed) sum` +73 %, `crypto sha256` +20 %. Cause, measured
    against the same compiler with the row off (`min_length()` → `None`,
    `/tmp/hperf/mfb-noshare`; `python3 -I /tmp/hperf/tool/cmp.py
    /tmp/hperf/ab1 N H`, load 7–17): fib 46.154 → 55.862 ms, treewalk 12.828
    → 16.795, sum 0.349 → 0.603, sha256 1.551 → 1.793; with the row off
    every named row is within 4 % of the pre-H compiler except the
    `findLastIndex` (Fixed), (Record-Fixed) and (State-Fixed) rows (+20 %,
    gone with the rule below: placement). `-ncode`
    of `fib` (`/tmp/hperf/bench-H`): the base case `IF n < 2 THEN RETURN n`
    ended `mov x1, x8; b shared_exit_0`, and `shared_exit_0` was the last
    return's `mov x0, #0; b shared_exit_3` — round two had cut the kept
    success copy at the epilogue it shares with the raise, which ends later
    and so was kept. The base case took two taken branches per call, the
    last return one; `walkWeighted` and `findLastIndexFromEnd` had the same
    shape. Every row the A/B named is a success exit sharing a call-free run,
    except `sum` and `copy`, whose timed code is the same text with the row
    on and off (`/tmp/hperf/lfsum-{N,H}.txt`: the inner loop is untouched,
    only an untimed early return and a raise changed) — placement.
    Rule chosen (`shared_exit::exit_shape`): a run leaves for its kept copy
    only (a) when the conditional branch directly in front of it skips
    exactly it, to a label directly after it — a failed call's propagation
    `cbz x0, call_ok; <run>; call_ok:` — and then the test is inverted to the
    shared copy (`cbnz x0, shared_exit_N`), which removes the run *and* the
    `b`, and the path that goes on falls through instead of taking the test;
    or (b) when it holds or directly follows a call (a raise; a branch next
    to a call is noise). Any other run stays, so a success exit keeps its
    epilogue and the round-two cut never happens. Weighed and not taken: a
    function-size threshold (fib, `walkWeighted` and the predicates are
    small, but so are a large function's hot returns), keeping only the
    first return (still a branch per other return), aligning the shared
    labels (the cost is the branch, not the target). Size, the §2 corpus,
    `bash /tmp/hperf/tool/corpus.sh <mfb> <label>` (machine instructions,
    `census.py` `instructions − op:label`), row off → H → this rule:
    `macos-aarch64` brogue 504495 → 454893 (−9.83 %) → 455159 (−9.78 %),
    dungeon 880294 → 700544 (−20.42 %) → 711224 (−19.21 %), life 80395 →
    74413 (−7.44 %) → 76083 (−5.36 %), sorts 791850 → 622186 (−21.43 %) →
    630817 (−20.34 %); x86-64 in §2. The rule keeps 94–100 % of H's saving
    on brogue, dungeon and sorts and 66–72 % on `life`, whose largest loss
    (`patternFor`, 1314 instructions) is error cleanup reached through a
    label (`owned_value_free_skip_N: mov x1, x21; …; <epilogue>`), cold but
    not recognizable as such without block frequencies.
    Speed, the same A/B on this compiler (`/tmp/hperf/ab4`, preH / H / this,
    `python3 -I /tmp/hperf/tool/cmp.py /tmp/hperf/ab4 preH F3`, load
    19–56): fib 46.649 / 56.121 / 39.002 ms, treewalk 14.014 / 16.814 /
    12.328, sha256 1.481 / 1.797 / 1.481, hmac 2.018 / 2.365 / 1.985,
    scalarbench classify 1.822 / 2.073 / 1.463, list (Fixed) sum 0.359 /
    0.594 / 0.360, list (Record-Fixed) copy 0.449 / 0.694 / 0.441,
    findLastIndex (Fixed) 0.767 / 0.884 / 0.692, (Record-Fixed) 0.767 /
    0.916 / 0.691, (State-Fixed) 0.768 / 0.909 / 0.692; geomean over 469
    rows 0.9710 against pre-H. fib and treewalk are faster than before H:
    each recursive call's failure test now falls through. The rows slower
    than pre-H in one run and not the next are placement: each candidate
    rule's run had a different set (`list (Dynamic) partition` 1.25 with
    the first rule, `set (Fixed) toList` 2.18 with the second, `map
    (Dynamic) values` 1.43 and `list (Record-Fixed) sortBy` 1.19 with this
    one), each within 3 % in the other runs; `list (Dynamic) forEach`'s
    timed region and every function it calls are the same text in the
    second and third rule's dumps and `sortBy`'s differ by one inverted
    allocation test (`python3 -I /tmp/hperf/tool/fnset.py`). Padding proof,
    two drivers of the benchmark's own sources: K never-taken `IF`s in
    `parseRun` (untimed), K = 0..7, row off / H / second rule
    (`/tmp/hperf/tool/mkpad.sh`), `set (Fixed) toList` 0.856–0.953 ms on
    all three; K never-taken `IF`s inside `runVm`'s `WHILE`, K = 0..5
    (`mkpadin.sh`), `interp vm` row off 10.48–13.91, this rule 9.87–14.03,
    the order flipping between K = 0 and K = 1, while fib (row off 45.6–46.4,
    H 55.9–56.8, this 36.7–37.3) and treewalk (12.9–13.2 / 16.8–17.1 /
    12.1–12.4) hold their order at every K.
    Tests: `rt_codegen_forms::fib_keeps_its_returns_and_branches_to_the_shared_exit_on_failure`
    (RED on `22f4ee1e8`, whose base case is `b shared_exit_0`);
    `shared_exits` now asserts `pick`'s eight success exits stay and
    `risky`'s raises share (4-point proof in `ff636069c`);
    `rt_regalloc_levels_agree::a_failure_propagates_through_inverted_tests_at_every_level`;
    seven new `opt2::shared_exit` units, nine edited (proof in `6c62a06e5`).
    Goldens: 177 diffs (`575c5d35c`), each undone-and-compared against
    `22f4ee1e8` with `/tmp/hperf/tool/gatecls.sh`: 15079 functions, 0
    differing once the shared exits are inlined back.

Gates (once, at the end, on `/tmp/171h/mfb-final` = `26981a459`'s release
build): `artifact-gate.sh all` → 0 diffs after regeneration (above);
`test-accept.sh` → 1778 passed; `scripts/test-fast.sh --test rt_codegen_forms
--test rt_regalloc_levels_agree --test codegen_win64_{fp_callee_saved,
entry_seed_scratch,entry_stack_balance,app_resource_path,host_paths} --test
cli_dbg --test rt_entry_error_location --test codegen_parked_error_source_free
--test codegen_trap_error_free --test rt_error_value_copies --test
file_size_budget` → `test-fast: ok`; `cargo test --bin mfb` → `6440 passed;
0 failed; 5 ignored` (test-fast's own bin run: 6423 passed / 17 skip-listed;
rt_codegen_forms 23, rt_regalloc_levels_agree 11, cli_dbg 21,
rt_entry_error_location 7, file_size_budget 35). Deferred to the parent's
batch gate (owner directive 2026-10-31): the workspace suite, the Linux box
runtime proofs, the corpus census and the benchmark.

Gates for Correction 11 (once, at the end, on `ff636069c`'s release build;
docs-only commits after it, the dump identical: `cmp` of the benchmark's
`-ncode` with `355690767`'s build): `cargo test --bin mfb` → `6454 passed;
0 failed; 5 ignored`; `scripts/test-fast.sh --test rt_codegen_forms --test
rt_regalloc_levels_agree --test codegen_win64_{app_resource_path,
entry_seed_scratch,entry_stack_balance,fp_callee_saved,host_paths} --test
cli_dbg --test rt_entry_error_location --test file_size_budget` →
`test-fast: ok` (bin 6437 passed / 17 skip-listed; rt_codegen_forms 24,
rt_regalloc_levels_agree 12, cli_dbg 21, rt_entry_error_location 7,
file_size_budget 35); `artifact-gate.sh target/release/mfb all` → 177 diffs,
classified (Correction 11), regenerated, then `2478 golden(s) checked, 0
diff(s)`; `test-accept.sh target/release/mfb /tmp/hperf/accept` →
`acceptance tests passed (1780 test(s) ran)`. Not run (owner directive
2026-10-31, and no qemu/VMs): the workspace suite, the Linux box runtime
proofs, the Win64 box-206 backtrace check — the inverted test is a
conditional branch the plan-169 unwinder already classifies inside the
body, and `debugger::backtrace` units pass.

## Summary

The largest single size win in plan-171: 5.4–20.3 % of machine instructions
on AArch64 and 3.7–15.4 % on x86-64 (four example programs, measured, after
Correction 11; 7.4–21.4 % and 5.5–16.3 % before it, at the cost of a taken
branch on every success exit), in a rewrite that adds no instruction form;
the builder change is one argument order. Success exits keep their own
epilogue and a failed call's test branches straight to the shared exit, so
the hot path loses a taken branch per fallible call (`fib(35)` 46.6 → 39.0
ms against the compiler before this plan). Its risks are a misplaced canonical copy and a run shared across a
label. Both are unit-tested, the error-origin fixtures prove raises still
report their own site, and box 206 proves Win64 unwinding through a shared
exit.
