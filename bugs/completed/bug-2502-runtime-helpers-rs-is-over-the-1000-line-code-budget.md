> **Cause (coordinator, phase 54).** `runtime/thread/runtime_helpers.rs` crossed 1000 code lines (1006) with no ceiling row. Fix: split into modules per `.ai/build-tooling.md` (an over-budget file); emitted code must not move (artifact gate 0 diffs), no behaviour change.

# bug-2502: `src/codegen/runtime/thread/runtime_helpers.rs` is over the 1000-line code budget

Last updated: 2026-12-05
Severity: LOW
Class: Maintenance (file-size budget, plan-176)

Status: Fixed (phase 54, bug-staging-73 agent A)

Found by: bug-staging-69 agent A's final landing tier.

`cargo test --test file_size_budget` (`scripts/test-fast.sh --test file_size_budget`) prints
`NEW code 1006 > 1000 src/codegen/runtime/thread/runtime_helpers.rs`. The file has no row in
`tests/guards/file_size_ceilings.txt`, and it is the same at 55bb9da79a, the base of phase 50
(`python3 tools/loc-census/census.py --file` on that revision's copy: 1006 code lines). The guard
never fails the run, so it landed unnoticed.

Expected: split the file into modules (`.ai/build-tooling.md` § "Splitting an over-budget file");
the emitted code must not move.

## Resolution

`runtime/thread/runtime_helpers.rs` (1006 code lines) became `runtime_helpers/mod.rs` (181: the state and queue
constants, `thread_symbol`, `emit_thread_external_call`, `emit_thread_queue_init`,
`lower_thread_stdin_subscription_helper`, `emit_relative_sleep`) plus three parts: `windows_call.rs` (177:
`emit_windows_thread_call`, now `pub(super)`), `start.rs` (471: `lower_thread_start_helper`) and `trampoline.rs`
(186: `lower_thread_trampoline`). Pure motion — the one change to an item is that visibility. `mod.rs` re-exports
the two lowering functions, so no caller moved. 18 spec citations (`[[...runtime_helpers.rs:Symbol]]`) were swept to
the part that now holds each symbol, and four prose mentions (`.ai/arch-abi.md` x2, two comments, one test header).

Measured: `python3 -I tools/loc-census/census.py --file` on each part (181 / 177 / 471 / 186 code lines, 1015 total:
the nine extra are the `mod`/`use` lines); `cargo test --test file_size_budget` clean (no ceiling row existed);
`scripts/artifact-gate.sh target/release/mfb thread|process|os` each `0 diff(s)`; `tls` shows the same five
`tls_codegen_cover_rt` diffs bug-2583 expects, and the five `-ncode` outputs of that fixture hash identically between
the compiler before the split and after it (`shasum -a 256` of `mfb build -q -ncode --target <t>`, five targets).
