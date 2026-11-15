# plan-191-E: Function ordering by a static call graph

Last updated: 2026-11-11
Effort: medium (1h–2h)
Depends on: plan-188-C (within-function layout, landed), plan-188-D (ICF, landed)

The catalog row "Code layout / block placement" (Level 2) is `~`: plan-188-C moved
cold blocks to the end of each function, but functions are emitted in lowering
order: the platform glue first, then the program entry, the user's functions,
then the monomorphized package helpers and the runtime helpers. A function sits next to its
lowering neighbour, not next to the functions it calls. This sub-plan adds the
profile-free half of the row: at `-O2` and above, outside `--debug`, the
program's functions are reordered by a static call graph so each hot callee
sits behind its most frequent caller (C3 call-chain clustering), and functions
reached only from cold sites (error construction, error exits, error-return
pads) or never referenced move to the end. Profile-guided ordering stays with
the PGO row. The outcome: same instructions and the same code size, a
different function order, every program's output unchanged.

References:

- `src/codegen/engine/builder/lower_module.rs:lower_module_for_platform` (the
  plan's `functions`, after `icf::fold`).
- `src/arch/encode_plan.rs:encode_plan_with_unwind` (text order = plan order).
- `src/optimizer/icf.rs` (plan-188-D; the module-level row this one follows).
- `src/optimizer/opt2/layout.rs:COLD_EXIT_PREFIX`,
  `src/codegen/engine/control/builder_exits.rs:error_return_pad_label`,
  `src/codegen/error/constants/error_constants.rs` (the error constructors).
- `src/os/windows/link/unwind.rs` (`.pdata` sorted by address),
  `src/os/{macos,linux,windows}/link/mod.rs` (entry resolved by symbol name).
- `src/arch/{aarch64,x86_64,riscv64}/encode/relax.rs` (relaxation is per
  function); `aarch64 bl` (`branch26`, ±128 MiB), riscv64 `auipc`+`jalr`
  (`riscv_call`), x86-64 `call rel32`: every cross-function reference is a
  relocation.
- Ottoni & Maher, "Optimizing Function Placement for Large-Scale Data-Center
  Applications" (CGO 2017) — C3, the algorithm lld's
  `--call-graph-profile-sort` implements; here driven by static weights.

## Prerequisites

| Must be true | Command | Status |
|---|---|---|
| plan-188-C landed (cold tails, `cold_exit_N` labels) | `ls planning/completed/plan-188-C-*` | MET (2026-11-11) |
| plan-188-D landed (ICF runs before the plan is built) | `ls planning/completed/plan-188-D-*` | MET (2026-11-11) |

## 1. Goal

- Row "Code layout / block placement" (Level 2, stage `codegen`),
  `src/optimizer/order.rs:order(functions, entry_symbol, debug) -> u64`, called
  from `lower_module_for_platform` right after `icf::fold`, gated
  `level_enabled(2) && !debug && entry_symbol.is_some()`.
- The order is a permutation of the folded function list: no instruction,
  relocation, frame or data object changes, so code size is equal byte for byte.
- Deterministic: the order depends only on the plan's contents (no hash order,
  no addresses).

### Non-goals

- No profile (the PGO row).
- No change at `-O0`/`-O1` or in a `--debug` build (§4.4); default-level
  goldens do not move.
- No function splitting (the Level-4 "Hot/cold function outlining" row).
- No alignment padding between functions.

## 2. Current State

Measured on the census corpus (`KEEP=/tmp/p189e/keep-base
tools/ncode-census/ncode-census.sh /tmp/p189e/mfb-base macos-aarch64
/tmp/p189e/base-macos.tsv`, base release `mfb` of `330d3ed748`, `-O1`: 57
projects, 0 failed, 16,345 functions, 21,173,086 instructions), probe
`python3 -I /tmp/p189e/probe.py <dumps>`:

- **No function falls into its neighbour**: 0 of 16,345 end in anything but
  `ret`/`b`/`br_table`/`branch_self` (`fallthrough 0`), so a reorder cannot
  change control flow.
- **576,910 references** to a function symbol in instruction fields; 213,485 of
  them cold (in a `cold_exit_N` or `error_return_pad_N` block, in a block that
  calls an error constructor, or a call of an error constructor).
- **3,925 functions, 3,511,580 instructions (18.0 %)** are reached from `_main`
  only through cold sites, or not at all.
- Locality (share of estimated call weight, §4.2, whose call site and callee
  entry lie within N bytes, 4 bytes per instruction, mean over 57 dumps):
  4 KiB 0.670, 16 KiB 0.806, 64 KiB 0.833.
- C3 simulated by the probe (`--c3`) on the benchmark, brogue and life: mean
  4 KiB 0.544 → 0.674 / 16 KiB 0.728 → 0.768 / 64 KiB 0.742 → 0.871 with a
  4 KiB cluster cap; 0.664 / 0.830 / 0.896 with 16 KiB; 0.559 / 0.855 / 0.901
  with 64 KiB; 0.560 / 0.849 / 0.886 with lld's 1 MiB.

Interactions, checked in the source:

- **Entry**: Mach-O `LC_MAIN`, ELF `e_entry` and PE `AddressOfEntryPoint` all
  resolve `image.entry` by symbol name (`os/*/link/mod.rs`); nothing needs
  `_main` first.
- **Win64 `.pdata`**: `unwind.rs` sorts the records by begin address
  (`records.sort_by_key`), whatever the plan order.
- **Branch relaxation and short forms**: every relaxer and x86's short-branch
  selection work inside one function; calls are relocations with ±128 MiB or
  more reach, so order changes no instruction.
- **ICF**: runs first, on lowering order, so its survivor (`_main`, else the
  earliest in lowering order) is unchanged; ordering sees the folded list.

## 3. Design Overview

A module-level pass over the finished `Vec<CodeFunction>`, after ICF:

1. Build the static call graph: every instruction field naming another
   function's symbol is a *site* (a `bl`, or an `adrp`/`add_pageoff` taking a
   function's address for a callback or thread entry), with the loop depth of
   the instruction and whether it is cold.
2. Estimate frequencies: `_main` = 1; callers before callees over the SCC
   condensation; a site weighs `freq(caller) × 8^min(depth, 3)`.
3. Cold functions: not reachable from `_main` through a hot site.
4. C3 over the hot functions: by density (frequency per instruction) descending,
   append each function's cluster to its heaviest caller's cluster unless the
   merged cluster would exceed 4,096 instructions (16 KiB at 4 bytes) or
   dilute the caller cluster's density more than 8×. Clusters are emitted by
   density, then every cold function in lowering order.

Behavior-preserving because only the order of whole functions changes; no
function falls through into the next (§2), and every reference between
functions is a symbol relocation resolved after layout.

**Byte-identity is not the gate**: only `-O2`/`-O3` builds change, and no
golden is built at those levels (§4.5).

Rejected alternatives:

- **Pettis–Hansen chain merging.** Undirected; C3 is the directed successor
  (callee after caller) that lld and HHVM ship and that measured better on
  hardware in its paper.
- **Depth-first callee-after-caller order.** Puts a callee after the first
  caller in DFS order, not the heaviest; no size bound, so one huge helper
  separates everything behind it.
- **Profile from `--coverage` counters.** The PGO row.

## 4. Detailed Design

### 4.1 Sites

For function `f` with labels `L(f)`: walk its instructions; a non-label
instruction's `Operand::Raw` field naming a function symbol `g ≠ f.symbol`,
`g ∉ L(f)` (a label may be spelled like a symbol, as in ICF) is a site. Every
`CodeRelocation.to` naming a function that no instruction field named adds a
depth-0 hot site (a reference the field scan cannot see still counts).

*Loop depth* of instruction `i`: the number of backward branches `j → label at
k` (a `branch_targets` target defined at `k ≤ j`) with `k ≤ i ≤ j`.

*Cold*: the instruction's block — from a label to the next label — begins with
a `cold_exit_` or `error_return_pad` label, or calls an error constructor
(`_mfb_make_error_result`, `_mfb_rt_park_error`, `_mfb_build_error_loc`); or the
site names an error constructor.

### 4.2 Frequencies

Tarjan SCCs over hot sites (iterative), condensation in topological order from
the SCC of `_main`. `freq(_main) = 1`; each function's frequency is the sum over
hot sites in other SCCs of `freq(caller) × 8^min(depth, 3)`, capped at `1e30`;
sites inside an SCC (recursion) add nothing. Sums run in plan order, so the
floating-point result is the same on every host.

### 4.3 Clustering (C3)

Edge weight `w(c → g)` = sum of `c`'s hot sites naming `g`. Best caller of `g`:
the heaviest edge into `g`, ties to the earliest caller in plan order. Each hot
function starts as its own cluster (size = its non-label instruction count, at
least 1; weight = its frequency). Visit hot functions by density descending (ties
by plan index); merge `g`'s cluster onto the end of its best caller's cluster
when they differ, the merged size is ≤ 4,096, and the merged density × 8 ≥ the
caller cluster's density. Output: clusters by density descending (ties by the
head's plan index), then the cold functions in plan order. Return the number of
functions whose index changed (`stats::FUNCTIONS_ORDERED`, `-v`).

### 4.4 `--debug`

A `--debug` build keeps lowering order. Its symbol table lists functions in plan
order and the debugger's `list func` prints them in symbol-table order
(`mfb spec tooling debugger`), so a debug build's listing keeps the source order
the programmer expects. A `--debug` build is a debugging build, and ICF is off
there too.

### 4.5 Goldens

Every committed native golden is built at the default level, `-O1`
(`OptLevel::default`), where the row does not run, so the artifact gate must stay
at 0 diffs with no regeneration. An unexpected diff is a bug in the gate (§4.4).

## Phases

### Phase 1 — the row

- [x] `src/optimizer/order.rs` (§4.1–§4.3), `pub(crate) mod order;`; the call in
      `lower_module_for_platform`; catalog row "Code layout / block placement"
      (level 2, stage `codegen`); `stats::FUNCTIONS_ORDERED`.
- [x] Unit tests (`src/optimizer/order/tests.rs`): a hot callee follows its
      caller; a function reached only from a cold block, and an unreferenced
      one, go to the end in lowering order; a loop-nested call outweighs a
      straight-line one; the result is a permutation and repeatable; `-O1`,
      `--debug` and a module without entry leave the order alone; the cluster
      cap holds.
- [x] Runtime test (`tests/runtime/rt_function_order.rs`; Correction 3): a program with hot helpers, error paths
      and a callback prints the same output at `-O1` and `-O2`, and its `-O2`
      plan lists the functions in a different order.

Acceptance: `cargo test --release --bin mfb optimizer::order` → pass;
`mfb build -O2 -v examples/brogue` prints a non-zero "Code layout / block
placement" count.
Measured: `cargo test --release --bin mfb optimizer::order` → 8 passed;
`cargo test --release --test rt_function_order` → 2 passed; `mfb build -O2 -v`
on a scratch copy of `examples/brogue` → `Code layout / block placement: 153`
(155 functions, 153 at a new index, by the dumps), `-O1` → no line.
Commit: c0703672b2, a8e8e55a3b, 5107a23749 (Correction 1)

### Phase 2 — measure and prove

- [x] Census at `-O2`, base and new; probe locality before/after; instructions
      and functions equal.
- [x] Code size equal: `size -m` `__text` of four corpus programs at `-O2`,
      base vs new.
- [x] Interleaved A/B on the `-O2` language benchmark, min of mins; every row
      > 10 % slower explained by placement (padding methodology,
      plan-188-C Correction 6) or fixed.
- [x] Runtime: Linux boxes 2226 (aarch64), 2232 (riscv64), 2227 (x86-64) with
      `scripts/linux-runtime-proof.sh` at `-O2` (a wrapper adding `-O2` to
      every `build`, `/tmp/p189e/mfb-new2-O2`; failures re-run with the base
      compiler's, `/tmp/p189e/mfb-base-O2`). Correction 4.
- [x] Runtime: Windows 206 at `-O2`. Unreachable during the session (Offline
      Win64 check, Correction 4); run in the batch gate 2026-11-14 (merge
      f1dd943eb0): 937 runnable fixtures built `--target windows-x86_64` at
      `-O2` and `-O1` by main's compiler (4b207f29e1) and the merged one, all
      3748 executables run on 192.168.1.206, output and exit code identical
      main vs merged in every case. gdb: 20 attaches to `examples/debug`
      (`--debug -O2`, merged) all walk to `_main`, kernel32, ntdll.

Acceptance: every program's output equal at `-O2` base vs new; size equal.
Measured: census at `-O2` (`KEEP=… tools/ncode-census/ncode-census.sh <mfb>
macos-aarch64 <tsv> -O2`, base and new, 57 projects, 0 failed): functions
16,345 and instructions 19,185,916 in both, `census.py --diff` moves no metric;
`python3 -I /tmp/p189e/samefns.py keep-base-O2 keep-new-O2` → every function
body and every non-function field identical in all 57 dumps (package ids
normalized, Correction 1), 16,295 functions at a new index, 0 dumps in
unchanged order; locality (`python3 -I /tmp/p189e/loc.py keep-base-O2
keep-new-O2`, §4.2's weights) within 4 KiB 0.670 → 0.796, 16 KiB 0.812 → 0.863,
64 KiB 0.847 → 0.895. Language benchmark at `-O2`: `size -m` `__text`
9,281,220 → 9,281,220, file 10,206,892 → 10,206,892, all 516 checksums equal
(`cmp` of `--run 1` stderr); brogue 1,623,072 → 1,623,072, life 236,304 →
236,304, hangman 125,716 → 125,716 (`size -m build/*.out`, scratch copies,
`-O2`); A/B in Correction 2; runtime in Correction 4.
Commit: (measurement only; recorded in 02b20919e5 and this plan's last commit)

### Phase 3 — docs and gates

- [x] `planning/optimizations.md` row → `Y` with measured numbers; the top count
      sentence and its awk command.
- [x] `mfb spec architecture native`: the function-order paragraph after ICF.
- [x] `.ai/codegen-invariants.md`: a function must end in an unconditional
      terminator; no function may fall into the next.
- [x] Gates: `scripts/test-fast.sh`, `cargo test --release --bin mfb`, targeted
      tests, `artifact-gate.sh … all` 0 diffs, `test-accept.sh`.

Measured (release `mfb` of HEAD): `bash scripts/test-fast.sh` → `test-fast: ok`
(fmt, check, build, skips, tests; a first run failed `fmt` on one test file,
fixed in 84d87e8a21); `cargo test --release --bin mfb` → 6,654 passed, 0
failed, 5 ignored; `cargo test --release --test rt_function_order` → 2 passed;
`--test cli_build_determinism` → 3 passed; `bash scripts/artifact-gate.sh
target/release/mfb all` → `1804 tests, 2035 build(s), 2544 golden(s) checked,
0 diff(s)` with no golden regenerated (§4.5: no golden is built at `-O2`; the
package fix moved none); `bash scripts/test-accept.sh target/release/mfb
/tmp/p189e/accept` → `acceptance tests passed (1840 test(s) ran)`, the 18
byte-compared golden `.mfp` files among them; `mfb spec architecture native |
grep -c '[['` → 0; `COLUMNS=400 mfb man optimizations | grep -c 'Code layout /
block placement'` → 1.
Re-run on HEAD after the clippy fixes and the `last_use` split (87bd411c28,
bb4abb510b; Correction 5): artifact gate `1804 tests, 2035 build(s), 2544
golden(s) checked, 0 diff(s)`; `test-fast: ok`; `cargo test --release --bin
mfb -- optimizer::order last_use binary_repr` → 220 passed.
Commit: 85799ec59f, 02b20919e5, 84d87e8a21, 87bd411c28, bb4abb510b

## Open Decisions

1. **Cluster cap 4,096 instructions (16 KiB at 4 bytes).** Measured best of
   4 KiB/16 KiB/64 KiB/1 MiB on the probe (§2); 16 KiB is the Apple Silicon
   page. Chosen: 4,096.
2. **Loop weight 8 per depth, depth capped at 3.** A static guess, the scale of
   classic static branch-frequency estimates. Chosen: 8, cap 3.
3. **Address references are sites.** A function whose address is taken
   (callback, thread entry) is assumed called near where the address is taken.
   Chosen: yes.
4. **Init-once code is not singled out.** The user's `main` is called once from
   `_main` too, so "called once" cannot tell init from the program's hot loop
   without a profile. Chosen: only cold-site reachability decides cold.
5. **`--debug` keeps lowering order** (§4.4). Chosen: yes.

## Corrections

1. **(2026-11-11) A pre-existing bug found by the census, fixed (5107a23749).**
   The first per-function comparison of the base and new `-O2` dumps failed on
   `examples/browser/app`: every function of the local `fetch` package carried a
   different package id (`_mfb_fn_2b1d3beda99fc263_2Efetch_*` vs
   `_mfb_fn_59b0f69386ad29a8_2Efetch_*`). Not this row — `-v` shows it never runs
   for a package build — but the package writer: four builds of `fetch` by the
   base compiler gave four ids, against `mfb spec package ir-section` ("a
   deterministic content hash — never a per-build random value"). The id hashes
   the whole `packageBinaryRepr`, and two writer steps interned into its string
   and type tables in hash order (`external_function_returns.values()`, a
   `HashMap`; `record_used_imports`' `HashSet`). Both now intern in name order;
   `cli_build_determinism::a_package_importing_a_dependency_is_byte_identical_across_repeated_builds`
   is RED on the base compiler and GREEN after; `fetch` built four times now
   gives one id. The census comparisons below normalize the 16-hex package ids
   (the base and new censuses built their packages separately).
2. **(2026-11-11) Benchmark: the outliers are placement.** Interleaved A/B,
   `-O2` language benchmark, base `330d3ed748` vs new, `--run 10` per run,
   7 rounds (`/tmp/p189e/bench/ab.sh`, then 4 more in `ab2/`), row min of mins
   (`python3 -I /tmp/p189e/bench/cmp.py /tmp/p189e/bench/ab7`): **geomean
   new/base 1.0029 over 393 rows ≥ 0.1 ms**. The host was shared and loaded
   (load average 64–217, `ab*/load.txt`). Every function is instruction-for-
   instruction identical (Phase 2), so a row can move only by address. Two
   padding sweeps separate that: (a) the base compiler with a K-statement
   function ahead of the benchmark code (`/tmp/p189e/bench/padbuild.sh`,
   K ∈ {0,1,2,3,5,8}, 3 rounds): median row spread max/min over K 1.072, and
   `crypto ed25519` 1.55×, `thread sum` 1.68×, `encoding base64` 1.42×, `width
   ascii` 1.77× by K alone — each larger than its A/B delta
   (`/tmp/p189e/bench/padcmp.py`); (b) the new compiler with K ∈ {1,2,3}
   (4–32 bytes): the three rows still > 10 % slower after 7 rounds return to
   base speed — `list (Fixed) contains` 0.503 → 0.338–0.339 (base
   0.323–0.337), `list (Fixed) replace` 0.561 → 0.498–0.499 (base 0.477–0.497),
   `map (Record-Dynamic) getOr` 0.234 → 0.210–0.217 (base 0.205–0.209). A
   microbenchmark of the `contains` row alone (`/tmp/p189e/micro/gen.sh`, K = 0..7,
   both compilers, min of 5) runs 0.324/0.338 ms for base and new alike at every
   K (`/tmp/p189e/micro/sweep.txt`). Static estimates are not a profile; no row
   is faster beyond placement either, as expected for i-cache effects on
   programs whose hot loops fit the cache.
3. **(2026-11-11) The runtime test compares orders, not lengths.** §Phase 1
   planned to check the `-O2` plan against an `-O2 --debug` plan function by
   function, but `--debug` changes code too (the test program: 35 functions /
   6,686 instructions at `-O2`, 46 / 10,724 at `-O2 --debug`), and `-O2` inlines
   `square`. The test compares the relative order of the functions two plans
   share: `-O2 --debug` keeps the `-O1` (lowering) order, `-O2` does not, and the
   cold error constructor follows `main`. Code-size equality is shown by the
   census instead (both compilers at `-O2`, Phase 2).
4. **(2026-11-11) Runtime, all at `-O2`.** linux-aarch64 glibc (2226, full):
   954 passed, 5 failed, 1 not run — `tls-poll-list-rt`, `libsnd-read-samples-rt`,
   `libsnd-load-sound-rt`, `func_net_ping_valid`, `func_net_ping_range_invalid`
   fail and `libsnd-open-file-info-rt` does not build with the base compiler
   at `-O2` too (`FILTER=` re-runs): verdicts identical. linux-riscv64 glibc
   (2232, full): 956 passed, 3 failed, 1 not run — `tls-poll-list-rt` and
   `tls-poll-rt` fail and the libsnd fixture does not build with the base
   compiler too; `thread-receive-print` failed once with `7-705-0008`
   ("Operation did not complete before its deadline", a `thread::receive`
   under the 4-way concurrent run) and passes 3 of 3 runs alone with the new
   compiler. linux-x86_64 musl (2227, QEMU-emulated, filtered):
   `rt-behavior/functions` 38 passed, `control-flow` 44 passed,
   `rt-error/arithmetic` 15 passed, 0 failed. Windows: box 206 unreachable
   (Phase 2). Offline instead, `-O2` `windows-x86_64` builds of the
   `rt_function_order` program and brogue by both compilers
   (`python3 -I /tmp/p189e/pdata.py`): `.pdata` 33 and 154 records, sorted,
   disjoint, inside `.text`, every UNWIND_INFO version 1, under both; the
   (function length, unwind codes) multiset identical and its order changed —
   every function took its unwind record with it. Win64 execution remains
   unproven on hardware. (Proven later in the batch gate, 2026-11-14: see
   Phase 2.)
5. **(2026-11-11) A pre-existing file-size violation, fixed (bb4abb510b).**
   `cargo test --test file_size_budget` printed `NEW code 1007 > 1000
   src/codegen/engine/analysis/last_use.rs` — over on the base commit, from
   bug-1440's `0556269c0c`, a file this plan does not touch otherwise. The
   MATCH-view shape analysis moved unchanged to `last_use/view_shape.rs`; the
   banner is gone and the artifact gate stayed at 0 diffs.
