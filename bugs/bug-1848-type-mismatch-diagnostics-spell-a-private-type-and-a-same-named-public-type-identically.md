# bug-1848: type-mismatch diagnostics spell a file-scoped PRIVATE type and a same-named PUBLIC type identically ("has type Point, expected Point")

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Diagnostics

Status: Open
Regression Test: (proposed) tests/syntax/private/same-name-type-mismatch/ — PRIVATE `TYPE Point` in a.mfb, PUBLIC `TYPE Point` in b.mfb, a cross-file call passing one where the other is expected; the expected diagnostic text distinguishes the two

Found by: bug hunt 2026-11-11 (e7)

The spec lets two files declare a PRIVATE and a PUBLIC type (or enum, or union) of the
same name, and the type checker correctly refuses to pass one where the other is
expected. But the diagnostic renders both through `display_text`, which drops every
`#<hash>$` prefix, so the user reads a tautology:

```
Argument 1 for `showB` has type Point, expected Point.
```

Nothing in the message says which `Point` is which, that one of them is file-scoped, or
which file declares each. The same happens for enums (`has type Color, expected Color`)
and unions (`has type Shape, expected Shape`), and would for `TYPE_RETURN_MISMATCH`,
`TYPE_CONSTRUCTOR_ARGUMENT_MISMATCH` and any other message that prints two type names.

**Correct behavior:** when the two rendered names collide, the message disambiguates
them — e.g. `has type Point (PRIVATE, src/a.mfb), expected Point (src/b.mfb)` — or at
minimum appends a hint naming the files. A message with two distinct names stays as it is.

References:

- `./mfb spec language modules-and-packages` Visibility — two files may each declare a
  PRIVATE symbol of the same name; a PRIVATE beside a project PUBLIC of the same name is
  legal (with `PRIVATE_SHADOWS_PUBLIC`).
- `./mfb spec diagnostics` — diagnostics name the user's declaration, never the mangled
  symbol (bug-836, bug-1041 lineage).

## Failing Reproduction

mfb at HEAD 57f6705b0e (`/tmp/bughunt-target/release/mfb`), macOS aarch64,
`/tmp/bughunt/multifile/ptype1/`:

```
' src/a.mfb
PRIVATE TYPE Point
  x AS Integer
  y AS Integer
END TYPE
FUNC makeA() AS Point
  RETURN Point[x := 1, y := 2]
END FUNC
FUNC showA(p AS Point) AS String
  RETURN "A(" & toString(p.x) & "," & toString(p.y) & ")"
END FUNC

' src/b.mfb
TYPE Point
  label AS String
END TYPE
FUNC makeB() AS Point
  RETURN Point[label := "bee"]
END FUNC
FUNC showB(p AS Point) AS String
  RETURN "B(" & p.label & ")"
END FUNC

' src/main.mfb
IMPORT io
FUNC main() AS Nothing
  LET pa = makeA()
  LET pb = makeB()
  io::print(showB(pa))
  io::print(showA(pb))
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:5 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
                 Argument 1 for `showB` has type Point, expected Point.
  ./src/main.mfb:6 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
                 Argument 1 for `showA` has type Point, expected Point.
  ```
- Expected: the rejection (correct), with a message that tells the two `Point`s apart.

Same shape with `PRIVATE ENUM Color` / `ENUM Color` (`/tmp/bughunt/multifile/penum1`,
"has type Color, expected Color") and `PRIVATE UNION Shape` / `PRIVATE UNION Shape`
in two files (`/tmp/bughunt/multifile/puni1`, "has type Shape, expected Shape").

## Root Cause

`src/ir/shape/calls.rs` builds the text with `actual.name()` and `expected.name()`
(`ParameterType::name`, which for a user type returns the interned, mangled
`#<hash>$Point`); `src/rules/mod.rs:show_diagnostic` then passes the whole detail
through `crate::internal_name::display_text`, which strips every `#<hash>$` prefix
unconditionally. The demangling is right for one name (bug-1041's intent) but has no
notion of "two names that only differ in their prefix", so the message loses the only
distinguishing information.

## Goal

- A two-type diagnostic whose demangled names are equal is rendered with a
  disambiguator for each (declaring file, and `PRIVATE` where applicable).
- Diagnostics whose names differ are byte-identical to today.

### Non-goals (must NOT change)

- Exposing the `#<hash>$` spelling to users.
- The type-check result itself (the rejection is correct).

## Blast Radius

- `src/ir/shape/calls.rs` TYPE_CALL_ARGUMENT_MISMATCH (two sites, lines with
  `"Argument {} for `{callee}` has type {}, expected {}.{}"`) — fixed by this bug.
- Every other emitter that prints two type names (`TYPE_RETURN_MISMATCH`,
  `TYPE_CONSTRUCTOR_ARGUMENT_MISMATCH`, `TYPE_BINARY_OPERATOR_MISMATCH`,
  `TYPE_ASSIGNMENT_MISMATCH`, …) — same hazard; find with
  `grep -rn 'has type .*expected' src/ir/shape src/ir/verify`.
- `internal_name::display_text` — unchanged; the fix sits where two names meet.

## Fix Design

Add a helper (e.g. `internal_name::display_pair(a, b) -> (String, String)`) that
demangles both names and, when the results are equal but the inputs differ, appends a
qualifier derived from the mangled prefix: the hash maps back to a file path via the
project's file list (`scope_privates` computes `file_scope_hash(&file.path)`; keep the
map on the IR context), so the qualifier can be `Point (PRIVATE, src/a.mfb)`. Use it at
every two-name emitter. Rejected: emitting the hash itself — untypeable and unreadable.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the ptype1 fixture under `tests/syntax/private/`; its expected diagnostic
      text is the disambiguated form.
- [ ] Grep the two-name emitters listed above; record each in this file.

Acceptance: fixture fails on the message text only.
Commit: —

### Phase 2 — the fix

- [ ] Add the pair renderer and the hash→file map; switch the emitters.

Acceptance: fixture passes; all other syntax fixtures byte-identical.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Run the syntax tier; confirm no golden shifts outside the new fixture.

Acceptance: landing tier green.
Commit: —

## Validation Plan

- Regression test(s): the fixture above.
- Runtime proof: `mfb build -q /tmp/bughunt/multifile/ptype1` prints distinguishable names.
- Doc sync: none expected.
- Landing gate: `scripts/test-accept.sh` syntax tier.
- Full tier: scheduled background run.

## Open Decisions

- Exact qualifier wording — recommended `Point (PRIVATE, src/a.mfb)` / `Point (src/b.mfb)`.

## Summary

Correct rejection, useless message: blanket demangling erases the one bit that
differs. Risk is confined to message text.
