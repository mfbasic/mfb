# bug-1271: the in-process build-replay corpus has not grown since it was written: 38 fixtures with a build golden are not replayed, beyond the two it names

Last updated: 2026-11-02
Effort: small (<1h) plus whatever stale goldens the added fixtures expose
Severity: LOW
Class: Other (test coverage gap)

Status: Fixed (bug-staging-32, agent B2)
Regression Test: `codegen::engine::tests::builtins_codegen::build_replay::the_replay_corpus_is_every_build_golden_but_the_named_exclusions`

Found by bug-staging-31 agent A3 while reading a `test-fast` failure:
`tests/syntax/collections/builtin-callback-no-callable-type-invalid`, whose rule
codes bug-915 changes, is not replayed by
`codegen::engine::tests::builtins_codegen::build_replay`, so that change never
reached the replay at all.


## Cause (coordinator, bug-staging-32)

- Rule: the in-process build replay covers every fixture with a build golden except the exclusions the module names; coverage must not depend on someone remembering to append a line.
- Where: `src/codegen/builtins/tests/build_replay_corpus.txt` is a static list, now 38 fixtures short.
- Fix: derive the corpus from the fixture tree at test time (minus the named exclusions) or, if the replay must stay listed, add a guard test that fails when a fixture with a build golden is neither listed nor excluded, and list the 38. Prefer deriving; any newly replayed fixture that fails is a real finding to report, not to exclude.

## Failing Reproduction

```
cd tests
find rt-behavior rt-error syntax -name build.log -path "*/golden/*" | sed 's#/golden/build.log##' | sort > /tmp/all.txt
grep -v "^#" ../src/codegen/builtins/tests/build_replay_corpus.txt | sed '/^\s*$/d' | sort > /tmp/corpus.txt
comm -23 /tmp/all.txt /tmp/corpus.txt | wc -l
```

- Observed (staging `c79b359ce`): 40 (1717 fixtures, 1677 corpus lines), of which 38 are not the two named exclusions.
- Expected: 2, the two exclusions the module doc names
  (`syntax/general/diagnostic_render_cap`, `syntax/security/pkg-01-tampered-signature`).

The 40 at `c79b359ce` (the two named exclusions included):

```
rt-behavior/arithmetic/integer-div-by-constant
rt-behavior/bits/bitfield-extract-forms
rt-behavior/bits/logical-immediates
rt-behavior/collections/enum-literal-generic-rt
rt-behavior/collections/generic-literal-coercion-rt
rt-behavior/collections/indexed-access-forms
rt-behavior/collections/map-literal-runtime-duplicate-key-rt
rt-behavior/control-flow/branch-zero-and-bit-tests
rt-behavior/control-flow/if-select-shapes
rt-behavior/control-flow/match-jump-table
rt-behavior/functions/callgraph-dce-rt
rt-behavior/functions/frame-pair-saves
rt-behavior/functions/identical-bodies
rt-behavior/math/min-max-abs-clamp-select
rt-behavior/math/multiply-add-forms
rt-behavior/money/money_convert
rt-behavior/money/money_rate_integer
rt-behavior/money/money_rate_string
rt-behavior/money/money_rate_tostring
rt-behavior/money/money_scale
rt-behavior/operators/integer-compare-values
rt-behavior/types/union-variant-template-call-rt
rt-behavior/vector/v128-loop-slot-pressure
rt-error/arithmetic/integer-div-by-literal-zero
rt-error/arithmetic/integer-min-div-literal-minus-one
rt-error/general/toFloat_declined_overflow
rt-error/math/abs-int64-min-select
rt-error/money/money_rate_string_bad
syntax/collections/builtin-callback-no-callable-type-invalid
syntax/collections/generic-literal-coercion-invalid
syntax/functions/call-module-level-non-function-invalid
syntax/general/diagnostic_render_cap
syntax/money/money_rate_invalid
syntax/project/project-config-dependency-moved-option-error/packages/old_config_pkg
syntax/scope/local-shadows-enum-invalid
syntax/security/pkg-01-tampered-signature
syntax/types/types-private-type-unmarked-field-invalid
syntax/types/types-with-private-field-invalid
syntax/types/types-with-unknown-field-invalid
syntax/types/union-variant-template-call-invalid
```

## Root Cause

`src/codegen/builtins/tests/build_replay.rs` reads an explicit list
(`build_replay_corpus.txt`) and asserts only its LENGTH (`REPLAY_CORPUS_LEN`),
"for the reason the other corpora give: a sweep that skipped whatever stopped
matching would hollow out silently". Nothing compares the list with the fixtures
on disk, and the list has not changed since `9984e88bd` (2026-10-21,
`git log -- src/codegen/builtins/tests/build_replay_corpus.txt`), so every fixture
added since then is silently outside the replay.

## Goal

- The corpus equals every fixture with a golden minus the two named exclusions,
  and a test asserts that (on-disk set vs list), so a new fixture cannot be left
  out again.


## Fix (bug-staging-32, agent B2)

The corpus is derived, the preferred form: `build_replay.rs` walks `tests/rt-behavior`, `tests/rt-error`
and `tests/syntax` when the test runs and replays every directory holding a `golden/build.log` (nested
package fixtures included; `golden/`, `build/` and symlinks are not walked), sorted, minus the two
fixtures named in `EXCLUDED` with the module doc's reasons. `build_replay_corpus.txt` and
`REPLAY_CORPUS_LEN` are deleted (`grep -rn build_replay_corpus` finds no other live caller). The size
test is replaced by `the_replay_corpus_is_every_build_golden_but_the_named_exclusions`: every exclusion
still names a fixture with a build golden, the corpus is exactly the tree minus them, and four fixtures
the written list had missed (one a nested package fixture) are in it.

**RED.** At staging `b6cb9da53` plus this round's earlier commits, the bug's own `comm` measurement
gives 44 fixtures with a build golden outside the written list (40 at `c79b359ce`; since then
`types-constructor-unknown-field-invalid` (bug-1250) and others were added), the two exclusions among
them:

```
rt-behavior/arithmetic/integer-div-by-constant
rt-behavior/bits/bitfield-extract-forms
rt-behavior/bits/logical-immediates
rt-behavior/collections/enum-literal-generic-rt
rt-behavior/collections/generic-literal-coercion-rt
rt-behavior/collections/indexed-access-forms
rt-behavior/collections/map-literal-runtime-duplicate-key-rt
rt-behavior/control-flow/branch-zero-and-bit-tests
rt-behavior/control-flow/if-select-shapes
rt-behavior/control-flow/match-jump-table
rt-behavior/functions/callgraph-dce-rt
rt-behavior/functions/frame-pair-saves
rt-behavior/functions/identical-bodies
rt-behavior/functions/many-exits
rt-behavior/functions/x86-pool-pressure
rt-behavior/math/min-max-abs-clamp-select
rt-behavior/math/multiply-add-forms
rt-behavior/money/money_convert
rt-behavior/money/money_rate_integer
rt-behavior/money/money_rate_string
rt-behavior/money/money_rate_tostring
rt-behavior/money/money_scale
rt-behavior/operators/integer-compare-values
rt-behavior/types/union-variant-template-call-rt
rt-behavior/vector/v128-loop-slot-pressure
rt-error/arithmetic/integer-div-by-literal-zero
rt-error/arithmetic/integer-min-div-literal-minus-one
rt-error/functions/many-exits-uncaught
rt-error/general/toFloat_declined_overflow
rt-error/math/abs-int64-min-select
rt-error/money/money_rate_string_bad
syntax/collections/builtin-callback-no-callable-type-invalid
syntax/collections/generic-literal-coercion-invalid
syntax/functions/call-module-level-non-function-invalid
syntax/general/diagnostic_render_cap
syntax/money/money_rate_invalid
syntax/project/project-config-dependency-moved-option-error/packages/old_config_pkg
syntax/scope/local-shadows-enum-invalid
syntax/security/pkg-01-tampered-signature
syntax/types/types-constructor-unknown-field-invalid
syntax/types/types-private-type-unmarked-field-invalid
syntax/types/types-with-private-field-invalid
syntax/types/types-with-unknown-field-invalid
syntax/types/union-variant-template-call-invalid
```

**GREEN / findings.** test-fast with the derived corpus: the guard test passes, and the bin unit tests'
only failures are build_replay shards 05/11/15/18/19, on exactly this round's recorded golden moves —
`canvas_paint_transform_removed_invalid` (bug-1250), `builtin-callback-no-callable-type-invalid`
(bug-1270, newly replayed by this fix, as the bug predicted) and the four tcp fixtures' `.ast`/`.ir`
(bug-1240). Every other newly replayed fixture reproduces its golden, so there is no new finding to file.
