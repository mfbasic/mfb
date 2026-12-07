> **Cause (coordinator, phase 55).** `monomorph/lower/resolve.rs` compares a call's argument types against overload members' parameter types in different spellings for a template record instantiation (`Box OF String` versus the mangled `Box$String`), so `resolve_overload` never matches. Fix: compare in one canonical form where the instantiation is decided; reproduce on main without `STATE` first.

# bug-2600: an overload set whose members take instantiations of a template record never matches a call: every call is `TYPE_OVERLOAD_NO_MATCH`

Last updated: 2026-12-06
Effort: small (≤1h)
Severity: LOW
Class: Correctness (a valid program rejected with a wrong diagnostic)

Status: Fixed (bug-staging-74, agent B)
Regression Test: tests/rt-behavior/overloads/overload-over-template-record-rt (members `show(Box OF String)` / `show(Box OF Integer)` and, distinguished only by
a `STATE Box OF …` clause, `peek(fs::File STATE …)`; each call runs its own member) and, in tests/runtime/rt_template_overloads.rs,
`overload_members_over_template_record_instantiations_each_run_their_own_body`, `overload_members_distinguished_by_a_template_record_state_clause`,
`a_plain_member_over_a_template_record_wins_over_a_template_of_that_name`

Found by bug-staging-73 agent B while fixing bug-1924 (the overload-by-`STATE` row of its Blast Radius). Not fixed: it waits for a later phase.

## Failing Reproduction

Measured with main's compiler (`/tmp/main-dbg-target/release/mfb build -q`, macOS aarch64, 2026-12-06) of `/tmp/bs73b/r1924c`:

```
IMPORT io
TYPE Box OF T
  item AS T
END TYPE
FUNC show(b AS Box OF String) AS String
  RETURN "string:" & b.item
END FUNC
FUNC show(b AS Box OF Integer) AS String
  RETURN "integer:" & toString(b.item)
END FUNC
FUNC main AS Integer
  LET a = Box["x"]
  LET b = Box[3]
  io::print(show(a))
  io::print(show(b))
  RETURN 0
END FUNC
```

- Observed: two `TYPE_OVERLOAD_NO_MATCH`, "No overload of `show` accepts the argument types (Box$String); its overloads are
  `show(Box OF String) AS String`, `show(Box OF Integer) AS String`." (and the same for `Box$Integer`).
- Expected: builds; prints `string:x` and `integer:3`.

The same happens with the members distinguished only by the `STATE` clause (`FUNC show(f AS fs::File STATE Box OF String)` beside
`FUNC show(f AS fs::File STATE Box OF Integer)`, a call with `RES a AS fs::File STATE Box OF String`).

## What is known

`resolve_overload` (`src/monomorph/lower/resolve.rs`) builds each member's signature from `function_overloads`, the generic HIR declarations, whose parameter
types still spell the instantiation `Box OF String`; the call's argument types come from lowered expressions, which carry the concrete nominal `Box$String`.
`param_type_matches` compares the two spellings, so no member accepts. (Guess: the members' parameter types need `concrete_type` before the comparison, the way
`resolve_function_reference` concretizes its members' signatures.)

## Fix (bug-staging-74, agent B)

Reproduced on main (`/tmp/main-dbg-target/release/mfb build -q`) without `STATE` (two `TYPE_OVERLOAD_NO_MATCH`) and with it (the same, `fs.File STATE Box$String`);
all three new tests in `rt_template_overloads` failed RED before the fix, and the third (a plain `show(Box OF String)` beside `FUNC show OF T(b AS Box OF T)`)
showed a second site of the same cause: the plain member never won over the template, `show(Box["x"])` ran the template body.

Cause as the note says: a member's declared parameters spell an instantiation `Box OF String` (`UserOf`), a lowered argument carries the concrete `Box$String`,
and the comparison saw two spellings. The three places that compare a plain member with a call's argument types now compare in ONE spelling, the declaration's:
`Monomorphizer::template_views` (`monomorph/lower/types.rs`, a lookup in `type_instantiations`, so it instantiates nothing and reports nothing) is applied to
the argument types in `resolve_overload`, `resolve_general_builtin_override` (a built-in-named override over a template record) and the plain-beats-template
check of `instantiate_function`. `resolve_function_reference` already did this the other way round (`concrete_type` on the members). `STATE` needed no
extra code: `template_view` walks `Stateful`, `Res`, `Func` and the collections like `concrete_type` does.

The no-match diagnostic now names the argument types in that spelling as well (`(Box OF Float)`, was `(Box$Float)`), the spelling its member list uses.

Goldens expected to move: none found by the targeted runs (see the commit); the spec paragraph is in `architecture/12_monomorphization.md` (*Overload resolution*).
