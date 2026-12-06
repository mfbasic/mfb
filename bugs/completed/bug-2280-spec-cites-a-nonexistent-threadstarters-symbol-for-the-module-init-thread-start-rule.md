# bug-2280: three spec topics cite `[[src/ir/verify/module_init.rs:ThreadStarters]]`, a symbol that no longer exists

Last updated: 2026-11-16
Effort: small (<1h)
Severity: LOW
Class: Documentation (dangling citation)

Status: Fixed
Regression Test: (proposed) none beyond repointing the cites; `grep -rn "ThreadStarters" src` must find nothing

Found by: bug-1764 fix (phase 38, agent A)

The rule that a module-level initializer cannot start a thread is implemented by `InitializerReach` and `Reach`
in `src/ir/verify/module_init.rs`. `grep -rn "ThreadStarters" src --include='*.rs'` finds no definition, yet three
spec topics cite it for that rule: `src/docs/spec/language/16_threads.md` (the "A top-level initializer cannot start a
thread" bullet), `src/docs/spec/language/13_modules-and-packages.md` and `src/docs/spec/threading/02_isolation.md`.

Fix: repoint the three cites to `[[src/ir/verify/module_init.rs:InitializerReach]]`.

## Resolution

Same defect as bug-2220 (`ThreadStarters` replaced by `InitializerReach`); fixed there, commit 4b4d22e52e: all three citations (`language/13_modules-and-packages.md`, `language/16_threads.md`, `threading/02_isolation.md`) now cite `InitializerReach` and `initializer_starts`; `grep -rn ThreadStarters src` finds nothing.
