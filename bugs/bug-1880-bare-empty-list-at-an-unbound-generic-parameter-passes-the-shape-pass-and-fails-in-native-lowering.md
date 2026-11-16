# bug-1880: a bare `[]` at a generic parameter nothing else binds passes the shape pass as `List OF Unknown`, then dies in native lowering (`sort`, `take`, `drop`, `chunks`, `window`, `toSet`, `zip`), cascades to the wrong call (`get`, `filter`, `partition`), or instantiates a user template over `Unknown`

> **Cause (coordinator, phase 32).** Rule: spec type inference binds a type variable to `Unknown` only when no other argument binds it AND that result is then an error for a call, as bug-882 made an unannotated `LET x = []` ambiguous (owner decision 2026-10-05): a call whose resolved type variables are not fully known is a located shape error, never a lowering failure.
> Place: `src/ir/shape/expressions.rs:check_builtin_call` accepts `List OF Unknown` through `src/codegen/registry/unify.rs:bind_arguments`/`unify_at` (T := Unknown) and no check follows that the instantiation is fully known; `compat.rs:is_comparable_seen` and `shape/mod.rs`'s `Unknown => true` arms then let the `List OF Unknown` result satisfy every later check.
> Fix: after resolving a builtin call's type variables, a bare `[]` (or any argument whose type `contains_unknown`) that left a variable bound only to `Unknown` is ONE located error (reuse bug-882's unannotated-binding code and wording style; look for the existing code first), at the call. `len([])`, `isEmpty([])`, `typeName([])` stay accepted (doc: out of scope). Valid annotated programs lower byte-identically.
> Deletes: nothing.

> **Stopped (bs51 agent A, 2026-11-15): the rule changes a contract the doc does not settle.**
> A fix that refuses every call whose instantiation a not-fully-known argument leaves
> `Unknown` was written and measured (patch: `/tmp/bs51a-1880-stopped.patch`, 495 lines). It
> turns a committed, running program into a compile error:
> `tests/rt-behavior/collections/flatten-inline-rt` line 31,
> `io::print("s2: " & shows(collections::flatten([[], [], ["x"]])))`. The list literal types by its
> first element (`List OF List OF Unknown`, the same typing that makes bug-882 refuse
> `LET z = [[], ["x"]]`), so `T` binds `Unknown` and the program has run over the degenerate
> `flatten$Unknown` instance since plan-86 A3 (14aed9249d), which
> `mfb spec architecture monomorphization` documents as relied on ("the degenerate
> `flatten$Unknown` instantiation width-agnostic native ops rely on"). Under the doc's own Goal
> the call's expected type (`shows`' `List OF String` parameter) should fix `T` first, which is
> bug-1881, not done. Second observable move: `tests/syntax/collections/unannotated-empty-list-binding-invalid`
> (bug-882's fixture) goes from 4 errors to 1, because `LET sorted = collections::sort([])` is now
> refused in the monomorphizer, a stage that ends the build before the shape pass reports the
> other three bindings. Owner/coordinator choice needed: land bug-1881 (expected type seeds `T`)
> first, or rule that `flatten([[], [], ["x"]])` is refused (re-baselining that rt fixture) or
> that a list literal types by all its elements (which also changes bug-882's
> `[[], ["x"]]`).
>
> What the patch does, for whoever resumes: the rule lives in the TWO binders. (1) Native
> builtins, shape pass: `Selection::leaves_unknown` (`registry/descriptors.rs:match_overload`,
> any binding with `has_unknown_part`), `registry::resolved_call_leaves_unknown`
> (`lookup.rs`), and in `ir/shape/expressions.rs:check_builtin_call` one
> `emit_call_typed_unknown` "Call to `X` cannot infer template arguments from `T`." naming the
> first argument with an `Unknown` part that is not wholly `Unknown`, plus a consumer whose
> direct argument is such a call not reporting it again. (2) Source-generic builtins (sort, take,
> zip, distinct, toSet: these reach the shape pass already rewritten to an instance) and user
> templates: `monomorph/lower/instantiate.rs:bind_template` returns
> `TemplateBindFailure::Mismatch` (flatten's existing wording). (3) Generic records:
> `monomorph/lower/body.rs` constructor-field inference reports "Constructor `Box` cannot infer
> template arguments from …" and keeps the instantiation. Measured with it: every doc shape is
> one located error at the call; `append([], 1)` 1, `getOr([], 0, 7)` 7, `repeat([], 1, 3)` 3,
> `transform([], LAMBDA(v AS Integer) -> v + 1)` 0, `reduce([1, 2], [], grow)` 2,
> `len([])`/`isEmpty([])`/`typeName([])` and `LET b AS Box OF Integer = Box[[]]` accepted; the two
> new fixtures (`empty-literal-unbound-generic-invalid`, `-native-invalid`) RED on the old
> compiler and GREEN on the new; the probe over the 30 fixtures/examples containing a bare `[]`
> argument found only the two moves above. A `LET b = collections::get([], 0)` still also gets
> the binding's existing `TYPE_UNKNOWN_VALUE` cascade, as every refused call in a `LET` does
> today (`LET x = collections::get("s", 0)` measured the same on main).


Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (internal error reaches the user; diagnostic missing or mislocated; silent `Unknown` instantiation)

Status: Open
Regression Test: (proposed) tests/syntax/collections/empty-literal-unbound-generic-invalid (one fixture per shape below, golden build.log with a located rule code), plus a unit test beside `ir::shape::tests::literal_lists::an_unannotated_binding_of_an_untyped_empty_list_is_refused`

Found by: bug hunt 2026-11-11 (T)

`mfb spec architecture type-inference` ("Call arguments — the parameter type IS the expected
type", rule 3 and the bind order) says an empty `[]` at a generic parameter "fixes nothing: T
comes from the other arguments, and it binds T (to Unknown) only when no other argument does".
Nothing then refuses the call. The shape pass judges `List OF Unknown` compatible with every
parameter and every consumer (`Unknown flows through every predicate as permissive`), so a call
like `collections::sort([])` — whose only argument is the literal — is accepted and reaches
codegen with `T = Unknown`. What happens next depends on the member: a native lowering aborts the
build with an unlocated internal message, a source-generic body reports a `TYPE_UNKNOWN_VALUE`
about its own internals, the `Unknown` result leaks into the next call and is reported there, or
(user templates and generic records) the program simply runs over `List OF Unknown`. bug-882
(owner decision 2026-10-05) settled the binding form — `LET x = []` is ambiguous and must fail
with a located diagnostic — and explicitly left "a bare `[]` call argument with no expected type"
to a later doc. This is that doc. `collections::flatten([])` already shows the intended shape:
a located `TYPE_CALL_ARGUMENT_MISMATCH` ("cannot infer template arguments from `List OF
Unknown`").

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Each program is
`IMPORT io` / `IMPORT collections` and one `FUNC main() AS Nothing` holding the line shown
(probe projects under `/tmp/bughunt/infer/cases/<name>`).

Unlocated internal errors (no rule code, no file, no line; exit non-zero):

```
io::print(toString(len(collections::sort([]))))
  error: native sort: List OF Unknown has no ordered element type while lowering eval call io.print
io::print(toString(len(collections::take([], 2))))         ' same for drop, chunks, window
  error: native collection packed payload does not support type 'Unknown' while lowering assign result while lowering while
io::print(toString(len(collections::toSet([]))))
  error: native plan has no storage class for type 'Unknown'
io::print(toString(len(collections::zip([], [1]))))
  error: native collection packed payload does not support type 'Unknown' while lowering bind p AS Pair$Unknown$Integer while lowering while
```

Cascaded to the wrong call (the diagnostic names `toString`/`len`, not the `[]`):

```
io::print(toString(collections::get([], 0)))
  main.mfb:4 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: Call to `toString` has argument type(s) (Unknown), expected Integer, ...
io::print(toString(len(collections::filter([], LAMBDA(v AS Integer) -> TRUE))))
  ' same text — `len` of the filter result types Unknown, although len always returns Integer
io::print(toString(len(collections::partition([], LAMBDA(v AS Integer) -> TRUE).left)))
  ' same text — `.left` of the Partition types Unknown
```

Located, but about the member's own body, and with the annotated binding blamed:

```
io::print(toString(len(collections::distinct([]))))
  main.mfb:4 error[2-203-0043 TYPE_UNKNOWN_VALUE]: In the body of `collections::distinct`, instantiated by this call: Initializer for binding `item` does not have a known type.
LET g AS Integer = collections::get([], 0)
  main.mfb:4 error[2-203-0043 TYPE_UNKNOWN_VALUE]: Initializer for binding `g` does not have a known type.
  ' the binding IS annotated; the spec says the annotated form "takes the expected-type path"
```

Silently accepted and run over `Unknown` (user template, generic record):

```
FUNC k OF T(xs AS List OF T) AS Integer
  io::print("k sees " & typeName(xs))
  RETURN len(xs)
END FUNC
TYPE Box OF T
  items AS List OF T
END TYPE
...
  io::print(toString(k([])))        → k sees List OF Unknown / 0
  LET b = Box[[]]
  io::print(typeName(b))            → Box$Unknown
```

- Observed: the four behaviours above, by member.
- Expected: one located diagnostic at the call for every shape, the way
  `collections::flatten([])` is reported today (`TYPE_CALL_ARGUMENT_MISMATCH`: "Call to
  `collections::flatten` cannot infer template arguments from `List OF Unknown`") or the way
  bug-882 reports the binding (`TYPE_UNKNOWN_VALUE` asking for a type). Never an internal
  error, never a diagnostic on a downstream call, never a program that runs over
  `List OF Unknown` / `Box$Unknown` (a type no program can write).

The same results hold in every position the inference table lists, measured:

| position | sort/take | get |
| --- | --- | --- |
| plain expression statement | internal | cascade at `toString` |
| `LET s AS List OF Integer = collections::sort([])` | internal ("while lowering bind s AS List OF Integer") | `TYPE_UNKNOWN_VALUE` blaming `g` |
| `MUT s ... : s = collections::sort([])` | internal ("while lowering assign s") | — |
| `RETURN collections::take([], 1)` from `AS List OF Integer` | internal ("while lowering assign result while lowering while") | — |
| inline TRAP `LET s AS List OF Integer = collections::sort([]) TRAP(e) RECOVER [9] END TRAP` | internal ("while lowering if while lowering while ...") | `TYPE_UNKNOWN_VALUE` blaming `g` |

(The typed positions are also bug-1881: the spec says the declared type should seed `T` there.)

Contrast (works, bounds the bug): any other argument that fixes `T` —
`collections::append([], 1)` → 1 (bug-550), `collections::getOr([], 0, 7)` → 7,
`collections::repeat([], 1, 3)` → 3, `collections::transform([], LAMBDA(v AS Integer) -> v + 1)`
→ 0, `collections::reduce([1, 2], [], grow)` → 2, `collections::zip([1], [])`-style calls where the
other list is typed; a bound `LET e AS List OF Integer = []` passed to every member above; and
`collections::flatten([])`, which is refused with a located diagnostic.

## Root Cause

1. `src/ir/shape/expressions.rs:check_builtin_call` types the argument `List OF Unknown` and asks
   `builtins::resolve_call_return_type_with_kinds` / the registry's selection, which accept it:
   `src/codegen/registry/unify.rs:bind_arguments` sorts a `contains_unknown` argument into the
   last pass and `unify_at` binds `T := Unknown` when nothing else bound it (the spec's "binds T
   (to Unknown) only when no other argument does"). No check follows that the instantiation is
   fully known — the analogue of bug-882's `contains_unknown` test on an unannotated binding is
   missing for a call's resolved type variables.
2. `src/ir/shape/compat.rs:is_comparable_seen` and `src/ir/shape/mod.rs` (the
   `ParameterType::Unknown => true` arms) make `Unknown` compatible with everything, so the call's
   `List OF Unknown` result also satisfies `LET s AS List OF Integer`, `RETURN`, and an
   assignment; the shape pass has no reason to stop.
3. Lowering then meets `Unknown` where a concrete element kind is required:
   `src/codegen/collection/assign/builder_inplace_sort.rs` ("native sort: {list_type} has no
   ordered element type"), `src/codegen/collection/layout/builder_collection_layout/construct.rs`
   ("native collection packed payload does not support type"), `src/target/shared/plan/lower.rs`
   ("native plan has no storage class for type") — each a `Err(format!(..))` with no source
   location. A source-generic member (`src/codegen/builtins/collections/func_distinct.rs`,
   `func_take.rs`: `Body::Mfb`, instantiated per call by the monomorphizer) is instantiated over
   `T = Unknown` and either reports its own body (`distinct`) or hits the native layer inside it
   (`take`/`drop`/`chunks`/`window`: "while lowering while"). A result-typed member (`get`'s `T`,
   `filter`'s `List OF T`, `partition`'s `Partition OF T`) leaks `Unknown` into its consumer,
   whose own check (`toString`, `len`) is the one that fires.
4. User templates and generic records go through `src/monomorph` with the same `T = Unknown`
   binding and no refusal, so `k([])` and `Box[[]]` compile and run (hypothesis for the exact
   site: the template-argument inference in `src/monomorph` binds `Unknown` like
   `bind_arguments` does and never consults `contains_unknown`; confirm by instrumenting the
   instantiation of `k`).

`flatten` is immune because its parameter is `List OF List OF T` and the inference refuses to
match `List OF Unknown` against a nested pattern (the located message above).

## Goal

- Every call whose generic instantiation still contains `Unknown` after binding all arguments
  (and, per bug-1881, the expected type) is refused by the shape pass with one located
  diagnostic at the call: reuse `TYPE_CALL_ARGUMENT_MISMATCH` with `flatten`'s wording ("cannot
  infer template arguments from `List OF Unknown`") or `TYPE_UNKNOWN_VALUE` with bug-882's
  ("declare the ... type"); say which in the fix.
- No `native ...` lowering error for any of the calls above; no downstream `toString`/`len`
  diagnostic; no `List OF Unknown` / `Box$Unknown` at run time.

### Non-goals (must NOT change)

- Calls where another argument fixes `T` (`append([], 1)`, `getOr([], 0, 7)`, `reduce(xs, [], f)`)
  keep compiling and keep their results — bug-550's and the bind-order rule's territory.
- The native lowering checks themselves stay as the last line of defence; do NOT fix by
  teaching `builder_inplace_sort` etc. to accept `Unknown` or to silently pick `Integer`.
- `flatten([])`'s existing diagnostic (only its wording may be unified with the new one).
- bug-882's binding rule and its test.

## Blast Radius

Measured with a bare `[]` as the only type-bearing argument (`/tmp/bughunt/infer/cases1.txt`):

- `collections::sort`, `take`, `drop`, `chunks`, `window`, `toSet`, `zip` (both lists or one) — unlocated internal error; fixed by this bug.
- `collections::get`, `filter`, `partition` — accepted, `Unknown` result reported at the consumer; fixed by this bug.
- `collections::distinct` — located `TYPE_UNKNOWN_VALUE` about the member's own body; fixed by this bug (reported at the call, about the argument).
- `collections::findIndex([], LAMBDA ... -> TRUE)`, `all`, `any`, `transform`, `sortBy`, `groupBy`, `forEach`, `reduce`, `reduceRight`, `contains`, `find`, `mid`, `set`, `insert`, `removeAt`, `prepend`, `repeat`, `replace` — compile and run (the lambda's parameter type or a value argument fixes `T`, or the result does not depend on it); unaffected. Whether a call whose `T` is fixed only by a lambda parameter should stay accepted is a design question the fix should state, not change.
- User template `k OF T(xs AS List OF T)` called `k([])`; generic record `Box OF T` built `Box[[]]` — silently instantiated over `Unknown`; fixed by this bug.
- `collections::sum([])`, `math::abs([])` and the other parameter-overload sets — the same `Unknown` but a different mechanism (overload selection, not a type variable): bug-1882.
- `encoding::utf8Decode([])` — bug-1823; `tcp::write(s, [])` — bug-1821 (monomorphic parameter, run-time header check): unaffected by this fix.
- `len([])`, `isEmpty([])`, `typeName([])` — accepted today (`typeName([])` prints `List OF Unknown`); out of scope, note for the owner.

## Fix Design

Add the call-site analogue of bug-882's rule in the shape pass: after builtin overload selection
(`check_builtin_call`) and after user-template argument inference, if the resolved instantiation
(`substitute(param, bindings)` for every generic position, and the result type) still
`contains_unknown`, emit one located diagnostic at the call and type the call `Unknown` via
`emit_call_typed_unknown` so nothing downstream reports again. Do the same for a generic record
constructor whose type arguments resolve to `Unknown`. Lowering is not touched.

Rejected: special-casing each native lowering to produce a located error (the location is gone
by then, and it leaves the silent template instantiation); defaulting `T` to `Integer`
(contradicts the owner's bug-882 ruling that an element-less empty literal is ambiguous).

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] `tests/syntax/collections/empty-literal-unbound-generic-invalid`: `sort([])`, `take([], 1)`,
      `toSet([])`, `get([], 0)`, `distinct([])`, `k([])`, `Box[[]]`, each expecting one located rule
      code at its line. Confirm the fixtures fail today for the reasons above.
- [ ] Complete the blast-radius audit over every `Body::Mfb` and native generic member
      (`grep -l "List OF T\|Set OF T\|Map OF K" src/codegen/builtins/*/func_*.rs`).

Acceptance: the fixtures fail with the unlocated / cascaded output recorded above.
Commit: —

### Phase 2 — the fix

- [ ] Shape-pass refusal for a resolved instantiation containing `Unknown` (builtin generic, user
      template, generic record constructor).
- [ ] Keep `flatten`'s wording or unify it with the new one; update
      `src/docs/spec/architecture/22_type-inference.md` rule 3 / bind-order prose to say what
      happens when `T` binds to `Unknown` (today it only says it does).

Acceptance: Phase 1 fixtures pass; the contrast programs still build and print the same values.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Rerun every reproduction above; run `scripts/test-accept.sh` and the syntax golden gate.

Acceptance: landing tier green; only the new fixtures' goldens are added.
Commit: —

## Validation Plan

- Regression test(s): the Phase 1 fixtures; a unit test in `ir::shape::tests` for the resolved-instantiation check.
- Runtime proof: `k([])` no longer builds; `k([1])` still prints `k sees List OF Integer`.
- Doc sync: `mfb spec architecture type-inference` (rule 3 / bind order) and `mfb spec diagnostics rule-codes` if a new code is minted.
- Landing gate: `cargo test --test syntax_goldens` (or the project's syntax gate), `scripts/test-accept.sh`.
- Full tier: the scheduled background run.

## Open Decisions

- Which code: `TYPE_CALL_ARGUMENT_MISMATCH` (flatten's) vs `TYPE_UNKNOWN_VALUE` (bug-882's). Recommended: `TYPE_CALL_ARGUMENT_MISMATCH` with flatten's wording, so a call and a binding keep distinct codes.
- Whether `len([])` / `isEmpty([])` / `typeName([])` should also be refused (they are harmless today). Recommended: leave as-is, document.

## Summary

The risk is in the shape pass: the refusal must fire exactly when the instantiation is left
with `Unknown` after every argument and the expected type have had their say (bug-1881), and
never for calls another argument already fixes. Lowering, the native checks, and bug-882's
binding rule are untouched.
