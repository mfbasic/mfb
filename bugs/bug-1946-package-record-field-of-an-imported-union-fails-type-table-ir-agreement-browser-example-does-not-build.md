# bug-1946: a package exporting a record whose field is an imported UNION cannot be imported (`disagrees between the type table and the IR`); the browser example no longer builds

Last updated: 2026-11-14
Effort: medium (1h–2h)
Severity: LOW
Class: Correctness (valid package refused on import; documented example build fails)

Status: Open (behaviour fixed; regression test owed). Re-measured 2026-11-14 at 090201c9df with a fresh `cargo build --release`:
the three-project repro below imports and `app` builds, the same shape with `EXPORT ENUM Color` imports and builds, and
`examples/browser/app` builds by its README steps. The fix is bc014952d0 (`bug-907 follow-up: the type-table/IR agreement
compares both views as the table spells them`; it touched `src/binary_repr/reader/type_agreement.rs` and
`src/binary_repr/sections/type_table.rs`), which landed after this bug was filed against 57f6705b0e. That commit added no
test for a foreign union/enum field, so the doc stays open until the Regression Test below exists; then move it to
`bugs/completed/`. Severity lowered from HIGH (the failure no longer reproduces).
Regression Test: (proposed) tests/packages/ — a three-project fixture `pa` (exports `UNION Node`), `pb` (imports `pa`, exports `TYPE Wrap` with a field `node AS pa::Node`), `app` (imports both) builds and runs; plus a reader unit test in src/binary_repr/reader/type_agreement.rs for a record field spelled `pa.Node` in the IR whose table entry is a re-exported foreign union

Found by: bug hunt 2026-11-11 (d8)

A package `pb` that imports a package `pa` and exports a record type with a field whose
type is a **union** owned by `pa` (`node AS pa::Node`) builds without complaint, but
every consumer that imports `pb` is refused at `IMPORT pb` with
`IMPORT_PACKAGE_INVALID ... exported type `Wrap` disagrees between the type table and
the IR: type table Record([... ("node", "Node")]), IR Record([... ("node", "pa.Node")])`.
The same shape with a **record** field (`pa::Node` declared `EXPORT TYPE Node`) is
accepted, so the agreement check's "spell the IR as the table spells it" mapping covers
foreign records but not foreign unions.

The reference example `examples/browser` is exactly this shape (`fetch::LoadResult.document
AS dom::Node`, where `dom::Node` is `EXPORT UNION Node`), so the build the browser README
documents fails at step 3 (`mfb build examples/browser/app`) on a fresh checkout after the
packages are rebuilt as the README says. The check was added on 2026-11-12 by bug-907
(`git log --format='%h %s' -- src/binary_repr/reader/type_agreement.rs` →
`9ceddc2f24 bug-907: the reader refuses a package whose TYPE_TABLE and IR disagree`,
`bc014952d0 bug-907 follow-up: ... compares both views as the table spells them`), so this
is a regression introduced by that fix: the two views do agree, the comparison just spells
the union differently on each side.

**Correct behavior:** `pb.mfp` imports cleanly; `app` builds and prints `hi`; the browser
example builds by the steps its README gives.

References:

- `./mfb spec packages` (re-export of a dependency's type under its original identity,
  bug-390/bug-436): a type owned by an imported dependency and named in this package's own
  API is encoded as a foreign reference keyed by the bare name; the qualified spelling
  `pa::Node` and the bare spelling are interned under one key.
- `src/binary_repr/reader/type_agreement.rs` module doc (bug-907): the reader refuses a
  package only when "the two views of every exported declaration" are not "the same shape".
  Here both views name the same type.
- examples/browser/README.md "Building" (the documented three-step build that fails).
- bugs/completed/bug-907-package-ir-enum-disagreeing-with-type-table-wrong-tostring.md (the
  check whose spelling mapping this bug is a gap in).

## Failing Reproduction

mfb at HEAD 57f6705b0e (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Three
projects under `/tmp/bughunt/examples/r1/`:

`pa/project.json`
```json
{"name":"pa","version":"0.1.0","mfb":"1.0","kind":"package","description":"probe","sources":[{"root":"src","role":"package","include":["**/*.mfb"]}]}
```
`pa/src/lib.mfb`
```
EXPORT TYPE Leaf
  name AS String
END TYPE
EXPORT TYPE Two
  a AS Integer
END TYPE
EXPORT UNION Node
  Leaf
  Two
END UNION
EXPORT FUNC make(n AS String) AS Node
  LET r AS Node = Leaf[n]
  RETURN r
END FUNC
EXPORT FUNC nameOf(n AS Node) AS String
  MATCH n
    CASE Leaf(l)
      RETURN l.name
    CASE ELSE
      RETURN "two"
  END MATCH
END FUNC
```
`pb/project.json`
```json
{"name":"pb","version":"0.1.0","mfb":"1.0","kind":"package","description":"probe","sources":[{"root":"src","role":"package","include":["**/*.mfb"]}],
 "packages":[{"name":"pa","version":"=0.1.0","source":"file:packages/pa.mfp","direct":true,"requiredBy":[]}]}
```
`pb/src/lib.mfb`
```
IMPORT pa
EXPORT TYPE Wrap
  ok AS Boolean
  node AS pa::Node
END TYPE
EXPORT FUNC wrap(n AS String) AS Wrap
  LET w AS Wrap = Wrap[TRUE, pa::make(n)]
  RETURN w
END FUNC
```
`app/project.json`
```json
{"name":"app","version":"0.1.0","mfb":"1.0","kind":"executable","sources":[{"root":"src","role":"main","include":["**/*.mfb"]}],"entry":"main","targets":["native"],
 "packages":[{"name":"pa","version":"=0.1.0","source":"file:packages/pa.mfp","direct":true,"requiredBy":["pb"]},{"name":"pb","version":"=0.1.0","source":"file:packages/pb.mfp","direct":true,"requiredBy":[]}]}
```
`app/src/main.mfb`
```
IMPORT io
IMPORT pa
IMPORT pb
FUNC main()
  LET w AS pb::Wrap = pb::wrap("hi")
  LET n AS pa::Node = w.node
  io::print(pa::nameOf(n))
END FUNC
```

```
cd /tmp/bughunt/examples/r1
(cd pa && mfb build -q .) && cp pa/pa.mfp pb/packages/
(cd pb && mfb build -q .) && cp pa/pa.mfp pb/pb.mfp app/packages/
(cd app && mfb build -q . && ./build/app.out)
```

- Observed:
  ```
  Wrote package to ./pa.mfp
  uses pa - [Unsigned]
  Wrote package to ./pb.mfp
     1 | IMPORT io
     2 | IMPORT pa
     3 | IMPORT pb
       | ^
  ./src/main.mfb:3 error[2-201-0001 IMPORT_PACKAGE_INVALID]: imported package binary could not be read
                 Package `pb` type exports could not be read: failed to read './packages/pb.mfp': exported type `Wrap` disagrees between the type table and the IR: type table Record([("ok", "Boolean"), ("node", "Node")]), IR Record([("ok", "Boolean"), ("node", "pa.Node")])
  ```
- Expected: `Wrote executable to ./build/app.out` and the program prints `hi`.

Contrast (works): the same three projects with `pa` declaring `EXPORT TYPE Node` /
`name AS String` (a record, no union) — `app` builds and `pb`'s `Wrap` imports cleanly
(run first in the same directory before the union variant; `mfb pkg info pb/pb.mfp`
shows `pb` re-exports `UNION Node` with its own sigHash in the failing variant).

Also fails (same message, `("node", "Color")` vs `("node", "pa.Color")`): `pa` declaring
`EXPORT ENUM Color / Red / Blue` and `pb`'s field `node AS pa::Color`
(`/tmp/bughunt/examples/r2`, same commands). So the spelling gap covers every non-record
imported nominal in an exported record field; only imported records are mapped.

The real-world instance, from the repo's own README (fresh `.mfp` files; the
committed example tree has only git-ignored, stale MFPC-v2 `.mfp` copies):
```
rsync -a --exclude build examples/browser/ /tmp/bughunt/examples/src_copy/browser/
cd /tmp/bughunt/examples/src_copy/browser
(cd dom && mfb build -q .)
for p in fetch display; do cp dom/dom.mfp $p/packages/; (cd $p && mfb build -q .); done
cp dom/dom.mfp fetch/fetch.mfp display/display.mfp app/packages/
(cd app && mfb build -q .)
```
Observed:
```
./src/main.mfb:7 error[2-201-0001 IMPORT_PACKAGE_INVALID]: imported package binary could not be read
               Package `fetch` type exports could not be read: failed to read './packages/fetch.mfp': exported type `LoadResult` disagrees between the type table and the IR: type table Record([("ok", "Boolean"), ("document", "Node"), ...]), IR Record([("ok", "Boolean"), ("document", "dom.Node"), ...])
```
(`display.mfp`, whose exported API names `dom::Node` only in function signatures, not in
an exported record field, is accepted: a probe executable importing only `dom` and
`display` from the same fresh `.mfp` files builds — `/tmp/bughunt/examples/r3`,
`Wrote executable to ./build/r3.out`.)

## Root Cause

Hypothesis, ordered by likelihood (not confirmed by instrumenting the writer):

1. `src/binary_repr/reader/type_agreement.rs:table_spelling` rewrites an IR nominal
   `pa.Node` to the table's bare key only when `foreign` (the set of `FOREIGN_TYPE_KIND`
   entries) contains `Node`. For a foreign **record** the writer's
   `src/binary_repr/sections/type_table.rs:TypeTable::type_id` fallback emits a
   kind-12 foreign entry under the bare key, so the rewrite applies. For a foreign
   **union**, `mfb pkg info pb/pb.mfp` shows `pb` exporting `UNION Node` with its own
   sigHash (`Exports: ... UNION Node`), i.e. the dependency's union is materialised in
   `pb`'s table as a kind-2 union entry (its variants need table entries so a consumer
   can `MATCH` them), not as a kind-12 foreign reference. `table_spelling` then finds
   neither `pa.Node` in `entries` nor `Node` in `foreign`, keeps the qualified IR
   spelling, and the shapes differ by spelling alone.
2. Alternatively the writer does emit a kind-12 entry for the union but keyed under the
   qualified name, so `foreign_type_key("pa.Node")` matches nothing.

Either way the fix belongs in `table_spelling` (or in a shared "table key for an IR
nominal" helper the writer also uses): compare the two views under one spelling for
every nominal the package does not define, not only kind-12 entries.

## Goal

- The repro's `app` builds and prints `hi`; `examples/browser/app` builds by its README.
- The bug-907 check still refuses a package whose enum member order / record fields /
  union variants genuinely differ between the two views.

### Non-goals (must NOT change)

- The `.mfp` byte layout and the identity (owner, ABI hash) of re-exported foreign types
  (bug-390/bug-436).
- Do not loosen the check to "ignore nominal field types"; the comparison must still
  catch a field retyped between the two views.

## Blast Radius

- `src/binary_repr/reader/type_agreement.rs:table_spelling` — fixed by this bug.
- Any package exporting a record or union whose field names an imported union
  (`examples/browser/fetch` is the in-tree instance; `grep -rn 'AS [a-z]*::' examples/*/src
  packages/*/src` for others).
- Imported enums as record fields — not tested here; the same helper spells them, so
  the fix's test should cover `pa::Color` (enum) as well.

## Fix Design

Make `table_spelling` resolve an IR nominal the package does not define to the table
key the writer actually used, whatever the entry kind: look the bare name up in the full
`entries` set (not only in `foreign`) when the qualified name is absent, or have the
writer record the mapping it used. Add the three-project fixture as a regression test.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the three-project fixture (record field typed as an imported union, and as an
      imported enum) under tests/packages; confirm it fails with the message above.

Acceptance: the test fails for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Correct the spelling mapping in `type_agreement.rs`.

Acceptance: fixture builds and prints `hi`; bug-907's own tests still pass.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Rebuild `examples/browser` by its README and run the app's console path if any.
- [ ] Landing tier.

Acceptance: green.
Commit: —

## Validation Plan

- Regression test(s): the fixture above.
- Runtime proof: `examples/browser/app` builds from fresh `.mfp` files.
- Doc sync: none expected.
- Landing gate: `cargo test --test packages*` plus `scripts/test-accept.sh` package section.
- Full tier: scheduled background run.

## Summary

The bug-907 agreement check compares a foreign union field under two spellings and so
refuses every package that puts an imported union in an exported record. Risk is low and
concentrated in the spelling helper; the writer's layout is untouched.
