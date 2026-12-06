> **Cause (coordinator, phase 51).** The map-literal arm in `ast/expr/mod.rs` reads the value type as `RES` + `parse_type_name` and never calls `parse_optional_element_state`, which the annotation path (`ast/expr/type_names.rs`) does. Fix: one value-type parser for both spellings, not a second copy of the rule.

# bug-1920: a `Map OF K TO RES R STATE T { … }` literal does not parse, so a map of stateful resources cannot be built from a literal, even an empty one

Last updated: 2026-12-05
Effort: small (<1h)
Severity: LOW
Class: Correctness (valid program rejected; parse-error cascade)

Status: Fixed (2026-12-05, bug-staging-70)
Regression Test: `tests/rt-behavior/resources/map-literal-stateful-resource-value-rt` (empty, constant-key and computed-key literals; prints `empty=0 set=5 fixed=5,6 computed=7,6`); `tests/syntax/resources/map-literal-state-mismatch-invalid`; `tests/syntax/resources/map-literal-state-requires-res-invalid`
Found by: bug hunt 2026-11-11 (V)

The spec lets a map value carry a resource's `STATE` (`Map OF K TO RES fs::File STATE
Cursor`, §15.6), and that works as a declared binding type. A map **literal** cannot spell
it. The literal's value type takes `RES` but not the `STATE` clause, so
`Map OF String TO RES fs::File STATE P {}` fails with five parse errors starting at
`STATE`. Without the clause, the literal's type is `Map OF String TO RES fs.File`, which the
stateful binding rejects with `TYPE_BINDING_MISMATCH`. A non-empty literal
(`{ "z" := f }` with a stateful `f`) is likewise unwritable. The only way to get such a map
is an initializer-less `MUT` (its default is the empty map).

The same value type is accepted everywhere else a type is written: a binding annotation, a
parameter (`tests/syntax/resources/resource-union-state-collection-valid`'s
`countMap(byId AS Map OF String TO RES Stream STATE PendingState)`), a list element, a
thread plane.

**Correct behavior:** `Map OF K TO RES R STATE T { … }` parses with the same value-type
grammar as `Map OF K TO RES R STATE T` in an annotation. Its type then equals the
annotated map's, so the empty literal initializes a stateful map binding and a non-empty
literal takes stateful resources whose `STATE` agrees.

References:

- `mfb spec language resource-management` §15.6: "A resource collection element may carry
  `STATE`. The `RES` element (or map value) takes a uniform `STATE T` clause folded into
  the element type — `List OF RES fs::File STATE Cursor`, `Map OF K TO RES fs::File STATE
  Cursor`".
- `mfb spec language grammar` `mapLit = "Map" "OF" type "TO" type "{" [ mapEntries ] "}"`.
  The grammar's `type` spells neither `RES` nor `STATE`, yet the parser accepts `RES` in
  this position, so the grammar text is behind too.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).
Project from `mfb init`, `src/main.mfb`:

```
IMPORT io
IMPORT fs
IMPORT collections
TYPE P
  n AS Integer
END TYPE
FUNC main AS Integer
  MUT c AS Map OF String TO RES fs::File STATE P = Map OF String TO RES fs::File STATE P {}
  RES f AS fs::File STATE P = fs::openFile("/etc/hosts")
  f.state.n = 5
  c = collections::set(c, "h", f)
  io::print(toString(collections::get(c, "h").state.n))
  RETURN 0
END FUNC
```

- Observed: `./src/main.mfb:8 error[1-102-0004 MFB_PARSE_UNEXPECTED_STATEMENT]: parser
  found an unexpected statement`, preceded by `MFB_PARSE_UNEXPECTED_TOKEN` "Expected `{`
  after map literal type." at `STATE`, two "Expected end of statement …", and
  `MFB_PARSE_EXPECTED_EXPRESSION`. That is five errors for one clause.
- Expected: builds and prints `5`.

Contrast (each measured):

- Dropping the clause from the literal
  (`… STATE P = Map OF String TO RES fs::File {}`) parses, but then fails
  `TYPE_BINDING_MISMATCH`: "Binding `c` has initializer type Map OF String TO RES fs.File,
  expected Map OF String TO RES fs.File STATE P."
- `MUT c AS Map OF String TO RES fs::File STATE P` with **no initializer** builds and prints
  `5`. The type itself is fine.
- `MUT a AS Map OF String TO RES fs::File = Map OF String TO RES fs::File {}` (stateless)
  builds.
- The same parse failure occurs for a `RES Thread OF Integer TO Integer STATE P` value
  type.

## Root Cause

`src/ast/expr/mod.rs` (primary-expression parser, the `Map OF` arm that calls
`parse_map_literal`) reads the value type as `match_keyword(Keyword::Res)` followed by
`parse_type_name()` and stops. The type-annotation path in
`src/ast/expr/type_names.rs:parse_type_name_inner` (the `Map OF K TO` arm) also calls
`parse_optional_element_state(second, value_res)` after the value type. The literal arm
does not, so `STATE` is left as the next token and `parse_map_literal` reports
"Expected `{`".

## Goal

- The map-literal value type accepts the same `[RES] type [STATE T]` as the annotation
  (call `parse_optional_element_state`, same `RES`-required rule).
- The repro builds and prints `5`. A literal whose element's `STATE` disagrees is
  `TYPE_STATE_MISMATCH`, as for `collections::set`.

### Non-goals (must NOT change)

- `Set OF RES …` stays refused ("A Set element cannot be a resource").
- `STATE` without `RES` stays a parse error, with the existing message.

## Blast Radius

- `src/ast/expr/mod.rs` map-literal arm is the fix site. It is the only collection
  literal that spells its element type (lists are untyped `[ … ]`, sets cannot hold
  resources).
- `mfb spec language grammar` `mapLit`/`type` productions should show the `RES`/`STATE`
  value form the parser accepts.

## Resolution (2026-12-05)

`src/ast/expr/type_names.rs:parse_collection_element_type` is the one parser of a
`[RES] type [STATE T]` element position; the `List` and `Map` annotation arms and the
`Map` literal all call it. Spec: `language grammar` (`elementType`, `mapLit`) and
`language resource-management` §15.6.

**One departure from the Goal.** A literal entry whose resource's STATE disagrees reports
`TYPE_MAP_VALUE_MISMATCH` ("Map value has type fs.File STATE P, expected RES fs.File
STATE Q"), not `TYPE_STATE_MISMATCH`. That is the existing check every map literal value
goes through, and the same answer the sibling literal and constructor give: a list literal
reports `TYPE_LIST_ELEMENT_MISMATCH` and a record constructor
`TYPE_CONSTRUCTOR_ARGUMENT_MISMATCH` for the same element (measured with the compiler
before this change). Giving only the map literal `TYPE_STATE_MISMATCH` would make it the
odd one out; changing all three is a diagnostics decision for the owner.

Goldens: only the three new fixtures' own.
