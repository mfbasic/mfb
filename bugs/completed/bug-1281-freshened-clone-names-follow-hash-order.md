# bug-1281: a duplicated loop's fresh local names follow `HashSet` order, so two `-O3` builds of the same program can differ (`examples/money-demo`: `pushLog`'s `piece$dup1`/`piece$dup2` swap)

Last updated: 2026-11-07
Effort: small (<1h)
Severity: LOW
Class: Other (nondeterministic build output)

Status: Fixed (bug-staging-33; the bs32-agent-b1 candidate f4e679663, reviewed and re-applied on a clean base)
Regression Test: `src/codegen/builtins/tests/opt_loop_facts.rs::a_freshened_clone_is_the_same_every_time`


## Cause (coordinator, bug-staging-33)

- Rule: compilation is deterministic: the same source and flags give byte-identical output.
- Where: `src/optimizer/opt1/plans/loops.rs` `freshened_clone` hands out `$dupN` salts in HashSet order.
- Fix: a candidate exists (bs32-agent-b1, commit f4e679663: salts in name order, with a test); review it and land it from a clean base.

## Failing Reproduction

```
cp -R examples/money-demo /tmp/a; cp -R examples/money-demo /tmp/b
(cd /tmp/a && mfb build -q -O3 -target macos-aarch64 -ncode .)
(cd /tmp/b && mfb build -q -O3 -target macos-aarch64 -ncode .)
cmp /tmp/a/money-demo.ncode /tmp/b/money-demo.ncode   # differ (staging b6cb9da53 compiler)
```

The only difference is in `pushLog`'s `stackSlots`: slots 14, 27 and 108 are named
`piece$dup2`/`cut$dup1`/`prefix$dup3` in one build and `piece$dup1`/`cut$dup3`/`prefix$dup2` in
the other; the instructions are the same. The new unit test failed before the fix (`cargo test
--release --bin mfb -- a_freshened_clone_is_the_same_every_time`).

## Root Cause

`opt1::plans::loops::freshened_clone` (the loop rows that duplicate statements: peeling,
unswitching, fission) gave each declared name the next salt in the iteration order of
`declared_names`' `HashSet`, which is randomly seeded per set. Which name got which `$dupN`
therefore changed from build to build. (`.ai/codegen-invariants.md`: codegen that iterates a
`HashMap` to decide emission order is nondeterministic.)

## Fix

Salts are handed out in name order. Expected golden effect: a fixture whose `-O2`/`-O3` output
names a `$dupN` local may show a different (now fixed) `N`; nothing else changes.

## Verification (bug-staging-33)

- Unit test: `cargo test --release --bin mfb -- a_freshened_clone_is_the_same_every_time`
  failed with the test applied and the fix not (panicked at `opt_loop_facts.rs:262`), and passes with it.
- RED at main 53bf0347a (`/tmp/main-dbg-target/release/mfb`): six copies of `examples/money-demo`
  built with `mfb build -q -O3 -target macos-aarch64 -ncode .` gave 5 distinct `.ncode` SHA-256s.
- GREEN: eight copies at `-O2` gave one hash (`a61036f35c87ef8d…`), eight at `-O3` gave one
  hash (`5e8a69d8aaefd975…`); the `-O3` hash is one main also produced (2 of its 6 builds),
  so the fix picks one of the existing namings and changes nothing else.
- Review: `freshened_clone` is the only `$dupN` minting site; `peel`, `unswitch` and
  `fission` all reach it (`git grep -n 'freshened_clone' src/optimizer`).

Expected golden moves: none committed. `git grep -F -l '$dup'` finds no golden, so no
committed `-O2`/`-O3` artifact names a `$dup` local today; a future fixture that does gets the
name-ordered `N`.
