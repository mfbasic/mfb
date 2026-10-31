# bug-1022: a template call (`collections::merge`, any user `FUNC f OF T`) rejects a union variant where its `T` is the union, though the builtin collection members now accept it

Last updated: 2026-10-31
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness (language surface; follows owner decisions on bug-988/989)

Status: Fixed (bs25-agent-d, landed from bs25-agent-e)
Regression Test: `tests/rt-behavior/types/union-variant-template-call-rt` (the working calls, printing the wrapped/converted values, plus `addAll([], shapes)`), `tests/syntax/types/union-variant-template-call-invalid` (the refused orders), unit tests `codegen::registry::tests::unify_shapes::the_collection_is_the_bucket_wherever_it_is_written` and `::no_builtin_signature_puts_a_bare_variable_before_its_collection`

## Cause (coordinator, bug-staging-24)

- OWNER RULING 2026-10-18: template calls follow the SAME rules as builtin generic calls. The principle (owner): the final destination is the bucket: a value is fitted into the declared type it ends up in (a collection argument's element type for `append`-style members; the accumulator the callback declares for `reduce`, which is not an exception but the same rule); a member fits a union bucket (wrapped; a collection of members is converted), a union never fits a member bucket, and `T` is never widened to make a call fit.
- Applied to templates: a collection argument fixes `T` in ANY position (so `addTo(aShape, squares)` is an error and `addTo(aSquare, shapes)` / `addAll(shapes, squares)` work); an empty `[]` fixes nothing and `T` comes from the other arguments (`addAll([], shapes)` keeps working, as `user-generic-unknown-refine-rt` / bug-442 pins).
- Where: the template-instantiation inference in `src/monomorph/` (its own unifier, unchanged by bug-988/989). bs24-agent-h measured that the builtin binder as coded binds left-to-right, which differs from the principle only when a bare value precedes a collection (no builtin has that shape) and lacks the empty-list refinement.
- Fix: ONE binding rule both use: collection arguments bind `T` first, empty collections bind nothing, then bare values must fit (wrapped into a union `T`); templates call it instead of their own unifier. The doc's examples above that contradict this (`pick(aShape, squares)` vs `addTo`) follow the principle: the collection decides.
## Failing Reproduction

Measured by the coordinator on 2026-10-10, main 2f0052332 (`/tmp/main-dbg-target/release/mfb`).
`Shape` is `UNION Shape  Square  Circle`.

```
FUNC pick OF T(x AS T, xs AS List OF T) AS Integer
  RETURN len(xs)
END FUNC

FUNC both OF T(a AS List OF T, b AS List OF T) AS Integer
  RETURN len(a) + len(b)
END FUNC
```

| call | result |
|---|---|
| `collections::merge(shapeMap, squareMap, TRUE)` | `TYPE_CALL_ARGUMENT_MISMATCH`: "cannot infer template arguments from `Map OF String TO Square`" |
| `pick(Square[side := 2.0], shapes)` | `TYPE_CALL_ARGUMENT_MISMATCH`: "cannot infer template arguments from `List OF Shape`" |
| `both(shapes, squares)` | `TYPE_CALL_ARGUMENT_MISMATCH`: "cannot infer template arguments from `List OF Square`" |
| control: `collections::append(shapes, squares)` (builtin) | builds; prints `2` |

Expected: the three template calls build; `merge` and `both` convert the variant collection,
`pick` wraps the `Square`. `both(squares, shapes)`, `merge(squareMap, shapeMap, TRUE)` and
`pick(aShape, squares)` stay `TYPE_CALL_ARGUMENT_MISMATCH`.

## Related

- bug-988, bug-989, bug-990 (the builtin side, fixed). Reported by bs18-agent-j; reproduced by
  the coordinator.

## `reduce` with an empty initial value (follows the ruling)

`collections::reduce(xs, [], grow)` (`grow AS FUNC(List OF Integer, Integer) AS List OF Integer`)
was refused on main. Under the owner ruling ("the accumulator the callback declares for `reduce`,
which is not an exception but the same rule") it is accepted: `[]` fixes nothing,
`U = List OF Integer` comes from the callback, and the `[]` is fitted into that bucket
(coordinator, bug-staging-25 round 2). The shared rule exposed that `reduce`'s `Arg(1)` return
was typed as the literal's `List OF Unknown`; the rule is that an argument fitted into its
parameter's bucket HAS the bucket type, so `RegistryFunction::match_overload` resolves an
`Arg(n)` return to the instantiated parameter type whenever argument n was fitted
(`is_fitted_into`: converted to a union form, bug-989, or a less-informed form such as `[]`),
and echoes the argument verbatim otherwise (its `RES`/`STATE` spelling survives). `LET out =
collections::reduce(xs, [], grow)` types `out` as `List OF Integer` (fixture prints `reduce 3
last 6`, `reduceRight 3 first 6`).

The generic-record constructor inference keeps its positional field pairing here; inferring from
the NAMED field is bug-1136, a later phase.

## Implementation (bs25-agent-d, bug-staging-25)

- ONE binding rule: `src/codegen/registry/unify.rs:bind_arguments`. Arguments bind in three
  passes, each in argument order: structured parameters with a fully known argument (a
  collection fixes `T` in any position; between two collections the first fixes it), then
  bare values (a member fits a union `T` and is wrapped; a union never fits a member `T`),
  then arguments carrying `Unknown` (an empty `[]` fixes nothing; binds `Unknown` only when
  nothing else does). The `Var` arm's agreement now uses `refines` both ways (moved here from
  monomorph), so `pick([], rows)` still binds (`user-generic-unknown-refine-rt`, bug-442).
- Builtins: `RegistryFunction::match_overload` and `lookup.rs`'s generic argument-type
  resolution call `bind_arguments` (`Generic::Builtin`) instead of a left-to-right loop.
- Templates: monomorph's own unifier (`unify_type`, `refines`) is deleted.
  `src/monomorph/helpers.rs:bind_template_arguments` reclassifies template-parameter leaves
  (`with_vars`) and calls `bind_arguments` under `Generic::Template`; `bind_template`, the
  overload specificity check `most_specific` (now with the real union oracle, since a template
  can now accept a member where it could not before), and generic-record constructor
  inference all go through it. Lowering already wraps/converts at the instantiated parameter
  type (`pick$Shape` receives `unionWrap(aSquare)`).
- `Generic` carries only what differs between a registry signature and a template: leaf
  matching (registry `leaf_matches` vs declared-type identity), the template's kept `RES`
  marker (bug-752), and a template's refusal to instantiate a container parameter from an
  `Unknown` argument. Isolation (an ISOLATED FUNC is a FUNC, not the reverse) and the
  STATE-agnostic resource agreement (bug-427) are the builtin rules and now apply to templates.

Builtin calls: `reduce`/`reduceRight` with an `Unknown`-bearing initial value now select and
return the callback's accumulator type (above). Otherwise the order differs from the old left-to-right loop only for a bare
type variable before a structured parameter mentioning it, which is reduce/reduceRight alone
(`only_reduce_puts_a_bare_variable_before_its_structured_use`), and gives the same binding there
(`reduce_binds_the_same_accumulator_in_either_order`).

Goldens expected to move (measured, coordinator to regenerate): the `.ir` of eight fixtures, and
in each only the annotated result type of a builtin call whose `Arg(n)` argument is an empty
`[]` the other arguments typed, moving from `List OF Unknown` to the bucket type
(`is_fitted_into`, one overload binding): `rt-behavior/collections/empty-list-literal-argument-rt`
(`append`/`prepend`/`insert`), `rt-behavior/collections/func_collection_repeat` (`repeat`, `List
OF Float`/`String`/`Tree`), and `collections.repeat` in `rt-behavior/regex/regex-find-absence-rt`,
`regex-from-string-rt`, `regex-posix-classes-rt`, `regex-surface-parity-rt`,
`replace-empty-pattern-rt` and `rt-behavior/scope/global-init-calls-builtin-tables-valid`
(`List OF Integer`/`List OF Boolean`). Found by test-fast's `build_replay` shards; each diff
inspected line by line. `empty-list-literal-argument-rt` still prints its golden output. An
`append([], ["a", "b"])` binds both `append` forms, so it keeps `List OF Unknown` until the
expected type picks one (bug-550).

Earlier analysis: Goldens expected to move (coordinator to prove): none outside the two new fixtures, unless a
fixture's template call relied on the old rules in one of these ways: (a) a lone template's
failing call whose first-failing argument is now a different one (the message names the
argument that does not fit, e.g. `pick(aShape, squares)` now says "from `Shape`", not "from
`List OF Square`"); (b) a template given a plain FUNC where it declares an ISOLATED FUNC (now
`TYPE_CALL_ARGUMENT_MISMATCH` at binding). A grep of every template signature in src/, tests/,
examples/ and packages/ (`grep -rhoE "(FUNC|SUB) [A-Za-z_]+ OF .*" | grep -E "ISOLATED|Thread|RES|STATE"`)
found none of (b)'s shape.
