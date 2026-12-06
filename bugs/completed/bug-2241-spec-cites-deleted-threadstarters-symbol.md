# bug-2241: two spec topics cite `src/ir/verify/module_init.rs:ThreadStarters`, a symbol that no longer exists

Last updated: 2026-11-16
Effort: small (<1h)
Severity: LOW
Class: Documentation (stale citation)

Status: Fixed
Regression Test: `./scripts/spec-census.sh --citations language` reports `MISS-SYMBOL 0`
Found by: bs55-agent-a during the end-of-round spec checks for bugs 2030/1971/1850/1846/1847 (2026-11-16)

`./scripts/spec-census.sh --citations language architecture` (bs55-agent-a, on top of
ea4f7eafeb) reports:

```
MISS-SYMBOL  src/docs/spec/language/13_modules-and-packages.md:96 [[src/ir/verify/module_init.rs:ThreadStarters]]  ELSEWHERE=no   STALE-BY-DELETION (claim suspect)
MISS-SYMBOL  src/docs/spec/language/16_threads.md:34        [[src/ir/verify/module_init.rs:ThreadStarters]]  ELSEWHERE=no   STALE-BY-DELETION (claim suspect)
```

Both lines back the claim that a top-level initializer that can reach `thread::start`
is `TYPE_MODULE_INIT_STARTS_THREAD`. The citation is pre-existing (present at
ea4f7eafeb: `git show ea4f7eafeb:src/docs/spec/language/16_threads.md | grep -c
ThreadStarters` prints 1; `git grep ThreadStarters -- src` outside `src/docs/spec`
prints nothing). `git log -S ThreadStarters -- src/ir` names bug-1155 (which added it)
and bug-1560 (which reworked `module_init.rs`); the file now has `struct Reach` and
`pub(super) struct InitializerReach`, and the rule is reported from
`src/ir/verify/mod.rs` (`"TYPE_MODULE_INIT_STARTS_THREAD"`).

## Fix Design

Per `.ai/spec-content.md` 4.1 (stale by deletion: the claim is suspect): re-verify the
claim against `src/ir/verify/module_init.rs` (`InitializerReach`) and the
`src/ir/verify/tests/module_init_thread_start.rs` tests, then re-cite both lines to the
symbol that now implements it, or correct the sentence.

## Resolution

Same defect as bug-2220 (`ThreadStarters` replaced by `InitializerReach`); fixed there, commit 4b4d22e52e: all three citations (`language/13_modules-and-packages.md`, `language/16_threads.md`, `threading/02_isolation.md`) now cite `InitializerReach` and `initializer_starts`; `grep -rn ThreadStarters src` finds nothing.
