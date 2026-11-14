# bug-1568: `UNION Extra INCLUDES pkg::Shape` is unusable for the included members — bare `Circle` is `SYMBOL_UNKNOWN_TYPE`, a qualified `CASE pkg::Circle(c)` arm binds `c` as `Unknown`, and matching such a value at run time segfaults / raises "Allocation failed"

> **Cause (coordinator, phase 25, measured).** Rule: `mfb spec language types` §4.3: "Included members are reintroduced as members of the new union for construction and matching" (bare in the including file, qualified too; the spec example settles the Open Decision: bare stays).
> Place: `src/ir/lower/mod.rs` (type index `new`): `expanded_union_variants` resolves each `INCLUDES` through `union_decls`, built from the project's OWN HIR only; imported unions are folded into `variant_unions` afterwards, so `shapes.Shape`'s members never become `Extra`'s. Measured (`mfb build --ir`, main 57f6705b0e): `Extra.variants = [Tri]`; `LET ec AS Extra = shapes::Rect[..]` lowers to a bare `constructor` with no `unionWrap` (the `Tri` bind gets one), so the match reads an untagged record as a union: the crash.
> Fix: one include expansion over local AND imported unions, used by lowering's variant table, the verifier's `verify/types.rs:expanded_union_variant_names` and the resolver's member names (so the bare `Circle` resolves in the including file and `CASE shapes::Circle(c)` binds `c`). Each consumer stops expanding includes on its own.

Last updated: 2026-11-12
Effort: large (3h–1d)
Severity: HIGH
Class: Correctness (valid program rejected; unreported `Unknown`; memory-unsafe dispatch at run time)

Status: Fixed (bug-staging-44, bs44-agent-b)
Regression Test: tests/rt-behavior/packages/union-includes-imported-rt and its `.mfp` twin union-includes-imported-mfp-rt; tests/syntax/packages/union-includes-imported-invalid

Found by: bug hunt 2026-11-11 (D)

`mfb spec language types` §4.3 documents extending an imported union:

```basic
UNION ExtraShape INCLUDES shape::Shape
  Triangle
END UNION
LET c AS ExtraShape = Circle[radius := 10.0]   ' member included from shape::Shape
```

and: "Included members are reintroduced as members of the new union for construction and
matching. In the declaring package they are addressed like local types; importers address them
through the declaring package namespace, such as `extras::Circle[radius := 10.0]`."

Against a real source package none of that holds. In the including project the bare member
name does not resolve (the spec example itself is rejected). The qualified spelling
`shapes::Circle[…]` constructs and converts into `Extra`, and a `CASE shapes::Circle(c)` arm is
accepted by the exhaustiveness check — but the arm leaves `c` unbound (`c.radius` is `Unknown`,
reported only as "RETURN value does not have a known type"), and a program that avoids the
field read and only dispatches on the arm crashes at run time when the value is an included
member: `Segmentation fault` in one shape, `Allocation failed` (7-701-0001) in another, at the
call that performs the `MATCH`. The same `INCLUDES` within one file works (constructed through
a function call or a constructor, matched, fields read), and matching a `shapes::Shape` value
with `CASE shapes::Circle(c)` in the consumer works too — only the include of an *imported*
union is broken.

**The single correct behavior a fix produces:** the spec's contract — in the including file the
included members are addressable bare (and qualified), `CASE Circle(c)` / `CASE shapes::Circle(c)`
bind `c` as `shapes::Circle`, and the lowered union dispatch uses the same member tags for
included members as for local ones so matching never reads a wrong payload.

References:

- `mfb spec language types` §4.3 — the quoted contract and example.
- `mfb spec language pattern-matching` §9 — "each non-`ELSE` union case must bind one local".
- bugs/completed/bug-194 — the include-cycle fix (the include path exists; this is the
  imported-union case of it).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

`packages/shapes/project.json` (kind `package`, description set), `packages/shapes/src/lib.mfb`:

```
EXPORT TYPE Circle
  radius AS Float
  PUBLIC note AS String
END TYPE
EXPORT TYPE Rect
  w AS Float
  h AS Float
END TYPE
EXPORT UNION Shape
  Circle
  Rect
END UNION
EXPORT FUNC mkCircle(r AS Float) AS Circle
  RETURN Circle[r, "n"]
END FUNC
```

Consumer `project.json` with `"packages": [{ "name": "shapes", "version": "=0.1.0",
"source": "file:packages/shapes", "direct": true, "requiredBy": [] }]`, `src/main.mfb`:

```
IMPORT io
IMPORT shapes
TYPE Tri
  a AS Float
END TYPE
UNION Extra INCLUDES shapes::Shape
  Tri
END UNION
FUNC kind(e AS Extra) AS String
  MATCH e
    CASE Tri(t) : RETURN "tri"
    CASE shapes::Circle(c) : RETURN "circle"
    CASE shapes::Rect(r) : RETURN "rect"
  END MATCH
END FUNC
FUNC main AS Integer
  io::print("a")
  LET ed AS Extra = Tri[1.0]
  io::print("b")
  io::print(kind(ed))
  LET ec AS Extra = shapes::Rect[7.0, 1.0]
  io::print("c")
  io::print(kind(ec))
  LET ea AS Extra = shapes::mkCircle(3.0)
  io::print("d")
  io::print(kind(ea))
  RETURN 0
END FUNC
```

- Observed: builds clean; running prints `a`, `b`, `tri`, `c`, then
  ```
  Thread:   0x00000000
  Error:    7-701-0001
  Message:  Allocation failed.
  Location: src/main.mfb:23:13
  ```
  (exit 255; line 23 is `io::print(kind(ec))`). An earlier variant of the same program
  (fields read through `shapes::area(c)`) printed `0.00` for the circle's area and another
  variant segfaulted (exit 139) with no output.
- Expected: `a b tri c rect d circle`.

Compile-time symptoms of the same gap, each measured on this project:

1. Bare member names (the spec's own form): `LET e1 AS Extra = Rect[7.0, 1.0]` and
   `LET e2 AS Extra = Circle[radius := 10.0]` →
   `SYMBOL_UNKNOWN_TYPE: Type `Rect` is not a built-in or top-level project type.` (and `Circle`).
   A bare `CASE Circle(c)` arm is refused the same way.
2. Qualified arm binding: `CASE shapes::Circle(c) : RETURN c.radius` →
   `./src/main.mfb:12 error[2-203-0043 TYPE_UNKNOWN_VALUE]: RETURN value does not have a known type.`
   — nothing at the arm; with `RETURN shapes::area(c)` instead there is no diagnostic at all
   and the run prints `0.00` (an `Unknown` left unchecked reaching a call).

Contrast (works today):

- Same `INCLUDES` within one file (`UNION Extra INCLUDES Shape`): bare `Circle[…]`, a member
  returned from a function, `CASE Circle(c)` with `c.radius` → `3.00 5.00 7.00`.
- Consumer matching the *imported* union directly: `MATCH e` over `e AS shapes::Shape` with
  `CASE shapes::Circle(c) : … c.radius` → `rect 7.00`, `circle 3.00`.
- Construction and conversion into `Extra` compile (`shapes::Rect[…]`, `shapes::mkCircle(3.0)`
  as `Extra`); `kind(ed)` for the local member `Tri` dispatches correctly.

## Root Cause

Hypotheses, ordered by likelihood (not yet localized to one line):

1. Member identity for included members of an imported union is kept as the package-qualified
   spelling (`shapes.Circle`) in some tables and the bare `Circle` in others. The resolver
   registers only the consumer's own declarations and `pkg.Name` spellings
   (`src/resolver/resolution/types.rs:resolve_leaf`, bug-632 arm), so the spec's bare `Circle`
   never resolves (symptom 1). `src/ir/verify/env.rs:union_variants` /
   `expanded_union_variant_names` expand the include by name; if the expansion yields the
   package's *internal* member names while the arm is checked against the consumer-visible
   `shapes.Circle`, the arm passes exhaustiveness (no `TYPE_MATCH_PATTERN_MISMATCH` was
   reported) yet `checker_binds_pattern` / `lower::match_case_binding` finds no member of
   that name and leaves `c` unbound (symptom 2, the same "left unbound → `Unknown`" path as
   bug-1562).
2. At run time the union's variant tag table for `Extra` is built from the expanded member
   list in one order and the member-to-tag mapping used by conversion
   (`src/ir/lower/construct.rs:union_conversion`) or by `lower_match_compare` in another, so an
   included member's tag selects the wrong arm/payload layout — consistent with the local
   `Tri` arm working and the included members reading garbage (0.00 area, bad pointer →
   `Allocation failed`/segfault).
3. `src/ir/package.rs` (`prefix_package_symbols`, the `includes` rewrites at lines ~210/791)
   renames the included union's member spellings when the package is merged, after the
   consumer's `Extra` was lowered with the pre-rename spellings.

Confirm by dumping the IR (`mfb build` with the IR artifact) for `Extra` and `kind` and
comparing the variant names/tags in the union declaration, the conversion at `LET ec`, and the
match arms.

## Goal

- The spec example compiles: bare `Circle[radius := 10.0]` and `CASE Circle(c)` in the
  including file; the qualified forms keep working.
- `c` in `CASE shapes::Circle(c)` is typed `shapes::Circle`; `c.radius` reads correctly.
- Dispatch over an `Extra` holding an included member selects the right arm; no fault.
- A `MATCH` arm that names a member the union does not carry is still `TYPE_MATCH_PATTERN_MISMATCH`.

### Non-goals (must NOT change)

- Same-file `INCLUDES` (already correct); matching an imported union directly.
- "`INCLUDES` does not create subtyping": a `shapes::Shape` value is still not an `Extra`.
- Field visibility: `note` (PUBLIC) stays hidden from the consumer.

## Blast Radius

- Resolver type lookup for included members (`resolve_leaf`) — fixed (bare names in the
  including file).
- `ir::verify` union expansion + `match_case_binding` — fixed (arm binding).
- Union tag/variant tables for a union that includes an imported union — fixed (runtime).
- `.mfp` path: the same consumer against the *installed* `shapes.mfp` must behave identically
  (`tests/rt-behavior/packages/mfp-package-dependency-rt` shape) — add to the fixture.

## Fix Design

Pin one canonical member identity (the package-qualified nominal) for every included member
of an imported union at the point `Extra` is lowered, and derive the three consumers from it:
the resolver's visible-name set for the including file (adding the bare spelling as an alias,
per spec), the verifier's expanded variant set, and the codegen tag table. Add an IR verify
assertion that every `Match` arm over a union names a variant of the lowered union's tag table
(would have caught symptom 2 as a verifier error instead of an `Unknown`).

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the packages fixture (source `file:` dependency and `.mfp` twin) with the spec's bare
      forms and the qualified forms; expected output `tri rect circle` plus field reads.
- [ ] Dump IR for `Extra`/`kind`/`LET ec` and record which hypothesis holds.

Acceptance: fixture fails as observed; root cause pinned to a symbol.
Commit: —

### Phase 2 — the fix

- [ ] Canonical included-member identity; bare-name aliasing in the including file; arm binding.
- [ ] Verifier assertion for arm/tag-table agreement.

Acceptance: fixture passes on both dependency forms; same-file INCLUDES fixtures unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

Acceptance: only the new fixture's goldens are added.
Commit: —

## Validation Plan

- Regression test(s): the fixture above.
- Runtime proof: repro prints `a b tri c rect d circle`; field-read variant prints `27.00`.
- Doc sync: none expected (spec already states the contract); if bare aliasing is ruled out,
  §4.3's example and sentence must change instead.
- Landing gate: packages rt harness, match syntax harness, artifact gate.
- Full tier: scheduled background run.

## Open Decisions

- Whether the spec's bare `Circle` in the including file stays the contract (recommended: yes,
  it is written as the example) or the owner narrows it to the qualified spelling.

## Summary

Three symptoms, one mechanism: the included members of an imported union have no single
identity across resolver, verifier and codegen. The runtime fault is the dangerous part and
is why this is HIGH.

## Fix (bs44-agent-b, bug-staging-44)

Cause note confirmed by measurement (hypothesis 1/2 of this doc are superseded): lowering's
`TypeIndex::new` expanded `INCLUDES` over the project's own unions only, so `Extra`'s variant
table lacked `shapes.Circle`/`shapes.Rect`; with no `unionWrap` the MATCH read an untagged
record as a union. After the fix the repro (`/tmp/bs44-1568`, copied) prints
`a b tri c rect d circle`.

- **One expansion.** `src/ir/union_includes.rs:expand_union` — a union's members are each
  include's members (depth-first, declaration order, cycle-guarded on the DFS path as bug-194's
  walk was), then its own; an unknown include contributes nothing and clears `complete`. An
  imported union is a leaf (its `.mfp` row is already expanded). Every consumer walks through it
  over its own table of local AND imported unions, and each own walk is deleted:
  - lowering: `ir/lower/mod.rs:TypeIndex::new` (its `expanded_union_variants` is gone; local
    unions are now expanded after the imported types are folded in, so an included member's
    first owner — the union `shapes::Rect[..]` constructs into — stays `shapes.Shape`);
  - the verifier: `ir/verify/env.rs:TypeEnv::union_variants` (its `collect_union_variants` walk
    is gone) and `ir/verify/types.rs:expanded_union_variant_names`, both via
    `TypeEnv::expand_union`;
  - the shape pass's union table (`ir/shape/declarations.rs:Walker::new`, the same local-only
    walk — a fourth copy);
  - native codegen's tag order (`function_lowering/local_analysis.rs:expanded_nir_union_variants`);
  - the bare-name aliases below.
- **Bare members (the spec's form; the Open Decision is settled by §4.3's example).**
  `src/ast/included_members.rs:alias_included_members`, run by `ast::parse_project` right after
  the project's files are parsed: every member a project union includes from an imported union
  gets its bare leaf rewritten to the member's identity `<package>.<Name>` — the canonicalization
  the parser already does for `pkg::Leaf` — so the resolver, monomorphizer, lowering and verifier
  see one type and `CASE Circle(c)` / `CASE shapes::Circle(c)` bind `c` as `shapes.Circle`. It
  applies in each file that imports the member's package (where the qualified name resolves).
  A project type of the same name keeps the bare name, and two included members sharing a leaf
  are not aliased (ambiguous); in both cases the qualified spelling reaches the member, so no
  currently valid program changes meaning. The rewrite reuses `scope_privates`' type-position
  walker (`rewrite_file_type_names`); its tokenizer now keeps a package-qualified name
  (`pkg.Foo`) as one token, which it must (otherwise `shapes.Circle` would become
  `shapes.shapes.Circle`) — and which also stops a file's `PRIVATE TYPE Foo` from mangling the
  leaf of an imported `pkg::Foo` there.
- Not done here: a bare included member used as a member of ANOTHER local union's declaration
  is not aliased, because that walker never rewrites union member lines — bug-2030 (the same gap
  rejects a `PRIVATE TYPE` as a union member).
- Unchanged: same-file INCLUDES, matching an imported union directly, "INCLUDES creates no
  subtyping", PUBLIC field visibility (the original repro with `PUBLIC note` still builds and
  runs).

Docs: `mfb spec language types` §4.3 (the identity, where the bare name applies, its two
exclusions, the one expansion); `mfb spec language modules-and-packages` §13 (the one exception
to "a bare imported type is refused").

Regression tests (new fixtures; their own goldens seeded with `sync-goldens.sh target/release/mfb
'union-includes-imported*'`):
- `tests/rt-behavior/packages/union-includes-imported-rt` (source `file:` package) and its `.mfp`
  twin `union-includes-imported-mfp-rt`: bare and qualified construction (positional, named,
  function-returned), bare and qualified arms with field reads, a union that includes the
  including union (`More INCLUDES Extra`), and a direct match over `shapes::Shape`.
- `tests/syntax/packages/union-includes-imported-invalid`: a CASE naming a non-member is still
  `TYPE_MATCH_PATTERN_MISMATCH`; a `shapes::Shape` value is still not an `Extra`
  (`TYPE_BINDING_MISMATCH`).
- Unit: `ast::included_members::tests::an_included_imported_member_is_aliased_bare_unless_the_project_owns_the_name`.

Measured under the signed debugger: `bp kind` on the repro's `--debug -O0` build stops four
times and the run prints `tri`, `rect`, `circle` (no fault).

### Expected golden moves (coordinator regenerates)

None among existing goldens: the expansion yields the same members in the same order for every
union that includes only local unions, and the alias pass and lowering change only programs that
include an imported union (measured by `scripts/test-fast.sh --accept 'union-includes-imported*'`,
see the report).
