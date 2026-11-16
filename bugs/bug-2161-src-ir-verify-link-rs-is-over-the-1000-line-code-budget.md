# bug-2161: `src/ir/verify/link.rs` is over the 1000-line code budget (1015), unrecorded

Last updated: 2026-11-15
Effort: small (<1h)
Severity: LOW
Class: Tooling (repo rule)

Status: Open
Regression Test: `cargo test --release --test file_size_budget` banner reads `0 over`
Found by: bs51 agent A at end of round (2026-11-15)

`cargo test --release --test file_size_budget` (bs51-agent-a tree, base 9d6e8f359a plus
this phase's commits, none of which touch the file) prints
`NEW code 1015 > 1000 src/ir/verify/link.rs` and `1 over`; the test still passes (the banner
is advisory). The file has no line in `tests/guards/file_size_ceilings.txt`. Its last two
commits are 25be459d17 (bug-1590) and 4870424cb8 (bug-1592), 2026-11-14, so one of them pushed
it over. AGENTS.md: a code file over 1000 non-comment LOC splits into modules.

## Fix

Split `src/ir/verify/link.rs` into a module directory (e.g. the LINK argument/ABI-ctype checks
bug-1590/1592 added into their own file), no behaviour change; the banner then reads `0 over`.
