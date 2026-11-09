# bug-1122: `fs::isWithin`'s `child` parameter is aliased `parent`, the opposite of what it names

Last updated: 2026-10-26
Effort: small (≤1h)
Severity: LOW
Class: API (registry descriptor)

Status: Open
Regression Test: —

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
