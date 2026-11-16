# bug-1562: a user `TYPE Err` union member's `CASE Err(e)` leaves `e` unbound — field reads type `Unknown` with no root diagnostic (`Err` is still a reserved spelling after bug-945)

> **Cause (coordinator, phase 34).** Rule: bug-945: result spellings are ordinary names; a user `TYPE Err` is an ordinary type, and `CASE Err(e)` binds `e` as that type (the built-in Error arm has its own spelling, `Error`).
> Place: two leftovers: `src/ir/shape/calls.rs:checker_binds_pattern` (`if matches!(variant, "Error" | "Err") { return false; }` treats `CASE Err(e)` as the built-in error arm, so `e` is never bound) and `src/resolver/resolution/body.rs:resolve_expression` (Constructor arm: `["Error", "Err"]` skips type resolution, so an undeclared `Err` is not `SYMBOL_UNKNOWN_TYPE`).
> Fix: drop `"Err"` from both lists (the comment even still says `CASE Ok`); keep `Error` as the built-in arm. Check with `grep -rn '"Err"' src` for any other leftover of the same shape and fix it in the same commit; tests: the doc's repro (a user `TYPE Err` member binds), and an undeclared `Err[...]` is `SYMBOL_UNKNOWN_TYPE`.
> Deletes: the `"Err"` entries.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; unreported `Unknown`; spec says only `Result`/`Ok` were freed)

Status: Fixed (bug-staging-53, agent B)
Regression Test: tests/syntax/match/user-err-member-valid (a `UNION Outcome` of `Ok`/`Err`, matched with `CASE Err(e)` and reading `e.v`; rt golden prints `ok1err2`), tests/syntax/match/undeclared-err-constructor-invalid (`Err[3]` with no `TYPE Err` is `SYMBOL_UNKNOWN_TYPE`)

Found by: bug hunt 2026-11-11 (D)

bug-945 made `Result` and `Ok` ordinary identifiers (`mfb spec language error-model` §8.5b:
"`Result` and `Ok` are ordinary identifiers. A user may declare `TYPE Result`, `TYPE Ok`, a
union member of either name … and construct, match, export and import them like any other
type"). The companion spelling `Err` was left special-cased in two places. The user-visible
consequence: declare `TYPE Err` as a member of a union and match it — the natural
`Ok`/`Err` outcome union the spec now permits — and the arm's binding is never bound, so
every field read on it is `Unknown`, reported only as a downstream `TYPE_CALL_ARGUMENT_MISMATCH`
"argument type(s) (Unknown)" with nothing at the `CASE`. Renaming the type to `Bad` makes the
same program build and run. The spec's §9 names only `CASE Error(e)` as the built-in record
arm; it says nothing that would make `Err` different from `Ok`.

**The single correct behavior a fix produces:** `Err` is an ordinary identifier exactly as
`Ok` and `Result` are: `CASE Err(e)` over a union that declares a user member `Err` binds `e`
with type `Err`, and an undeclared `Err[…]` constructor is `SYMBOL_UNKNOWN_TYPE` like any
undeclared name (today it is a weaker `TYPE_UNKNOWN_VALUE` at the binding, under the
documented resolver skip).

References:

- `mfb spec language error-model` §8.5b — `Result`/`Ok` ordinary; the `Err` constructor
  skip is documented there ("Constructor resolution special-cases `Error` and `Err`") and
  should go with this fix.
- `mfb spec language pattern-matching` §9 — "each non-`ELSE` union case must bind one local:
  `CASE MemberType(binding)`"; only `CASE Error(e)` is called out as the built-in record.
- bugs/completed/bug-945 — deleted the `Ok` skips "in pattern/constructor resolution" and
  "the `Result`/`Ok`/`Error`/`Err` arm rule in `ir::verify::matching`" but left the two
  `"Error" | "Err"` lists below.
- `.ai/codegen-invariants.md` — "Left unchecked in a type check means `Unknown`".

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
TYPE Ok
  v AS Integer
END TYPE
TYPE Err
  v AS Integer
END TYPE
UNION Outcome
  Ok
  Err
END UNION
FUNC go(o AS Outcome) AS String
  MATCH o
    CASE Ok(k) : RETURN "ok" & toString(k.v)
    CASE Err(e) : RETURN "err" & toString(e.v)
  END MATCH
END FUNC
FUNC main AS Integer
  io::print(go(Ok[1]) & go(Err[2]))
  RETURN 0
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:15 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
                 Call to `toString` has argument type(s) (Unknown), expected Integer, Float[, Integer], …
  ```
  Nothing is reported at the `CASE Err(e)` arm itself; renaming the binding (`CASE Err(x)`)
  changes nothing.
- Expected: builds; prints `ok1err2`.

Contrast (works today, same program with `Err` renamed to `Bad` everywhere): builds, prints
`ok1bad2`. `TYPE Err` outside a union is fine too: `LET e = Err[2]` then `e.v` prints `2` —
the constructor path resolves the field through the declared record even though the
resolver skipped the type name. An undeclared `Err[3]` is accepted by the resolver and
reported only as `TYPE_UNKNOWN_VALUE: Initializer for binding `z` does not have a known
type.` (a sibling `Bad[3]` is `SYMBOL_UNKNOWN_TYPE`).

## Root Cause

- `src/ir/shape/calls.rs:checker_binds_pattern`: `if matches!(variant.as_ref(), "Error" |
  "Err") { return false; }` — a `CASE Err(e)` is treated as the built-in error arm, so
  `walk_match_case` (`src/ir/shape/statements.rs`) never inserts `e` into `case_locals`
  ("a `CASE Ok`/`CASE Error` arm … leaves the name unbound, so a read of it types
  `Unknown`"), and the shape pass types `e.v` as `Unknown`. The comment still says
  `CASE Ok`, which bug-945 removed — `Err` is the leftover twin.
- `src/resolver/resolution/body.rs:resolve_expression` (Constructor arm): `if
  !["Error", "Err"].iter().any(|name| type_.is_named(name))` skips type resolution for an
  `Err[…]` constructor, so an undeclared `Err` is not `SYMBOL_UNKNOWN_TYPE`.
- The IR verifier (`src/ir/verify/matching.rs`) no longer has an `Err` rule (bug-945
  removed it), so the arm is otherwise accepted — which is why the only report is the
  `Unknown` cascade and not a located pattern error.

## Goal

- The reproduction builds and prints `ok1err2`.
- `Err[3]` with no `TYPE Err` is `SYMBOL_UNKNOWN_TYPE` at the constructor.
- `CASE Error(e)` behaviour is unchanged (still the built-in record; still
  `TYPE_MATCH_PATTERN_MISMATCH` over a union that does not carry it).

### Non-goals (must NOT change)

- The `Error`/`ErrorLoc` read-only built-ins and their constructor/match rules.
- Any `#Result`/`#Ok` internal handling.

## Blast Radius

- `src/ir/shape/calls.rs:checker_binds_pattern` — fixed by this bug (drop `"Err"`).
- `src/resolver/resolution/body.rs:resolve_expression` Constructor arm — fixed by this bug
  (drop `"Err"`).
- `grep -rn '"Err"' src --include='*.rs'` finds only these two non-test sites at HEAD.
- Fixtures pinning the `Unknown` cascade for a `CASE Error(e)` over a non-union — unaffected
  (`Error` stays).

## Fix Design

Delete `"Err"` from both lists; update the `checker_binds_pattern` comment and the §8.5b
sentence about the constructor skip. No new rule.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [x] Add `tests/syntax/match/user-err-member-valid` (the repro) and a negative
      `tests/syntax/match/undeclared-err-constructor-invalid` expecting `SYMBOL_UNKNOWN_TYPE`.

Acceptance: the first fails with the `Unknown` cascade, the second with `TYPE_UNKNOWN_VALUE`.
Commit: —

### Phase 2 — the fix

- [x] Remove the two `"Err"` special cases; fix the comment; update §8.5b.

Acceptance: both fixtures pass; `tests/syntax/match/*` and `tests/syntax/errorcode/*` unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

Acceptance: only the new fixtures' goldens are added.
Commit: —

## Validation Plan

- Regression test(s): the two fixtures.
- Runtime proof: repro prints `ok1err2`.
- Doc sync: `src/docs/spec/language/08_error-model.md` §8.5b (remove the `Err` constructor
  skip sentence, or reword to `Error` only).
- Landing gate: match syntax harness, spec citation sweep, artifact gate.
- Full tier: scheduled background run.

## Open Decisions

- None; bug-945's owner ruling already covers "ordinary names" for the result spellings.

## Summary

Two-token deletion plus a doc line; the residual risk is a fixture somewhere relying on
`Err` being skipped (the Phase 1 grep finds none in `src`; `tests/` to be grepped).

## Outcome

- RED at the branch base (`target/release/mfb build -q tests/syntax/match/<fixture>`):
  `user-err-member-valid` failed with the `TYPE_CALL_ARGUMENT_MISMATCH … (Unknown)` cascade at
  line 17; `undeclared-err-constructor-invalid` reported `TYPE_UNKNOWN_VALUE` at line 5.
- Fix: `checker_binds_pattern` now refuses only `type_.is_named("Error")` (the typed form, so the
  `no_type_strings` ratchet stays at budget 0); the resolver's Constructor arm skips resolution
  only for `Error`. `grep -rn '"Err"' src --include='*.rs'` now finds only an unrelated test
  string (`builder_error_emission/tests`). Spec §8.5b reworded (only `Error` is special-cased).
- GREEN: both fixtures pass (`bash scripts/test-accept.sh target/release/mfb <tmp>
  user-err-member-valid undeclared-err-constructor-invalid` → 2 test(s) ran, passed); the
  program prints `ok1err2`.
- Existing goldens expected to move: none. `grep -rlE '\bErr\[|CASE +Err\b' --include='*.mfb'
  tests examples packages src` finds no source besides the two new fixtures, so no existing
  program reaches either changed branch.
