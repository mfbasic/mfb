> **Cause (coordinator, phase 53).** Two spec paragraphs (`language/13_modules-and-packages.md`, `16_threads.md`) cite `module_init.rs:ThreadStarters`, deleted by an earlier change. Rule: `.ai/spec-content.md` (a citation names a live symbol). Fix: find what now enforces `TYPE_MODULE_INIT_STARTS_THREAD` and re-point the citations, re-verifying the claim; run `scripts/spec-census.sh --citations language stdlib`.

# bug-2220: two `mfb spec language` citations name `module_init.rs:ThreadStarters`, which no longer exists

Last updated: 2026-11-16
Effort: small (<1h)
Severity: LOW
Class: Documentation (stale-by-deletion spec citation)

Status: Fixed
Found by: bug-staging-54 agent A, `./scripts/spec-census.sh --citations language stdlib` while landing bug-1622

`src/docs/spec/language/13_modules-and-packages.md` (the `TYPE_MODULE_INIT_STARTS_THREAD`
paragraph) and `src/docs/spec/language/16_threads.md` ("A top-level initializer cannot start
a thread") cite `[[src/ir/verify/module_init.rs:ThreadStarters]]`. The census reports both as
`MISS-SYMBOL … ELSEWHERE=no STALE-BY-DELETION (claim suspect)`: no `ThreadStarters` exists
anywhere under `src/` (`grep -rn ThreadStarters src | grep -v '\.md:'` finds nothing).

History (`git log -S ThreadStarters -- src`): bug-1155 (cd8173a12e) added
`module_init::ThreadStarters` (a call-graph fixpoint) and both citations; bug-1560
(f658eeecfa) reworked `src/ir/verify/module_init.rs`, which now holds `creates_thread`,
`Reach` and `pub(super) struct InitializerReach` instead.

**Correct behavior:** the two citations resolve. Per `.ai/spec-content.md` §4.1 a
stale-by-deletion citation makes the CLAIM suspect: re-verify that an initializer reaching
`thread::start` directly, through a project function, or through a function handed to a call
is still `TYPE_MODULE_INIT_STARTS_THREAD`, then re-point the citations at the symbol that
implements it now (likely `InitializerReach`), or correct the sentence.

## Reproduction

```
./scripts/spec-census.sh --citations language
# MISS-SYMBOL  src/docs/spec/language/13_modules-and-packages.md:87 [[src/ir/verify/module_init.rs:ThreadStarters]]  ELSEWHERE=no  STALE-BY-DELETION (claim suspect)
# MISS-SYMBOL  src/docs/spec/language/16_threads.md:34 [[src/ir/verify/module_init.rs:ThreadStarters]]  ELSEWHERE=no  STALE-BY-DELETION (claim suspect)
```

Not fixed here (found outside the bug being worked; filed per the round's rules).

## Resolution (bug-staging-72, agent B)

Documentation task: no code touched. What enforces `TYPE_MODULE_INIT_STARTS_THREAD` today:
`src/ir/verify/module_init.rs` `InitializerReach::solve` (the call-graph fixpoint that replaced
`ThreadStarters`) and `InitializerReach::initializer_starts`, called from the module-binding loop in
`src/ir/verify/mod.rs`, which emits the rule (`src/rules/table/type_check.rs`).

Claim re-verified, each shape measured:

- directly, and through a project function it calls: `scripts/test-accept.sh` fixture
  `syntax/threads/thread-start-module-level-invalid` (golden build.log names `g` and `answer ... (through
  `startAndWait`)`), green;
- through a function value a function binds to a local (or lists) and calls:
  `syntax/threads/thread-start-module-level-via-lambda-invalid`, green;
- handed to a call, stored-only (not a start), call through a parameter (not a same-named function), and
  the package-callee spelling: the nine `ir::verify::tests::module_init_thread_start::*` unit tests, green;
- through an imported package's function: probed with a scratch executable + `file:` package
  (`LET A = starter::startIt(2)`): `mfb build` fails with `error: src/main.mfb:4:
  TYPE_MODULE_INIT_STARTS_THREAD: Module-level binding `A` ... (through `starter::startIt`)`. The one claim that
  was stale: `threading/02_isolation.md` said that diagnostic "carries no source line"; it carries `file:line`
  and no source excerpt, so the sentence now says that.

The three citations (`language/13_modules-and-packages.md`, `language/16_threads.md`,
`threading/02_isolation.md` — the bug named two, the third was found by running the census over every package) now
cite `InitializerReach` and `initializer_starts`. `scripts/spec-census.sh --citations language stdlib` has no
`ThreadStarters` miss left; it still reports two unrelated misses (`22_test-framework.md` `MAX_STMT_DEPTH`
stale-by-move, `06_functions.md` `types_from_builtin_non_value` stale-by-deletion): bug-2584. bug-2241 and bug-2280
were the same defect and are closed with this fix.
