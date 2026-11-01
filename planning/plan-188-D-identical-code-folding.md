# plan-188-D: Identical code folding

Last updated: 2026-11-01
Effort: medium (1h–2h)
Depends on: plan-188-C (letter order only — no shared code)

Monomorphization, package helpers and platform variants leave functions whose
finished machine code is identical: 550 removable functions, 51,921 instructions in
the macos-aarch64 corpus. This sub-plan lands the catalog row "Identical code
folding" (Level 1 since the 2026-10-24 review): after every function of a module
is finalized, functions with identical code, frame and relocations are folded into
one, and every reference to a removed symbol is redirected to the survivor. The
outcome: at `-O1` without `--debug`, no two functions in a native code plan have
identical normalized code; with `--debug` or at `-O0` nothing is folded; every
program prints the same output.

References:

- `src/codegen/engine/builder/lower_module.rs:lower_module_for_platform` (where the
  plan's `functions` are assembled, after `bind_deferred_relocation_libraries`).
- `src/codegen/engine/types/types.rs:NativeCodePlan`, `CodeFunction`,
  `CodeRelocation`, `CodeDataObject` (no relocation field).
- `src/arch/encode_plan.rs:encode_plan` (symbols are laid out from
  `plan.functions`).
- `src/target/shared/nir/mod.rs` (`NirModule::debug`, the `--debug` switch).
- `planning/optimizations.md` "Review of 2026-10-24 — the default-level exception"
  (the ICF bullet: exact byte equality, relocations as identity, `--debug` folds
  nothing).
- `mfb spec language types` §4.11 (functions are not comparable),
  `mfb spec tooling debugger` (symbols).

## Prerequisites

The family's prerequisites are in plan-188-A. In addition:

| Must be true | Command | Status |
|---|---|---|
| plan-188-C complete | `ls planning/plan-188-C-* → no matches` (archived) | NOT MET (2026-11-01: `planning/plan-188-C-block-layout.md` present) — WAIVED: letter order only, no shared code; the owner's parallel-run directive (2026-10-31) runs 188-D beside 188-C (Correction 1) |

## 1. Goal

- Row "Identical code folding" (level 1, stage `codegen`),
  `src/optimizer/icf.rs:fold(functions, entry_symbol) -> u64`, called from
  `lower_module_for_platform` before the plan is built, gated
  `level_enabled(1) && !module.debug.enabled`.
- After it runs, no two `CodeFunction`s of the plan share a fold key (§4.1).

### Non-goals (explicit constraints)

- No merging of functions that differ in anything but local label spelling and
  self-reference (no "similar" functions, no parameterized merging — that is the
  Level-4 "Function merging (IR-level)" row).
- No change to data objects (they hold no relocations, so no data references a
  function symbol).
- `--debug` builds and `-O0` fold nothing; the entry symbol `_main` is never
  removed.
- No object-writer change: folded symbols are removed and redirected, not aliased.

## 2. Current State

Every `CodeFunction` reaches `encode_plan`, which lays out one symbol per
function. Nothing compares functions.

Measured (`python3 -I /tmp/p188/icf.py <KEEP dumps>`: per project, key = the
instruction list with function-local labels renamed in order of first appearance
and the function's own symbol replaced by `SELF`; base release `mfb` of
`d58b5397a`):

| Target | groups | removable functions | removable instructions | of all instructions |
|---|---|---|---|---|
| macos-aarch64 | 282 | 550 | 51,921 | 0.19 % of 27,057,789 |
| linux-x86_64 | 240 | 466 | 57,444 | 0.19 % of 30,519,671 |
| linux-riscv64 | 61 | 75 | 38,770 | 0.86 % of 4,506,516 |

The largest groups (macos-aarch64) are platform and package helpers duplicated
across variants: `_mfb_ifn_canvas_5FpolyCurveRecord` (322 instructions, twice, in
11 projects), `_mfb_macapp_canvas_mouseDown` / `rightMouseDown` /
`otherMouseDown` (109 each), `_mfb_ifn_canvas_5FmetalRenderable` (54, twice, in
12 projects), and many 3–8-instruction stubs. The probe does not compare frames or
relocation records separately; the row does (§4.1), so its count can only be
lower.

## 3. Design Overview

A module-level pass over the finished `Vec<CodeFunction>`. Grouping by an exact
key, survivor = earliest in plan order (or `_main`), removal plus redirect of every
reference, repeated until a round folds nothing (a redirect can make two callers
identical). Behavior-preserving because the survivor executes the same
instructions with the same relocated operands as each removed copy, and MFBASIC
cannot compare function values (§4.11) or print a stack trace.

**Correctness risk** is a reference the redirect misses: a symbol named somewhere
other than an instruction field or a `CodeRelocation`. Data objects hold none
(`CodeDataObject` has no relocation field); hand-written emitters reach functions
only through `bl`/`adrp` + relocation. A miss fails the link loudly
("internal relocation target … is not defined"), never silently.

**Byte-identity is not the gate.** Fixtures with duplicate functions move on
every target (canvas/app and package-heavy ones); classified by the row's `-v`
count and runtime equality.

Rejected alternatives:

- **Symbol aliases in the object writers** (keep both names at one offset). Needs
  a change in each container writer and leaves two names per address in debugger
  and profiler output; redirection needs neither.
- **Folding at `--debug`.** The review's ICF bullet: a `--debug` build keeps every
  symbol.

## 4. Detailed Design

### 4.1 Fold key

For a `CodeFunction f`: the sequence of its instructions, each rendered as the op
mnemonic plus its fields in order, where a field naming one of `f`'s own labels is
replaced by its first-appearance index and a field naming `f.symbol` by `SELF`;
then `f.frame.stack_size`, `f.frame.callee_saved`, `f.stack_slots` (name, type,
offset), and `f.relocations` (with `from` dropped and `to == f.symbol` as `SELF`;
`kind`, `binding`, `library` kept), in order. `params`/`returns` are excluded
(metadata only; two functions with equal code are interchangeable at every call
site). Groups are kept in a `BTreeMap` keyed by the rendered key so the result is
deterministic.

### 4.2 Fold

1. Build groups. For each group of two or more: survivor = `_main` if present,
   else the earliest in plan order; record `removed → survivor`.
2. Delete removed functions. In every remaining function, replace each instruction
   field and each `CodeRelocation.to` equal to a removed symbol by its survivor.
3. Repeat from 1 until a round removes nothing. Count removed functions in
   `stats::IDENTICAL_FUNCTIONS_FOLDED`.

Placement: in `lower_module_for_platform`, after
`bind_deferred_relocation_libraries` and before `NativeCodePlan { … }` /
`plan.validate()`, so the `-ncode` dump and every later stage see the folded plan.

## Phases

> **NOTE — keep the checkboxes current** (template rules).

### Phase 1 — the row

- [x] `src/optimizer/icf.rs` (§4), `pub(crate) mod icf;` in `src/optimizer/mod.rs`;
      the call in `lower_module_for_platform`; catalog row "Identical code folding"
      (level 1, stage `codegen`); stats counter. (`fold(functions, entry, debug)`
      self-guards, Correction 2; `mfb build -O1 -v examples/canvas/rain` →
      `Identical code folding: 21`.)
- [x] Unit tests (`src/optimizer/icf/tests.rs`): two identical functions fold and a
      caller's `bl` is redirected; a function-value `adrp`/`add_pageoff` of the
      removed symbol is redirected; differing only in label spelling folds; a
      self-recursive pair folds; differing frame, stack slots, or one relocation's
      `library` does not; a chain that becomes identical after a redirect folds in
      round two; `_main` survives; `--debug` and `-O0` fold nothing; output order of
      survivors is stable. Plus: a label order mismatch, calls to different
      functions, a local label spelled like a removed symbol, a module with no
      entry. `cargo test --bin mfb icf` → 12 passed.
- [x] `tests/runtime/rt_codegen_forms.rs::identical_code_folding`: a fixture
      `tests/rt-behavior/functions/identical-bodies` with two user functions of
      identical multi-statement bodies (so leaf inlining, which takes only a
      single `RETURN <expression>`, leaves them) called directly and through a
      `FUNC` value prints the same
      at `-O0` and `-O1`, and its `-O1` dump has one of the two symbols.
      (Every target's dump: 2 at `-O0`, 1 at `-O1`; host output equal. `cargo
      test --release --test rt_codegen_forms identical_code_folding` → 1 passed.
      The fixture's bodies are String-returning `IF`s: a body with checked
      arithmetic carries its source line as an immediate, so two such user
      functions never fold.)
- [x] Golden re-baseline, every target (plan-188-A Phase 1's procedure;
      classification: the `.ncode` of a moved fixture differs only by removed
      functions and redirected symbol names, checked on one fixture per target
      with `census.py --diff`). (59 `.ncode` goldens on all five targets, each
      classified by whole-plan equality with the start compiler's plan plus the
      fold — Correction 6; then `scripts/artifact-gate.sh target/release/mfb all`
      → 2474 golden(s) checked, 0 diff(s).)
- [x] Runtime: `bash scripts/test-accept.sh target/release/mfb /tmp/188d-accept`;
      Parent's batch gate (2026-11-01) at 8d11cd4c9: linux-runtime-proof.sh 2226 (aarch64 glibc) 923 passed, 4 environmental (libsnd dlopen, net ping); 2232 (riscv64 glibc) 927 passed, 0 failed; 2227 (x86-64 musl) FILTER=functions 37/0 and control-flow 43/0; Windows 206 identical-bodies, match-jump-table, integer-div-by-constant, if-select-shapes, integer-compare-values at -O1/-O3 10/10 identical to goldens; full suite 8d11cd4c9 393 binaries: codegen_helper_scratch_release (folded helpers; fixed fd24c3711), bug-1141, main's bug-1149. Merged to main fd24c3711. Benchmark: see plan-171-E's combined run (geomean 1.0056).
      `linux-runtime-proof.sh` on 2223 (linux-aarch64) and 2227 (linux-x86_64);
      the new fixture on 2229 (linux-riscv64) and on `test@192.168.1.206`
      (windows-x86_64); `scripts/test-macapp.sh` (the folded `_mfb_macapp_*`
      mouse handlers are app-mode code no console fixture runs) and
      `scripts/test-appimage.sh --libc both` (the GTK twins).
      Done: test-accept → `acceptance tests passed (1776 test(s) ran)`;
      `scripts/test-macapp.sh target/release/mfb` → `macOS app mode runtime tests
      passed`, but headless: its GUI tests (keystroke, canvas pointer publication)
      are skipped without `MFB_MACAPP_GUI=1`, so no folded mouse handler was
      executed — the GUI run is left to the parent with the box runs. Remaining: the GUI run,
      the box runs (`linux-runtime-proof.sh` 2223/2227,
      the fixture on 2229 and box 206) and `test-appimage.sh --libc both` —
      deferred to the parent's batch gate (owner directive 2026-10-31).

Acceptance: duplicates are gone at `-O1` and every target's output is unchanged.
  Check: `cargo test --bin mfb icf` → pass (est. 2 min);
  `cargo test --release --test rt_codegen_forms identical_code_folding` → pass
  (est. 2 min); `mfb build -O1 -v examples/canvas/rain` reports a non-zero
  "Identical code folding" count (est. 1 min); the app-mode scripts → pass
  (est. 20 min — the only execution of the folded app handlers).
  Measured: `icf` 12 passed; `identical_code_folding` 1 passed; rain 21; app
  scripts: macapp headless passed, GUI and appimage deferred (box above).
Commit: 9f751f735 (row, tests, fixture), 479b25096 (59 goldens), 778921365
  (three lowering-surface tests read the unfolded plan), d693506f5 (size budget:
  the AArch64 decoder table split, pre-existing from plan-171-G)

### Phase 2 — docs

- [x] `mfb spec tooling debugger`: at `-O1`+ without `--debug`, functions with
      identical code share one symbol; `--debug` keeps every symbol.
      `mfb spec architecture native`: the row. (`backtrace` section: a frame in a
      removed copy is the survivor's frame and unwinds identically; such a build
      names no program function anyway. `06_native.md`: the fold paragraph.
      `cargo test --bin mfb spec` → pass, citations resolve.)
- [x] `planning/optimizations.md`: row "Identical code folding" `Imp` → `Y` with
      the measured count. (Y count 85 → 86, the file's awk → `86 10 4 194`.)

Acceptance: `COLUMNS=400 target/release/mfb man optimizations | grep -c 'Identical code folding'` → 1 (est. 1 min; Correction 7). Measured: 1.
Commit: 38e4307b7

## Validation Plan

- Tests: icf units; `rt_codegen_forms::identical_code_folding`; the app-mode
  scripts.
- Coverage check: the row's `-v` count on `examples/canvas/rain` and
  `examples/brogue`.
- Runtime proof: Phase 1's runs.
- Doc sync: Phase 2.
- Final gate (once): `bash scripts/test-fast.sh`; artifact gate `0 diff(s)` after
  classified regeneration; `test-accept.sh` full; `cargo test --workspace
  --no-fail-fast` → `EXIT=0` (est. 60–90 min).

## Gate record (2026-11-01, worktree `opts-188D`, base `92976e289`)

- `bash scripts/test-fast.sh` → `test-fast: ok` (fmt, check, build, skips, tests).
- `cargo test --bin mfb` → 6392 passed, 0 failed, 5 ignored (after
  `778921365`; at `9f751f735` 3 failed — Correction 8).
- Targeted (`cargo test --release --test …`): rt_codegen_forms 22 passed,
  rt_regalloc_levels_agree 9, cli_dbg 21, rt_debug_report 9,
  link_macos_unique_imports 1, link_linux_pie_headers 3,
  link_linux_rodata_readonly 3, link_macos_rodata_readonly 1,
  file_size_budget 35 (no banner after `d693506f5`).
- `scripts/artifact-gate.sh target/release/mfb all` → 59 diffs, all
  classified (Correction 6), regenerated → 2474 golden(s) checked, 0 diff(s).
- `scripts/test-accept.sh target/release/mfb /tmp/188d-accept` →
  `acceptance tests passed (1776 test(s) ran)`.
- `scripts/test-macapp.sh target/release/mfb` → passed (headless).
- `[~]` deferred to the parent's batch gate (owner directive 2026-10-31):
  `cargo test --workspace`, the box runtime proofs, `test-appimage.sh --libc
  both`, the macapp GUI run, `census.py --diff`.

## Decisions

- Level 1, `--debug` folds nothing — owner, 2026-10-24 review
  (`planning/optimizations.md`, "Identical code folding 4 → 1").
- Redirect instead of alias — author's call (§3).

## Corrections

1. **Prerequisite waived (2026-11-01).** plan-188-C is not archived
   (`ls planning/plan-188-C-*` → `plan-188-C-block-layout.md`). The dependency is
   letter order only (this plan shares no code with 188-C); the owner's
   parallel-run directive runs 188-D in its own worktree beside it. Win64 unwind
   tables (plan-169-A) land in parallel too: a folded function simply has no
   `.pdata` entry of its own, since it no longer exists in the plan — the
   parent reconciles at merge.
2. **Signature.** `fold(functions, entry_symbol, debug) -> u64` self-guards
   (`enabled(debug)` = `!debug && level_enabled(1)`), like every other row, so
   the `--debug`/`-O0` unit tests drive `fold` itself. It also folds nothing for
   a module with no program entry (`entry_symbol` `None`): only a program is
   encoded into an image, and a module without one may have its symbols named
   from outside the plan.
3. **A local label can be spelled like a function symbol.**
   `_mfb_macapp_reconcile` branches to its own label `_mfb_macapp_reconcile_canvas`,
   which is also a function's symbol (`examples/canvas/rain` `-ncode`). The key
   tests "own label" before "own symbol", and the redirect never rewrites a field
   naming a label of the function it is in.
4. **Leaf-inlining is not the only fold blocker for user code.** A user body
   with checked arithmetic, or anything that can raise, carries its source
   location as a code immediate, so two such functions at different lines never
   fold (correct: they report different locations). The fixture uses
   String-returning `IF` bodies.
5. **Measured fold counts** (`mfb build -O1 -v`): `examples/canvas/rain` 21
   functions / 643 instructions on macos-aarch64 (the `_mfb_macapp_canvas_*`
   mouse-handler twins, `metalRenderable`/`vulkanRenderable`), 12 on
   linux-x86_64; `examples/brogue` 0. The plan's 550-function corpus figure is
   the census of all 56 projects; `census.py --diff` is deferred (below).
6. **Golden classification.** The artifact gate on the new compiler
   (`scripts/artifact-gate.sh target/release/mfb all`) showed 59 diffs, all
   `.ncode` (57 `.ncodesum` + 2 macOS app `.ncode` dumps), on every target. Each
   (fixture, target) was rebuilt with the start compiler (`92976e289`) and the
   new one, and `/tmp/188d-tools/simfold.py` applied this plan's fold to the
   start compiler's whole plan and compared it with the new plan: all 59
   `EXACT` (209 functions, 9,629 instructions removed; nothing else in any plan
   changed). That replaces `census.py --diff` on one fixture per target with a
   whole-plan equality on every moved fixture.
7. **Phase 2's check as written reads 0.** `mfb man` wraps the table cell
   ("Identical code" / "folding" on two lines) at the terminal width, so
   `grep -c 'Identical code folding'` on a narrow pipe prints 0; with
   `COLUMNS=400` it prints 1. The check now pins the width.
8. **Three lowering-surface unit tests read the folded plan.** `cargo test
   --bin mfb` on `9f751f735`: 3 failed (the canvas surface/program "lowers on
   every app-capable backend" pair, and closure_carry's one environment routine
   per capturing closure) — each lists `plan.functions` by name, and the fold
   removes lowered functions whose code another already has (the Linux Vulkan
   stubs fold into the Metal ones, so the per-backend lists differ). The
   assertions are unchanged; the tests lower through
   `testutil::code_for_src_unfolded` (this row off, `cfg(test)`), with the
   4-point proof in `778921365`.
9. **Deferred to the parent's batch gate (owner directive 2026-10-31):**
   `cargo test --workspace`, the remote box runtime proofs,
   `test-appimage.sh`, `census.py --diff`. Unproven at runtime by this plan:
   linux-aarch64, linux-x86_64, linux-riscv64 and windows-x86_64 (their folded
   plans are proven equal to the start compiler's plan with only the fold
   applied, and macOS runs them).

## Summary

Small, size-only (0.19 % of instructions on AArch64 and x86-64, 0.86 % on
riscv64), low risk: a missed reference fails the link instead of miscompiling.
