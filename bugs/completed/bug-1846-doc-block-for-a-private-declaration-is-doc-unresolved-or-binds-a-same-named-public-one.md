# bug-1846: a DOC block for a PRIVATE declaration is `DOC_UNRESOLVED`, or silently binds a same-named PUBLIC declaration in another file

> **Cause (coordinator, phase 36).** Rule: every reference in a file to a PRIVATE declaration follows the file-scoped rename, a DOC header included (`mfb spec language documentation`: a DOC block may name a non-exported declaration).
> Place: `src/ast/scope_privates.rs:rewrite_item_refs` ends with `Item::FuncAlias(_) | Item::Doc(_) => {}`: a DOC header's name is never renamed, so it resolves by its source spelling (unknown, or a same-named PUBLIC one in another file).
> Fix: rewrite the DOC header name through the file's `rename` map in the `Item::Doc` arm (the DOC's ARG lines then validate against the renamed declaration). Verify `mfb doc` renders it in the Internal section.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; wrong binding when a decoy exists)

Status: Fixed (bug-staging-55, agent A)
Regression Test: tests/syntax/doc/private-decl-doc-block-valid (DOC FUNC/TYPE+PROP/ENUM on PRIVATE declarations; `FUNC pick(String)` and `FUNC pick(Hid)` selecting the PUBLIC and the PRIVATE overload of one file), tests/syntax/doc/private-decl-doc-block-shadows-public-valid (doc3: `ARG n` valid), tests/syntax/doc/private-decl-doc-block-invalid (`ARG s` is DOC_ARG_UNKNOWN against the file's PRIVATE helper; a header naming another file's PRIVATE TYPE is DOC_UNRESOLVED); unit test src/ast/scope_privates/tests/mod.rs `a_doc_header_naming_a_private_declaration_follows_the_rename`

Found by: bug hunt 2026-11-11 (e7)

A `DOC … END DOC` block whose header names a `PRIVATE` top-level declaration
(`FUNC`, `TYPE`, `ENUM`; a `UNION` or `RESOURCE` follows the same path) fails the
build with `DOC_UNRESOLVED` ("does not name a FUNC in this package"), although the
declaration is right beside it in the same file. The spec says the opposite: a
non-exported declaration "is automatically internal" and "Non-exported declarations are
documented in source for maintainers" (`./mfb spec language documentation`), and the
grammar lets a DOC block sit anywhere a declaration may.

Worse, when another file declares a PUBLIC symbol of the same name, the DOC block
resolves to **that** declaration instead of the PRIVATE one beside it: the ARG lines are
then validated against the wrong signature (`DOC_ARG_UNKNOWN` for a parameter that the
documented function does have), and when the signatures happen to agree the
documentation is silently attached to a function in a different file.

**Correct behavior:** a DOC header resolves by the same file-scoped rule as every other
reference in its file — a PRIVATE declaration of that name in the same file wins, then
the project PUBLIC ones. `DOC FUNC helper` beside `PRIVATE FUNC helper` validates against
that helper and the build succeeds; `mfb doc` renders it in the Internal section.

References:

- `./mfb spec language documentation` — "A non-exported declaration is automatically
  internal"; "Non-exported declarations are documented in source for maintainers but
  never persisted"; "`mfb doc` renders both public and internal sections (including
  non-exported, implicitly-internal declarations)".
- `./mfb spec language modules-and-packages` Visibility — "the compiler renames each
  [PRIVATE declaration] to a file-unique internal name before resolution"; a file's own
  PRIVATE declaration wins within that file.
- bug-1971 (the same rename gap for UNION members); bug-1041 (PRIVATE-name diagnostics).

## Failing Reproduction

mfb at HEAD 57f6705b0e (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

Single file, `/tmp/bughunt/multifile/doc2/src/main.mfb`:

```
IMPORT io
PRIVATE FUNC helper(n AS Integer) AS Integer
  RETURN n
END FUNC
DOC
  FUNC helper
  DESC a private helper
END DOC
PRIVATE TYPE Hid
  x AS Integer
END TYPE
DOC
  TYPE Hid
  DESC a private type
END DOC
PRIVATE ENUM HE
  A, B
END ENUM
DOC
  ENUM HE
  DESC a private enum
END DOC
FUNC main() AS Nothing
  io::print(toString(helper(Hid[x := 1].x)) & toString(HE.A))
END FUNC
```

- Observed (`mfb build -q .`, exit 1):
  ```
  ./src/main.mfb:6 error[2-205-0001 DOC_UNRESOLVED]: DOC header name does not resolve to any declaration in the package
                 DOC header `FUNC helper` does not name a FUNC in this package.
  ./src/main.mfb:13 error[2-205-0001 DOC_UNRESOLVED]: ...
                 DOC header `TYPE Hid` does not name a TYPE in this package.
  ./src/main.mfb:20 error[2-205-0001 DOC_UNRESOLVED]: ...
                 DOC header `ENUM HE` does not name a ENUM in this package.
  ```
- Expected: builds clean (exit 0). Deleting the three `PRIVATE` keywords makes exactly
  this program build and `mfb doc .` render it, so the only variable is the visibility.

Wrong binding, `/tmp/bughunt/multifile/doc3/` (two files):

```
' src/a.mfb
PRIVATE FUNC helper(n AS Integer) AS Integer
  RETURN n
END FUNC
DOC
  FUNC helper
  DESC documents a.mfb's PRIVATE helper, which takes n
  ARG n the number
END DOC
FUNC pubA(n AS Integer) AS Integer
  RETURN helper(n)
END FUNC

' src/b.mfb
FUNC helper(s AS String) AS String
  RETURN s
END FUNC

' src/main.mfb
IMPORT io
FUNC main() AS Nothing
  io::print(toString(pubA(2)) & helper("x"))
END FUNC
```

- Observed:
  ```
  ./src/a.mfb:7 error[2-205-0004 DOC_ARG_UNKNOWN]: ARG name does not match any parameter in the target signature
                 `n` is not a parameter of the documented declaration.
  ```
  (the DOC bound to b.mfb's `helper(s AS String)`; with `ARG s` instead the build is
  clean and the block documents the wrong function).
- Expected: the block documents a.mfb's `helper(n AS Integer)`; `ARG n` is valid.

## Root Cause

`src/ast/scope_privates.rs:rewrite_item` renames every PRIVATE declaration to
`#<hash>$name` and rewrites the file's references, but its item match ends with
`Item::FuncAlias(_) | Item::Doc(_) => {}` — a DOC block's header name (`DocBlock`
header ident) is never rewritten. `src/resolver/resolution/docs.rs:resolve_doc_blocks`
then indexes declarations by their post-rename `function.name` / `type_decl.name`
(`#<hash>$helper`) and looks the header's plain `helper` up in that map: no entry →
`DOC_UNRESOLVED`; a PUBLIC `helper` from any file → that entry, regardless of the
block's own file.

The contrast cases are immune because an unmarked (PUBLIC) declaration keeps its source
name, so the plain header matches.

## Goal

- A DOC header naming a PRIVATE declaration in the same file resolves to it (FUNC,
  including the parenthesized-overload form `FUNC helper(Integer)`, TYPE, UNION, ENUM,
  RESOURCE), validates ARG/PROP/RET/ERROR against it, and the build succeeds.
- When the same file has both a PRIVATE and a PUBLIC overload of a FUNC name
  (bug-912's legal overload set), a bare-name header documents the family as today and
  a parenthesized header selects by signature among the file's own declarations.
- A header naming a PRIVATE declaration of **another** file still fails
  `DOC_UNRESOLVED` (nothing outside the file can see it).

### Non-goals (must NOT change)

- Persistence: a PRIVATE declaration's DOC is never written to the `.mfp` (spec: only
  exported declarations are persisted).
- `mfb doc` output for PUBLIC/EXPORT declarations; DOC_DUPLICATE semantics.
- Do not "fix" this by indexing declarations under `display_name` only — that would make a
  PRIVATE `helper` in a.mfb and the PUBLIC `helper` in b.mfb collide in the index and
  revive the wrong-binding symptom.

## Blast Radius

- `src/ast/scope_privates.rs:rewrite_item` `Item::Doc(_) => {}` — fixed by this bug
  (rewrite the header name through the file's rename map, respecting the header kind:
  FUNC names through the function map, TYPE/UNION/ENUM/RESOURCE through the type map).
- `src/resolver/resolution/docs.rs:resolve_doc_blocks` — the index is keyed on the
  mangled name, which is correct once the header is mangled too; the `DOC_UNRESOLVED`
  message should still print `display_name` of the header.
- `Item::FuncAlias(_)` in the same arm — a `FUNC alias AS pkg::name` targets a LINK
  function, never a PRIVATE declaration; unaffected.
- `src/ast/scope_privates.rs:rewrite_test_group` — TESTING bodies are already
  rewritten (verified: `/tmp/bughunt/multifile/t2` passes 2/2 with a PRIVATE helper
  shadowing a PUBLIC one); unaffected.

## Fix Design

In `scope_privates`, when visiting `Item::Doc(doc)`: if `doc.header_kind` is `Func`
and `rename` (the file's function/binding rename map) has `doc.header_name`, replace it
with the mangled name; if the kind is a type kind and `types` has it, replace it. The
rename maps are the same ones used for references, so the "PRIVATE wins in its own file"
rule is inherited for free. Then `resolve_doc_blocks` needs no change beyond rendering
the header name through `crate::internal_name::display_name` in its diagnostics.

Rejected: resolving DOC headers by `display_name` in the resolver — loses the file
scoping and reintroduces the cross-file misbinding.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the two fixtures above under `tests/syntax/doc/`; confirm they fail with
      `DOC_UNRESOLVED` / `DOC_ARG_UNKNOWN`.
- [ ] Audit `scope_privates::rewrite_item` for every item kind that carries a name
      reference and is skipped (the DOC header is the one found here).

Acceptance: the new fixtures fail for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Rewrite the DOC header name in `scope_privates::rewrite_item`.
- [ ] Render the header through `display_name` in `resolve_doc_blocks` diagnostics.

Acceptance: fixtures pass; `mfb doc` on the single-file repro renders the three
declarations in the Internal section.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Run the syntax-fixture gate and `cargo test --test scripts_index_is_complete`
      (no scripts change expected); diff any DOC-related goldens.
- [ ] Update `./mfb spec language documentation` only if the wording needs the
      file-scoping sentence; otherwise none.

Acceptance: landing tier green; the repro builds.
Commit: —

## Validation Plan

- Regression test(s): the two fixtures above.
- Runtime proof: `mfb build -q /tmp/bughunt/multifile/doc2` exits 0; `mfb doc` renders
  `helper`, `Hid`, `HE` as internal.
- Doc sync: none expected (the spec already states the intended behavior).
- Landing gate: `scripts/test-accept.sh` syntax tier for `tests/syntax/doc/`.
- Full tier: scheduled background run.

## Open Decisions

- None.

## Summary

A one-arm gap in the PRIVATE rename pass: DOC headers are the only in-file name
reference `scope_privates` leaves unmangled, so the resolver's mangled-name index never
matches them. Risk is confined to the header rewrite; nothing about persistence changes.

## Fix

`src/ast/scope_privates.rs`:

- `rewrite_item_refs`, new `Item::Doc` arm: a FUNC header's parenthesized parameter
  types are type positions and go through `rewrite_type_str` like every other one (so
  `FUNC pick(Hid)` matches the renamed `pick(h AS #<hash>$Hid)`). This arm is shared
  with the included-member alias walk, as every type position is.
- `rename_doc_headers` (run once per file after the declarations and references are
  renamed): a header naming a key of the file's `rename` map takes the file-scoped name.
  The one exception is the Goal's bug-912 case: a FUNC header that selects a same-file
  PUBLIC/EXPORT overload of the name (a function whose post-rename name is still the
  source name) keeps the source name — by parameter types when the header has them; a
  bare header selects the PUBLIC overload, which is what it bound before (the Goal's "as
  today"). So persistence and `mfb doc` see the same target as before for that overload.
  The header's name is a declaration reference, not a type position, so it follows the
  declaration map `rename`, never the included-member type aliases.
- Diagnostics already render the header through `internal_name::display_text`
  (`rules::show_diagnostic`), so `resolve_doc_blocks` needed no change: the
  `DOC_ARG_UNKNOWN` / `DOC_UNRESOLVED` lines name `helper` / `Secret`, never the
  mangled form (see the invalid fixture's golden).

Measured (macOS aarch64, `target/release/mfb build -q .`):

- doc2 (with a `PROP x` added): before three `DOC_UNRESOLVED`; after builds, prints `1A`.
- doc3: before `DOC_ARG_UNKNOWN` for `n`; after builds, prints `2x`; with `ARG s` it is
  now `DOC_ARG_UNKNOWN` (was clean, documenting b.mfb's helper).
- `FUNC pick(Hid)` beside PUBLIC `pick(String)` + PRIVATE `pick(h AS Hid)`: before
  `DOC_OVERLOAD_UNRESOLVED`; after both headers resolve, prints `pub a priv 2`.
- unit test RED before (`left: [("Hid", None), ("helper", None), …]`), GREEN after
  (`cargo test --release --bin mfb -- scope_privates::tests`: 26 passed).
- `mfb doc .` on doc2 writes the page with `helper`, `Hid`, `HE` (anchors `helper`,
  `hid`, `he`) in the Internal section, exit 0. `mfb doc` does not run the file-scope
  pass at all (`src/cli/doc.rs:build_source_doc_page`), so it was unaffected by this
  bug and by this fix; that gap is filed as bug-2240 (a project that builds can fail
  `mfb doc`, and a DOC block binds differently there).

Spec: `mfb spec language documentation` (new bullet: a header follows file scoping,
with the overload exception and the `mfb doc` as-is note) and `mfb spec language
modules-and-packages` Visibility (a DOC header is one of the references that follow
the rename).

### Goldens expected to move

None. No DOC header outside the new fixtures names a PRIVATE declaration of its file
(a scan of every `.mfb` in the tree for a `DOC` header naming a `PRIVATE` name of the
same file lists only the new fixtures), and a header whose parameter types name a
PRIVATE type could not resolve before.

