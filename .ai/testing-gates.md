# Testing, goldens & gate mechanics

Reference for the MFB compiler's test/golden/gate harness — the codegen artifact-gate, byte-identity goldens, the acceptance/test-accept harness, and the concurrency and staleness hazards around them.

## Test tiers

Two tiers. Landing runs the first; nothing waits on the second.

**Landing tier: `bash scripts/test-fast.sh`, in your own worktree, before every landing** (a bug fix, a plan phase, any merge to main). It runs fmt, `cargo check --workspace --all-targets`, the workspace's unit tests minus the cross-product sweeps listed in `scripts/test-fast-skips.txt`, and the guard binaries. Measured 2026-10-17 on the 12-core macOS host, under load: the unit tests run in 31 s with the skips and 639 s without (`--report-time`; the skipped sweeps are 17 of 5,005 tests). Add the targeted gates for what you changed:
- the tests you wrote (the bug's RED test, the phase's new tests), by name;
- `--artifact <builtin>` for a codegen change reaching that builtin (2 s for `collections`, `scripts/artifact-gate.sh target/release/mfb collections`);
- `--accept <glob>` for the fixtures you touched;
- `--test <binary>` for the integration binaries of the area you touched (`rt_canvas_*` for canvas, `rt_net_*` for net, …), `--test inplace_self_update_census` when the self-update arms change, and `--test script_selftests` when `scripts/test-accept.sh` or `scripts/remote-common.sh` change;
- the sweep that covers your area, when you changed what it sweeps: each `test-fast-skips.txt` entry says what it crosses, so an optimizer change runs the optimizer entries (`cargo test --bin mfb builtins_codegen::optimizer::`), a NIR change the `nir_` ones;
- ABI and cross-arch changes keep their box-execution gates (`.ai/remote_systems.md`).

Green landing tier + green targeted gates = land.

**Full tier: `bash scripts/test-full.sh [<rev>]`, in the background, never per landing.** `cargo test --workspace --no-fail-fast` (every sweep, and `golden`'s full artifact gate) at one commit, in a fresh detached worktree under `~/.cache/mfb-full-suite/`, one run per machine at a time. Run it on main's tip nightly or after a batch of merges, as one background command, and poll its log. A red record (`runs/<sha>.result`) is a bug: file it, then bisect between the last green record and this one. CI's `test` job runs the same suite on every push, but only once main is pushed and CI is green again; until then the local record is the backstop.

Never run the full suite in the shared main checkout: it blocks every landing until it exits, and a fast-forward mid-run writes goldens underneath it.

## The artifact-gate (`scripts/artifact-gate.sh`)

`scripts/artifact-gate.sh` is the codegen gate: it runs only execution-free `mfb build` dumps (`-ast -ir -br -nir -nplan -nobj -ncode -mir`; front-end + codegen, NO link, NO execution), diffs deterministic artifact goldens, and CANNOT be killed by a runtime test. Use it — not `test-accept.sh` — for any change that only affects codegen / IR / lowering. It needs an explicit `<mfb-exe> <builtin|all>` selector: a bare invocation prints usage and runs NOTHING.

### When to run it
- Per individual piece / phase: use FAST targeted checks (seconds), NOT the full gate. The scoped gate `artifact-gate.sh <exe> <builtin>` (e.g. `collections`: 2 s, measured 2026-10-17), plus `test-accept.sh` on the touched fixtures and the landing tier (`scripts/test-fast.sh`, "Test tiers" above). To prove blast radius is contained, rebuild ONE representative *unaffected* fixture (`byte-identity/strings`) and confirm its `.ncode` sha still matches its golden.
- The full `artifact-gate.sh <exe> all` (~15–20 min) runs ONCE per major section/grouping boundary and at finalization — the authoritative tree-wide proof before merge. Do NOT run it per sub-phase. When waiting on it, kick it off in the background and do other work / give an ETA — don't chain 600s foreground until-loops that time out and re-block.

### Coverage & the `.ncodesum` goldens
- Byte-identity fixtures `tests/byte-identity/<pkg>/golden/*.ncodesum` (×5 targets: `macos-aarch64`, `linux-x86_64`, `linux-aarch64`, `linux-riscv64`, `windows-x86_64`) cover **22 builtin packages** (audio, bits, collections, crypto, csv, datetime, encoding, fs, general, http, io, json, math, money, net, os, regex, strings, term, thread, tls, vector) + `rt-behavior/crypto/crypto-ec-valid`. The gate `shasum -a 256`s the built `.ncode` and compares — so a codegen change to any covered builtin flips at least one hash and goes red. All five targets regenerate on the macOS host (`-ncode` is execution-free; no box 2229 needed for sums).
- **Per-target fixture counts (not uniform):** each of the four Unix targets carries 29 `.ncodesum` goldens; `windows-x86_64` carries **27** — only `link-const-pins` (native lib `c`, no Windows locator) and `rt-behavior/crypto/crypto-ec-valid` have none, so they are not built for Windows (measure: `find tests/byte-identity tests/rt-behavior -name '*.<target>.ncodesum' | wc -l`). `os` and `process` DO carry Windows goldens now; this line once listed them as Windows-unsupported, which went stale when bug-454 made `os.appResourcePath` lower on Windows. Adding a `<pkg>.<target>.ncodesum` under `golden/` is what makes the gate build+sum that target for that fixture — the target list per fixture is derived from the golden filenames (`artifact-gate.sh`), so a missing golden silently drops that target. `thread` gained its `windows-x86_64` golden once the `thread.*` Windows import set declared the stdin-broadcast heap/console symbols (it drives the same stdin log as `io.input`).
- `.ncodesum` is an **artifact-gate-ONLY** signal: `test-accept.sh` does NOT read it (it only adds `-ncode` when a `.ncode` golden is present). The `.ncodesum` hash is a change-SENTINEL — it says *something* moved, not *what*; localize with stash → `mfb build -ncode` → diff.
- Gotcha: `mfb build -ncode` writes `$pkg.ncode` (no target infix); the golden is `$pkg.<target>.ncode`. The gate maps infix-less actual → infixed golden.
- Green means "nothing *covered* changed" — NOT 100%. NOT covered (record before trusting green for a site): `app` (app-mode only, non-cross-compilable — covered by `syntax/app/*`), **`canvas`** (measured 2026-09-01, plan-116-A: `grep -rln "IMPORT canvas\|IMPORT app" tests/byte-identity/` → **no matches**, so not one of the 132 `.ncodesum` fixtures builds a program that emits the canvas runtime, and NO canvas codegen change can move a single hash — plan-116-A rewrote both GPU emitters and both shaders and the gate reported 0 diffs over 1823 goldens. Every letter of plan-116 will see the same misleading 0 FROM THAT DIRECTORY. **Correction (bug-484):** the gate is wider than `tests/byte-identity/` — `tests/syntax/app/app-mouse-surface` builds a canvas program and carries `.ir`, `.nir`, `.nplan` and four per-target `.ncodesum` goldens, so a change to a canvas MFBASIC helper or to either GPU emitter DOES move it (bug-484 moved all seven; `e920ede36` regenerated it too). It is a change-sentinel for the canvas runtime, not a correctness check of it; the instruments that genuinely cover that code are `scripts/test-canvas-vulkan.sh` and the `rt_canvas_*` suites), `testing` (TCASE-only), `errorCode` (constants, no code symbols), any compiler-internal path not reached by a builtin call, and `tests/acceptance/**` (no `golden/` dir → the harness runs `mfb test` and compares nothing; do NOT add a golden there — presence of `golden/` is a mode switch and that project declares no `entry`). A real false negative: `strings::graphemeAt` lived only in `tests/acceptance/`; 0 diffs across 1217 goldens while a real `mul` operand-order change existed. Before trusting the gate for a site, confirm it's reachable from a test that owns a `golden/`; where it isn't, add a `tests/rt-behavior/**` fixture, or build a scratch project + `mfb build -ncode` and diff against the pre-change compiler (`git show <commit>^:<path>` — and CHECK THE BUILD SUCCEEDED; a failed build silently reuses the old binary and fakes a match).

- **A `<pkg>_codegen_cover_rt` fixture does not call every member.** Before trusting a green gate for a change to one member, `grep -n '<pkg>::<member>' tests/byte-identity/<pkg>/src/main.mfb`. No hit means the gate never emitted your code; add the call (that fixture's `.ast`/`.ir` goldens move too).

- **Two shapes no committed golden exercises at all** (measured): no byte-identity fixture contains an inline `TRAP` (`grep -rl "END TRAP" tests/byte-identity/` → 0 files), and no golden covers a whole-record STATE replace (`grep -rl state_assign_value tests/` → only `tests/runtime/rt_res_state_inplace_mutation.rs`). So `artifact-gate.sh` reporting 0 diffs after a change to the `TRAP` desugar or the STATE-assign path is a drift sentinel, never coverage — same trap as `canvas` above.
- **`.ast` and `.ir` goldens embed source line numbers** (`"line": N` on every node), so editing a fixture's `src/main.mfb` churns both goldens even when the edit is a pure COMMENT. Keep such edits line-count-neutral instead of re-baselining goldens for a comment.

### Broadly-emitted changes break goldens BEYOND byte-identity/
The `byte-identity/<pkg>` fixtures are a per-package SMOKE test, not the whole golden surface. `syntax/**` and `rt-behavior/**` also carry `.ir` host dumps and `.app.ncode`/`.ncodesum` native goldens the gate checks. A change to a broadly-emitted path breaks those too, and a per-phase check that only regenerates `byte-identity/` MISSES them — the full gate is the only authoritative finder. `sync-goldens.sh` refreshes `.ir`/`.ast`/`build.log` for byte-identity + rt-behavior but SKIPS `syntax/**` and does NOT refresh target-infixed `.ncodesum` or `.app.ncode` — regen those by hand (`mfb build -q -ncode [-target T] [--app]` then `cp`/`shasum` into `golden/`). Rule: after any shared-codegen change, run the FULL gate once before merge and regenerate every fixture it flags, tree-wide.

### The gate is BLIND to diagnostic prose (run test-accept for those)
The gate checks CODEGEN; it cannot see the error message of an *invalid* program. A metadata/diagnostics migration (e.g. collapsing `expected_arguments`, which dropped the `[optional]` bracket: `strings.find` → `"String, String, Integer"` instead of `"String, String[, Integer]"`) is INVISIBLE to the gate — only `test-accept.sh` catches it. Also, deleting dead wrappers can break CROSS-MODULE tests invisibly to `cargo build --bin mfb` warnings; `cargo build --bin mfb --tests` is the real check.

### A green `test-accept.sh` run is NOT evidence emitted code held still
`test-accept.sh` compares **no `.ncodesum` on any path** — that extension is the
artifact-gate's own kind and nothing in the acceptance harness reads it
(`scripts/artifact-kinds.sh:69-72`). The `tests/byte-identity/<pkg>` fixtures do run
under acceptance, which is what makes the green misleading: they build, and their native
goldens are never looked at. So a clean FULL acceptance run says nothing about whether a
lowering change moved a byte of emitted code. Gate any codegen-lowering change with
`scripts/artifact-gate.sh <mfb> all` (or `cargo test --test golden`, whose
`artifact_gate_all` drives the same script) — the cover fixtures are the only thing
pinning emitted code per target.
Corollary when a cover DOES move: the per-package split makes blast radius legible. If
only the touched package's cover shifts, every sibling package's cover stays
byte-identical, and that fixture's own `.ast`/`.ir` are unchanged, the change is
lowering-only and confined — front end and IR held still, so nothing upstream was
perturbed (bug-659, the Fixed `exp`/`pow` overflow gate).

### Concurrency & macOS hazards
- **The two harnesses lock against each other PER TREE (bug-470).** Both
  `artifact-gate.sh` and `test-accept.sh` regenerate and delete the same fixture
  dumps, so within one worktree they are mutually exclusive; `scripts/gate-lock.sh`
  takes an atomic `mkdir` lock at `<tree>/tests/.gate.lock` (macOS has no
  `flock(1)`) and both scripts refuse with **exit 98** naming the rival script,
  its PID and the tree. `sync-goldens.sh` holds the lock across BOTH the
  `test-accept.sh` it spawns and the golden copy that follows, so acquire is
  re-entrant within one process tree; a lock whose recorded PID is gone is
  reclaimed, so a killed run does not wedge the tree.
  **A run in a DIFFERENT worktree is not refused and must not be** — each tree
  owns its own `tests/`. The guards this replaced keyed on the script's NAME and
  so got both answers wrong at once: they missed the sibling script in the same
  tree, and they serialized unrelated trees. Exit 98 is a REFUSAL, not a gate
  result — nothing was checked, so re-run; do not read it as a diff.
  **This includes `cargo test --test golden`:** its `artifact_gate_all` shells out to the
  same script and takes the same lock, so running it alongside `test-accept.sh` does NOT
  queue — it fails in ~0.2s with "another gate run holds the lock", a refusal that
  checked nothing but reads like a golden regression. Run the two serially. The same
  collision can also SIGKILL a fixture's build mid-run, surfacing on the acceptance side
  as a bogus `[exit 137]` mismatch.
- Do NOT run two artifact-gates at once (yours + another session/worktree): they saturate cores and one gets KILLED mid-run. Exit 144 / 0-byte output = infrastructure kill, NOT a codegen regression — re-run alone, don't treat it as a diff (a real diff prints `artifact-gate: N tests … M diff(s)` + DIFF lines). Check `pgrep -f artifact-gate` (and `ps -o command=`) first. A killed run leaves stray untracked dump files (`tests/byte-identity/.../*.ncode`) — clean before re-running.
- Never run `cargo` (even `cargo check`) while the gate/acceptance is using `target/debug/mfb`: macOS invalidates the in-place-modified Mach-O's signature, so every subsequent harness exec is SIGKILLed and the suite silently stops producing actuals (looks like a pile of "missing actual"). If the binary's mtime changed mid-run (`stat -f "%m" target/debug/mfb`), discard that run's actuals.

- **Rebuilding `target/release/mfb` while a harness runs poisons that run.** Fixtures get built by two compilers: phantom `[exit 139]`s and goldens that "change again", all gone on a clean rerun. A reflexive `cargo build --release` counts, and it need not follow a source edit: `build.rs` watches `.git/HEAD` and `.git/index` for the `mfb --version` stamp, so a commit or a `git add` makes the next `cargo build` relink. `artifact-gate.sh` and `test-accept.sh` are immune — each runs from a private copy of the binary taken at start (`scripts/mfb-snapshot.sh`) — so the run tests the compiler that existed when it STARTED, not the one on disk when it finishes. Still exposed: cargo tests that resolve `target/release/mfb` themselves (`mfb_exe()`), and any script that invokes the binary directly.
- **A binary built while a peer's commit lands does not contain it**, even though `git merge-base --is-ancestor` says the commit is in HEAD. The tell is a diff set matching exactly that commit's blast radius. Don't regenerate: check the binary is newer than the commit by more than a build's duration, touch the changed files, and rebuild.
- **Wait on a harness by its log, not by `pgrep -f <script>`.** Your wait loop's own command line matches the pattern, and so do other sessions' waiters. On a lock collision the scripts exit 98; retry on exactly 98, with backoff.
- **Give each background run's log a unique name.** A same-named `/tmp` log from an earlier session reads as the current result until the new run truncates it.
- **Starved or hung?** Test output is buffered per binary, so a starved run can print nothing for many minutes. Sample `ps -o time= -p <test-binary-pid>` a minute apart: rising CPU time means it is working.
- **A full `cargo test` in the shared main checkout blocks landing anything until it exits**; a fast-forward mid-run writes goldens underneath it. The full tier is `scripts/test-full.sh`, which makes its own worktree ("Test tiers").
- **`rt_inplace_self_update`'s three grid tests are `#[ignore]`d**, so a plain `cargo test` does not run them; `.github/workflows/coverage.yml`'s `test` job does, on every Unix row. After changing the self-update arms (`src/codegen/collection/assign/**`) or the arena, run them yourself: `cargo test --release --test rt_inplace_self_update -- --ignored` (hours; narrow with `MFB_SELF_UPDATE_FILTER` / `MFB_SELF_UPDATE_SITES` while iterating). A filter without `-- --ignored` runs nothing and passes.

### A/B two artifact baselines (Linux)
To show a codegen fix changed only what it should: `scripts/artifact-baseline.sh <old-mfb> capture /tmp/a.manifest` with the OLD compiler *before* rebuilding, again with the new, then `diff` the files yourself (`verify` mode only prints `head -80` and deletes its temp manifest). 11,154 hashes across all three Linux targets, fully local — replaces hours of emulated-hardware runtime proof (e.g. exactly 19 of 1014 fixtures, all reaching `fs::tempDirectory`). Note the `JOBS=10` + release-binary caveat for the Linux boxes (only one box has a Rust toolchain; cross-compile and ship).

### Scope: execution-free BY DESIGN
`artifact-gate.sh` and `test-accept.sh` both source `scripts/artifact-kinds.sh` (one table of dump kinds: host `ast ir hex`, native `nir nplan nobj ncode mir`, app `nir nplan ncode`; `hex`→`-br`, else `-<kind>`). Add a new codegen-dump kind = edit ONE file. The 11 kinds NOT in the gate (`mfp`, `info`, `audit`, `testrun`, `covmap.json`, `covdata`, `covfail`) each need a link / `pkg info` / `audit` / `test` RUN step, so they're deliberately out of scope — do NOT "bring the gate to 19 kinds"; its `checked` count is correct. Baseline is literal `diffs=0`.

## The man-example gate (`scripts/man-examples-gate.sh`, CI job `man-examples`)
bug-472. Man prose is `&'static str` the compiler never reads, so neither `cargo test` nor the artifact-gate can see a broken example. This gate lifts every Examples block out of RENDERED `mfb man` output (via `scripts/man-run-examples.sh`, one package at a time), builds it, and runs it. `testing` goes through `--test`: `mfb build` drops TESTING blocks, so build-and-run would be vacuous there. An example that genuinely cannot run on a CI host is listed in `scripts/man-examples-not-run.txt` as `pkg::fn#N  reason`; it is still BUILT, and an entry naming an example that no longer exists fails the gate, so the list cannot rot. A run failure that is a defect is a bug, never a not-run entry. Run locally: `bash scripts/man-examples-gate.sh target/release/mfb` (logs per package under `WORK`). On Linux the runner picks `-glibc.out` and runs a `--app` build's `-glibc.AppImage` with `--appimage-extract-and-run`; `find -perm +111` is BSD-only (GNU find rejects it), use `-perm -u+x`.

## `cargo test … | tail` reports tail's exit code, not cargo's

zsh gives a pipeline the **last** command's status, so `cargo test --no-fail-fast … 2>&1 | tail -40` exits 0 no matter how many tests failed — and `tail -40` also shows only the last target's summary, which is usually a tiny one. A green-looking tail is not a green suite. Redirect to a file and check cargo's own status:

```
cargo test --no-fail-fast -- --skip artifact_gate_all > /tmp/run.log 2>&1; echo "EXIT=$?"
grep -c '^failures:' /tmp/run.log     # must be 0
```

`--skip artifact_gate_all` matters too: `tests/gate/golden.rs` holds exactly one test and it shells out to `scripts/artifact-gate.sh all`, so a plain `cargo test` **is** the full cross-target sweep. That and the in-process sweeps are why a plain `cargo test` is the full tier, not a landing check ("Test tiers").

**`cargo test` is also fail-fast across test binaries.** It stops after the first failing binary, so one red early binary (the artifact gate, routinely) hides every later `rt_*` binary while the summary shows a single failure. Always pass `--no-fail-fast`. A red CI row has the same shape: it names only its first failing binary. Count the binaries each run reached (`grep -cE 'tests.[a-z_0-9]+\.rs \(target' <job-log>`) and check `gh run view <id> --json jobs` before deciding a fix did nothing.

## The plan-111 no-type-strings floor (`tests/guards/no_type_strings.rs`)

A whole-tree scan over eight needle classes — see `.ai/codegen-invariants.md` for the classes, the two exemptions and the two traps (the budget table is tight in both directions, so clearing sites without lowering the row is a red test; and it must not use `architecture_guards.rs`'s `code_above_tests`, which truncates a file at its first `#[cfg(test)]`).

Since plan-111-G it is a **floor**: six of the eight classes read 0 tree-wide, and `BUDGETS` has two rows left, each with its remainder enumerated in the table's comment. Three of its seven assertions exist to stop the gate rotting rather than to count anything — `the_grammar_file_is_exactly_one`, `boundary_list_is_closed`, and `immediate_operand_class_vocabulary_is_closed`. That last one is worth knowing about: `move_immediate`'s `"type"` attribute LOOKS like a type and is not (it is the immediate encoder's width class), and the test both pins the token list and requires a **computed** class to come from `abi::immediate_class`. It reads literal arguments, so before plan-111-G three emitters passing `&type_.name()` were invisible to it and the committed goldens carried `"type": "Money"` and `"type": "Nothing"` outside the "closed" list. A scan test that only sees literals is not a closure proof — close the computed path too.

## Linker-stage changes are invisible to the artifact-gate

The `.ncodesum` artifact-gate golden is generated PRE-link. A `write_executable` section/header change cannot shift it, because the gate stops at the codegen dump stages before any linking happens, and there is no full linked-executable golden anywhere in the tree. To verify a linker-stage change, dump a real *built* executable (section/header layout of an actually-linked exe) and inspect that — do NOT rely on the artifact-gate, which will stay green regardless.

## Byte-identity: targets it gates & what churns the goldens

Byte-identity = the committed `.ncode` / `.ncodesum` codegen goldens (checked by `scripts/artifact-gate.sh`). This is about WHICH targets it gates and WHAT legitimately churns the goldens.

### Which targets byte-identity gates
- **App-mode codegen coverage, and what is still uncovered.** `tests/syntax/app/macos-app-mode-term` is the only fixture that builds `--app`, and until bug-539 it carried sums for `macos-aarch64` and `windows-x86_64` ONLY — so the whole `linux_gtk` app backend (~250 KB of hand-written emitters) had **no byte-identity coverage on any target** and a change there was invisible to a green gate. It now also carries `linux-x86_64.app` and `linux-aarch64.app` sums. Adding a `<pkg>.<target>.app.ncodesum` file is all it takes: artifact-gate discovers targets from golden FILENAMES and splits the `.app` infix itself. Still uncovered by any fixture: `canvas::` in app mode.
- **GTK app mode cannot be proven from this host, and only 2228 answers today.** A GTK `--app` runtime check means shipping the AppImage to a real box (see `.ai/remote_systems.md`). Practical recipe, from bug-539: extract once (`./x.AppImage --appimage-extract`) and run the INNER ELF — repeated `--appimage-extract-and-run` races its own temp dir and exits **127**, which reads exactly like a program crash and is not one. `GSK_RENDERER=cairo` is required under Xvfb or the window captures blank; screenshot the window id from `xwininfo -root -tree`, never `-window root`. `gdb -batch -ex run` on the inner ELF is what turns "it exits 127 sometimes" into a located SIGSEGV. **linux-aarch64 GTK had no reachable box at all** during bug-539 (2224/2225/2226 all refused ssh), so a hand-written aarch64 app body may have to land on lowering-level evidence plus structural assertions over the AArch64 plan (`tests/cli/cli_linux_app_mode.rs:linux_app_mode_gtk_term_helpers_are_structurally_sound_on_aarch64`) — say so plainly rather than implying runtime coverage.
- The byte-identity gate that MATTERS most is **AArch64 + RISC-V** (`linux-aarch64` / `linux-riscv64`). SysV-x86 (boxes 2227/2228) codegen is proven by rt-behavior / execution, not bytes.
- **`windows-x86_64` now DOES carry byte-identity `.ncodesum` goldens** (21 of the 24 fixtures — see the per-target counts above). They are a per-target DETERMINISM/CHANGE sentinel: a Windows codegen change flips the hash and reds the gate, so regenerate the `windows-x86_64.ncodesum` like any other target (macOS host, `-ncode` is execution-free). This UPDATES the older "Win64 byte-identity is a non-goal / proven by execution not bytes" stance — Windows codegen IS change-gated by bytes now.
- The non-goal that REMAINS: do not *shape a design* "to keep Windows byte-identical across a change" or treat a Windows golden churn as a defect to avoid — a churn just means "regenerate the golden," never "revert the change." The sentinel catches DRIFT, it is not a stability constraint.
- Byte-identity is about BYTES, not CORRECTNESS. Windows must still be EXECUTION-verified on box 2230, or a real regression hides: deleting the x86 fixpoint once made Win64 produce ZERO output (broken arena), undetected because Win64 checks were skipped as "non-goal". Gate for ANY ABI/codegen change: `cargo test` + AArch64/RISC-V byte-identity + SysV-x86 (2227/2228) AND Win64 (2230) EXECUTION.

### Win64 codegen invariant
The `win_x86_64` HAND-WRITTEN emitters read Win32 call results (GetStdHandle/WriteFile/VirtualAlloc/CreateFileW/GetFileAttributesW/…). Those land in the C-return register (`rax`) — read them via the EXPLICIT `c_return(0)`, never the generic `return_register()` (which is the aligned MFB result `rcx` on Win64, once the CFG fixpoint is gone). Win64 MFB args AND results are aligned to the call bank (rcx,rdx,r8,r9); a variable-shifted result can land on rcx, so the x86 encoder's `var_shift` shifts in a scratch when `dst==rcx`.

### What churns the goldens #1: the embedded utf8proc table
Changing ANY byte of the embedded `_mfb_unicode_properties` table (e.g. packing new bits into `flags`) shifts the `.ncode`/`.ncodesum` of **every fixture that embeds the table** — far more than the `strings::` unicode callers, because the table rides in ~any binary doing string work (`toString`, error messages). Measured: **11** fixtures across all targets — `byte-identity/`{strings, regex, crypto, csv, datetime, encoding, http, json, net, term} + `rt-behavior/crypto/crypto-ec-valid` (+ app-mode `macos-app-mode-term`). `os`/`audio`/`tls`/`math`/… do NOT embed it. Confirm membership: `mfb build -q -ncode <fixtureDir>` then `grep -oE '_mfb_unicode_[a-z0-9_]+' <pkg>.ncode | sort -u` (symbol names appear in the `.ncode` TEXT dump but NOT `.nobj`, which references data by offset — scan `.ncode`). Structural changes count too: removing a whole data object (e.g. dropping `_mfb_unicode_sequences`) or per-table feature-gated emission (a table emits iff a function relocates against its symbol) shifts the same 11. All 5 targets shift equally (table bytes are target-independent); only `nobj`/`ncode` stages embed it (`.ast`/`.ir`/`.nir`/`.nplan` do NOT).

### What churns the goldens #2: label renames (no machine-byte change)
The `-ncode` output is a **textual JSON instruction dump** that contains label names verbatim (`{"op":"label","name":"..."}`, `{"op":"b.eq","target":"..._zero_skip"}`). So renaming a label — e.g. collapsing an inline loop onto a shared emitter whose label suffixes differ — changes the `.ncode` dump and its `.ncodesum` **even though the final encoded machine bytes are identical** (labels resolve to offsets; same instruction count → same offsets). Consequence: a "generic emitter" merge that only differs in label spelling is NOT free — it churns a committed golden. If the merge serves no structural goal, keep the loop inline (e.g. `crypto.rs` randomBytes zero-loop is kept inline). The `.ncodesum` hash catching label renames is CORRECT, not a false positive; to prove machine-byte identity independent of labels you'd diff `.nobj`/final bytes, but treating any `.ncode` change as golden churn is the right conservative stance.

### What churns the goldens #3: a registry `description`
A record, field, resource or variant `description` is rendered into the package's synthesized MFBASIC companion, so editing one shifts line numbers in every `.ir` golden of that package. `.ncode` does not move, so a `.ncodesum` check wrongly suggests nothing changed. Regenerate the package's `.ir` goldens and confirm the diff is only `"line"` numbers.

### What churns the goldens #4: a new `standard_error_messages()` entry
Every module that references an `_mfb_rt_fs_*` or `_mfb_rt_thread_*` symbol emits the whole `standard_error_messages()` list (`src/codegen/engine/builder/error_messages.rs`), whether or not it uses the other packages. A new package's error string must be added there, so it moves the fs, thread and http `.ncodesum` goldens on every target.

### Regenerating the goldens
- The committed `.ncode`/`.ncodesum` are **RELEASE**-generated. Debug and release `mfb` from the SAME source emit identical `.ncode` (verified), but always run `scripts/artifact-gate.sh target/release/mfb all` for a true 0-diff.
- **One regen script.** `scripts/regen-native-goldens.sh target/release/mfb [fixture-dir…]` rewrites every existing per-target native golden — raw `.ncode/.nir/.nplan/.nobj/.mir` and their `…sum` forms, `.app` variants included, anywhere under `tests/` — for the target named in its filename, with the host taken from `uname`. It never creates a golden and never writes one whose build failed, and it exits non-zero if any build failed. It replaced three overlapping scripts (plan-131-B). Run it, then re-run the gate to 0.
- **Classify before you regenerate.** Run `artifact-gate.sh <exe> all` from a detached main-tip worktree FIRST (`git worktree add --detach /tmp/<x> main`, release build). If that baseline is `0 diff(s)`, every diff on your branch is yours and regenerating is correct; a baseline diff is a pre-existing stale golden and must be classified separately. A one-instruction change in the program entry (e.g. the `entry_error_code_write` staging) churns EVERY fixture on EVERY target — 125 goldens in plan-99 — because the entry stub is in every binary; that is expected, not a red flag.
- `artifact-gate.sh` has **no accept/write mode**. Regenerate a `.ncodesum` by building the target's dump and writing its sha256: for each target token `t` in `golden/<pkg>.<t>.ncodesum`, `mfb build -q -ncode [-target <t>] [--app if t ends .app] <fixtureDir>` writes `<fixtureDir>/<pkg>.ncode`; then `shasum -a 256 … | cut -d' ' -f1 > golden/<pkg>.<t>.ncodesum`. Host target = `macos-aarch64` (no `-target`). Raw `.ncode` goldens (small backends) are `cp`'d instead of summed.

- **A regen that rewrites more than the change explains has corrupted goldens.** Classify the changed files by target before committing: a real codegen change moves the fixtures that emit that code on every target, while a broken regen moves one target across unrelated fixtures. Compare `git status --porcelain | wc -l` with the predicted blast radius first.

## Acceptance golden harness mechanics (`scripts/test-accept.sh` / `sync-goldens.sh`)

**`MFB_OPT` — the opt-level global switch (plan-100).** `MFB_OPT=<n>` appends
`-O<n>` to every `mfb build` the loop runs, mirroring `MFB_TARGET`. Unset (the
default) appends nothing, so the harness runs the exact command it always has and
the binary applies its own default of `-O1`. It is deliberately NOT echoed into
the `$ mfb build …` label the way `target_label` is: `build.log` is itself an
exact-compared golden, so echoing `-O1` would drift every fixture's build.log
under `MFB_OPT=1` and break the very "explicit `-O1` == default" gate that run
exists to prove. `MFB_OPT=0` is a **correctness** run, not a byte-identity run —
`.ncode` artifacts are expected to drift (the dial passes are off) and must NOT be
re-baselined; what must hold is that every fixture builds and behavior matches,
with **no exceptions** — both dial rows are behavior-preserving. If a `-O0` run
ever shows a *behavior* mismatch, that is a real bug, not an expected difference.
(FMA contraction looks like a counter-example and is not: it changes float results
— `a*b-c` staying finite vs. trapping `ErrFloatOverflow` — which is exactly why
`fuse_scalar_fma` is **not** on the dial. It is mandatory lowering in
`src/codegen/compiler/opt/`, pinned by `rt-behavior/arithmetic/float-fma-fusion`
plus `rt-error/arithmetic/arithmetic-float-fma-observed-rt`.)

**A non-default `MFB_OPT` skips the per-target native dumps (bug-456).** Every
`ARTIFACT_NATIVE_KINDS` golden — `.nir`, `.nplan`, `.nobj`, `.ncode`, `.mir` —
is emitted downstream of the `-O`-gated passes: `build_nir_module` runs
`optimizer::opt1::optimize_nir(module, active_opt_level())`
(`src/target/shared/lower.rs:79`) and is the sole `NirModule` producer. Goldens
were recorded at the default, so at any other level the dial rewrites them and
they mismatch by design. The harness therefore compares none of them when
`MFB_OPT` is a level other than `1`, and reports how many it skipped
(`… , 69 level-variant golden(s) skipped at -O3`) — the sweep's real signal is
`.run`/build.log, and burying it in a fixed list of expected mismatches is what
made a healthy `MFB_OPT=3` run indistinguishable from a broken one. **A healthy
tree now exits 0 at every level.** `MFB_OPT=1` still compares everything: the
flagless build IS `-O1`, so that run is the "explicit `-O1` == default"
byte-identity gate.

The predicate is `artifact_kind_is_level_variant` in `scripts/artifact-kinds.sh`
and it is keyed to the *kind family*, not to observed drift. That distinction is
load-bearing: measured at `-O3` on 2026-09-06 only `.ncode`, `.mir` and
`macos-app-mode-term`'s `.app.nir`/`.app.nplan` actually differ, and `.nobj`
never does — but a 2026-08-31 measurement saw `.nir`/`.nplan` hold still too,
and they moved when the fixture set changed (loop rotation only shows up in a
fixture that has a loop). Which goldens drift is a property of the corpus; which
kinds *can* is a property of the pipeline.

`.ncodesum` is not in this picture. `test-accept.sh` compares no `.ncodesum` on
any path — the `tests/byte-identity` fixtures do run, but nothing in the harness
reads that extension — and `artifact-gate.sh` has no `MFB_OPT` switch. So no
harness compares an `.ncodesum` at a non-default level at all.

**The fixture count is a signal.** The summary line is `acceptance tests passed
(N test(s) ran)`. If `N` moves between two runs of the same tree, the harness is
losing fixtures, whatever the pass/fail says — that is how a stdin bug that had
been silently skipping 72 fixtures was found. Every subprocess in the loop body
must get `/dev/null` stdin (via `run_with_watchdog`, or an explicit `</dev/null`),
because the driving loop reads its fixture list from a `find` pipe on fd 0 and a
fixture that reads stdin will eat it.

Generating acceptance goldens for a NEW `tests/**` fixture:

- **`scripts/diag-set-diff.sh <mfb> [-v] [globs]` is the diagnostic-relocation gate** (plan-107): for every golden `build.log`/`test.log`/`*.testrun` carrying a diagnostic it re-runs the echoed `mfb build …`/`mfb test …` command (no `-q` for `test`) and classifies the fixture SAME / REORDER (same multiset, different order — the expected churn when a rule moves between `ir::shape` and `ir::verify`; regenerate those goldens and prove them pure line moves) / SETDIFF (a rule went missing, doubled, or changed wording — a bug). It records `[exit N]` and unlocated `error:` lines. Blind spot: a fixture whose golden is CLEAN is never run, so a relocation that introduces a false error on a compiling program (e.g. a package/resource typing change) shows up only in `artifact-gate all` (MISSING `.ast`/`.ir`) or `test-accept` — run the gate before landing such a change, not at the letter's end.
- **`scripts/sync-goldens.sh` honors its name filters:** `sync-goldens.sh <exe> <name-glob>...` forwards the globs to test-accept.sh, so a single-fixture sync is ~4s (was the full ~15-min cycle). Args are arg-shape agnostic — basename, full `tests/`-relative path, or glob all work; no glob still syncs everything. It refreshes only files that already exist in `golden/` and never creates new ones, and never touches `.run`. For a brand-new fixture create the placeholder golden files first (`ast`, `ir`, `build.log`, optional `.run`), then run the filtered sync.
- A golden-bearing fixture needs `golden/{ast,ir,build.log}` + optionally `<pkg>.run`. Create `project.json` + `src/main.mfb` plus empty placeholder golden files so the harness knows what to produce.
- **A fixture sets the RUN's environment with `run.env`** (beside `project.json`; `NAME=value` per line, `#`/blank skipped). `test-accept.sh` and `linux-runtime-proof.sh` both apply it, the build never sees it, and the logged `$ <exe>` line is unchanged. It is how `tests/rt-behavior/datetime/*-tz-*` pin `TZ=America/New_York` (bug-520); before it no fixture could test host-zone DST behaviour.
- **The `<pkg>.run` golden is a TRIGGER FLAG, not diff-compared.** Its mere existence makes the harness build+run the exe; the run's stdout is captured into **`build.log`** (which IS compared). Keep `.run` accurate for docs but a content mismatch there never fails the suite.
- Actuals land in `$ACTUAL_DIR/<test-rel-path>/{<pkg>.ast,<pkg>.ir,build.log}`. No `.run` actual is emitted.
- **What makes the harness run the PLAIN `mfb build`** (vs. the `-ast -ir` dump pass): a `golden/<pkg>.mfp` OR `.info` OR `.run` exists. This matters for a fixture whose diagnostic only fires at package-emit time — the `-ast -ir` pass never reaches that code, so with no such golden the fixture silently proves nothing. Use `.mfp` when the build SUCCEEDS (it also pins emitted bytes); use `.run` when it FAILS (no `.mfp` is produced).
- **An unexpected actual is a FAILURE**, not a no-op: `compare_optional_output` fails with "unexpected actual" when an actual exists with no golden. A new fixture needs placeholders for EVERY artifact the harness produces.
- On macOS aarch64 host only aarch64 native goldens are checked — x86/riscv `.ncode` shifts don't appear.
- **test-accept.sh does NOT understand `.<ext>sum` goldens; artifact-gate.sh does.** The harness only checks the raw `.<ext>` golden (e.g. `.app.ncode`) when deciding which `-<flag>` to request and what to diff. So a fixture whose codegen dump is committed as a checksum (`.app.ncodesum`, because the raw dump is tens of MB) gets NO `-ncode` request from test-accept — the ncodesum is verified only by artifact-gate. Consequence: a sum-only fixture's `build.log` golden must NOT contain an `-ncode` command / "Wrote native code plan" line, or the harness (which no longer emits it) reds on the build.log diff. This bit `syntax/app/macos-app-mode-term` — its build.log was left referencing `-app … -ncode` after the `.app.ncode`→`.app.ncodesum` migration, while 116 console byte-identity siblings correctly show only `-ast -ir`. Fix = regen the build.log (drop the ncode line); ncodesum stays owned by artifact-gate.
- **A fixture writes files only under `target/` or `fs::tempDirectory()`.** `test-accept.sh` runs every fixture from the repository root and creates `target/` there itself (bug-1302: with `CARGO_TARGET_DIR` elsewhere a fresh tree has none); any other relative path is not the harness's and fails in a clean checkout.
- **Per-fixture skip hook: `test-gate.sh`.** A fixture dir may ship an executable `test-gate.sh`; test-accept runs it from the fixture dir before the fixture, exit 0 = run, non-zero = skip with the gate's stdout as the logged reason (`[skip] <name>: <reason>`, counted separately in the summary, never a failure). For environment-dependent fixtures (e.g. the live-network `rt-behavior/tls/tls-connect-google-rt`) so an offline box skips loudly instead of reding. A filter matching only skipped fixtures is NOT "no tests matched".

### Harness footguns

- **`sync-goldens.sh`'s first argument is the mfb binary.** `sync-goldens.sh canvas` makes every build fail with exit 127, copies those results over every golden in the tree, and still reports `synced N golden file(s)` with exit 0.
- **`test-accept.sh`'s second argument is a scratch directory it `rm -rf`s.** Goldens are read from `tests/` regardless; pass `mktemp -d`, never a real directory.
- **A harness called without its binary argument prints usage and runs nothing.** Inside a wrapper that ignores the exit status, that looks like a pass. Believe only a summary line with a count (`N golden(s) checked` / `N test(s) ran`).
- **Box-test scripts embed MFBASIC in heredocs that nothing compiles** (`scripts/test-canvas-vulkan.sh`, `test-winapp.sh`, `test-macapp.sh`). After renaming or removing a builtin member, `grep -rn '<old name>' scripts/` and build those programs; under `set -e` a failed build ends the script early and skips every later assertion.
- **`tests/acceptance` is ONE project** (`project.json` globs `**/*.mfb`), so top-level `FUNC` names are shared across every suite file; prefix helpers with the package name. Unions are not comparable, so `expectEqual` can't take one — render it to a String first.
- **Capture a new fixture's `build.log` with `mfb build -q`**, as the harness runs it, or it mismatches. `N test(s) ran` counts tests, not fixture directories; a nested `packages/<pkg>` counts separately.
- **`mfb build -app` without `-target` builds for the host.** A test comparing two backends must pass `-target` on both sides, or on Linux CI the "macOS" side silently becomes the GTK backend.
- **A golden that pins a compiler error or a fatal signal is a dead fixture**: it compares failure with failure. `only_syntax_goldens_may_pin_a_compiler_diagnostic` and `no_golden_pins_a_fatal_signal` (`tests/guards/architecture_guards.rs`) reject both; fix the fixture rather than exempting it.

### Registry/attestation fixtures need a hermetic MFB_HOME
`mfb build` verifies an imported package's attestation against the key pinned at `$MFB_HOME/<sha256(repo-url)>/server.pub` (`local_paths_for_repo` in `src/cli/mod.rs`), defaulting to `$HOME/.mfb`. The harness never isolated this, so a fixture's output depended on the **machine**, not the code. Now `test-accept.sh` exports a per-run `mktemp -d` as `MFB_HOME`.

How it surfaced: changing `DEFAULT_REPO_URL` to mfb-repo.fly.dev changed which `~/.mfb/<hash>/` dir is consulted, so `pkg-01-tampered-signature` reported "invalid attestation signature" instead of "no pinned registry key". **The trap: the obvious fix was to sync the golden, and it was WRONG.** The committed golden was correct; syncing would have baked one laptop's key store into the tree. The decisive experiment is one command: run the fixture twice, once with `MFB_HOME=$(mktemp -d)`. Do that before believing any package/registry golden diff.

Note also that a `repository/`-only change CAN turn the main acceptance suite red — run it too, don't trust "repository suite 164 pass" alone. When waiting on a run, poll the output FILE in the foreground (every `pgrep`-based waiter self-matches). Never run cargo during a run.

## Canvas reference images: exact for software, tolerance for GPU

`tests/golden/canvas/*.png` are **not** instances of the `tests/byte-identity/`
codegen drift gate above, and `artifact-gate.sh` does not touch them. They are
rendered *pictures*, gated by `tests/canvas/rt_canvas_golden.rs`, and the rule is the
opposite of the drift-sentinel rule: a mismatch is a **bug hunt**, not a
regeneration.

That asymmetry is the point. Byte-identity goldens track incidental codegen churn,
so a diff from a correct change means "regenerate". A canvas reference tracks
*rendered output* from a rasteriser with no floating driver, no transcendental and
exact-coverage AA — so a diff means the rendering changed, which is a behavioural
claim and falls under AGENTS.md's four-question rule. The reference is regenerated
with `MFB_UPDATE_CANVAS_GOLDEN=1` only after the *reference* has been proven wrong,
and the commit says what proved it.

### An OPAQUE fixture cannot detect a duplicated draw

Compositing an opaque source over itself is idempotent, so a renderer that draws an
item **twice** produces a byte-identical frame and every pixel assertion passes. The
canvas fixture font makes this concrete and easy to walk into: its glyph is a
deliberately axis-aligned square, so its coverage is binary (0 or 255) and a
double-composited glyph is indistinguishable from a single one.

Measured, plan-116-A: with the post-glyph run-base reset deliberately removed — a bug
that redraws every glyph quad — `scripts/test-canvas-vulkan.sh` still reported
`ok ... worst=1 differing=0.0530%`, byte-identical to the correct build. Making the
same label **translucent** (`rgba(220, 40, 160, 160)`) turned it into a real gate:
bug present → `worst=27 differing=0.4983%` inside the glyph band; bug absent →
`worst=1`.

So: any scene meant to catch a **draw-count** or **draw-order** error needs a
translucent source, and ideally one item drawn *after* the thing whose ordering is
under test — with the text last, a trailing run flush is always empty and the
ordering is never exercised at all.

### A reference captured without `MFB_CANVAS_SYNC` silently loses its TEXT

A canvas harness that sets `MFB_CANVAS_DUMP` must also set `MFB_CANVAS_SYNC=1`, and must
build the program with `--debug` (`common::build_app_debug`): the dump and
`MFB_CANVAS_STATS` readers exist only in a `--debug` build (so do `MFB_CANVAS_DAMAGE`,
`MFB_CANVAS_DISPLAY_HZ`, `MFB_CANVAS_FRAME_HOLD_MS` and `MFB_CANVAS_GLYPH_BUDGET`), so a
normal build writes no file and the harness reads nothing.
A normal build reads only `MFB_HEADLESS`, `MFB_CANVAS_GPU`, `MFB_CANVAS_SYNC` and
`MFB_MOUSE_INJECT` (`mfb spec tooling debug-report`).
Without it the process tears down while the graphics thread is still reading the
scene: the geometry survives (the ring holds a published copy) but a `canvas::Font`'s
outlines do not, because they live in the worker's per-thread arena
(`.ai/canvas-threading.md` §1). The frame lands with every shape and **no text**.

This is not a flake, which is what makes it dangerous as a *reference*-capture bug.
Measured on plan-116-C's transform scene: five consecutive runs without `SYNC` gave 0
text pixels every time, so `compare_exact` called the truncated frame a match, the
reference was regenerated from it, and the suite was green. With `SYNC` — or without
it but with an `os::sleep(1500)` after `present`, which is what identifies teardown
rather than the font path as the mechanism — the same scene gives 840.

`tests/canvas/rt_canvas_golden.rs` was the one canvas suite missing the flag, and nothing
caught it for two letters because `smiley.png` and `blendmodes.png` load no font and
are byte-identical either way. **A scene with no font is not evidence that a harness
waits.**

Two comparators, in `tests/common/canvas_image.rs`:

* `compare_exact` — the gate for the software rasteriser.
* `compare_within_tolerance` — for plan-98-E/F's GPU backends, where an exact match
  is the wrong test. It bounds the error in two directions at once, which one limit
  alone cannot: a per-channel epsilon (no pixel off by more than N) *and* a
  differing-pixel budget (no more than X% differ at all). An epsilon alone accepts a
  systematically wrong frame — a wrong gamma, a half-pixel offset — as noise; a
  pixel budget alone accepts a few catastrophically wrong pixels.

References are stored as PNG and compared as *decoded pixels*, never as file bytes.
PNG encoders vary in the bytes they emit for given pixels, but a PNG decodes to
exactly one pixel array — so this is precisely as exact as a raw blob, at ~1% of
the size (21 KB vs 2.3 MB for one 900x640 frame) and directly viewable.

### The GPU comparison is against the ORACLE, not a stored picture

`tests/canvas/rt_canvas_metal.rs` and `scripts/test-canvas-vulkan.sh` both render the *same
program twice* — once with `MFB_CANVAS_GPU=1`, once without — and diff the two
frames. Neither compares a GPU frame to a checked-in PNG, and that is deliberate: an
oracle comparison cannot go stale. If the rasteriser changes, both sides change
together and the assertion still means "the two backends agree", whereas a stored GPU
reference would have to be regenerated alongside every rasteriser change and would
quietly stop testing anything the day someone regenerated it carelessly.

The Vulkan half must be a **script** rather than a `cargo test`, for the same
structural reason `scripts/test-appimage.sh` is one: the dev host is macOS and cannot
run a Linux binary, so the artifact travels. It needs no display server — the
renderer draws offscreen and reads back — which is what makes it runnable at all,
since no reachable Linux box has one. Run it as
`scripts/test-canvas-vulkan.sh <mfb> [--box <port>] [--libc glibc|musl]`; `--libc`
must match the box (2228 is glibc, 2227 musl), because musl's loader absorbs the
glibc compat sonames and the wrong one does not fail cleanly. On 2227 also pass
`--icd auto`: without it the script reports `vulkanReady=FALSE` and skips, which reads
as nothing to test rather than a missing ICD.

**Both skip when the GPU path was not taken, and both key that skip off the flag the
renderer itself gates on** (`metalReady` / `vulkanReady`). A skip keyed off anything
else can disagree with the runtime about whether the GPU actually ran — which is how
a passing test can mean "the software path produced both frames". The tell for that
failure is a GPU frame **byte-identical** to the oracle: two independent rasterisers
do not agree to the byte by luck, so an exact match on a first run means the GPU path
never ran.

The reverse limit: agreement with the oracle cannot catch a bug in the oracle. When a
change touches the software rasteriser and the shaders together, check the rasteriser
independently — a hand-computed pixel, or a symmetry the picture must have (one source
drawn at two offsets must give the same picture, translated).

## Perf timings never reach a golden (plan-130-B)

The plan-67 perf table used to be blamed for execution-acceptance noise ("a debug mfb injects perf"). That was never the gate: the instrumentation was emitted only by a compiler built with `RUSTFLAGS="--cfg perf"`, and since plan-130-B there is no such flag at all — the timings are the `perf` section of the stderr debug report, emitted only for a program built with **`mfb build --debug`**, on macOS only (`./mfb spec tooling debug-report`). No test builds its goldens with `--debug`, and none carries perf output: measured 2026-09-12, `git grep -l "_mfb_rt_perf_" -- tests` names only `tests/runtime/rt_debug_report.rs` (its own no-perf assertion), and `git grep -l "name count avg median min max sum" -- tests` names nothing. A debug and a release `mfb` emit the same programs in this respect.

Whether a full `scripts/test-accept.sh <exe> <dir>` pass now reaches 0 mismatches is unmeasured since plan-130-B; record the baseline before treating a mismatch as a regression.

**The real gates (use these):**
- The landing tier (`scripts/test-fast.sh`, "Test tiers") per change; the full tier (`scripts/test-full.sh`, the whole `cargo test`) on main's tip. Green = the executable proof.
- `scripts/artifact-gate.sh target/release/mfb all` — codegen byte-identity, execution-free. Either profile of `mfb` works (the goldens carry no perf symbols); the release binary is the one the rt tests run, so prefer it (plan-130-B measured `0 diff(s)` with it).
- For a NEW rt-behavior fixture: seed its goldens with the **release** mfb (`sync-goldens.sh target/release/mfb <glob>`) so the program output is deterministic (no perf table), and verify with `test-accept.sh target/release/mfb`. A new fixture needs its `golden/` dir pre-created with empty placeholder files (build.log + `<name>.ast`/`.ir`/`.run`) — sync-goldens only *refreshes* existing golden files, never creates them.

**Known-stale (macOS host):** `{audio,http,json,net,regex,strings}_codegen_cover_rt.macos-aarch64.ncodesum` byte-identity goldens differ from a locally-rebuilt macOS mfb (regen'd on another host/profile). Pre-existing on main; not something a feature branch introduced.

## `mfb_exe()`/`repo_exe()` reuse a stale release binary — FIXED for both

**This hazard is closed for `mfb_exe()`.** It now runs `cargo build --release --bin mfb`
unconditionally inside `BUILD_RELEASE_MFB.call_once` and never skips on mere existence —
the comment at the call site spells out why (a binary left from an earlier checkout
produces both false failures and, worse, false passes). Cargo's own up-to-date check makes
it a fast no-op when current. Keep the history below: it is why the code looks the way it
does, and the failure signature recurs elsewhere.

`repo_exe()` used to early-return on existence (`if exe.exists() { return; }`). It is
always `release/mfb-repo` (it sits beside `mfb_exe()`), which a debug `cargo test
--workspace` never rebuilds, so the full suite's reused target dir kept an October
`mfb-repo` that refused MFPC 3 containers: every published ABI index read as empty and
three `cli_repo_*` tests failed on a correct tree (bug-856 follow-up). It now asks Cargo
unconditionally too.

The original hazard, for reference: `mfb_exe()` resolved the **release** binary but built it
only when absent, so once it existed it was never rebuilt for the life of the target dir —
`cargo test` (which builds debug) would run any subprocess/CLI integration test
(`cli_json_depth_limit.rs`, etc.) against a stale release binary.

Two phantom reds this produced, both pure staleness (not regressions):
- Built release pre-merge, then `git merge main` pulled a sibling's JSON-depth-limit fix + its new test; the stale binary lacked the guard and aborted (SIGABRT/stack overflow) while the fresh debug binary reported the bounded error correctly. Looked like the change broke an unrelated test.
- Full `cargo test` on main returned `CARGO_EXIT=101` with the new CLI depth tests panicking "killed by signal" — `target/release/mfb` was days old (pre-fix). Unit tests passed; only the release-subprocess tests failed.

**How to apply:** before trusting a full-suite result that includes any `mfb_exe()` subprocess test, `cargo build --release --bin mfb` first (or check `ls -la target/release/mfb` mtime vs your last edit). A signal/behavior RED from a subprocess test on an otherwise-green tree is a stale-release smell → `rm target/release/mfb` and re-run. Debug-path repro (`target/debug/mfb`) stays correct because you rebuild it explicitly. Real CI with a fresh target dir never hits this; confirm at HEAD via a detached worktree.

**Two staleness traps `mfb_exe()` doesn't cover.**
- `mfb man` and `mfb spec` embed their content with `include_str!`, so an edit under `src/docs/spec/**` or to a registry descriptor is invisible until the binary is rebuilt. Rendering with an old binary looks exactly like the edit didn't land.
- `cargo test --release --bin mfb` builds the test harness, not `target/release/mfb`. Run `cargo build --release --bin mfb` right before any hand-run `./target/release/mfb …` probe; a stale binary can reproduce a bug you already fixed.

## A pty helper must outlive its child, or macOS eats the output

`tests/common/process.rs`'s pty helpers (`run_under_pty`,
`run_pty_prompt_interaction_inner`) drive a child through a real tty. Both used to
close the parent's `slave` fd right after `Popen` and drain the master until EOF.
That is a race, and it is only ever lost on a loaded machine:

Once the child's fds are the **last** slave references, its exit tears the pty down,
and on macOS/BSD a master read after that point returns `EIO` **and discards whatever
the tty still had queued**. A child that writes a few lines and exits immediately can
therefore beat the parent's first read and yield *zero* bytes — the symptom is an
assertion like `expected tty output, got []` from a program that ran fine and exited 0.

Demonstrated directly (child writes, exits, parent then reads):

```
parent drops its slave (old behaviour): b''
parent holds a spare slave (fixed)    : b'hello-tty\r\n'
```

**How to apply:** a parent driving a pty must hold its own `os.dup(slave)` open for the
whole drain, and must end the drain on `proc.poll()` (child exited) rather than on an EOF
it is racing, sweeping the buffer dry afterwards. Never terminate a pty drain on EOF alone.
Keep a wall-clock deadline too, so a genuinely wedged child stays a bounded, named failure
instead of a hang.

This class does not reproduce locally on an idle machine — 40/40 and then 25/25 under a
saturating CPU load, both green, before *and* after. A single CI red with a working program
and empty captured output is the tell; treat it as this bug, not as flake to re-run.

## A deadline on a launched child measures its CPU time, not the wall clock

A "still decoding / still running / draws in bounded time" test (a decompression bomb, a
glyph bomb, a huge-angle arc) kills the child when it overruns. A wall-clock deadline
measures the host as much as the program: the first launch of a freshly built binary on a
saturated machine spent 20 s before the program's first instruction while the decoder itself
refused the file in 80 ms (bug-2540). Use `common::cpu_deadline::wait_within_cpu_budget`:
the budget is the child's user + system CPU time (every thread), so a slow START spends none
of it and a looping or allocating decoder spends it at once. Pass the number you would have
used as a wall deadline; never raise it. CPU time cannot see a BLOCKED child, so a wall
backstop (10x the budget) still ends the wait and reports "blocked", not "slow work".
`tests/guards/child_cpu_deadline.rs` pins both children (a spinning one is cut off, a
slow-starting one is waited for). `common::run_bounded` still uses a wall deadline (bug-2570).

## Never interpolate a host path into MFB source raw

A test that builds an MFB program around a host path — a port file, a scratch
dir, a fixture — must render it with `common::mfb_path_literal`, NOT
`to_string_lossy()` / `display()`. MFB reads `\` in a string literal as an escape
introducer, and a Windows path is nothing but backslashes. Measured on box 2230,
the literal

    "C:\Users\test\AppData\Local\Temp\f.txt"

compiles to

    C:Users<TAB>estAppDataLocalTempf.txt

`\t` became a TAB and every other backslash was swallowed. **Nothing errors.**
The program writes to that mangled RELATIVE path, the test waits on the absolute
one it asked for, and the failure reads as a product bug in whatever the program
was doing — three `http` suites reported "mfb http server never published its
port" on the Windows row while the same servers worked by hand. Unix never
notices, because its paths have no backslashes.

`mfb_path_literal` escapes `\` and `"`. Verified that `\\` in MFB source yields
exactly one backslash (a 38-char path round-tripped intact).

Related shape, same cause: a `#![cfg(unix)]` runtime test plus a codegen-
INSPECTION test look like two tests and are ZERO runtime coverage on Windows —
see `.ai/arch-abi.md`'s bug-544 entry.

## Compiler tests live in the bin target

`mfb` has **no `src/lib.rs`** — it is a binary crate (`src/main.rs` with `mod arch;`). So all the compiler/codegen/native-encoder unit tests (e.g. `arch::x86_64::encode::tests::*`, `#[cfg(test)] mod tests;`) compile into the **bin** test target.

**How to apply:** to run/filter a single compiler test fast, use `cargo test --bin mfb <filter>`. `cargo test --lib` runs the `mfb_repository` sub-crate's lib (~313 tests) and will report `0 tests / N filtered out` for any compiler test name — misleading, looks like the test vanished. Plain `cargo test` runs everything (bin + repository and wire libs + every integration bin) and is the full tier: run it through `scripts/test-full.sh`, and land on `scripts/test-fast.sh` ("Test tiers").

## A split can break ONLY the test build

A pure file split can leave the **release build + artifact-gate + acceptance all green while the TEST build is broken**. This happens when a `#[cfg(test)] mod tests` stays in file A but exercises private helpers that the split moved to sibling file B: `cargo build --release` never compiles test modules, and the `.mfb` acceptance suite runs the compiled compiler (not the Rust unit tests), so neither catches it. This shipped once when `package.rs`'s tests called `percent_decode_path`/`insert_package_dependency`/… after they moved to `url.rs`/`json_edit.rs`.

**Why it slipped:** the verify saw "acceptance tests passed" and *inferred* the `citations_resolve` cargo-test passed, but that test's build had a compile error. Inferring a cargo-test result from the acceptance result is invalid — they compile different things.

**How to apply:** for every split, after acceptance, **confirm an actual `test result: ok` line** from a `cargo test -p mfb --bins <module>::` run that compiles the split area's test modules — do not infer it. If a moved private fn is used by a test that stays behind, either move the tests with the fn or widen the fn to `pub(super)` and import it into the test module.

## Splits must sweep man AND spec citations

When splitting/moving a file, OR removing/renaming a stdlib symbol, sweep `[[path:Symbol]]` provenance citations in `src/docs/spec/` and run `spec_citations_resolve` (`cargo test -p mfb --bins citations_resolve`). **`man_citations_resolve` no longer exists** — the per-builtin `src/docs/man/builtins/**` tree it guarded was retired by the registry migration, and built-in pages are now prose fields on the descriptors with no citations in them. `src/docs/man/**` still holds the narrative guide topics, which carry no `[[path:symbol]]` markers.

**Why:** the two guard tests differ in strictness and it bites you.
- `spec_citations_resolve` (src/docs/spec/mod.rs) is **file-level only** — it passes as long as the cited file exists, even if the symbol moved out of it.
- `man_citations_resolve` (src/docs/man/mod.rs) **was** symbol-level and failed the whole `cargo test`. It is gone with the tree it guarded; `src/docs/man/mod.rs` now only tests topic discovery. Verified 2026-08-31: `grep -rn citations_resolve src/ --include='*.rs'` returns one hit, `src/docs/spec/mod.rs:226`.

So a split that only sweeps spec/ leaves man/ citations broken, and the file-level spec test won't warn you. There is no citation-repoint tool (the old `fix_citations.py` script never worked against `src/docs/spec` and was deleted in `4b693b6fa`, bug-344), so do the repoint by hand.

**How to apply:** after a move, `grep -rn "\[\[.*<oldfile>" src/docs/spec src/docs/man`, map each symbol to its new file (grep the actual definition — a symbol can land in a different file than the doc's suggested name, e.g. crypto `ed25519Sign` ended up in `crypto_ecdsa.mfb`), repoint, rebuild (docs are embedded), run both tests. Citations are stripped at render time so repointing them changes no golden.

**Not just file moves — REMOVALS/RENAMES too.** Deleting or renaming a *private* stdlib helper (`__crypto_*`, `__http_*`, `__csv_*`, …) breaks any spec page that cites it by symbol. E.g. removing `__crypto_bytePrefix`, `__crypto_pbkdf2Block256/512`, `__csv_crChar`, `__http_crlf` — each was cited from `src/docs/spec/stdlib/` and, at the time, from the retired `src/docs/man/builtins/**` tree; the acceptance suite stayed green, only `cargo test` caught it. So after ANY stdlib `.mfb` dedup/inline, `grep -rn "__<pkg>_" src/docs/` for every symbol you removed and repoint to the surviving one, then run `spec_citations_resolve`. **A private helper named in a BUILT-IN page's prose is no longer caught by any test** — those pages are `&'static str` the compiler never reads. `scripts/man-census.sh --scope` greps the rendered output for `__pkg_` and is the only thing that will notice.

## Concurrent test-accept clobbers actuals

On this SHARED machine other agents run their own `test-accept.sh` concurrently (seen: an `agent-*` worktree doing Windows cross-compile + ssh to port 2230). If a foreign run and yours both write the **same** `target/accept-actual` dir, they clobber each other's per-test output mid-check, yielding phantom `missing actual rt-behavior/.../x.ast` / `.ir` mismatches on fixtures **unrelated to your change** (e.g. `money_inexact_float_warn` "failed" this way while only `collections::partition` was touched).

**Why:** `test-accept.sh` runs each test, writes `target/accept-actual/<rel>/*`, diffs, then `remove_output_dir`s it. A second concurrent run racing the same dir deletes files the first is about to diff.

**How to apply:** before trusting an acceptance failure, (1) check the failing fixture actually exercises your change (`grep` it); (2) re-run JUST that fixture into a **private** actual dir: `scripts/test-accept.sh <exe> /tmp/accept-check <glob>` — a pass there proves it was a concurrent-clobber false failure, not a regression. Also: `pgrep -fl test-accept` to see if a foreign run is live, and wait on YOUR specific PID (`until ! kill -0 <pid>`) not `grep -q test-accept` (which matches foreign runs and never fires).

### …and a PRIVATE actual dir does not save you: build contention makes the same symptom

The remedy above — run into your own `/tmp/accept-check` — fixes the *clobber*. It does
not fix the other cause of an identical `missing actual …/x.ast` line: the fixture's
**build was starved**, so the artifact was never written in the first place.

Measured, plan-116-J. A full `test-accept.sh` into a private scratch dir, run alongside a
`cargo test --release` and an `artifact-gate.sh`, reported
`acceptance tests failed: 2 mismatch(es) (1399 test(s) ran)` — both
`missing actual rt-behavior/astrings/copy-drop-rt/copy_drop_rt.{ast,ir}`, a fixture with
no connection to the change under test. Re-run alone, into a fresh scratch dir:
**passes**. The same session's `artifact-gate.sh` produced the twin symptom on its own
side — `MISSING byte-identity/vector/vector_codegen_cover_rt.linux-aarch64.ncode`, one
cross-compile of seven for a fixture equally unrelated — and `MISSING` counts as a diff,
so the gate reported `1 diff(s)` and exited 1.

**How to tell the two apart, and why it matters.** The clobber needs a *foreign* run
sharing your actual dir; starvation needs only enough concurrent compilation. So
`pgrep -fl test-accept` can come back empty and the failure still be phantom. The
discriminator is the same either way and it is cheap: **re-run the named fixture alone**.
What it is worth is that the two have different preventions — a private dir prevents the
clobber and does nothing for starvation, for which the prevention is simply not running
three build-heavy gates at once.

**The tell:** a `missing actual` / `MISSING` on a fixture that has nothing to do with your
change, and where the *golden* exists but the *actual* does not. A real regression changes
an artifact; it does not fail to produce one.

## The `.run` golden is an empty marker

When hand-validating a fixture's runtime output, do NOT diff against `golden/<pkg>.run` — that file is a **zero-byte marker** whose mere presence tells `test-accept.sh` to build, run, and capture. The **expected program stdout is in `golden/build.log`**, between the bare `$ .../build/<pkg>.out` run line and its following `[exit N]`. Extract it with:

    awk '/^\$ .*\/build\/.*\.out$/{c=1;next} c&&/^\[exit /{c=0} c{print}' golden/build.log

Diffing riscv64 output against the empty `.run` once produced ~11 wrongly-reported "failures" that were actually correct (identical to build.log). Also: riscv64 runtime is NOT exercised by the acceptance suite (rv64 fixtures carry only compile-only `.ncodesum` goldens), so to validate rv64 behavior you must build `-target linux-riscv64`, ship to 2229, run, and diff against the build.log run output yourself — and beware host-path/thread-timing fixtures that differ for environmental reasons (confirm with an arena-vs-HEAD output diff, not vs golden).

## A corpus sweep that builds IN-TREE clobbers a concurrent one

A sweep that builds every fixture into the fixture's own `tests/<fixture>/build` dir (the old
full-executable oracle script did; `diag-set-diff.sh` and `test-accept.sh` still build in-tree) is **NOT namespaced
by target**. Two such sweeps for DIFFERENT targets at the same time build the same fixture into the
same `build/` dir simultaneously — they clobber each other's `.out`, and `shasum` then hits "No such
file", silently DROPPING entries from the baseline (e.g. 1315 lines instead of 1320, missing 5 glibc
variants).

**Why:** a corrupt baseline makes the very next compare show a false DIFF (missing/wrong hashes)
that looks like a real byte-identity regression but isn't.

**How to apply:** for a full-executable baseline use `scripts/artifact-baseline.sh … --targets <t>`,
which builds every fixture in a private scratch copy and so cannot clobber or be clobbered. Run any
in-tree sweep **SERIALLY**, one target at a time. Also: do NOT `nohup … &` inside a
`run_in_background` Bash call — the double-background orphans the real work to PPID 1 and the
harness reports premature "completed" for the launcher shell.

## Acceptance pre-existing reds baseline

A plain `scripts/test-accept.sh` on the macOS host reports **4 pre-existing mismatches unrelated to any given change** — reproduced identically on a clean detached base checkout:

- `rt-behavior/native/libsnd-load-sound-rt` + `rt-behavior/native/libsnd-playback-rt` — `error: PACKAGE_BINARY_REPRESENTATION_VERIFY_TYPE: ResultValue is annotated \`SoundFile\` but its Result carries \`SoundFile STATE SoundInfo\`` at build.
- `rt-behavior/native/native-link-inline-trap-rt` — same class, `Db` / `Db STATE DbInfo`.
- `rt-behavior/tls/tls-connect-google-rt` — needs a live network peer (google:443).

The three `native` ones are a real, deterministic native-resource STATE binary-representation red on main (a different subsystem from most work); the tls one is environmental. **Before treating an acceptance mismatch as your regression, prove it:** `git worktree add --detach <path> <base>`, build, and `scripts/test-accept.sh <exe> <dir> "<fixture-glob>"` (test-accept takes name-glob filters) — if it fails on the clean base too, it's baseline, not you.

Also: a plain host `test-accept` only builds the HOST target (macos-aarch64), so it never checks any `*.windows-x86_64.ncodesum` — those are artifact-gate's job; `ncode-determinism-alltargets.sh`'s TARGETS list also excludes windows.

## Known-red baseline: durable lessons

Two lasting lessons survive from the citation-test baseline history:

- **A file/symbol move MUST sweep its `[[path:symbol]]` citations in BOTH** `src/docs/man/` (symbol-level, strict — fails `cargo test`) and `src/docs/spec/` (file-level). A move that commits the rename but skips the sweep turns the citation tests red on its own branch AND surfaces only when merged. When a citation test is red, run it, read the `[[path:symbol]]` list, and check whether each symbol simply MOVED (repoint by hand; `fix_citations.py` is broken). (See the "Splits must sweep man AND spec citations" section — the mechanics live there.)
- **`std::ptr::eq` on a `const`-promoted `&[...]` is unstable.** The promoted allocation is duplicated across call sites (inlining), so the same logical element resolves to two different addresses. `supported_helper_specs()` returned such a promoted array; a diagnostic showed the slice was pointer-stable across two *direct* calls yet `spec_for_call()` (a separate fn) returned a different address for the same spec. Fix = a single named `static`. If you ever compare catalogued data by pointer identity, it MUST live in a named `static`, never a promoted `&[...]`.

## A zero-byte golden asserts nothing, and `sync-goldens.sh` will not save you

`sync-goldens.sh` only ever **overwrites an existing** golden; it never creates
one. That is the documented shape-preserving behaviour, and it has a sharp edge:
a golden committed as a **zero-byte placeholder** is indistinguishable from a
real one to every regeneration sweep, so it survives forever while asserting
nothing. bug-467 shipped `rt-behavior/tcp/tcp-write-peer-closed-raises-rt` with
all four goldens at 0 bytes, against the sibling `tcp-read-eof-raises-rt`'s
523 / 7004 / 58725 / 0.

**How to apply:** after adding an rt fixture, `wc -c` its goldens and compare
against a sibling in the same directory. Only `.run` may legitimately be empty
(it is the marker — see above). A `build.log`, `.ast` or `.ir` of 0 bytes means
the fixture was never synced, and *nothing* in `cargo test` will tell you: the
acceptance harness is not part of the cargo suite, so a green `cargo test` is
silent about it.

## A behavioural test whose observable cannot MOVE is vacuous — ship the control

A test that asserts "X still works after Y" is only a test if X visibly works
*without* Y. When it does not, the assertion is green or red for reasons that have
nothing to do with what is being tested, and **the failure is indistinguishable from
the bug**.

Measured, plan-116-J. The natural test for "a group keeps the image its items name"
is: install a `canvas::Picture`, drop the caller's binding, present the group, assert
the image draws. Written that way it renders an **all-black frame** — and so does the
identical program with the binding still alive, because `canvas::Picture` draws nothing
on any backend. `helper_geometry/` gives it the `NONE` geometry kind
(`CASE Picture(pic) RETURN __canvas_emptyHeader()`) that every renderer skips, and
`canvas::imageHandle` has no caller in any renderer. So the test fails before the
feature is written, fails after the feature is correct, and says nothing either way.

**How to apply.** Before asserting that an observable *stayed* good, write the control
that shows it can be good at all, and **keep it in the file**:

* pick an observable that is known to move — plan-116-J switched every behavioural
  test from an `Image` to a `Font`, because `Text` renders and `glyphs=` in
  `MFB_CANVAS_STATS` moves;
* ship the positive control **beside** the assertion
  (`the_control_draws_with_the_binding_alive`), so a future change that kills the
  observable fails the control loudly instead of leaving the real test green-by-accident;
* prove the test RED before trusting it green — comment out the fix and confirm the
  assertion fails while the control still passes.

The same rule catches the milder version: a "no leak" assertion against a resource that
allocates nothing, or an `lsof` check on a handle that holds no descriptor, is a gate
that could not have failed. Run it if the plan says to, and **record it as vacuous
rather than counting it as a pass** — a green result that was never at risk is worse
than no result, because it is remembered as evidence.

See also *"Negative-only assertions pass when the peer is unreachable"*: same failure,
approached from the other side.

## Negative-only assertions pass when the peer is unreachable

A case that asserts only "it was rejected" also passes when nothing was reachable: a wedged server, a wrong port, a certificate that was never written. Three of the four cases in `tests/net/rt_tls_connect_allow_self_signed.rs` have this shape. In a suite of mostly-rejection cases, the one case that must SUCCEED is the only liveness check, so read it first. A harness that flips from failing everything to mostly green after an unrelated infrastructure change is more likely broken than fixed.

## A network-timing fixture can be flaky in BOTH directions

A "peer went away" fixture has two independent failure modes, and fixing one
trades against the other. Measured on bug-467, macOS + Linux, small writes
(32 bytes, 200 of them) after the peer's close:

* against a **broken** build it is RED on ~8 runs in 10 — the other 2 surface
  `ECONNRESET` rather than `EPIPE`, which raises without a signal and reads as a
  pass. So it under-detects.
* against a **correct** build it printed `completed=TRUE` under the load of a
  full 1347-fixture acceptance sweep — every small write was absorbed by the
  local send buffer before the RST arrived, so nothing failed and the **golden
  mismatched on a correct build**. It was green on an idle machine and red under
  load, which is the worst possible signal.

**Why:** whether a write fails at all depends on the peer's RST racing the loop,
and whether it fails *by signal* depends on the RST having landed before the
write is issued. Neither is under the fixture's control.

**How to apply — give the two tests different jobs, do not try to make one do
both:**

* the **golden fixture** takes the shape that is DETERMINISTIC. Write chunks
  large enough to fill the send buffer (64 KiB × 200 works) so the write BLOCKS
  waiting for ACKs a departed peer will never send; a blocked write is where the
  failure reliably surfaces. Measured 12/12 idle and 15/15 under eight spinning
  CPU hogs. Cost: a blocked write tends to see `ECONNRESET` rather than take the
  signal, so this shape is RED on only ~4 runs in 10 against a broken build.
* the **Rust test** takes the sensitive shape (small writes) and runs the program
  **N times**, asserting the invariant on every run. Ten runs at ~80% per-run
  detection is a ~1e-7 miss, against ~20% for a single run.
* assert only what is ALWAYS true per run — for bug-467 that is "no signal, exit
  0", not "a raise happened", because a completed loop is a legitimate outcome of
  a correct build. Assert the raise happened **once across the N runs**, so the
  probe cannot silently stop reproducing the condition and pass for the wrong
  reason.

Measure both directions before trusting any such fixture: run it ~10× against a
compiler built from the unfixed base AND ~15× under `for i in $(seq 8); do (while
:; do :; done) & done` load against the fixed one. An idle-machine 10/10 proves
nothing about a full sweep.

## An ephemeral port picked with bind-then-release hands a case the WRONG server

`free_port()` — bind `127.0.0.1:0`, read the port, drop the listener, then tell an
external server (`openssl s_server`, a python peer, …) to bind that number — is the
usual way to give a subprocess a port. It has a window: the port is free between the
drop and the server's bind, and concurrent cases in the same test binary can be handed
the same number.

**The failure is not "address in use".** One server wins the bind; the loser exits
immediately. The loser's readiness probe — `TcpStream::connect(port).is_ok()` — then
succeeds *against the winner's server*, reports ready, and the loser's client talks to
the wrong peer. For a test that asserts on **what the peer presented**, that returns
another case's answer rather than an error.

Measured on `tests/rt_tls_connect_allow_self_signed.rs` (bug-477), whose four cases
serve four different TLS identities: `accepts_a_self_signed_peer` reported `raised` on
one run and `still_rejects_a_name_mismatch` reported a completed handshake on the next
— i.e. each got a verdict belonging to a sibling case. Both under load; 10 subsequent
idle runs (5 parallel, 5 `--test-threads=1`) were green, so **it does not reproduce on
demand** and a green re-run is not evidence of anything.

**The fix is not a bigger sleep.** Make a live child part of the readiness condition:

```rust
match child.try_wait()? {
    Some(_) => { /* exited before accepting: it lost the bind — take a new port */ }
    None => { if TcpStream::connect(("127.0.0.1", port)).is_ok() { return (child, port) } }
}
```

…and hold a process-wide `Mutex` from the `free_port()` call through the successful
bind so two cases cannot be in the window at once. The retry is the correctness part;
the mutex only makes it rare. Note the readiness probe must stay — dropping it
reintroduces the original race against `listen(2)`.

**The general rule:** a readiness probe that only asks "is *something* listening?"
cannot tell your server from someone else's. When the test's assertion depends on
*which* peer answered, the probe has to establish identity — or, as here, establish
that the process you started is the one still holding the port.

## A lock that one test module cannot reach is an invariant that is only *stated*

Two wrong-answer flakes found in one session, in unrelated crates, with the same shape:
**a test read process-global state a concurrent sibling was mutating, and asserted on
the wrong outcome rather than erroring.** Both were green when run alone.

* `tests/rt_tls_connect_allow_self_signed.rs` — an ephemeral port picked with
  bind-then-release, so the loser of a collision probed the *winner's* `s_server` and
  returned that case's TLS verdict (see the section above).
* `repository/src/local.rs` — `pin_server_key` reads the process-wide
  `MFB_REPO_SERVER_FINGERPRINT`. `local::tests` had an `ENV_LOCK` whose doc comment
  said "every test that exercises it must run one at a time", but the lock was private
  to that module and `client::tests` reaches the same code through link's
  trust-on-first-use pin. So `link_fetch_rejects_a_blob_that_is_not_an_ident_keypair`
  asserted on `"pairing blob ident keypair is inconsistent"` and received
  `"… does not match the expected MFB_REPO_SERVER_FINGERPRINT …; refusing to pin"`.

**The generalisable part.** When a guard exists for process-global state, its
*visibility* is part of the invariant, not an implementation detail. A `static
ENV_LOCK` private to the module that happens to have written it first protects that
module and silently exempts every other one — and the comment above it will still claim
otherwise, which is worse than no comment. Ask: *who else reaches this state?* Env
vars, ports, `MFB_HOME`, the current directory and any `static mut`-shaped global are
all process-wide, so "who else" spans the whole test binary, not the module.

**Diagnosing one.** The signature is an assertion failure whose `left` is a coherent
message from a *different* code path — not a garbled value. Run the test alone: if it
passes, stop looking at the test and start looking for who else writes what it reads.
`grep -rn 'set_var' <crate>/src/` finds the env case in seconds.

**Fixing one.** Share the guard rather than adding a second: two locks over one
variable serialise nothing. Make it `pub(crate)` (its module too, if it is a
`#[cfg(test)] mod tests`) and take it in every test that touches the state. Clearing
the variable *on acquire*, as `env_guard` does, is worth copying — it means a test that
panics mid-way cannot leak into the next one.

**Writing tests that survive it.** `cargo test` runs each `#[test]` on its own thread in one process, so another test's data can land in any process-global you read (a trace sink, a counter, a dial). Look up your subject by a name no other test uses; never assert by index or on a whole collection's length (`children.len() == 1`, `buckets[0]`).

**Panic hooks are process-global too.** A `std::panic::take_hook`/`set_hook` save-silence-restore races across test threads and can leave the whole binary silent. The tell is a test listed under `failures:` with no `---- <name> stdout ----` block. Use `crate::testutil::silence_panics`; `only_testutil_installs_a_panic_hook` rejects any other hook in `src/`.

## A `debug_assert!` runs on NO platform in CI (bug-550)

Every job in `.github/workflows/coverage.yml` builds `--release`, on all five
platforms. `debug_assert!`, `debug_assert_eq!` and anything behind
`#[cfg(debug_assertions)]` are compiled OUT of every one of them. So an
invariant expressed that way is not a weak check — it is **no check**, and the
comment beside it saying "fails loudly in debug builds" is describing something
that never happens to anybody.

At the time of the audit that population was 35 `debug_assert*!` sites plus 8
`cfg(debug_assertions)` gates:

    grep -rn "debug_assert!(\|debug_assert_eq!(\|debug_assert_ne!(" src --include='*.rs' | grep -v '///' | wc -l
    grep -rn "cfg(debug_assertions)" src --include='*.rs' | wc -l

**How to decide where a new invariant goes.** Four instruments, in order of
preference — reach for the cheapest one that can actually see the property:

1. **`const _: () = assert!(…)`** when both sides are compile-time constants
   (`ITEM_BLOCK_SIZE % 8 == 0`). Decided when the COMPILER is built; free at run
   time. Strictly better than either assert spelling.
2. **A real `#[test]` walking the data** when the property is over STATIC data —
   the clean-room registry above all. A test pays once at test time instead of on
   every user's compile, and it runs in CI. This is the file's own established
   precedent (plan-116-E **E6**,
   `the_consuming_parameters_name_real_members`; and
   `every_registry_row_has_the_shape_its_builder_requires` beside it).
3. **`assert!`** when the property is dynamic — a function of the program being
   compiled — and the predicate is O(1), or bounded by something small and
   fixed like the register file. Correctness of generated code beats a
   micro-optimisation of the compiler.
4. **`debug_assert!` only when the predicate is genuinely expensive** — O(code
   size) with allocation, or worse. Then write down, at the site, that it is
   debug-only ON PURPOSE and what it would cost otherwise; the next audit will
   ask.

**The trap that makes this worth a section.** `assert!` in release is on the hot
path of every compile the user ever runs. Two predicates in this tree are
disqualified by that and must stay debug-only: `regalloc/mod.rs`'s uncolored-vreg
sweep renders EVERY field of EVERY instruction to a `String` and parses it
(O(instructions × fields), one allocation each), and `riscv64/v128/mod.rs`'s slot
overlap check is O(n²). Measure before promoting anything that touches the
instruction stream — interleave the runs, because a loaded box makes a 1% change
look like 20%.

**And do not promote a `debug_assert!(false)` that has a deliberate release
fallback.** `arch/x86_64/select.rs` maps a residual ABI token to the call bank so
it still encodes, and `rules/mod.rs` degrades to a visible `0-000-0000
UNKNOWN_RULE` diagnostic. In both the release path is a designed, documented
degradation, and replacing it with a panic is a product change, not an audit
call — the right instrument for those is a test over the emit sites.

## Where an oracle lives (and why a fixture without one rots)

A committed expected value is a **pin**, not a proof. The thing that made it
correct is the oracle, and if the oracle evaporates the next person changing the
implementation has a number they cannot re-derive and cannot safely change. That
happened with `crypto::argon2id` (bug-515): the Rust reference, the RustCrypto
cross-check and the OpenSSL cross-check all lived in `/tmp` and did not survive
the session.

Three homes, by what is being validated — put a new oracle in the one that
matches, do not invent a fourth:

| Oracle for | Home | Example |
|---|---|---|
| An MFBASIC **package** under `packages/` | `packages/<pkg>/oracle/` | `packages/yaml/oracle` (Node, eemeli/yaml pinned 1.2 Core), `packages/mustache/oracle`, `packages/jwt/oracle`, `packages/json_schema/oracle`, `packages/timezones/oracle` (Python `zoneinfo`, `tzdata` pinned to the vendored tzdb release) |
| A **builtin** package or codegen kernel | `tools/<area>/` | `tools/oracles/crypto/argon2id`, `tools/math-kernels` |
| A primitive whose independent implementation is small enough to run in CI | the test file itself | `tests/interop/rt_crypto_hpke_interop.rs` — 808 lines carrying its own RFC 9180 / RFC 7748 implementation, so the cross-check runs on every `cargo test` |

The third is the best of the three when it is affordable, because it is the only
one that executes in CI. Prefer it; fall back to `tools/` when the reference needs
a dependency, a pinned third-party version, or minutes of compute.

**Two rules for any of them.**

1. **Fetch published vectors; never recite them.** A hallucinated vector is worse
   than none because it looks like evidence. RFC texts are retrievable
   (`curl -O https://www.rfc-editor.org/rfc/rfc9106.txt`).
2. **Pin the cross-check's version, and commit the lockfile.** A cross-check whose
   dependency floats is not a cross-check — the thing it agreed with is gone.

**And check the oracle can be wrong.** Agreement between an implementation and a
reference written by reading that implementation proves nothing; a wrong oracle is
ratified, not caught. That is why `oracles/crypto/argon2id` carries *three*
opinions (its own reference, RustCrypto, OpenSSL) and why `packages/yaml` keeps
PyYAML alongside the sharper 1.2 oracle — where two references disagree with each
other is where the spec is worth re-reading.

**Some official vectors exist only in machine-readable form.** WebFetch of an RFC page can
truncate before the vector appendix, and the summary will invent a section rather than
say so. RFC 9180 (HPKE) prints only some suites; CFRG's `test-vectors.json`
(`https://raw.githubusercontent.com/cfrg/draft-irtf-cfrg-hpke/master/test-vectors.json`)
has all of them, including X448 with ChaCha20-Poly1305. `curl` it.

## A test that reads a file is a pin only if `git ls-files` lists the file

A gitignored artifact (any `packages/**/*.mfp`) makes a test pass on a machine that happens to have built it and fail on every fresh clone. For each path a test reads, require `git ls-files <path>` to be non-empty, or generate the file inside the test. Run a new suite once from `git worktree add --detach /tmp/x HEAD`.

## A codegen fix usually can't be proven RED by an `rt-behavior` fixture

Revert the fix, rebuild release, and confirm the new test fails before trusting it. Register-clobber, stack-slot and import-set fixes often won't: the allocator keeps the value alive anyway, the slot layout doesn't collide, or another call pulls in the missing import. Pure leak fixes print the same output either way. Guard these with a codegen-inspection test that builds a fixture and asserts on the emitted `.ncode` or import set.

The reverse: when a codegen-inspection `rt_*` test goes red after a layout or ABI change, the codegen is usually right and the test's hardcoded offset or op-adjacency constant is stale (integration tests can't import `pub(crate)` constants). Dump the `.ncode` and check the invariant before hunting a regression.

## `src/**` coverage comes only from the `--bins` unit tests

`mfb` has no `[lib]` target, so nothing under `tests/` links `src/**`; those tests spawn `target/release/mfb`, whose profile is never merged. While iterating, run `scripts/coverage.sh --bins` (minutes, not hours); the in-process seam for a lowering path is `testutil::code_for_src_on` / `testutil::app_code_cached`. `repository/` is the opposite: it is a library, so its integration tests count, and a `--bins` run understates it.

- Rank gaps with `scripts/coverage-report.py gaps` / `delta`, which apply `scripts/coverage-exceptions.txt` as `scripts/coverage-check.sh` does. A census over raw `llvm-cov` JSON points at files the gate already excuses. In the delta line `below N%: A -> B`, `A == B` means the work didn't move the gate.
- `// coverage:off` comments are not enforced; only the exceptions file changes the gate.
- A test module counts in its own file's denominator unless it lives under a `tests/` directory (`IGNORE` in `scripts/coverage-common.sh`). Inside one, `unwrap_or_else(|e| panic!(…))`, `let … else { panic!() }` and match alternatives that never fire are permanently uncovered regions.
- Adding a `#[cfg(test)] mod` to a package `mod.rs` makes its `func_*::register` calls countable; cover them with a test that registers the package and asserts its member list.

## Repository crate: which tests gate a change

- `server.rs`/`store.rs` tests are in the LIB target. `cargo test --bin mfb-repo <filter>` reports `0 passed … filtered out`; run `cargo test --lib <filter>` from `repository/`.
- The acceptance suite for a repository change is `tests/cli/cli_repo_*.rs` (root crate). It compiles `repository/src` as a dependency, so run it from a detached worktree, not the tree you're editing.
- `artifact-gate.sh` can't see `repository/` at all; a green gate says nothing about it.
- Per-package authorization must use `packages.owner_id` (`package_owner`), never the ident's `owner#` prefix, which is frozen at first publish.

## An RSS leak pin calibrated on macOS passes on Linux with the leak present

Peak-RSS growth per iteration is about 4× smaller on Linux, and the arena chunk floor hides it entirely at low counts. Calibrate at 200k iterations or more and confirm on a Linux box. Measure RSS with `--test-threads=1`; parallel tests produce bogus failures.

## Discriminate same-size leak candidates by the alloc/free delta, not the leak size

When two different records of the same size (two 96 B resource records, say) are both plausible culprits, the **fix's** signature is what tells them apart: removing a redundant ALLOCATION shows as *fewer allocs, frees unchanged*; adding a missing FREE shows as *frees up, allocs unchanged*. A "this shape is now flat" control can be consistent with BOTH hypotheses at once — it localizes without discriminating, so never stop at flatness when two candidates remain.

## A soak bound can make the test incapable of failing

`tests/runtime/rt_debug_soak.rs`'s `BLOCK_BOUND` is 4096 B of allowed growth between the N-iteration and 2N-iteration runs. At 32 B or 96 B leaked per iteration, the N a bug report happens to quote often grows LESS than 4096 B — the soak passes green while the leak is live. Before trusting a soak (or picking its N), check `(2N - N) * per_iteration_bytes > BLOCK_BOUND`.

## Pin an allocation formula with `--debug` `alloc_bytes`, not RSS

A `mfb build --debug` program prints a report on STDERR, between `mfb.debug.begin` and `mfb.debug.end 1` (on Linux, run the `-glibc.out`). Its `arena.0.alloc_bytes` is the sum of every request the arena served, freed or not, alongside `alloc_calls` and `peak_live_bytes`. Unlike RSS, these counters are exact and the same on every host: a 16 MiB append program reported identical `alloc_bytes` and `peak_live_bytes` on macos-aarch64 and linux-aarch64-glibc, while its peak RSS differed.

So a test can bound them by a formula with no tuned slack. Replay the growth sequence, sum each generation's block size rounded up to 16 bytes, and add the same program's `alloc_bytes` at n = 0. `tests/runtime/rt_list_append_growth_bounds.rs` does this for every in-place grow arm. A model built this way matched measurements to within that rounding, so a miss is a real finding. The first miss there was exactly 16 bytes per generation: a record-field grow reallocates the record's field-slot prefix along with the list.

A Byte-vs-Integer element contrast shows a reservation that ignores element width, but on its own it can miss one. A bulk append of 8-byte chunks binds on data before count, so it measured Byte < Integer while still over-reserving. Pair the contrast with the formula bound.

## A grep census under-reports

Each of these was found after a census was declared complete, and re-running the same command reproduced the blind spot:

- **Count an effect by its shared vocabulary, not one helper.** Runtime-error sites counted by one helper name under a non-recursive glob (`src/target/shared/code/*.rs`) found ~48 of ~330; every real site references an `ERR_*_SYMBOL`/`ERR_*_CODE` constant or writes `RESULT_ERROR_MESSAGE_REGISTER`.
- **An exclusion filter can match a real directory.** `-not -path '*/packages/*'` also drops `tests/syntax/packages/`. Run once without the filter and diff.
- **Wrapped text hides tokens.** rustfmt puts `spec`, `.abi` and `.params` on separate lines, and Markdown wraps split backticked phrases. Grep the bare field name or the rendered `mfb spec … --all` output — or delete the field and let `cargo check` list every reader.
- **A name also appears outside call syntax**: MFBASIC inside Rust string literals, and bare-name lists like `&["rgb", "rgba"]`. Grep the quoted name in `*.rs` too.

## A fault that only reproduces on a CI runner

Stop trying to reproduce it locally. Push a throwaway workflow on a branch that runs the program under `gdb -batch -ex run -ex bt -ex 'thread apply all bt' -ex 'info registers'`, keep large output after the backtrace, land only the fix, and delete the branch.
