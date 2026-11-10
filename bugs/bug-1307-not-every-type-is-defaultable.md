# bug-1307: not every type is defaultable: unions, functions, Results, resources and threads have no default

Last updated: 2026-11-09
Effort: large (design first)
Severity: MED
Class: Language design (owner direction)

Status: Open (NEEDS A DESIGN: the owner gave the direction, and the defaults below are not decided)
Regression Test: (proposed) per kind, `MUT x AS T` with no initializer and `Rec[]` with a field of that kind both build
and hold the decided default

**Owner direction (2026-11-09), from the bug-1126 ruling:** "[] should default all fields... this is important for
nested Records and the like. everything should be defaultable."

## Today

Spec `language types` §4.10 (`./mfb spec language types`, the defaultability predicate,
`src/ir/verify/resources/defaultability.rs:is_defaultable`):
- Defaultable: the scalars, `String`, `Nothing`, `Error`/`ErrorLoc`, every collection (its empty form),
  `AttributedString`, an `ENUM` (its first variant), and a record whose fields are all defaultable.
- NOT defaultable:
  - function and lambda types;
  - the internal fallible-result type;
  - resource-plane types (`RES`) and any `TYPE` wrapped as a resource handle;
  - `Thread` and `ThreadWorker`;
  - any `UNION`;
  - a recursive record cycle with no collection edge.

So `Rec[]` (bug-1126) and `MUT r AS Rec` are refused when `Rec` has a field of one of those kinds
(`TYPE_CONSTRUCTOR_OMITS_UNDEFAULTABLE_FIELD`, `TYPE_MUT_REQUIRES_DEFAULTABLE_TYPE`).

## What the owner must decide (one default per kind)

- `UNION`: the first declared variant, defaulted recursively (like `ENUM`)? A recursive union's first variant must
  then be non-recursive, or the default is infinite.
- Function/lambda types: a function that does what? (Raise? Return the result type's default?)
- Resources (`RES T`, `fs::File`, sockets...): a closed handle, raising `ErrResourceClosed` on use? Does dropping
  it free nothing?
- `Thread`/`ThreadWorker`: a handle to no thread? What do `join`/`send` do with it?
- A recursive record cycle with no collection edge: still refused, or broken at the cycle?
- The internal fallible-result type is not user-nameable. Confirm it stays out.

## Related

- bug-1126 (phase 22): `T[]` defaults every field that has a default today. That is the part of the ruling that
  needs no new defaults.
