# bug-1126: `Point[]` (all-defaults record constructor) is rejected with an arity error

Last updated: 2026-10-26
Effort: small (≤1h)
Severity: LOW
Class: Compiler (type checker)

Status: Fixed (bug-staging-41, agent A)
Regression Test: tests/rt-behavior/types/record-constructor-all-defaults-rt;
`rt_record_constructor_partial_fields::undefaultable_unknown_and_positional_short_lists_are_still_refused`

## Cause (coordinator, bug-staging-41; premise replaced by the owner ruling)

**Owner ruling (2026-11-09), verbatim:** "[] should default all fields... this is important for nested Records and
the like. everything should be defaultable."

The rule: `T[]` is the by-field form with no names, so every field takes its default. It applies to records, generic
records, imported records and union-variant constructors alike, through the one place that decides positional vs
by-field. This reverses the bug-1021 coordinator review (9fb1be5de9, "`Ck[]` names no field, so it stays the
positional form with its arity error"); the proof for changing the pins that encode the old rule is this ruling.
Defaultability itself is NOT changed by this bug: a field whose type has no default (a function, a `Result`, a
resource, a thread, a union, a record holding one) is still `TYPE_CONSTRUCTOR_OMITS_UNDEFAULTABLE_FIELD`; the owner's
"everything should be defaultable" is filed separately by the coordinator.

bug-1021 (`19691be2c`) let a by-field record constructor name some fields and
give the rest their defaults, and documented on `mfb man types` that
"`Point[]` is the all-defaults `Point`". The empty form does not build:

```
TYPE Point
  x AS Integer
  y AS Integer
END TYPE

FUNC main() AS Nothing
  LET p = Point[]
END FUNC
```

→ `error[2-203-0024 TYPE_CONSTRUCTOR_ARITY_MISMATCH]: Constructor 'Point' has 0
argument(s), expected 2.` `Point[x := 5]` works (`y` is `0`).

**The correct behavior a fix produces:** `Point[]` builds and equals the
all-defaults `Point`, as the page says.

References:

- Found by the plan-125 B recheck (`types` topic), finding 2; probe
  `/tmp/plan-125-scratch/B-recheck/man-topic-types/proj_p3_defaults`.

## Fix (bug-staging-41, agent A)

### The rule restored

`is_by_field` (`src/ir/lower/construct.rs`) is the one classification point: a constructor is the by-field form
exactly when none of its arguments is positional, so an empty list is the by-field form with no names and every field
is filled with its default (bug-1021's `omitted_field_default`). Lowering (`lower_constructor_args`) and the shape pass
(`walk_expression`'s constructor arm) both ask it. Deleted: lowering's `!arguments.is_empty()` exception (bug-1021's
coordinator review) and the shape pass's private copy of the classification (it had the same exception). The arity
check (`check_constructor`) is untouched: lowering now hands it every field.

### Tests changed (proof: the owner ruling)

- `undefaultable_unknown_and_positional_short_lists_are_still_refused`: only its `Ck[]` assertion ("`Ck[]` names no
  field: it is positional and keeps the arity error") is disproved; it now asserts `Ck[]` gets no arity error. The
  `Held[...]` undefaultable row and the `Ck["a"]`/stray-name rows are unchanged.
- `tests/syntax/json/func_json_stringify_invalid/golden/build.log`: only the `json::JsonNull[]` block (line 7,
  `TYPE_CONSTRUCTOR_ARITY_MISMATCH` "Constructor `json.JsonNull` has 0 argument(s), expected 1.") is removed, by
  hand. No json contract needs it refused: `JsonNull` is `value AS Nothing` (spec `stdlib json`), `stringify` maps
  every `JsonNull` to `null`, and the line was a historical "old null shape" probe (b5cb72b51f).

### What `json::JsonNull[]` does now

It builds: `Nothing` is defaultable, so `json::JsonNull[]` is `json::JsonNull[NOTHING]`, and `json::stringify` of
it prints `null` (the new fixture's fifth line).

### Measured

- RED (main's compiler): the new fixture fails with 6 `TYPE_CONSTRUCTOR_ARITY_MISMATCH` (`Point[]`, `Line[]`, `Box[]`
  for `Box OF Integer`, `Circle[]` as a `Shape`, `json::JsonNull[]`, and `Point[]` in the comparison);
  `MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo test --release --test rt_record_constructor_partial_fields --
  undefaultable_unknown_and_positional_short_lists_are_still_refused` FAILED on the corrected assertion.
- GREEN: the fixture prints `0,0`, `0,0[]`, `0,0`, `circle 0`, `null`, `TRUE` (record, nested record, generic record,
  union variant, imported record, and `Point[] = Point[x := 0, y := 0]`); the same test by name passes.
- Defaultability unchanged (`/tmp/bs41a/r1126b`): `HoldsUnion[]`, `HoldsFile[]` (a `RES fs::File` field) and
  `HoldsFn[]` each still get `TYPE_CONSTRUCTOR_OMITS_UNDEFAULTABLE_FIELD` naming the field.
- `Ok[]` in `func_typesystem_ok_invalid` keeps its golden (`test-accept.sh … func_typesystem_ok_invalid`: passed).

### Goldens expected to move

Only `func_json_stringify_invalid/golden/build.log` (corrected by hand above, the disproved block only). No other
golden or Rust test carries a zero-argument constructor refusal
(`grep -rln "has 0 argument(s), expected" tests | xargs grep -l Constructor`: none left).

Spec: `language types` (the `Ck[]` sentence replaced by the rule). Man `types` already says "`Point[]` is the
all-defaults `Point`" and stays as written.
