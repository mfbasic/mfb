> **Cause (coordinator, phase 50).** A bare `[]` at a builtin parameter gets no expected type (`call_argument_expected_type` declines when overloads disagree) and `ir/shape/expressions.rs:check_builtin_call` never counts how many overloads survive an `Unknown` argument, so lowering fails unlocated. Fix: count survivors where selection happens: several => located `TYPE_OVERLOAD_AMBIGUOUS`; exactly one => its parameter type is the literal's expected type (the doc's recommendation). bug-1823 is the same cause: one fix, both docs.

# bug-1882: a bare `[]` at a parameter-overloaded builtin (`math::abs/sqrt/.../max/min/pow/clamp`, `collections::sum`, `collections::append`'s item-vs-list forms) matches every overload, is accepted, and dies in native lowering with an unlocated error

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (internal error reaches the user; ambiguity never diagnosed)

Status: Fixed (one fix with bug-1823; see "Resolution")
Regression Test: tests/syntax/overloads/empty-literal-ambiguous-parameter-overload-invalid (located `TYPE_OVERLOAD_AMBIGUOUS` for `math::abs([])`, `collections::sum([])`, `collections::append([], [1])`, `collections::append(lol, [])`), plus tests/rt-behavior/math/array-overload-empty-literal-rt for `math::max([1], [])` → `0` if the owner accepts it

Found by: bug hunt 2026-11-11 (T)

A parameter overload set — `math::abs(List OF Integer | List OF Float | List OF Fixed)`,
`collections::sum(List OF Integer | List OF Float | List OF Fixed)`, `collections::append(List OF
T, T)` vs `append(List OF T, List OF T)` — is selected from the argument types. A bare `[]` types
`List OF Unknown`, which the registry documents as a type "any parameter accepts"
(`lookup.rs:default_argument_padding`), so every overload survives. The spec's answer for a
return-type overload set left ambiguous is a located `TYPE_OVERLOAD_AMBIGUOUS` ("the fix is a type
annotation", `mfb spec language functions` §Overloading), and bug-1823 asks for the same for
`encoding::utf8Decode([])`. Here the compiler reports nothing: the shape pass lets the call
through, `agreed_argument_type`/`resolved_parameter_type` correctly decline to guess an expected
type for the disagreeing position, the literal lowers as `List OF Unknown`, and the member's
native lowering rejects it with an internal message that has no rule code, file or line. Two of
the `append` shapes are everyday code (`s = collections::append(s, [])` on a `List OF List OF
Integer`), and in those the ambiguity is real: "append an empty inner list" and "concatenate
nothing" are different programs.

## Resolution

Re-measured before fixing: since bug-1821 (`selected_parameter_type`) the unique-survivor
shapes already built (`math::max([1], [])`, `pow([], [1.0])`, `clamp([], 1, 2)`, `sin([])`,
`find([1, 2], [])`, `atan2([], [])`). `math::max([1], [])` raises `ErrInvalidArgument` at run
time (the two lists differ in length), exactly as with a declared empty list; the "prints `0`"
expectation above was wrong. What still failed were the shapes with several overloads alive.

- `ir::shape` (`src/ir/shape/overloads.rs`): after a builtin call's arguments are walked without
  an error, a partly-unknown argument that lowering gave no type, at a position the strictly
  surviving overloads (`registry::surviving_parameter_lists`) differ on, is
  `TYPE_OVERLOAD_AMBIGUOUS`. An enclosing builtin call and the binding rules do not report the
  refused value again.
- `ir::lower` types such a call as nothing when the survivors declare different concrete results
  (`registry::undecided_return_type`), so `LET t AS Float = collections::sum([])` has no
  follow-on `TYPE_BINDING_MISMATCH`.
- Monomorphization (user and imported overload sets): a partly-unknown argument fits every
  parameter that fills it in (`untyped_argument_fits`), so a bare `[]` is
  `TYPE_OVERLOAD_AMBIGUOUS` (was `TYPE_OVERLOAD_NO_MATCH`), and a set with one member taking a
  list there now builds. An imported `f(List OF List OF T)` / `f(List OF U)` pair called `f([])`
  is now ambiguous too (it silently selected the second).

Audit (a temporary registry probe over every member with 2+ implementations, each list parameter
replaced by `List OF Unknown`, strict binding): the members that keep several overloads alive are
`collections.append` (item/concatenating), `collections.find` (`find([], [])`; before this fix
it failed natively with "packed payload does not support type 'Unknown'"), `collections.sum`,
`encoding.utf8Decode`, and `math.abs/ceil/floor/log/log10/round/sqrt/max/min`. No other member.

Goldens: no existing golden is expected to move. A front-end sweep (`build -q -ir`, main's
compiler against this one) over the 220 projects under `tests/ examples/ packages/ benchmark/`
whose sources contain `[]` differed only in the four new fixtures.

Known residual: a use of a `FOR EACH` variable over a refused call
(`FOR EACH x IN math::abs([])` then `toString(x)`) is still reported, as for any other
untypable iterable.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Each is `IMPORT io`
plus the package and one `FUNC main() AS Nothing` (probes `/tmp/bughunt/infer/cases{1,3,5}.txt`,
`u7.mfb`, `u8.mfb`):

```
io::print(toString(len(math::abs([]))))
  error: math.abs array overload does not accept List OF Unknown while lowering eval call io.print
io::print(toString(len(math::sqrt([]))))          ' same text for sqrt, clamp([], 1, 2), max([], []), min
  error: math.sqrt array overload does not accept List OF Unknown while lowering eval call io.print
io::print(toString(len(math::max([1], []))))
  error: math.max array overload requires matching list types, got List OF Integer and List OF Unknown while lowering eval call io.print
io::print(toString(len(math::pow([], [1.0]))))
  error: math.pow array overload requires two List OF Float, got List OF Unknown and List OF Float while lowering eval call io.print
io::print(toString(collections::sum([])))
  error: native collection sum does not accept List OF Unknown while lowering eval call io.print
io::print(toString(len(collections::append([], [1]))))
  error: native collection list item must be Unknown, got List OF Integer while lowering eval call io.print
MUT s AS List OF List OF Integer = [[3]] : s = collections::append(s, [])
  error: native collection list item must be List OF Integer, got List OF Unknown while lowering assign s
```

The typed positions do not help (the overloads disagree, so no seed applies):

```
LET s AS List OF Integer = math::abs([])
  error: math.abs array overload does not accept List OF Unknown while lowering bind s AS List OF Integer
LET t AS Integer = collections::sum([])
  error: native collection sum does not accept List OF Unknown while lowering bind t AS Integer
LET t AS Integer = collections::sum([]) TRAP(e) RECOVER 9 END TRAP
  error: native collection sum does not accept List OF Unknown while lowering bind $trap_res0 AS #Result OF Integer
LET t AS List OF Integer = math::abs([]) TRAP(e) RECOVER [9] END TRAP
  error: math.abs array overload does not accept List OF Unknown while lowering bind $trap_res0 AS #Result OF List OF Unknown
```

- Observed: an unlocated internal error, exit non-zero, for every shape.
- Expected: a located `TYPE_OVERLOAD_AMBIGUOUS` at the call naming the surviving overloads
  (`math::abs([])`, `sum([])`, `append([], [1])`, `append(lol, [])`), or — where exactly one
  overload can be meant — that overload selected and the literal lowered against its parameter
  type (`math::max([1], [])` → `List OF Integer`, prints `0`; `math::pow([], [1.0])` → both
  `List OF Float`). Never the native message.

Contrast (measured):

- `LET e AS List OF Integer = []` then `math::abs(e)` → `0`, `collections::sum(e)` → `0`,
  `collections::append(lol, e)` → item form by type, builds.
- `collections::append([], 1)` → `1` (bug-550: the item fixes `T`, both overloads agree).
- `collections::append([1], [])` → `1` (the concatenating form is selected; builds).
- `collections::append(lol, [[]])` → `1` (unambiguous list form).
- A user overload set `f(List OF Integer)` / `f(List OF String)` called `f([])` is at least
  located: `TYPE_OVERLOAD_NO_MATCH` "No overload of `f` accepts the argument types (List OF
  Unknown)" — the wrong label (both accept it; the set is ambiguous), but a located one.
- `encoding::utf8Decode([])` — the same ambiguity through the monomorph rewrite, bug-1823.

## Root Cause

1. `src/ir/shape/expressions.rs:check_builtin_call` types the literal `List OF Unknown` and asks
   `builtins::resolve_call_return_type_with_kinds` (strict). The registry's selection
   (`RegistryFunction::resolve_with_kinds` / `dispatch_with_kinds`, `src/codegen/registry/`) treats
   `Unknown` as accepted by any parameter, so the first matching overload answers and the call is
   accepted; nothing counts the survivors and no `TYPE_OVERLOAD_AMBIGUOUS` is emitted for a
   *parameter* overload set (the code is only raised for return-type sets — grep
   `TYPE_OVERLOAD_AMBIGUOUS` in `src/`: `src/codegen/builtins/encoding/func_utf8_encode.rs` and
   docs).
2. `src/ir/lower/call_args.rs:call_argument_expected_type`: `argument_types_typed` declines (a
   set), `agreed_argument_type` declines (the position disagrees), `resolved_parameter_type`
   declines ("an ambiguous position yields `None` and lowers exactly as it did before, never a
   guess"), so the literal lowers with no expected type as `List OF Unknown`.
3. The lowering then refuses: `src/codegen/builtins/math/gen_math/arrays.rs` ("math.{function}
   array overload does not accept List OF {other}", "requires matching list types"),
   `src/codegen/builtins/collections/func_sum.rs` ("native collection sum does not accept"),
   `src/codegen/builtins/collections/gen_mutate.rs` ("native collection list item must be {}, got
   {}") — each an `Err(format!(..))` with no location.

bug-1823 is the same step 1 for `encoding::utf8Decode`, surfacing through the monomorph rewrite's
deferred name instead of a native check; this doc covers the members that reach a native lowering.

## Goal

- The shape pass refuses a builtin call whose argument types leave more than one overload
  surviving *because* an argument is `List OF Unknown` (or contains `Unknown`) with a located
  `TYPE_OVERLOAD_AMBIGUOUS` naming the candidates, so no native lowering ever sees the literal.
- Where the other arguments leave exactly one overload (`math::max([1], [])`, `math::pow([],
  [1.0])`), that overload's parameter type becomes the literal's expected type and the call
  builds (owner to confirm; else the same located diagnostic).

### Non-goals (must NOT change)

- bug-550's `append([], 1)` and `append([1], [])` keep building.
- Return-type overload selection (`utf8Encode`) and its existing `TYPE_OVERLOAD_AMBIGUOUS`.
- The native checks in `arrays.rs`, `func_sum.rs`, `gen_mutate.rs` stay; do NOT fix by making
  them accept `Unknown` or default to `Integer`.

## Blast Radius

Measured (`/tmp/bughunt/infer/cases1.txt`, `cases3.txt`, `cases5.txt`):

- `math::abs`, `sqrt`, `log`, `log10`, `ceil`, `floor`, `round` (Float|Fixed lists), `clamp`, `max`, `min` (Integer|Float|Fixed lists), `pow`, `atan2` (two Float lists), every single-list Float member (`sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `exp`) — `[]` reaches `arrays.rs`; fixed by this bug (the single-overload Float members are not ambiguous and should simply build — audit which they are).
- `collections::sum([])` — fixed by this bug.
- `collections::append([], [x])`, `collections::append(listOfLists, [])` — fixed by this bug; `append([], x)`, `append([x], [])`, `append(lol, [[]])` unaffected.
- `collections::find(value, item | List OF T)` with `find([1, 2], [])` → `0` today (the list form is selected and an empty needle matches at 0); same two-form shape as `append`, latent — the fix must say which form `find(xs, [])` means.
- `collections::contains`, `get`, `getOr`, `set` (List|Map|Set forms) — the collection argument's kind disambiguates; `[]` is a List, unaffected.
- `crypto::hash/hmac/seal/encrypt(... List OF Byte | String)` — `[]` can only be the byte form; builds (`crypto::hmac(h, [], [])` → runs); unaffected.
- `encoding::utf8Decode([])` — bug-1823.
- User overload sets — `TYPE_OVERLOAD_NO_MATCH` mislabel for an ambiguous `[]`; fix the label in the same change (`src/monomorph/lower/resolve.rs`, the two `TYPE_OVERLOAD_NO_MATCH` emitters, bug-836's path) or file separately.

## Fix Design

In `check_builtin_call`, after strict selection, count the implementations that still match when
an argument `contains_unknown`; more than one → `emit` `TYPE_OVERLOAD_AMBIGUOUS` with the
candidate signatures and type the call `Unknown` (`emit_call_typed_unknown`) so nothing cascades.
Exactly one → that implementation's parameter type is the literal's expected type (extend
`call_argument_expected_type` to ask the selection for the unique survivor's parameter at that
position, the way `resolved_parameter_type` does for a generic one). Rejected: resolving the
ambiguity by declaration order (silent, and wrong for `append(lol, [])`).

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Syntax fixture with the ambiguous calls above expecting one located rule code each; rt
      fixture for `math::max([1], [])` if accepted. Confirm they fail with the native errors.
- [ ] Audit every registry member with ≥2 implementations differing in a `List`/`Set`/`Map`
      parameter type at one position.

Acceptance: fixtures fail as recorded; audit verdicts written here.
Commit: —

### Phase 2 — the fix

- [ ] Survivor count + `TYPE_OVERLOAD_AMBIGUOUS` in `check_builtin_call`.
- [ ] Unique-survivor expected type in `call_argument_expected_type`.
- [ ] Relabel the user-overload `[]` case from `TYPE_OVERLOAD_NO_MATCH` to `TYPE_OVERLOAD_AMBIGUOUS`.

Acceptance: fixtures pass; contrast cases unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/test-accept.sh`; syntax and rt golden gates; rerun every repro.

Acceptance: green; only the new goldens added.
Commit: —

## Validation Plan

- Regression test(s): the Phase 1 fixtures; a registry unit test beside
  `resolved_parameter_type_infers_a_generic_position_from_the_call` for the survivor count.
- Runtime proof: `math::max([1], [])` prints `0` (if accepted); `append(lol, [])` is refused at compile time.
- Doc sync: `mfb spec language functions` §Overloading (parameter sets left ambiguous by an
  empty literal are `TYPE_OVERLOAD_AMBIGUOUS`), `mfb spec architecture type-inference` rule 2.
- Landing gate: `scripts/test-accept.sh`, syntax goldens.
- Full tier: the scheduled background run.

## Open Decisions

- Accept the unique-survivor case (`math::max([1], [])`) or refuse it too — recommended: accept; the other argument determines the type exactly as rule 3 does for a generic.
- Fold bug-1823 into this fix (same survivor count would catch `utf8Decode([])` before the monomorph rewrite) — recommended: yes, close both with one located diagnostic.

## Summary

The engineering risk is in the shape pass's survivor count: it must fire only when `Unknown` is
what keeps several overloads alive, never for the sets a concrete argument already decides.
Native checks, bug-550's accepted shapes and return-type overload selection are untouched.
