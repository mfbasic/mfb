# bug-2260: an inline `TRAP` on a `general` predicate (`isPositive`, `isEven`, `isEmpty`, `isNumeric`, ...) draws no `TYPE_INLINE_TRAP_DEAD_HANDLER` advisory, although the predicate never fails and the trapped lowering is an always-`Ok` value

Last updated: 2026-11-16
Effort: small (<1h)
Severity: LOW
Class: Diagnostics quality (a documented advisory is missing; a dead handler goes unflagged)

Status: Open
Regression Test: (proposed) tests/syntax/trap/inline-trap-general-predicate-dead-handler (`LET p = isPositive(k) TRAP(e) RECOVER FALSE END TRAP` carries the advisory in its build log)

Found by: bug-1721 fix (2026-11-16)

`mfb spec language error-model` §8 rule 11 says a `TRAP` on an expression that cannot fail draws
the advisory `TYPE_INLINE_TRAP_DEAD_HANDLER`; `mfb man general isPositive` says "`isPositive`
never fails". bug-1721's text assumed the advisory is emitted for the predicates. Measured at
the bug-1721 fix (`tests/rt-behavior/trap/inline-trap-general-predicates-rt`, `mfb build` of
24 trapped predicate calls): zero `TYPE_INLINE_TRAP_DEAD_HANDLER` lines
(`grep -c DEAD_HANDLER tests/rt-behavior/trap/inline-trap-general-predicates-rt/golden/build.log`
prints `0`), while the same shape on `vector::Float2[...]` prints one per trap.

**The single correct behavior a fix produces:** a trapped `general` predicate draws the advisory
exactly as `len`/`typeName` do, or the spec states that the predicates are not in the proven-total
census (owner question: the census requires a raise-checking guard per member,
`src/codegen/builtins/totality_proof.rs:RAISE_CHECKED_GENERAL_TOTAL` lists only `len` and
`typeName`).

## Root Cause

The proven-total set (`inline_builtin_is_infallible`) answers `false` for the eight predicates,
so the front end treats the handler as live. The native raw path now lowers them as always-`Ok`
(bug-1721), so the handler is dead code that is not flagged.

## Open Decisions

- Add the predicates to `RAISE_CHECKED_GENERAL_TOTAL` with a raise-checking guard row each, or
  document them as not flagged. Changes an observable diagnostic; owner call.
