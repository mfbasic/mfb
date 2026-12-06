> **Cause (coordinator, phase 53).** Two spec paragraphs (`language/13_modules-and-packages.md`, `16_threads.md`) cite `module_init.rs:ThreadStarters`, deleted by an earlier change. Rule: `.ai/spec-content.md` (a citation names a live symbol). Fix: find what now enforces `TYPE_MODULE_INIT_STARTS_THREAD` and re-point the citations, re-verifying the claim; run `scripts/spec-census.sh --citations language stdlib`.

# bug-2220: two `mfb spec language` citations name `module_init.rs:ThreadStarters`, which no longer exists

Last updated: 2026-11-16
Effort: small (<1h)
Severity: LOW
Class: Documentation (stale-by-deletion spec citation)

Status: Open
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
