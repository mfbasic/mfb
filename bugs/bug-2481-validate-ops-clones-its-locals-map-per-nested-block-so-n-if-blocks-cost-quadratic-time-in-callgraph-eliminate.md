# bug-2481: `validate_ops` clones its locals map per nested block, so N `IF` blocks in one function cost O(N * locals) in `callgraph::eliminate` (`module_used_runtime_helpers`)

Last updated: 2026-11-22
Effort: small (<1h)
Severity: LOW
Class: Other (compile-time performance)

Status: Open
Regression Test: (proposed) a `tests/codegen` test on `tests/common/scaling.rs:assert_build_linear` or a span row over the bug-2461 probe (`LET v<i> = k + <i>` then `IF v<i> > 0 THEN t = t + v<i> END IF`) once bug-2480 and bug-2131 stop dominating the build

Found by: bug-2461 fix (bug-staging-68), `sample` of the N = 4,000 build

After bug-2461's five front-end walkers were fixed, a `sample` of the 4,000-block probe build (`sample <pid> 5`, 3,838 samples in the main thread) puts 659 samples (17 %)
under `optimizer::opt1::callgraph::eliminate` -> `target::shared::validate::module_used_runtime_helpers` -> `used_runtime_helpers` -> `validate::body::validate_ops`, and
the self time of that walk is `HashMap<String, ParameterType>` clone and drop (`RawTable::clone`, `drop`).

## Root Cause

`src/target/shared/validate/body.rs:validate_ops` opens each nested block with `locals.clone()` (`then_locals`, `else_locals`, `guard_locals`, `body_locals`, ...), so a function
with N blocks copies the enclosing locals N times. Same class as bug-2461; `crate::scope::{Scope, ScopeMut, ScopeLayer}` is the type to use.

## The single correct behavior

A nested block layers over its parent; the walk grows at most x2.2 per doubling of N and the helper set it returns is unchanged.
