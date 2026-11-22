# bug-1512: `mfb audit` reports a function total when its only failure is in a `CASE` value or a parameter default, and labels a call inside a function-level `TRAP` body `-> trap` although that handler does not cover it

> **Cause (coordinator, phase 44).** All in `src/audit/collect/source.rs`: `walk_statements`'s `Match` arm skips `MatchPattern::Literal`/`OneOf` values, the `calls`/fixpoint passes never walk `Param.default` (a default runs at each omitting call site), and the `propagation` label treats a trap body's calls as `-> trap`. Fix: one visitor that yields every expression position of a statement (patterns, guards, defaults), used by every audit walker, and label propagation by where the call sits relative to the handler.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (audit under-reports fallibility; wrong propagation label)

Status: Fixed (bug-staging-63)
Regression Test: `src/audit/collect/source/tests/walks.rs` `a_call_in_a_case_value_is_a_call_site_of_the_function`, `a_call_omitting_a_parameter_with_a_fallible_default_is_fallible`, `a_call_in_a_function_trap_body_is_labelled_return`. Proposed shape: three cases (CASE-value call, default-argument call, call in a function TRAP body), plus the program below as a tests/ audit golden

Found by: bug hunt 2026-11-11 (a5)

The audit's source-level control-flow census walks statements and expressions by hand and
misses two positions where a call runs: a `CASE` value (`CASE 1, toInteger("x")`) and a
parameter default (`FUNC viaDefault(n AS Integer = toInteger("x"))`, evaluated for each call
that omits `n`). A function whose only failure is in one of them is left out of the fallible
set, so it and every caller that is fallible only through it vanish from "Control flow" —
the program below dies with 7-705-0003 while the audit lists neither `viaPattern`,
`callsDefault`, nor `main`'s call to `viaPattern`.

Separately, every call in a function-level `TRAP` body is labelled `-> trap`, because the
label is chosen from "this function has a trap". A handler does not cover its own body: an
error raised there goes to the caller.

**The single correct behavior a fix produces:** `viaPattern` and `callsDefault` are reported
`(fallible)` with their call sites (`toInteger` at line 4 `-> return`; `viaDefault` at line 12
`-> return`), `main` lists `fallible call viaPattern … -> return`, and the `toInteger` at line
17 (inside `trapBodyCall`'s TRAP) is `-> return`.

References:

- `mfb spec tooling audit-format` §Analysis Model: "A block 'escapes' if it contains a FAIL
  or PROPAGATE … or if it contains a fallible call"; overload handling is "an
  over-approximation that never under-reports".
- `mfb man audit`: Control flow lists "for every call that can fail, where its error goes:
  out of the function, or into a `TRAP`."
- `mfb spec language error-model` rule 3 / §8.4: an error in a function-level handler goes
  to the caller ("An inline TRAP protects its expression, not its handler"; a handler's own
  failure routes out).

## Failing Reproduction

mfb at HEAD f9945411b3, `/tmp/bughunt/walkers/a2` (`mfb audit .`):

```
IMPORT io
FUNC viaPattern(n AS Integer) AS Integer
  MATCH n
    CASE 1, toInteger("x") : RETURN 1
    CASE ELSE : RETURN 0
  END MATCH
END FUNC
FUNC viaDefault(n AS Integer = toInteger("x")) AS Integer
  RETURN n
END FUNC
FUNC callsDefault() AS Integer
  RETURN viaDefault()
END FUNC
FUNC trapBodyCall() AS Integer
  RETURN toInteger("q")
TRAP(e)
  RETURN toInteger("r")
END TRAP
END FUNC
FUNC main() AS Nothing
  io::print(toString(viaPattern(3)))
END FUNC
```

- Observed (`Control flow:` section, verbatim):
  ```
  trapBodyCall at src/main.mfb:14 (fallible)
    trap e -> returns value
    fallible call toInteger at src/main.mfb:15 -> trap
    fallible call toInteger at src/main.mfb:17 -> trap
  main at src/main.mfb:20 (fallible)
    fallible call io.print at src/main.mfb:21 -> return
    fallible call toString at src/main.mfb:21 -> return
  ```
- Running the built program: `Error: 7-705-0003 … Location: src/main.mfb:4:13`, exit 255 —
  `viaPattern` does fail. (`callsDefault()` called from `main` instead fails at the
  default, `Location: src/main.mfb:8:32` — `/tmp/bughunt/walkers/a3`, the same file with
  `main` printing `toString(callsDefault())`.)
- Expected: `viaPattern` and `callsDefault` listed `(fallible)`; `main` lists
  `fallible call viaPattern at src/main.mfb:21 -> return`; line 17 is `-> return`.

Contrast: the same `toInteger("x")` in a `WHEN` guard is reported (`walk_statements` walks
guards): `/tmp/bughunt/walkers/a4`, `CASE 1 WHEN toInteger("x") > 0 : RETURN 1`, reports
`viaGuard at src/main.mfb:2 (fallible)` / `fallible call toInteger at src/main.mfb:4 -> return`
and `main`'s `fallible call viaGuard at src/main.mfb:9 -> return`.

## Root Cause

All in `src/audit/collect/source.rs`:

- `walk_statements` (the call visitor behind both `block_escapes` and the per-site rows):
  its `Statement::Match` arm walks the scrutinee, `case.guard` and `case.body` but not
  `MatchPattern::Literal` / `OneOf` values.
- The function loop that builds `calls` and the fixpoint `fallible_functions` /
  `block_escapes` never walk `Param.default`. A default runs at each call site that omits
  the argument, so the omitting caller is the one that must become fallible (or the callee's
  call sites must carry the default's fallibility).
- The `propagation` label: `let propagation = if in_trap || has_trap { "trap" } else
  { "return" }` is applied to the visit of `trap.body` too (`walk_statements(&trap.body,
  false, &mut visit)`), so every fallible call in the handler is `-> trap`.

`statements_fail_or_propagate`, `statements_contain_fail` and `statements_contain_propagate`
(the `classify_trap` helpers) also do not descend into inline `TRAP` handler bodies, so a
function TRAP whose only `FAIL` is in a nested inline handler is classified by its other
statements (not separately reproduced as a wrong verdict: the nested handler's guarded call
is still walked as uncontained, which keeps the function fallible).

## Goal

- The repro's Control flow section matches the Expected list above.

### Non-goals (must NOT change)

- The audit stays a separate census from the lowering oracle (`ir/fallible.rs`), as its
  module doc requires; this bug only completes its traversal.

## Blast Radius

- `source.rs:walk_statements` Match arm, the default-parameter omission, and the trap-body
  label — fixed by this bug.
- `ir/fallible.rs:statement_escapes` — the lowering oracle's own `CASE`-value gap, bug-1509.
- bug-1742 (calls through a function value reported total) — different cause, same report.

## Fix Design

Walk pattern values in `walk_statements`; treat a call that omits a defaulted parameter as
also evaluating that default (walk the callee's default expressions at the call site, or add
the default's fallibility to the callee's call-site verdict); visit `trap.body` with a
`has_trap = false` context.

## Summary

Three small traversal fixes in one file; the default-parameter rule needs one decision
(attribute to the omitting caller — recommended — or to the callee).

## Fix (bug-staging-63)

The cause the doc names ("hand-written walks each miss a position") was already answered in the tree by
`src/ast/visit.rs` (`Visitor`, bug-1506: its `walk_*` descend into pattern values, guards, parameter defaults,
lambda parameters and inline handlers). The audit census kept its own copy. It now has none: `src/audit/collect/source/walk.rs`
holds four `Visitor`s, `CallWalker` (calls, with the line/`in_trap` context the old `walk_statements`/`walk_expression`
carried), `Exits` (fail/propagate/valued-return, replacing the four `statements_*` recursions, so it now also
descends into inline `TRAP` handlers: the not-reproduced gap in this doc's Root Cause), `Acquisitions` (replacing
`collect_resources` and the `trapped_handlers` position list) and `EnumLets` (replacing `collect_enum_lets`).
Measured with the pre-fix reference compiler on the doc's repro (`/tmp/main-dbg-target/release/mfb audit`): `viaPattern`
and `callsDefault` absent, `main` lists no `viaPattern`, both `trapBodyCall` calls `-> trap`; with this tree
(`target/debug/mfb audit`): `viaPattern (fallible)` with `toInteger` at line 4 `-> return`, `callsDefault (fallible)` with
`viaDefault` at line 14 `-> return`, `main` lists `fallible call viaPattern ... -> return`, and the handler's
`toInteger` is `-> return` (the function body's stays `-> trap`).

Decisions: a default's fallibility is attributed to the OMITTING call (the doc's recommended option; the runtime
trace in this doc locates the failure at the default's own line, run by the caller). `Callees` carries each overload's
parameter names and the `(function, parameter)` pairs whose default can fail (a fixpoint beside the function verdicts,
so a default that calls a fallible user function is covered); a call is fallible when it leaves such a parameter
unsupplied (positional count, or a named argument) on any overload of the name. The declaring function is judged on its
own body only. The label rule: the function-level handler covers the function BODY (`-> trap`) and never its own body
(`-> return`), exactly `error-model` rule 3.

Existing goldens expected to move (corrected after the first commit, which said none): two, both the trap-body label and
nothing else. Measured with `bash scripts/test-accept.sh target/debug/mfb /tmp/b63b/acc 'audit-*' package-name-mismatch-invalid
bug96_audit_tls_http_crypto native-link-free-rt native-resource-link-valid` (the 14 fixtures carrying a `.audit` golden):
`tests/syntax/packages/audit-trap-recovery/golden/audit_trap_recovery.audit` (`reraises`: `fallible call error at
src/main.mfb:15`, the `FAIL error(2, "wrapped")` inside the function-level `TRAP` handler, `-> trap` becomes `-> return`, text
and JSON) and `tests/syntax/packages/audit-resources/golden/audit_resources.audit` (`io.print` at `src/main.mfb:14`, a call in a
function-level handler, `-> trap` becomes `-> return`, text and JSON). Why: a handler does not cover its own body, so an error
raised there goes to the caller (`error-model` rule 3); the old label chose `trap` from "this function has a trap". The other
12 are unchanged. The coordinator proves and regenerates them.
Spec: `tooling audit-format` Analysis Model.
