> **Cause (coordinator, phase 54).** `monomorph/lower/types.rs:concrete_type` has arms for the collection and user types but none for `ParameterType::Stateful { base, state }`, so the state's `UserOf("Box", [String])` is never instantiated and the post-monomorph resolve cannot find `Box OF String`. Fix: recurse into `Stateful` (and a `RES` wrapper around it), instantiating base and state; the instantiated name must feed the overload mangling (bug-1200) consistently.

# bug-1924: a template record instantiation used as a `STATE` type (`STATE Box OF String`) is `SYMBOL_UNKNOWN_TYPE` at a parameter, return, thread worker view, collection element and record field, and works only at a local `RES` binding

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (valid program rejected with a wrong diagnostic)

Status: Fixed (bug-staging-73, agent B)
Regression Test: tests/rt-behavior/resources/bug1924_state_template_record_rt (was proposed as state-template-record-rt) — `TYPE Box OF T`, then `STATE Box OF String` on a parameter, a `AS RES fs::File STATE Box OF String` return, a `ThreadWorker … STATE Box OF String` entry, a `List OF RES fs::File STATE Box OF String` element and a record `RES` field; each reads back the owner's write
Found by: bug hunt 2026-11-11 (V)

A `STATE` type must be a copyable, defaultable record `TYPE`. A template record
instantiation (`Box OF String`, where `TYPE Box OF T`) is one. As a local
`RES f AS fs::File STATE Box OF String = …` binding it works: the state default-initializes,
and `f.state.item = "file"` then `io::print(f.state.item)` prints `file`. At every other
position a `STATE` clause can be written, the same type is refused with
`SYMBOL_UNKNOWN_TYPE` "Type `Box OF String` is not a built-in or top-level project type".
The error is usually reported twice. It is refused even when `Box OF String` is
instantiated elsewhere in the same program (`LET b AS Box OF String = Box["x", 1]`).

**Correct behavior:** a `STATE` clause naming a template record instantiation is
instantiated like any other use of that type. It is accepted at every `STATE` position
(parameter, return, local or top-level `RES` binding, thread parent view, thread worker
view, resource-plane element, collection element or map value, record field), and
`.state` reads and writes through it.

References:

- `mfb spec language resource-management` §15: "`T` must be a record `TYPE` that is
  copyable and defaultable … A union's member is a record `TYPE` in its own right and may
  be named." Nothing excludes a template record. §15 also lists "every position a clause
  can be written".
- `mfb spec language templates`: every used instantiation is resolved during compilation
  into a concrete declaration.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).
Project from `mfb init`, `src/main.mfb`:

```
IMPORT io
IMPORT fs
TYPE Box OF T
  item AS T
  hits AS Integer
END TYPE
FUNC mk() AS RES fs::File STATE Box OF String
  RES f AS fs::File STATE Box OF String = fs::openFile("/etc/hosts")
  f.state.item = "made"
  RETURN f
END FUNC
FUNC main AS Integer
  RES g AS fs::File STATE Box OF String = mk()
  io::print(g.state.item)
  RETURN 0
END FUNC
```

- Observed: `./src/main.mfb:7 error[2-201-0015 SYMBOL_UNKNOWN_TYPE]: type name could not
  be resolved — Type `Box OF String` is not a built-in or top-level project type.`
  (printed twice).
- Expected: builds and prints `made`.

Positions measured (each a separate program, same `Box`):

| Position | Result |
| --- | --- |
| local `RES f AS fs::File STATE Box OF String = fs::openFile(…)` | works (prints `file`) |
| local `RES t AS Thread OF Integer TO Integer STATE Box OF Integer = thread::start(…)` | works (`t.state.item = 41` reads back `41`) |
| parameter `rd(f AS fs::File STATE Box OF String)` | `SYMBOL_UNKNOWN_TYPE` |
| return `AS RES fs::File STATE Box OF String` | `SYMBOL_UNKNOWN_TYPE` ×2 |
| worker view `worker AS ThreadWorker OF Integer TO Integer STATE Box OF String` | `SYMBOL_UNKNOWN_TYPE` ×2 |
| element `MUT l AS List OF RES fs::File STATE Box OF String = []` | `SYMBOL_UNKNOWN_TYPE` |
| record field `f AS RES fs::File STATE Box OF String` | `SYMBOL_UNKNOWN_TYPE` |

Contrast: the same programs with a plain `TYPE Plain { item AS String }` in place of
`Box OF String` build and run.

## Root Cause

`src/monomorph/lower/types.rs:concrete_type` instantiates a type by structural recursion.
It has arms for `ListOf`, `SetOf`, `ResultOf`, `MapOf`, `MapEntryOf`, `ThreadHandle`,
`Func` and `UserOf`. It has no arm for `ParameterType::Stateful { base, state }` (or a
`RES` wrapper around one). That variant falls through `other => other.clone()`, so the
`UserOf("Box", [String])` inside the state is never instantiated. The post-monomorph
resolve pass then cannot find a type spelled `Box OF String`.

A local `RES` binding is immune because its clause is carried separately as
`HirStatement::Let { state_type, … }`, and `src/monomorph/lower/body.rs` concretizes that
`lowered_state` on its own before re-attaching it (the bug-671 comment there). A
parameter's separate `param.state_type` is concretized the same way in
`src/monomorph/lower/instantiate.rs:lower_function_inner`, but only for the *local's*
type. `param.type_` and `function.returns` go through `concrete_type`, which drops the
`Stateful` case.

## Goal

- `concrete_type` recurses into `Stateful { base, state }` (and any `RES`-wrapped
  element/field type that carries one), instantiating both `base` and `state`.
- Every row of the table builds and reads back the owner's write. Each produces at most
  one diagnostic when the state type is genuinely unknown.

### Non-goals (must NOT change)

- Non-template `STATE` types, and the `STATE` agreement rules (`TYPE_STATE_MISMATCH`,
  `TYPE_STATE_OPAQUE_NARROWING`).
- Overload mangling that spells the `STATE` clause (bug-1200, `src/monomorph/helpers.rs`).
  The instantiated state's mangled name must feed into it consistently.

## Blast Radius

- `src/monomorph/lower/types.rs:concrete_type` is the fix site. `template_view` in the same
  file has the same arm list (worth checking for the same gap).
- Imported-package template records cannot be exported open (`mfb spec language
  templates`), so only in-compilation templates are affected.

## Fix (bug-staging-73, agent B)

### Cause re-measured: the Cause note's arm is half of it

`concrete_type` had no `Stateful` (nor `Res`) arm, as the Cause note says; adding the arms fixed the nested positions (a collection
element, a map value, a record field: `types.rs:concrete_type`), measured with the new fixture's program before the second change: only the parameter, the
return and the worker view stayed `SYMBOL_UNKNOWN_TYPE`. Those carry their clause in a separate field (`HirParam::state_type`,
`HirFunction::return_state_type`; a top-level binding's `HirTopLevelBinding::state_type`), which `lower_function_inner` and `lower_binding` never ran through
`concrete_type` (the local binding's was, in `body.rs`, the bug-671 comment). The rule restored: every type position of a declaration is instantiated, the clause's
payload included, wherever the clause is carried. `template_view` (the inverse used for diagnostic spellings) got the same `Stateful` arm.

### Measured

- RED, main's compiler over the new fixture's program (`/tmp/main-dbg-target/release/mfb build -q`): five `SYMBOL_UNKNOWN_TYPE` "Type `Box OF String` is not a
  built-in or top-level project type", at the parameter, the return, the worker view, the record field and the collection element (the bug's table). With only the
  `concrete_type` arms the field and element errors were gone and the parameter, return and worker view remained; the top-level binding and the map value
  were measured after the arms (the map value then worked; the top-level binding needed `lower_binding`).
- GREEN: `tests/rt-behavior/resources/bug1924_state_template_record_rt` (golden `build.log` holds the program's output): the parameter, the return, the local
  `RES` binding, a collection element, a map value, a record field, a top-level binding, a worker view (`STATE Box OF String`) beside the parent view
  (`STATE Box OF Integer`) each read back what its owner wrote (`made changed element field mapped top=0 10 41`).
- Not fixed, filed: bug-2600 (overload sets over template-record parameters, `STATE`-distinguished ones included, never match: pre-existing, reproduced on main
  without any `STATE`), bug-2601 (a template parameter named only in a `STATE` clause is never bound). The bug-1200 non-goal (overload mangling that spells the `STATE`
  clause) is unchanged and unreachable for a template record until bug-2600 is fixed.

Spec: `language resource-management` (STATE type), `architecture monomorphization` (instantiation of a `STATE` clause).
