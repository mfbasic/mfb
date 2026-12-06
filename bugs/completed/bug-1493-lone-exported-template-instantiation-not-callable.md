> **Cause (coordinator, phase 54).** `monomorph/lower/resolve.rs:imported_overload_set` treats a sole export as 'no set' (right for a plain function, whose export is `f`), but a lone template instantiation is exported mangled (`identity$Integer`) so the call keeps the bare name and types `Unknown`. Fix: resolve through the mangled exports (a sole mangled export is a set of one), as for several.

# bug-1493: a package's one exported template instantiation is not callable: the importer's call types `Unknown` with no root diagnostic

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (a valid call is refused, and the root diagnostic is missing)

Status: Fixed (bug-staging-73, agent B)
Regression Test: tests/runtime/rt_imported_lone_template_export.rs (package `inst` with `EXPORT FUNC identity OF T`
used once in-package as `identity(5)`; importer `LET n AS Integer = inst::identity(3)` builds and prints `3`)

An `EXPORT FUNC f OF T` is exported once for each instantiation its own package makes
(`f$Integer`, `f$String`; the open template itself is never exported,
`./mfb spec language templates`). When the package makes **two or more**
instantiations, an importer's `pkg::f(3)` selects `f$Integer` through the imported
overload set and runs. When it makes **exactly one**, the same call is typed `Unknown`.
The only error is then `TYPE_UNKNOWN_VALUE` on the binding, or an argument mismatch
naming `Unknown`, and the call itself is never reported.

**Correct behavior:** a lone exported instantiation is called exactly as one member of
a two-member set is. `LET n AS Integer = inst::identity(3)` builds and prints `3`. A
call whose arguments don't fit it gets the imported set's no-match diagnostic (bug-1492).
The sibling contract: `collect_imported_functions` documents that "every export,
overloaded or not, is the signature that types a call to it" (bug-1039), and the
two-instantiation case below already does this.

This bug restores parity only. It does not decide whether a package should export the
instantiations its own call sites happen to make. That is an open design question
recorded in `planning/research/plan-170-open-template-packages.md` (Risks, R6).

References:

- `./mfb spec language templates` — no open template crosses a package boundary;
  concrete wrappers are the documented way to publish a template-backed API.
- `./mfb spec architecture monomorphization` — import call typing (`imported_call_return_type`,
  bug-1039) and imported overload selection.
- Found during plan-170, probes B2/B3 in `planning/research/plan-170-open-template-packages.md`.

## Failing Reproduction

Measured on this tree (`target/debug/mfb`, HEAD `1c9ad0cfab`, macOS aarch64,
`MFB_HOME=<scratch>/home`). Both projects use the manifest shape of bug-1492. The app
declares `{"name":"inst","version":"=0.1.0","source":"file:../inst","direct":true,"requiredBy":[]}`.

`inst/src/lib.mfb`:

```
EXPORT FUNC identity OF T(value AS T) AS T
  RETURN value
END FUNC

EXPORT FUNC useIt() AS Integer
  RETURN identity(5)
END FUNC
```

`mfb pkg info inst/inst.mfp` exports `FUNC useIt` and `FUNC identity$Integer`.

`app/src/main.mfb`:

```
IMPORT io
IMPORT inst

FUNC main() AS Integer
  LET n AS Integer = inst::identity(3)
  io::print(toString(n))
  RETURN 0
END FUNC
```

- Observed (exit 1): `main.mfb:5 error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined`
  `Initializer for binding `n` does not have a known type.`
- Expected: exit 0; the program prints `3`.

Contrast cases:

- Add `EXPORT FUNC useText() AS String` / `RETURN identity("a")` to the package. It
  then exports `identity$Integer` and `identity$String`, and the same importer builds
  and prints `3` (plus `text` for `inst::identity("text")`). Probe B3 asserts this.
- A lone plain `EXPORT FUNC f(x AS Integer)` keeps its bare name `f` (bug-653) and is
  called normally.
- With no in-package instantiation, `inst::identity(3)` is refused cleanly at the call
  with `SYMBOL_UNKNOWN_IDENTIFIER` "Package `inst` does not export `identity`." (probe B).

## Root Cause

`src/monomorph/lower/resolve.rs:imported_overload_set` treats only a base name with
≥2 exports as a set: "A sole export is no set — the call keeps its bare name". That
assumption holds for a plain function, whose sole export is named `f` (bug-653). It
fails for a template instantiation, whose sole export is the mangled `identity$Integer`.
The call keeps target `inst.identity`. `imported_call_return_type` then looks for an
export named exactly `identity`, finds none, and the call is typed `Unknown`.
The resolver accepted the bare name because `install_package_type_names` adds the
base of every mangled export to the package's visible surface, so nothing reports it.

## Goal

- The repro builds and prints `3`. The call is rewritten to `inst.identity$Integer`,
  the export the merge identity-prefixes.
- A lone instantiation called with a non-matching argument gets a located diagnostic
  (with bug-1492, the imported set's `TYPE_CALL_ARGUMENT_MISMATCH`), never an
  unreported `Unknown`.

### Non-goals (must NOT change)

- A lone plain export keeps its bare name and call path (bug-653's export-name
  stability).
- No open-template export, and no importer-side instantiation: an importer `Item`
  still cannot instantiate `identity` (plan-170).
- The `.mfp` format and export table contents.

## Blast Radius

- `imported_overload_set`'s `len() > 1` threshold — fixed by this bug, for the case
  where the lone export's name is not its base name.
- `imported_call_return_type` — already handles `name$Types`; unaffected once the
  call is rewritten.
- bug-1492 — the no-match diagnostic for imported sets. This bug's second goal
  depends on it.

## Fix (bug-staging-73, agent B)

### Cause confirmed; shared with bug-1492 only in the place it surfaces

Confirmed: `imported_overload_set` took only a group of ≥2 as a set, so a lone `identity$Integer` export kept the bare call
target `inst.identity`, which is no export, and the call typed `Unknown`. Measured before either fix (the two cases of
`rt_imported_lone_template_export`, run with `cargo test --release` on the tree before bug-1492's commit): the valid call
`inst::identity(3)` FAILED to build, and the non-matching `inst::identity("three")` reported only `TYPE_UNKNOWN_VALUE`
"Initializer for binding `n` does not have a known type".

The two bugs are two causes in one function pair, fixed separately, one commit each: bug-1492 (no report when no member
accepts) is `resolve_imported_overload`; this bug (a set of one is never resolved) is `imported_overload_set`.
`monomorph/lower/resolve.rs` is the one file both touch. They are not one fix: the filter of a set of one does not decide
what a no-match reports, and the no-match report does not make a lone instantiation resolvable. This bug's second goal (a
lone instantiation's mismatch is reported) needs both.

### The rule restored

A group is a set to resolve through when its members' export names are not the call's base name: a group of ≥2, or a sole
export whose name is mangled (`identity$Integer`: a template instantiation is exported mangled). A sole export under its own
name (a plain `EXPORT FUNC f`, bug-653) keeps its bare name and call path, as before. The call is then rewritten to
`inst.identity$Integer`, as it already was for a two-instantiation package; `imported_call_return_type` finds that export, so
the call types `Integer`. A value reference to the lone instantiation (`resolve_function_reference` shares
`imported_overload_set`) selects it the same way.

### Measured

- GREEN: `cargo test --release --test rt_imported_lone_template_export`: the bug document's importer builds and prints `3`;
  `inst::identity("three")` reports exactly one `TYPE_CALL_ARGUMENT_MISMATCH` at the call naming `(String)` and
  `` `inst::identity(Integer) AS Integer` ``, with no `TYPE_UNKNOWN_VALUE`.
- No existing golden moves: `scripts/test-accept.sh` over the 58 `tests/syntax` fixtures whose manifests name a package
  `source` (all pass), plus the imported-overload runtime binaries in the landing run.

Spec: `architecture monomorphization` (imported overloads across the package boundary; function-value reference set).
