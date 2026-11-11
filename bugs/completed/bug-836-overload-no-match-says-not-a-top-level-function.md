# bug-836: a call that matches no user overload reports `SYMBOL_UNKNOWN_IDENTIFIER: Callable `f` is not a top-level function`

Last updated: 2026-10-05
Effort: small (<1h)
Severity: LOW
Class: Other (misleading diagnostic)

Status: Fixed (bug-staging-41, agent A)
Regression Test: tests/syntax/functions/func_overload_call_no_match_invalid;
`monomorph::lower::tests::instantiation_overloads_and_inference::overload_no_match_is_reported`

## Cause (coordinator, bug-staging-41)

The rule (spec `language functions`): a call that matches no member of a user overload set is a resolution error that
names the call's argument types and the declared overloads, the same contract as `TYPE_OVERLOAD_NO_MATCH`. Today
the monomorphizer, which does the matching, leaves the bare callee name when nothing matches.
`src/resolver/resolution.rs:resolve_callable` then reports `SYMBOL_UNKNOWN_IDENTIFIER` "is not a top-level
function". The fix: the monomorphizer reports the no-match where it fails to match, because it holds the
candidates. The resolver's generic branch must not be the reporter for a name that IS a declared overload set.
Inspect the existing goldens carrying this message
(`func_visibility_top_level_invalid`, `collections-cutover-invalid`). Only lines that are overload no-match cases
may change; list them.

When a name has several `FUNC` declarations (an overload set) and a call matches none of
them exactly, the build fails with
`error[2-201-0011 SYMBOL_UNKNOWN_IDENTIFIER]: identifier could not be resolved / Callable `f` is not a top-level function.`
But `f` *is* a top-level function, declared right above the call. The message neither
says that no overload matched nor lists the candidates. That is what the
value-position analogue `TYPE_OVERLOAD_NO_MATCH` does ("Both name the declared
overloads"). Two common triggers both produce this message:

- omitting a defaulted argument in an overload set, which the spec says is not allowed;
- passing an integer literal where the only numeric overload takes `Byte`, which the
  spec says gets no literal coercion.

The single correct behavior: a resolution failure against a user overload set reports a
diagnostic that names the call's argument types and the declared overloads, for example
`TYPE_OVERLOAD_NO_MATCH` or a call-specific code. It does not claim the function does not
exist.

References:

- `src/docs/spec/language/06_functions.md`: "if no overload matches exactly, the call is
  a resolution error"; "within an overload set every parameter — including one declared
  with a default — must be supplied explicitly"; "an integer literal does not become
  `Byte` merely because an overload takes `Byte`".

## Failing Reproduction

```basic
IMPORT io
FUNC f(x AS Integer, y AS Integer = 1) AS Integer
  RETURN 1
END FUNC
FUNC f(x AS String) AS Integer
  RETURN 2
END FUNC
FUNC main() AS Nothing
  io::print(toString(f(1)))
END FUNC
```
- Observed: `error[2-201-0011 SYMBOL_UNKNOWN_IDENTIFIER]: identifier could not be resolved` / `Callable `f` is not a top-level function.`
- Expected: a no-matching-overload diagnostic naming `f(Integer)` and the two declarations.

Same message for `FUNC f(x AS Byte)` + `FUNC f(x AS String)` called as `f(1)`.
(Measured in /tmp/hardening/B01/t/fe31471 and fe28567.)

## Root Cause

The monomorphizer resolves user overloads to mangled names. When nothing matches, it
leaves the bare callee name `f`. That name is no longer a visible function symbol, so
`src/resolver/resolution.rs:resolve_callable` falls into the generic
`SYMBOL_UNKNOWN_IDENTIFIER` "is not a top-level function" branch.

## Goal

- An unmatched user-overload call yields an overload-specific diagnostic listing the
  candidates.

### Non-goals

- Resolution semantics stay as they are: exact match, no defaults inside overload sets.

## Validation Plan

- A syntax fixture with both triggers. Then the full suite. Existing goldens with this
  message (tests/syntax/functions/func_visibility_top_level_invalid,
  tests/syntax/collections/collections-cutover-invalid) must be inspected. Only lines that
  are overload no-match cases may change.

## Summary

This changes diagnostic quality only. The risk is in classifying which unresolved
callees are overload sets.

## Fix (bug-staging-41, agent A)

### The rule restored (spec `language functions`, "if no overload matches exactly, the call is a resolution error")

The monomorphizer, which holds the candidates, reports the no-match. `select_call_overload` (the one selection rule a
project set and an imported set share, bug-1038) now says WHY it selected nothing (`NoOverload::NoneAccepts` /
`NoOverload::Ambiguous`, the latter already reported); it used to answer `None` for both, and `resolve_overload`
left the bare name, which the resolver's generic branch read as undeclared ("Callable `f` is not a top-level
function"). `resolve_overload` reports `NoneAccepts` for a project set as `TYPE_OVERLOAD_NO_MATCH`
(`report_call_no_match`): "No overload of `f` accepts the argument types (Integer); its overloads are `f(Integer,
Integer) AS Integer`, `f(String) AS Integer`." A monomorph error ends the build before the resolver runs, so no
`SYMBOL_UNKNOWN_IDENTIFIER` follows. The rule's headline is generalized from "no overload has the expected callable
type" to "no overload matches the call's arguments or the expected callable type" (it now covers both uses).

Not reported here, left to `ir::verify`'s call rule exactly as before: an imported set (`resolve_imported_overload`)
and a set a built-in package declares in its companion source (`encoding::utf8Encode`/`utf8Decode`). Both keep their
bare name, which the verifier checks against the package's signatures and reports naming the accepted types
(`TYPE_CALL_ARITY_MISMATCH`, `TYPE_CALL_ARGUMENT_MISMATCH`). Reporting them here changed the two
`func_encoding_utf8*_invalid` goldens (measured, then restricted); the doc covers user overloads.

### Test changed (proof)

`overload_no_match_leaves_call_unresolved` (c5a5177c36, a coverage test) asserted that monomorphization does NOT
error on a no-match ("resolution is left to later stages"). That later stage is this bug's misleading
`SYMBOL_UNKNOWN_IDENTIFIER` (repro above), and the Cause ruling puts the report in the monomorphizer. No other test
names it (`grep -rn overload_no_match_leaves_call_unresolved src tests`). Renamed `overload_no_match_is_reported`;
the assertion is now `monomorphize(src).is_err()`, the sibling ambiguity test's pattern.

### Measured

- RED: the new fixture under main's compiler: 4 `SYMBOL_UNKNOWN_IDENTIFIER` "Callable `f`/`g`/`say` is not a
  top-level function". At HEAD `monomorphize` of the unit test's source returned `Ok` (the old assertion passed).
- GREEN: the fixture reports one `TYPE_OVERLOAD_NO_MATCH` per call (`f(1)` with a defaulted second parameter, `g(1)`
  against `Byte`/`String`, `say(1.5)` and `say()` against members with no result); the unit test passes by name
  (`cargo test --release --bin mfb -- overload_no_match_is_reported`).
- `scripts/test-fast.sh --accept func_overload_call_no_match_invalid`: fmt, check, build, skips, accept ok; tests
  FAILED only on `build_replay::replay_shard_08`, bug-1032's predicted golden
  (`resource-union-state-collection-no-res-invalid`).
- Acceptance over the 352 fixtures whose golden carries `SYMBOL_UNKNOWN_IDENTIFIER`, `TYPE_CALL_ARGUMENT_MISMATCH`,
  `TYPE_OVERLOAD_*` or "is not a top-level function" (the run matched 1822): after the restriction the only bug-836
  mismatch is the golden below. `func_visibility_top_level_invalid` and `collections-cutover-invalid` do not move (their
  "is not a top-level function" lines are not overload no-matches).

### Goldens expected to move

- `tests/syntax/functions/func_overload_value_no_match_invalid/golden/build.log`: the 7 `TYPE_OVERLOAD_NO_MATCH`
  headlines become "no overload matches the call's arguments or the expected callable type" (`rules/table/type_check.rs`
  `TYPE_OVERLOAD_NO_MATCH`); the detail lines are unchanged.

Spec: `language functions`, `architecture monomorphization` (`resolve_overload`), `diagnostics rule-codes` (headline).

Found, not fixed: a template beside a plain FUNC of the same name with no member accepting the call reports
`TYPE_CALL_ARGUMENT_MISMATCH` against the plain member only (bug-1461).
