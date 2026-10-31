# bug-1108: a by-field constructor that leaves out a field with no default reports errors about a `LET`/`MUT` binding the user never wrote

Last updated: 2026-10-31
Effort: small (<1h)
Severity: MEDIUM
Class: Other (diagnostics quality; regression from bug-1021)

Status: Fixed (bs25-agent-d)
Regression Test: `tests/runtime/rt_record_constructor_partial_fields.rs:undefaultable_unknown_and_positional_short_lists_are_still_refused` (first assertion now pins the constructor wording) and `tests/runtime/rt_record_constructor_partial_fields.rs:an_omitted_field_with_no_default_is_refused_once_at_the_constructor` (a RES, a union, a FUNC and a record-holding-a-resource field: one diagnostic each, at the constructor)

Found by the bug-staging-24 coordinator reviewing bug-1021, and placed in the next phase.

bug-1021 (owner decision) lets a by-field constructor leave fields out; an omitted field
takes the default an uninitialized `MUT x AS T` gets, by calling a synthesized function
whose body is `MUT <field> AS T` / `RETURN <field>` (`src/ir/lower.rs:omitted_field_default`),
so there is one definition of a type's default. For a field whose type has NO default, the
refusal then comes from that synthesized binding.

**The single correct behavior a fix produces:** one located diagnostic that says the
constructor leaves out field `f` of `Held`, whose type `RES fs::File` has no default, so
the field must be named; no message mentions `LET`, `MUT` or a binding.

## Cause (coordinator, bug-staging-25)

- Rule: a by-field constructor may leave out only a field whose type has a default; the refusal belongs to the CONSTRUCTOR and names the field (`mfb spec language types` §4 by-field constructor: "refused by the same rule as an uninitialized `MUT` of that type (`TYPE_MUT_REQUIRES_DEFAULTABLE_TYPE`), and the message names the field"). Keep that code; the message speaks of the constructor and the field, never of `LET`/`MUT`/a binding.
- Where it lives today: nowhere at the constructor. `src/ir/lower/construct.rs:omitted_field_default` synthesizes `MUT <field> AS T` for EVERY omitted field, and the verifier's `IrOp::Bind` arm (`src/ir/verify/ops.rs`, the RES-binding and uninitialized-`MUT` checks) refuses that compiler-made binding twice.
- Fix: the verifier's constructor check asks the one predicate (`TypeEnv::is_defaultable`) about each omitted field and reports once, at the constructor; the synthesized default binding is the compiler's own (it must never reach the user-binding rules), so neither `TYPE_RESOURCE_REQUIRES_RES` nor the binding-worded `TYPE_MUT_REQUIRES_DEFAULTABLE_TYPE` fires on it. The IR must say which fields were omitted (lowering knows); recognizing the synthesized function by its name is enumeration and is rejected.

## Reproduction (bug-staging-24 with bug-1021)

```
IMPORT fs

TYPE Held
  label AS String
  f AS RES fs::File
END TYPE

FUNC main AS Integer
  LET a = Held[label := "x"]
  RETURN 0
END FUNC
```

```
./src/main.mfb:9 error[2-203-0082 TYPE_RESOURCE_REQUIRES_RES]: resource must be bound with RES
               binding `f` holds resource `fs.File`; bind it with `RES`, not `LET`/`MUT`.
./src/main.mfb:9 error[2-203-0060 TYPE_MUT_REQUIRES_DEFAULTABLE_TYPE]: uninitialized mutable binding requires a defaultable type
               Mutable binding `f` cannot omit its initializer because type `RES fs.File` does not have a defined default value.
```

Main `76fbacb3e` (before bug-1021) reports one `TYPE_CONSTRUCTOR_ARITY_MISMATCH`.

## Where

The decision "this omitted field has no default" is made only by the verifier's
`src/ir/verify/resources.rs:is_defaultable` on the synthesized binding. A fix asks the same
predicate about the constructor's omitted field and reports it there, against the
constructor, before (or instead of) checking the synthesized function.

## Fix (bs25-agent-d, bug-staging-25)

- `IrValue::Constructor` carries `omitted`: the indices into `args` of the fields a by-field
  constructor leaves out. `src/ir/lower/construct.rs:lower_constructor_args` fills it (lowering
  knows); the binary codec encodes it under its own tag (24) only when non-empty, so every
  other constructor's bytes are unchanged; the IR JSON prints `"omitted"` only when non-empty.
- `src/ir/verify/compat.rs:check_constructor` asks `TypeEnv::is_defaultable` about each omitted
  field and reports `TYPE_MUT_REQUIRES_DEFAULTABLE_TYPE` once, at the constructor:
  "constructor `Held[...]` leaves out field `f`, whose type `RES fs.File` has no default; name it".
- `TypeEnv::field_default_functions` (collected with the closure counts, through the shared
  op-tree walker `visit_ops_values`) maps each function an omitted slot calls to its
  (constructor type, field index). `TypeEnv::is_field_default_binding` holds for a value-less
  binding in such a function only when every slot calling it is a field of exactly the binding's
  type — so the user-binding rules in the `IrOp::Bind` arm skip the compiler's own default
  binding, and a crafted package cannot use the marker to exempt any other binding (the
  constructor has already answered for that type). No function name is consulted.

Open for the owner: the rule code's registry headline is still "uninitialized mutable binding
requires a defaultable type" (it is the kept code's title, shared with the `MUT` rule); only the
detail line speaks of the constructor. Changing the headline is a registry change for every
`MUT` diagnostic too, so it was left as is.

Goldens expected to move: none. A scan of every committed `golden/*.ir` for a synthesized default
function (a parameterless function whose body is a value-less bind and a return) finds 0, and the
only build logs carrying `cannot omit its initializer` (`tests/syntax/types/mut-default-eligibility-invalid`,
`tests/syntax/types/types-declaration-shapes-invalid`) report user `MUT` bindings, which are unchanged.

## Round 2 (owner 2026-10-31)

Ruling: "If the current code isn't the correct error, make a new one." The refusal no longer reuses
`TYPE_MUT_REQUIRES_DEFAULTABLE_TYPE` (2-203-0060), whose headline speaks of an uninitialized
mutable binding. It has its own rule, `TYPE_CONSTRUCTOR_OMITS_UNDEFAULTABLE_FIELD` (2-203-0150,
registered in `src/rules/table/type_check.rs`, listed in `mfb spec diagnostics rule-codes`), headline
"a constructor leaves out a field whose type has no default", emitted from `check_constructor`
with the unchanged detail line. 2-203-0060 again means only the uninitialized-`MUT` rule. The
assertions in `tests/runtime/rt_record_constructor_partial_fields.rs` that pinned 2-203-0060 now
pin 2-203-0150; spec `language/04_types.md` names the new code. Goldens expected to move: none
(`grep -rl "leaves out field" tests` finds only the runtime test source, no golden build.log).
