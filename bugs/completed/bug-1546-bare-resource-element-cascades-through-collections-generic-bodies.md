# bug-1546: one bare-resource `List OF fs::File` declaration cascades into repeated "In the body of `collections::…`" errors per call, and an unlocated one at line 1

> **Cause (coordinator, phase 41).** A bare resource element type is rejected once at the declaration (`TYPE_RESOURCE_REQUIRES_RES`), then every instantiation of a source-generic helper re-verifies its monomorphized body with that element type and repeats the rule (several copies per call, plus `zip`'s compiler-built `Pair OF (Integer, fs.File)` at line 1). Fix: a template instantiation whose type argument was already reported adds nothing (or one per call site), decided where the instance is verified — not by listing helper names. Likely the same front-end sequencing as 1544/1769 (an instance of an already-rejected type); check and share the mechanism.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Diagnostics quality (cascading, duplicated, unlocated)

Status: Fixed (bug-staging-60, agent B)
Regression Test: tests/syntax/resources/bare-resource-list-into-generic-helpers-invalid

Found by: bug hunt 2026-11-11 (C)

Declaring a list of a resource without the `RES` marker (`LET files AS List OF fs::File`) is
correctly `TYPE_RESOURCE_REQUIRES_RES` at the declaration. But every later call that passes
that list to a source-generic collections helper then reports the same rule again from inside
the helper's body — several identical copies per call site — and `collections::zip` adds one
more copy located at `src/main.mfb:1` (the file's first line, an `IMPORT`), about the
compiler-built `Pair OF (Integer, fs.File)` record. A program with one such declaration and
eight helper calls printed 30+ errors.

**The single correct behavior a fix produces:** the one mistake is reported once, at the
declaration (`./src/main.mfb:6`); calls that use the already-reported type add nothing (or, at
most, one diagnostic per call site, never duplicates and never at line 1).

References:

- `mfb spec language resource-management` (`src/docs/spec/language/15_resource-management.md`,
  bug-1330) — a bare resource element "is `TYPE_RESOURCE_REQUIRES_RES`", "decided by one check
  over the marked type".
- `mfb spec language threads` §the worker-in-collection rule — "The rule is reported once per
  offending declaration, by the check that types the collection" (the sibling contract for the
  same family).
- `mfb spec architecture monomorphization` (`12_monomorphization.md`, template-body
  diagnostics) — "Each emits the diagnostic once per site, at the call's line".

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, `mfb build`:

```
IMPORT io
IMPORT fs
IMPORT collections
FUNC main() AS Nothing
  RES a = fs::openData("alpha", "r")
  LET files AS List OF fs::File = [a]
  LET top = collections::take(files, 1)
  io::print(toString(len(top)))
END FUNC
```

- Observed (rule lines only; each is followed by its detail line):
  ```
  ./src/main.mfb:6 error[2-203-0082 TYPE_RESOURCE_REQUIRES_RES] … Collection element type `fs.File` is a resource; mark it `RES` …
  ./src/main.mfb:7 error[2-203-0082 TYPE_RESOURCE_REQUIRES_RES] … In the body of `collections::take`, instantiated by this call: Collection element type `fs.File` is a resource; …
  ./src/main.mfb:7 error[…same, 2nd copy]
  ./src/main.mfb:7 error[…same, 3rd copy]
  ./src/main.mfb:7 error[…same, 4th copy]
  ./src/main.mfb:7 error[…same, 5th copy]
  ```
- Expected: only the line-6 error.

With `LET z = collections::zip([1], files)` in place of `take`:

```
./src/main.mfb:6 error[2-203-0082 TYPE_RESOURCE_REQUIRES_RES] … Collection element type `fs.File` is a resource; …
./src/main.mfb:7 error[2-203-0082 TYPE_RESOURCE_REQUIRES_RES] … In the body of `collections::zip`, instantiated by this call: …
./src/main.mfb:1 error[2-203-0082 TYPE_RESOURCE_REQUIRES_RES] … Record `Pair OF (Integer, fs.File)` field `second` type `fs.File` is a resource; mark it `RES` (e.g. `handle AS RES fs::File`), …
```

The `main.mfb:1` diagnostic is about a record the user never declared, at a line that has
nothing to do with it. Measured counts for other helpers in one larger program: `groupBy` 8
copies at its line, `sortBy` 4, `partition` 3, `take` 5 (2 more at a second `take` call).

A related shape with a correctly marked list shows the same multiplication: with
`LET files AS List OF RES fs::File = [b, c, a]`,
`collections::groupBy(files, LAMBDA(f AS fs::File) -> fs::size(f) > 5, LAMBDA(f AS fs::File) -> f)`
(the identity `valFn` that `mfb man collections groupBy` recommends for "groups items by a key
and stores the original items") prints five `In the body of `collections::groupBy`` errors at
its line (four "Collection element type `fs.File` is a resource", one "binding `v` holds
resource `fs.File`") and nothing at the call itself. Whether `groupBy` should accept a
resource `V` (the bug-752 fixture covers only `groupBy(files, rank, rank)`) is an open
decision for the owner; either way the answer should be one diagnostic at the call, not five
from the body.

## Root Cause

Not pinned. The template body's own locals and parameters (`List OF T`, the `v` binding,
`Pair OF (A, B)` from the zip body) are re-checked by `check_declared_res_marker`
(`src/ir/verify/resources/mod.rs`) after instantiation with `T = fs.File`; each declaration
inside the body is a separate "declaration", so each reports, and `ir::verify`'s `emit`
relocates each to the call site — one per body declaration, which reads as duplicates. The
`Pair` record instantiated for `zip` has no source span, so its field check is reported at
line 1. Guess: the fix is to skip the bare-resource check for declarations inside an
instantiated template body (the instantiating argument's own declaration already carries
the error), and to never emit at a span-less compiler-made record.

## Goal

- Both programs print exactly the line-6 diagnostic.

### Non-goals (must NOT change)

- A genuine bare resource written inside a user template body still reports at that body
  line (once).

## Validation Plan

- Regression test: the proposed syntax fixture.
- Landing gate: syntax goldens per `.ai/testing-gates.md`.

## Fix (bug-staging-60, agent B)

A SEPARATE mechanism from bug-1544/1769 (those are a monomorphization refusal that stops the
front end; here monomorphization succeeds and `ir::verify` over the instantiated body repeats
a rule). Two defects, both where the instance is verified:

1. `src/ir/verify/env.rs:emit` relocates a body diagnostic to each instantiation site; the
   several declarations of one body that fail the same rule with the same detail each pushed
   their own copy at the same site (take: 5, groupBy: 8). The relocated diagnostic is now
   pushed once per `(rule, detail, file, line)`, the "once per site" the spec already states.
2. The prelude's `Pair`/`Partition` instantiations are compiler-made records with line-0 spans,
   hosted in the user's first file, so `check_type_declarations` reported their bare-resource
   fields at line 1. Monomorphization now marks an instantiation of a toolchain template
   (`HirTypeDecl::toolchain_origin`, from the template's declaring file being internal or the
   prelude), `LinkSpans::toolchain_types` carries it, and the field-level declaration rules
   skip such a record (its field types are type arguments checked where the user spelled them).

Result: the declaration line reports once; each helper call adds exactly one report at its own
line (the doc allows "at most one per call site"); nothing at line 1. A user template's body is
untouched. Not done: suppressing the one-per-call-site report entirely (that would need verify
to know the type argument was already reported, a new cross-pass fact).

Existing goldens that move: none (`grep -rl "In the body of" tests/*/*/*/golden/build.log` finds
only bug642-generic-builtin-error-at-call-invalid, which still passes).
