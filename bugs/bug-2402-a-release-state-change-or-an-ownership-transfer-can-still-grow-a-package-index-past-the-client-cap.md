# bug-2402: only `/publish` is held to the client's 1 MiB cap on `/index`; a release-state change or an ownership transfer can still grow an at-limit index past it

Last updated: 2026-11-22
Effort: small (<1h) for state changes; the transfer case needs the owner's decision (refuse the transfer, or bound the history)
Severity: LOW
Class: Correctness (availability; the same dead end as bug-1815, reached by a rarer path)

Status: Open
Regression Test: (proposed) `repository/src/server/tests/index_limit.rs` — publish releases until the index is within a few bytes of `MAX_JSON_RESPONSE_BYTES`, then `POST /release-state` a release from `available` to `legal-tombstoned` (7 more bytes per release): the index served is over the cap

Found by: bug-1815 fix (bug-staging-64)

bug-1815 refuses the `/publish` that would make `GET /index/<ident>` larger than the client reads
(`repository/src/server/index.rs:ensure_index_stays_readable`). The index also grows on two paths that are not publishes:

- `POST /release-state` rewrites a release's `state`; the longest value (`legal-tombstoned`) is 7 bytes longer than `available`, per release, in the
  index (`grep -n "state" repository/src/server/index.rs`);
- an accepted ownership transfer adds a `transfers[]` entry (two signatures, two keys and a binding each) that no check bounds
  (`Store::transfer_history`, `repository/src/server/index.rs:assemble_index`).

A package whose index sits near the cap after its last publish can cross it on either path and become uninstallable with no way back. Not fixed here: refusing a
state change or a transfer is a new failure mode for owners and operators and needs a decision (alternatively publish could reserve headroom for the worst case,
which changes how many releases a package may hold).
