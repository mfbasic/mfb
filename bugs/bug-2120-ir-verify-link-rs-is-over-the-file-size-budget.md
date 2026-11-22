# bug-2120: `src/ir/verify/link.rs` is 1015 code lines, over the 1000-line budget (`cargo test --test file_size_budget` banner)

> **Cause (coordinator, phase 47).** bug-1590 and bug-1592 added call sites to one verifier file without moving a cohesive group out, so `src/ir/verify/link.rs` is over the 1000-code-line budget. Fix: split it as pure motion per `.ai/build-tooling.md` (plan-176 mechanics), sweep `[[path:symbol]]` citations, compiler output byte-identical. bug-2431 reports the same file: close it with this one.

Last updated: 2026-11-15
Effort: small (<1h)
Severity: LOW
Class: Maintenance (file-size rule, AGENTS.md "File size")

Status: Open
Regression Test: `cargo test --release --test file_size_budget -- --nocapture` no longer lists the file (the test itself passes while a banner prints; the rule is the budget)
Found by: coordinator, phase 29 gate (2026-11-15)

Phase 27 landed bug-1590 and bug-1592, which grew `src/ir/verify/link.rs` past the budget: the banner
prints `NEW code 1015 > 1000 src/ir/verify/link.rs` ("2 over"; the other file, `builder_resource_cleanup.rs`,
was split in phase 29). The test passes because the banner is advisory until the ceiling file is tightened, but the
AGENTS.md rule is a hard limit: over 1000 code lines means split into modules.

**The single correct behavior a fix produces:** `link.rs` is split as pure motion (`.ai/build-tooling.md`,
"Splitting an over-budget file (plan-176)") into modules each at most 1000 code lines; the compiler output is
byte-identical (artifact gate 0 diffs), `[[path:symbol]]` citations in man and spec docs are swept, and the
file-size banner no longer lists it.

## Failing Reproduction

`cargo test --release --test file_size_budget -- --nocapture` at main d6857118a8 and later prints the banner line
above.

## Root Cause

bug-1590 added the ctype-pairing call sites and bug-1592 the float-expression check to the one verifier file
without moving a cohesive group out (bug-1590 already put the pairing table in `link_pairing.rs`).

## Goal

- The banner no longer lists `src/ir/verify/link.rs`; no new file is over budget.
