> **Cause (coordinator, phase 54).** `monomorph/lower/resolve.rs:resolve_imported_overload` returns `None` when no member matches, so the call keeps a bare target that is no export and is typed `Unknown`: the call rule is never reached. Fix: report the call rule's mismatch with the accepted signatures at that point; one diagnostic, no `TYPE_UNKNOWN_VALUE` cascade. Confirm the hypothesis in the doc first.

# bug-1492: a call no member of an imported overload set accepts reports only `TYPE_UNKNOWN_VALUE`, never the call rule's mismatch

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostic missing; root cause replaced by a downstream `Unknown`)

Status: Fixed (bug-staging-73, agent B)
Regression Test: tests/runtime/rt_imported_overload_no_match.rs (package `ov` exporting `pick(Integer)` and
`pick(String)`; importer `LET out AS Item = ov::pick(Item[1])`)

A call to an imported package's overload set whose arguments match no member is
reported only as `TYPE_UNKNOWN_VALUE` on the binding the call initializes (or as a
downstream argument mismatch naming `Unknown` when the call is itself an argument).
The call is never reported. The spec says the call rule reports it:
`./mfb spec architecture monomorphization` "No survivor": "an imported set [is] left to
`ir::verify`'s call rule, which still sees the bare name and names the accepted types
(`TYPE_CALL_ARITY_MISMATCH`, `TYPE_CALL_ARGUMENT_MISMATCH`)". The comment at
`src/monomorph/lower/resolve.rs:resolve_imported_overload` says the same.

**Correct behavior:** one `TYPE_CALL_ARGUMENT_MISMATCH`, placed at the call, that
names the argument types and every exported member of the set. Any `Unknown` left
behind comes from that reported error, so no `TYPE_UNKNOWN_VALUE` follows it (bug-937
class, `.ai/codegen-invariants.md` "Left unchecked in a type check means `Unknown`").

References:

- `./mfb spec architecture monomorphization` — overload selection, "No survivor".
- `./mfb spec language functions` — overloading; an exported set is resolved across the
  package boundary by the same rules.
- Found during plan-170 (open-template package spike), probe B3 in
  `planning/research/plan-170-open-template-packages.md`.

## Failing Reproduction

Measured on this tree (`target/debug/mfb`, HEAD `1c9ad0cfab`, macOS aarch64,
`MFB_HOME=<scratch>/home`):

`ov/project.json`: `{"name":"ov","version":"0.1.0","mfb":"1.0","kind":"package","description":"repro","sources":[{"root":"src","role":"main","include":["**/*.mfb"]}],"packages":[]}`

`ov/src/lib.mfb`:

```
EXPORT FUNC pick(value AS Integer) AS Integer
  RETURN value
END FUNC

EXPORT FUNC pick(value AS String) AS String
  RETURN value
END FUNC
```

`app/project.json`: an executable (`"entry":"main"`) with
`"packages":[{"name":"ov","version":"=0.1.0","source":"file:../ov","direct":true,"requiredBy":[]}]`

`app/src/main.mfb`:

```
IMPORT io
IMPORT ov

TYPE Item
  value AS Integer
END TYPE

FUNC main() AS Integer
  LET out AS Item = ov::pick(Item[1])
  io::print(toString(out.value))
  RETURN 0
END FUNC
```

`mfb build app`:

- Observed (exit 1, the only diagnostic):
  `main.mfb:9 error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined`
  `Initializer for binding `out` does not have a known type.`
- Expected: `TYPE_CALL_ARGUMENT_MISMATCH` at line 9 naming `(Item)` and the
  members `pick(Integer) AS Integer` and `pick(String) AS String`.

Contrast cases:

- A same-project overload set with the same members reports `TYPE_OVERLOAD_NO_MATCH`
  naming every member (`report_call_no_match`, bug-836). That rule is correct and
  must not change.
- `ov::pick(3)` and `ov::pick("x")` select their members and run correctly.
- The same gap appears when the set is made of a package's exported template
  instantiations (`identity$Integer`, `identity$String`) and the importer passes
  its own record (plan-170 probe "B3 importer Item vs closed set").

## Root Cause

Not yet localized past the selection step (hypothesis, ordered by likelihood):

1. `resolve_imported_overload` returns `None` on no survivor, so the call keeps
   its bare `binding.pick` target. That target is no export (the exports are
   `pick$Integer` / `pick$String`), so `expression_type` / the post-monomorph
   call rule finds no signature, types the call `Unknown`, and does not report it.
   The call rule the spec relies on is never reached with a signature list.
   To confirm: trace `ir::verify`'s call check for a target missing from the package's
   export table. A call to a package function that doesn't exist at all is refused
   earlier, by the resolver.
2. The resolver's visible-surface check (`install_package_type_names` inserts each
   `base` of a mangled `base$…` export) accepts the bare name, so nothing upstream
   reports it either.

## Goal

- The repro reports exactly one located `TYPE_CALL_ARGUMENT_MISMATCH` naming the
  argument types and every member, and no `TYPE_UNKNOWN_VALUE`.
- The same holds when the call is an argument (`toString(ov::pick(Item[1]))`): no
  `Unknown`-typed downstream mismatch is the sole report.

### Non-goals (must NOT change)

- Same-project `TYPE_OVERLOAD_NO_MATCH` (bug-836) and value-reference selection
  (`TYPE_OVERLOAD_AMBIGUOUS` / `TYPE_OVERLOAD_NO_MATCH` for an expected `FUNC` type).
- Selection of a matching imported member, the `.mfp` export table, mangled
  export names (bug-653).
- Do not silence the `TYPE_UNKNOWN_VALUE` without adding the root report.

## Blast Radius

- `src/monomorph/lower/resolve.rs:resolve_imported_overload` no-survivor path — fixed by this bug.
- bug-1493 (a lone exported template instantiation is not callable) also leaves an
  `Unknown` call to a bare imported base name. Its cause is different (a group of
  one is never rewritten) and it is fixed there. Once both are fixed, an argument
  that matches no member of a lone instantiation should get this bug's diagnostic.

## Fix (bug-staging-73, agent B)

### Hypothesis confirmed

Hypothesis 1 holds. `resolve_imported_overload` ended in `.ok()?` on a no-survivor selection, so the call kept its
bare target `ov.pick`, which is no export (`pick$Integer` / `pick$String`); the call typed `Unknown` and the call rule
(`ir::shape`) has no signature for a target that is no export. Measured (before the fix, `cargo test --release --test
rt_imported_overload_no_match`, the three no-match cases): the only diagnostic was `TYPE_UNKNOWN_VALUE` "Initializer
for binding `out` does not have a known type" (binding case), and `TYPE_CALL_ARGUMENT_MISMATCH` "Call to `toString` has
argument type(s) (Unknown)" (call as an argument and wrong count). Hypothesis 2 is the reason nothing upstream
reported it, as the doc says.

### The rule restored

A no-survivor selection of an imported set is reported where the members are still visible (the same place and the same
`report_call_no_match` a project set uses), in the call rule's own rules, as the spec has always said it is reported
(`architecture monomorphization`, "No survivor"): `TYPE_CALL_ARITY_MISMATCH` when no member takes that many arguments,
`TYPE_CALL_ARGUMENT_MISMATCH` otherwise, at the call, naming the argument types and every exported member
(`` `ov::pick(Integer) AS Integer` ``). The build stops at monomorphization (a reported monomorph diagnostic ends the
front end), so the `Unknown` call never reaches a later pass and `TYPE_UNKNOWN_VALUE` does not follow. An argument
whose type only the later checks can judge (an `Unknown` part, a lambda) still lets the rest of the program be checked
(`note_refusal_inputs`, as for a refused template call). Project sets keep `TYPE_OVERLOAD_NO_MATCH` (bug-836),
value-reference selection is untouched.

### Measured

- GREEN: `cargo test --release --test rt_imported_overload_no_match`: the binding case, the call-as-argument case
  and the arity case each report exactly one diagnostic (`error[` counted), located at the call (`main.mfb:9`), naming
  `(Item)` and both members; the matching-members control (`ov::pick(3)`, `ov::pick("x")` prints `3 x`) passes.
- No existing golden moves (see bug-1461's run: the 30 template fixtures; the imported-overload cases are runtime tests,
  which passed).

Spec: `architecture monomorphization` (No survivor).
