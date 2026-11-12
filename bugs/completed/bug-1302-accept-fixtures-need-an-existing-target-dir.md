# bug-1302: 67 runtime fixtures write under the tree-relative `target/` and fail `test-accept` in a tree that has no `target/` directory

## Cause (coordinator, bug-staging-43)

**Rule:** the harness owns the directory a fixture runs in, so it creates every scratch directory fixtures address;
fixtures use `./target` as that scratch directory.
**Where:** `scripts/test-accept.sh` after `cd "$ROOT"`; precedent `scripts/linux-runtime-proof.sh`, which already does
`mkdir -p .../target` with the reason written down.
**Fix changes:** `mkdir -p "$ROOT/target"` in test-accept (and any harness that runs fixtures without forwarding to it,
if one exists); one line in `.ai/testing-gates.md`: a fixture writes only under `target/` or `fs::tempDirectory()`.
**Deletes:** nothing. The fixtures are not rewritten (139 goldens carry `target/` paths).

Last updated: 2026-11-07
Effort: small (<1h)
Severity: LOW
Class: Test (environment precondition)

Status: Fixed (bug-staging-43, agent B)
Regression Test: `scripts/test-accept.sh` run in a fresh `git worktree` with `CARGO_TARGET_DIR` elsewhere (by hand; below)

Found by the coordinator in the bug-staging-34 gate. 67 fixtures under `tests/rt-behavior` and
`tests/rt-error` write data files to a path such as `"target/csv_read_valid.csv"` (`grep -rln '"target/'
tests/rt-behavior tests/rt-error | grep main.mfb | wc -l` gives 67). They never create `target/`.
In a fresh worktree built with `CARGO_TARGET_DIR` pointing elsewhere, `target/` does not exist, so
those programs fail at run time with `7-703-0001 Filesystem path does not exist.` and their
`build.log` goldens mismatch. Whether a fixture passes depends on an earlier cargo build having
created `./target`.

**Correct behavior:** a fixture's result does not depend on the state of the checkout. Each
fixture that writes files creates the directory it writes into (or `test-accept` gives every run a
scratch directory it owns), and a fresh worktree passes.

## Failing Reproduction

```
git worktree add --detach /tmp/fresh main && cd /tmp/fresh
bash scripts/test-accept.sh <mfb> /tmp/fresh-out csv-behavior func_csv_parse_file_valid \
  bug159_listdir_notdir_error file-buffered-drain-integrity-rt
```

- Observed (staging-34 gate, 2026-11-07): 4 of the 1790 acceptance tests mismatched. For example,
  `csv-behavior` exited 255 with `7-703-0001` at `src/main.mfb:14:3`. Once `target/` existed, the
  same four passed with both main's and staging's compilers.
- Expected: pass with no `target/` present.

## Root Cause

The fixtures assume `./target` exists. Their writes are relative to the repository root, which is
`test-accept`'s working directory.

## Fix (bug-staging-43, agent B)

**Rule restored:** the harness owns the directory a fixture runs in, so it creates the scratch
directory fixtures address. `scripts/test-accept.sh` runs `mkdir -p "$ROOT/target"` right after
`cd "$ROOT"` (comment cites `linux-runtime-proof.sh`, the precedent). `.ai/testing-gates.md` gains one
line: a fixture writes files only under `target/` or `fs::tempDirectory()`. No fixture is rewritten.

Other harnesses that run fixtures: `test-fast.sh --accept`, `sync-goldens.sh` and
`linux-runtime-proof.sh` all go through `test-accept.sh` or already create `target/` (the latter), so
no second site.

RED -> GREEN (`git worktree add --detach /tmp/bs43b-fresh HEAD`, no `target/` in it; compiler this
tree's `target/release/mfb`; worktree removed afterwards):
- unfixed script: `bash scripts/test-accept.sh <mfb> $(mktemp -d) csv-behavior` ->
  `Error: 7-703-0001 ... Location: src/main.mfb:14:3`, `acceptance tests failed: 1 mismatch(es)`.
- fixed script copied in: `... csv-behavior func_csv_parse_file_valid bug159_listdir_notdir_error
  file-buffered-drain-integrity-rt` -> `acceptance tests passed (4 test(s) ran)`, and `target/` exists.

Expected golden moves: none (the change creates a directory; no fixture's output changes where
`target/` already existed).

Tests run: `bash scripts/test-fast.sh --test script_selftests --accept csv-behavior` -> `test-fast: ok`
(`script_selftests` covers the `test-accept.sh` machinery).
