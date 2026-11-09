# bug-1122: `fs::isWithin`'s `child` parameter is aliased `parent`, the opposite of what it names

Last updated: 2026-11-09
Effort: small (≤1h)
Severity: LOW
Class: API (registry descriptor)

Status: Fixed (bug-staging-40, agent b)
Regression Test: `cargo test --release --test cli_fs_is_within_parameter_names -- is_within_rejects_the_removed_aliases`

## Cause (coordinator, bug-staging-40)

The rule: a parameter alias names the same quantity as its parameter. `func_is_within.rs:register` gives `base` the
alias `path` and `child` the alias `parent`. Both read backwards, so `isWithin(parent := root, path := file)`
compiles with the roles silently swapped. Decision (coordinator, obvious answer): remove BOTH aliases. Moving
`parent` onto `base` would silently flip the meaning of any existing named call, while removal makes such a call a
loud compile error. Nothing in the repo uses either alias (`git grep -n -E 'isWithin\([^)]*(parent|path) *:='` ->
only bug docs). Delete: the two aliases and the "also accepted as ..." clauses in both parameter descs. The
regression test is a compile test showing that `parent :=` is rejected.

`src/codegen/builtins/fs/func_is_within.rs:register` gives the tested path
`child` the alias `parent`, and the container `base` the alias `path`. So
`fs::isWithin(path := root, parent := candidate)` is the correct spelling and
reads backwards: `parent :=` names the path being tested, not its container.
Probe: `fs::isWithin(path := t & "/a", parent := t & "/a/b")` → `TRUE`.

**The correct behavior a fix produces:** the `parent` alias is removed (or
moved to `base`, with a deprecation path decided by the owner); the page then
drops its "also accepted as `parent`" warning.

References:

- Found by plan-125-D Phase 5, finding `fs-isWithin` 1. Alias introduced by
  `73374e779` (`git log -S'aliases: &["parent"]'`).

## Fix (bug-staging-40)

Per the coordinator's decision above, both aliases are removed: `func_is_within.rs:register` now gives `base`
and `child` `aliases: &[]`, and both parameter descs lose their "also accepted as …" clause. A call that names
`path` or `parent` is the compile error `TYPE_UNKNOWN_ARGUMENT_NAME` (2-203-0059, "Call to `fs.isWithin` does not
have a parameter named `parent`."). Nothing in the tree used either alias
(`git grep -n -E 'isWithin\([^)]*(parent|path) *:='` → bug and plan docs only; the archived
`planning/old_man/builtins/fs/isWithin.md` is left as history).

Spec: no topic names these aliases (`grep -rn -i isWithin src/docs | grep -iE 'alias|parent'` → nothing). Man:
the rendered `mfb man fs isWithin` parameter table now reads "The containing path." / "The path tested for
containment." with no alias text.

Measured:
- RED: `MFB_TEST_EXE=<HEAD mfb> cargo test --release --test cli_fs_is_within_parameter_names` failed:
  `fs::isWithin(parent := ".", child := ".")` was not rejected as an unknown argument name (and the HEAD
  compiler built `fs::isWithin(path := ".", parent := ".")` and printed `TRUE`).
- GREEN: the same test with this tree's compiler, 1 passed: all three alias spellings rejected with
  `TYPE_UNKNOWN_ARGUMENT_NAME`, and `fs::isWithin(child := ".", base := ".")` still builds.
- `bash scripts/test-fast.sh --test cli_fs_is_within_parameter_names`: all steps ok (`test-fast: ok`).

Expected golden movement: none. The aliases reach only call binding; no fixture names them
(`git grep -l -e 'also accepted as \`path\`' -e 'also accepted as \`parent\`' -- tests src` → nothing).
