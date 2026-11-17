# bug-1881: `LET s AS List OF Integer = collections::sort([])` (and `take`, `drop`, `chunks`, `window`, `distinct`, `toSet` at a typed LET, assignment, RETURN or inline-TRAP RECOVER) ignores the declared type the spec says seeds `T` and fails the build

> **Cause (coordinator, phase 39).** `registry/lookup.rs:resolved_parameter_type` decides a call's type from the unseeded argument types (bug-989), so the seed from the declared type only refines the argument's expected type, never the `Body::Mfb` member instance (`T = Unknown`); the shape pass's `type_of(call)` is unseeded too and refuses the declared type instead of being seeded by it. Fix: the declared type seeds `T` where the call's own type is decided (rule 3 of type inference), at that one place for both consumers.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (valid program per spec does not build; spec/implementation disagree)

Status: Fixed (bug-staging-58, agent B)
Regression Test: tests/rt-behavior/collections/empty-literal-seeded-by-declared-type-rt (typed LET, MUT assignment, RETURN and inline-TRAP RECOVER over sort/take/drop/chunks/window/distinct/toSet, each printing `0`; `sort([2, 1])` still length 2); unit tests `src/monomorph/lower/tests/expected_type_seeds_template.rs`

Found by: bug hunt 2026-11-11 (T)

`mfb spec architecture type-inference` ("Call arguments — the parameter type IS the expected
type", rule 3) says a generic parameter's expected type is "the type the registry's own overload
selection resolves it to from the call's actual argument types, with the call's own expected type
seeding the unification". The table above it lists a typed `LET`/`MUT` initializer, `RETURN`, an
assignment to an existing binding and an inline-TRAP `RECOVER` as positions that carry an expected
type. So `LET s AS List OF Integer = collections::sort([])` has every piece of information the
compiler needs: the declared `List OF Integer` seeds `T := Integer`, the literal lowers as
`List OF Integer`, and `sort` is instantiated over `Integer`. The seed does work for
`collections::append` (`LET s AS List OF String = collections::append([], ["a"])` builds and
prints `List OF String`), but for the source-generic members — `sort`, `take`, `drop`, `chunks`,
`window`, `distinct` — and for `toSet`, the member is still instantiated over `T = Unknown` and the
build fails with an unlocated native error or a mismatch against the very type that should have
seeded it. The same programs with `LET e AS List OF Integer = []` in place of the literal build and
print `0`.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Each is `IMPORT io` /
`IMPORT collections` and one `FUNC main() AS Nothing` (probes under `/tmp/bughunt/infer/cases/`
and `/tmp/bughunt/infer/{tr1,u6,s2}.mfb`):

```
LET s AS List OF Integer = collections::sort([])
  error: native sort: List OF Unknown has no ordered element type while lowering bind s AS List OF Integer
LET s AS List OF Integer = collections::take([], 1)
  error: native collection packed payload does not support type 'Unknown' while lowering assign result while lowering while
LET s AS List OF List OF Integer = collections::chunks([], 2)
  error: native collection packed payload does not support type 'Unknown' while lowering assign result while lowering while
LET s AS List OF Integer = collections::distinct([])
  main.mfb:4 error[2-203-0043 TYPE_UNKNOWN_VALUE]: In the body of `collections::distinct`, instantiated by this call: Initializer for binding `item` does not have a known type.
LET s AS Set OF Integer = collections::toSet([])
  main.mfb:4 error[2-203-0007 TYPE_BINDING_MISMATCH]: Binding `s` has initializer type Set OF Unknown, expected Set OF Integer.
MUT s AS List OF Integer = [3] : s = collections::sort([])
  error: native sort: List OF Unknown has no ordered element type while lowering assign s
FUNC firstTwo() AS List OF Integer
  RETURN collections::take([], 1)
END FUNC
  error: native collection packed payload does not support type 'Unknown' while lowering assign result while lowering while
LET s AS List OF Integer = collections::sort([]) TRAP(e)
  RECOVER [9]
END TRAP
  error: native collection packed payload does not support type 'Unknown' while lowering if while lowering while while lowering while while lowering while
```

- Observed: build failure in every position; the native messages carry no rule code or location.
- Expected: each program builds and prints `0` (`len` of the empty result), exactly as the same
  line with `LET e AS List OF Integer = []` substituted for `[]` does today — the declared type
  seeds `T` (type-inference rule 3; the templates topic's "expected result types").

Contrast (measured):

- `LET s AS List OF String = collections::append([], ["a"])` → `1 List OF String` (seed works:
  the registry unit test `resolved_parameter_type_infers_a_generic_position_from_the_call`
  proves "the expected return type seeds the unification" for this exact shape).
- `LET s AS List OF List OF Integer = collections::append([], [1])` → `1 List OF List OF Integer`.
- `LET s AS List OF Integer = collections::filter([], LAMBDA(v AS Integer) -> TRUE)` → `0`
  (the lambda's parameter fixes `T`, no seed needed).
- `LET e AS List OF Integer = []` then `collections::sort(e)`, `take(e, 1)`, `toSet(e)`,
  `distinct(e)` → all `0`.
- With no declared type anywhere (`io::print(toString(len(collections::sort([]))))`) the same
  internal errors appear; that is bug-1880 (no seed exists, so the call must be refused).

## Root Cause

Two places read the call's type from the *unseeded* argument types, so the seeded parameter type
`call_argument_expected_type` hands the literal never reaches the member instance:

1. `src/codegen/registry/lookup.rs:resolved_parameter_type` — the bug-989 comment is explicit:
   "the ARGUMENTS decide first, exactly as the call's own type is decided (the return-type oracle
   is never seeded)". The seed therefore refines only the *argument's* expected type. For a
   `Body::Mfb` member (`src/codegen/builtins/collections/func_sort.rs`:
   `Body::mfb_with_fast_path(BODY, "__collections_sort", ...)`, likewise `func_take.rs`,
   `func_drop.rs`, `func_chunks.rs`, `func_window.rs`, `func_distinct.rs`) the monomorphizer
   instantiates `__collections_sort` from the call's own resolved type — `T = Unknown` — so the
   body runs over `List OF Unknown` whatever the literal was lowered to (hypothesis for the exact
   site: `src/monomorph/lower/instantiate.rs` keys the instance on the unseeded argument types;
   confirm by printing the instance key for the `sort([])` call).
2. The shape pass's `type_of(call)` is likewise unseeded: `toSet([])` types `Set OF Unknown`, and
   `src/ir/shape` then rejects it against the declared `Set OF Integer` with
   `TYPE_BINDING_MISMATCH` — the declared type is used to *refuse* the call instead of to seed
   it. (`sort([])` escapes that check only because `List OF Unknown` is judged compatible with
   `List OF Integer` while `Set OF Unknown` is not with `Set OF Integer` — an inconsistency the
   fix should remove either way.)

`append` is immune because its native lowering (`gen_mutate.rs`) consumes the lowered argument
values, whose types *did* receive the seed, and has no separately instantiated body.

## Goal

- At every expected-type position in the inference table, a bare `[]` argument to a builtin
  generic whose `T` only the expected type can fix builds and behaves as the typed-binding
  contrast does: `LET s AS List OF Integer = collections::sort([])` prints `0`; same for `take`,
  `drop`, `chunks`, `window`, `distinct`, `toSet`, and the `MUT` assignment, `RETURN` and inline
  `RECOVER` forms.

### Non-goals (must NOT change)

- The bug-989 ordering: arguments decide first, the seed only breaks a tie or fills an
  unresolved variable. Do NOT let a declared union form re-type a concrete argument.
- bug-1880: a call with no expected type anywhere stays refused (with a located diagnostic);
  this doc does not make `io::print(toString(len(collections::sort([]))))` build.
- User templates: bug-226 ruled a type parameter appearing only in the return type is refused
  ("cannot infer template argument(s) `T` ... they appear only in the return type"); this doc
  concerns builtin members whose `T` *does* appear in a parameter the literal fills.

## Blast Radius

Measured with a typed `LET` (`/tmp/bughunt/infer/cases5.txt`, `tr1.mfb`, `u6.mfb`, `s2.mfb`):

- `collections::sort`, `take`, `drop`, `chunks`, `window` (`Body::Mfb`) — unlocated native error; fixed by this bug.
- `collections::distinct` (`Body::Mfb`) — located `TYPE_UNKNOWN_VALUE` about the body; fixed by this bug.
- `collections::toSet` — `TYPE_BINDING_MISMATCH` against the seed type; fixed by this bug.
- `collections::append`, `prepend`, `insert`, `set`, `getOr`, `repeat`, `replace`, `reduce` (seed or another argument fixes `T`) — build today; unaffected, regression guards.
- `collections::filter`, `transform`, `sortBy`, `groupBy`, `all`, `any`, `findIndex` with a typed lambda — build today; unaffected.
- `collections::get([], 0)` at `LET g AS Integer` — the seed (`Integer`) can bind `T` through the `T` return; today `TYPE_UNKNOWN_VALUE` blaming `g`. Same mechanism; fixed by this bug.
- `collections::zip([1], [])` at `LET s AS List OF Pair OF (Integer, String)` — `TYPE_BINDING_MISMATCH` "initializer type List OF Pair OF (Integer, Unknown), expected List OF Pair$Integer$String" (the seed could fix `B`; the message also leaks the mangled `Pair$Integer$String`); same mechanism as `toSet`, fixed by this bug. Untyped, `zip([1], [])` is the bug-1880 internal error ("bind p AS Pair$Integer$Unknown").
- `collections::sum([])`, `math::abs([])` at a typed LET — parameter overload sets, not type variables: bug-1882.
- Every other source-generic member (`grep -l "Body::mfb" src/codegen/builtins/*/func_*.rs`) that takes a `List OF T` — latent, same hazard, audit in Phase 1.

## Fix Design

Thread the seeded instantiation through: when `resolved_parameter_type` had to use the seed to
make a position fully known, the call's resolved type (the monomorph instance key and the shape
pass's `type_of`) must be computed from the same seeded bindings, not re-derived unseeded. One
owner of "the bindings for this call" (seeded exactly as rule 3 says, arguments first) that both
the argument lowering and the instance/result type read. Rejected: teaching each `Body::Mfb`
body to tolerate `Unknown` (it would run over an element type nothing chose); seeding the
return-type oracle first (bug-989 regression).

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] rt fixture with the typed LET / MUT / RETURN / RECOVER forms above, golden `0` per line;
      confirm it fails with the errors recorded here.
- [ ] Audit every `Body::Mfb` collection member for the same shape.

Acceptance: fixture fails; audit verdicts recorded.
Commit: —

### Phase 2 — the fix

- [ ] Compute the call's instance key / result type from the seeded bindings when the unseeded
      ones contain `Unknown`.
- [ ] Make the shape pass judge `toSet([])` against the seeded result, so `Set OF Unknown` vs
      `Set OF Integer` is never reported for a seedable call.

Acceptance: the Phase 1 fixture passes; contrast programs unchanged; bug-989's golden unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/test-accept.sh` and the collections golden gates; rerun all repros.

Acceptance: green; only the new fixture's goldens added.
Commit: —

## Validation Plan

- Regression test(s): the Phase 1 fixture; a monomorph unit test that a `sort([])` call with an expected `List OF Integer` instantiates `__collections_sort` over `Integer`.
- Runtime proof: the repro programs print `0`.
- Doc sync: `mfb spec architecture type-inference` rule 3 (state that the seed also decides the instance), `mfb man collections sort` example if one is added.
- Landing gate: `scripts/test-accept.sh`, the collections rt goldens.
- Full tier: the scheduled background run.

## Open Decisions

- Whether `LET g AS Integer = collections::get([], 0)` should build (it would raise ErrIndexOutOfRange at run time) or be refused as pointless — recommended: build, it is a legal program the spec's table accepts.

## Summary

The risk is in making one seeded binding set the single source of truth for argument lowering,
the monomorph instance key and the shape pass's result type without disturbing bug-989's
arguments-first ordering. `append` and every call another argument already fixes stay as they are.

## Outcome

- RED at the branch base: every form in the doc reproduces (sort/take/chunks/distinct/toSet/assign/RETURN/RECOVER); `collections::append` and the typed-`e` contrasts build.
- Cause note, measured against the code: the call's type for a `Body::Mfb` member is decided in the MONOMORPHIZER (`instantiate_function` / `bind_template`: the instance key `__collections_sort<T>`), not in `resolved_parameter_type` (that one only types the literal argument at IR lowering, after the instance is chosen); toSet and zip are `Body::Mfb` too, so the shape pass's `TYPE_BINDING_MISMATCH` disappears once the instance is the seeded one. One place fixes all of them.
- Fix: `src/monomorph/lower/instantiate.rs:bind_template` now takes the call's expected type; when the arguments leave a bound parameter partly `Unknown` (and every parameter is bound: a parameter only the return type names stays the bug-226 refusal) `bind_seeded` binds the template's return type against the expected type first and the arguments on top, and is used only if it decides every parameter without `Unknown`. Arguments still decide first (bug-989); a call with no expected type keeps the `Unknown` instance (bug-1880 untouched).
- Spec: `mfb spec architecture type-inference` rule 3.
- Existing goldens expected to move: `tests/rt-behavior/collections/flatten-inline-rt/golden/flatten_inline_rt.ir` only: line 31, `shows(collections::flatten([[], [], ["x"]]))`, is now the `#collections_flatten$String` instance typed `List OF String` instead of `#collections_flatten$Unknown` (the expected type `List OF String` comes from `shows`'s parameter), and the now-unused `$Unknown` instance function disappears. Measured by `grep -rl '\$Unknown"' tests --include='*.ir'` (this is the only golden naming an `$Unknown` instance) and by the failing `flatten_inline_rt.ir` diff in `scripts/test-accept.sh`; the program's `.run` is unchanged. Not regenerated here.
- Not fixed, filed: bug-2290 — a NATIVE generic member (`collections::get([], 0)` at `LET g AS Integer`, an `abi_inline` member) is still `TYPE_UNKNOWN_VALUE`: its call type comes from the registry return-type oracle over the argument types, not from a monomorph instance.
