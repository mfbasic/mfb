# bug-1971: a `PRIVATE TYPE` cannot be named as a UNION member, even by a union in the same file — `SYMBOL_UNKNOWN_TYPE`, or, when another file has a PUBLIC type of that name, the union silently takes the other file's type

> **Cause (coordinator, phase 36).** Same cause and one fix as bug-2030 (the `Item::Type` arm of `src/ast/scope_privates.rs:rewrite_item_refs` leaves a UNION's member list un-renamed). The agent closes both docs from the one change; this doc's second program (a same-named PUBLIC type in another file) is the extra test.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; wrong declaration bound)

Status: Open
Regression Test: (proposed) tests/rt-behavior/scope/private-type-as-union-member-rt (program 1 prints `1`) and tests/rt-behavior/scope/private-type-union-member-shadows-public-rt (program 2 prints `1` with the PRIVATE_SHADOWS_PUBLIC warning only)

Found by: bug hunt 2026-11-11 (g4)

`mfb spec language modules-and-packages` says a `PRIVATE` top-level declaration "is scoped to its
own file … (the compiler renames each to a file-unique internal name before resolution)", and
"the `PRIVATE` one wins *within that file*" over a same-named PUBLIC one. Every type position in
the file follows the rename — a record field `a AS A`, `List OF A`, a parameter, a `MATCH`
arm — except a UNION's member list. A union member naming a file-PRIVATE type keeps the
un-renamed spelling, so:

1. with no other `A` in the project the member is `SYMBOL_UNKNOWN_TYPE` ("Type `A` is not a
   built-in or top-level project type"), even when the union itself is `PRIVATE` too;
2. when another file declares a PUBLIC `TYPE A`, the union binds **that** `A`, while the
   constructor `A[1]` and the `CASE A(a)` arm in the file use the PRIVATE one, producing four
   contradictory errors (`Binding v has initializer type A, expected AB`, `CASE A is not a
   member of UNION AB`, `does not cover A`, and a `toString(Unknown)` cascade).

**The single correct behavior a fix produces:** inside the declaring file, a union member (and
an `INCLUDES` entry) naming a PRIVATE type resolves to that PRIVATE type; both programs build
and print `1`.

References:

- `./mfb spec language modules-and-packages` — PRIVATE is file-local, renamed before resolution,
  and wins within its file.
- `./mfb spec language types` §4.3 — union members name concrete TYPE declarations.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

Program 1 (single file `src/main.mfb`):

```
IMPORT io
PRIVATE TYPE A
  x AS Integer
END TYPE
UNION AB
  A
END UNION
FUNC main() AS Nothing
  LET v AS AB = A[1]
  MATCH v
    CASE A(a) : io::print(toString(a.x))
  END MATCH
END FUNC
```

- Observed: `./src/main.mfb:6 error[2-201-0015 SYMBOL_UNKNOWN_TYPE]: … Type `A` is not a built-in or top-level project type.` (exit 1). Same with `PRIVATE UNION AB`.
- Expected: builds, prints `1`.

Program 2: program 1 plus `src/other.mfb` containing `TYPE A` / `y AS String` / `END TYPE`.

- Observed (exit 1): `TYPE_CALL_ARGUMENT_MISMATCH` (toString of Unknown, line 11),
  `TYPE_BINDING_MISMATCH` (`Binding v has initializer type A, expected AB`, line 9),
  `TYPE_MATCH_NOT_EXHAUSTIVE` (line 10), `TYPE_MATCH_PATTERN_MISMATCH` (`CASE A is not a member
  of UNION AB`, line 11), plus the expected `PRIVATE_SHADOWS_PUBLIC` warning.
- Expected: only the warning; builds, prints `1`.

Contrast (same HEAD): the PRIVATE type as a record field type (`TYPE H` / `a AS A`) and as
`List OF A` builds and runs (`/tmp/bughunt/gfuzz/n/pv2.mfb` prints `1`).

Programs: `/tmp/bughunt/gfuzz/n/pv1.mfb`, `pv3.mfb`, `/tmp/bughunt/gfuzz/n/mf/`.

## Root Cause

`src/ast/scope_privates.rs:rewrite_item_refs`, `Item::Type` arm, rewrites `type_decl.includes`
and every `type_decl.fields[*].type_name` through `rewrite_type_str`, but never touches
`type_decl.variants` (`src/ast/types.rs:TypeDecl::variants`, the `UnionVariant` list). The
union member keeps the source spelling `A` while the PRIVATE declaration was renamed to its
file-unique name, so resolution finds either nothing or the PUBLIC `A` of another file.
(The `MatchPattern::Union` arm in `rewrite_stmt` already renames the CASE pattern, which is
why program 2's arm and the union disagree.)

## Goal

- Both programs build and print `1`.

### Non-goals (must NOT change)

- A PRIVATE type named from *another* file stays unresolvable there.
- `PRIVATE_SHADOWS_PUBLIC` warning unchanged.

## Blast Radius

- `src/ast/scope_privates.rs:rewrite_item_refs` `Item::Type` — union `variants` — fixed by this bug.
- Template union members (`Box OF A` where `A` is PRIVATE) go through the same list; include
  one in the regression test.
