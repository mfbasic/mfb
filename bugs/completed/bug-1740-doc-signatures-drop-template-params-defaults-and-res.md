# bug-1740: `mfb doc` / `mfb pkg doc` signatures drop `OF T`, parameter defaults, `RES` and `STATE`, and print `fs.File` for `fs::File`

> **Cause (coordinator, phase 42).** `Function::signature_line` / `TypeDecl::signature_line` (src/ast) build the doc signature from a subset of the declaration: they omit template parameters (`OF T`), parameter defaults, `RES`/`STATE` markers, and print the canonical `fs.File` instead of the written `fs::File`. Fix: render every clause the declaration carries from its AST fields in one place (the serialize path the formatter already uses if one exists), covering function and type declarations alike.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (generated documentation states a wrong contract)

Status: Fixed (bug-staging-61, agent A)
Regression Test: `src/ast/tests/serialize_and_signatures.rs` — `function_signature_line_renders_every_clause_the_declaration_carries`, `type_decl_signature_line_renders_template_params_and_includes`; `src/doc/tests/mod.rs` — `a_documented_declaration_shows_every_clause_of_its_signature`

Found by: bug hunt 2026-11-11 (M)

The signature block of every declaration card in `mfb doc` and `mfb pkg doc` output is
built by `Function::signature_line` / `TypeDecl::signature_line`. These functions
are documented as producing the "source-form signature line", but they leave out
several parts of the declaration. A reader of the generated page sees a wrong API:

- a template function `EXPORT FUNC ident OF T(x AS T) AS T` renders as
  `EXPORT FUNC ident(x AS T) AS T`. `T` then looks like an undeclared type;
- a generic type `EXPORT TYPE Box OF T` renders as `EXPORT TYPE Box`;
- a defaulted parameter `b AS Integer = 7` renders as `b AS Integer`, so the
  page claims the argument is required;
- a resource return `AS RES fs::File` renders as `AS fs.File`. That drops `RES`
  and prints the internal dotted spelling `fs.File`, which is not valid source.
  A `STATE T` clause on a parameter or a return is dropped as well (the fields are
  read nowhere in the function).

The same string is persisted into the `.mfp` doc section (`src/ir/docs.rs` calls
the same `signature_line`), so `mfb pkg doc` on a compiled package shows the same
wrong signatures, and so does any other consumer of that section.

Correct behavior: the signature shows the declaration as it is written in source:
template parameters (`FUNC ident OF T(...)`, `TYPE Box OF T`), each parameter's
`= <default>`, `STATE <T>` on parameters and returns, and `RES` on a resource
return, with package-qualified types spelled `fs::File`.

References:

- `mfb spec tooling doc-html` ("Signature source: resolved from the matching AST
  Function/type decl"; the signature is rendered verbatim in `<pre><code>`).
- `mfb spec language documentation`: the RESOURCE signature includes its close op
  "because that is the observable contract". The same reasoning applies to
  defaults, `RES` and template parameters.
- `src/ast/serialize/decls.rs:Function::signature_line`, whose doc comment says it renders the "source-form
  signature line".

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Package
project `d5` (`mfb init-pkg`, name `d5`), `src/m.mfb`:

```basic
IMPORT fs

DOC
  FUNC ident
  DESC generic identity
END DOC
EXPORT FUNC ident OF T(x AS T) AS T
  RETURN x
END FUNC

DOC
  TYPE Box
  DESC generic box
END DOC
EXPORT TYPE Box OF T
  v AS T
END TYPE

DOC
  FUNC withDefault
  DESC has a default
END DOC
EXPORT FUNC withDefault(a AS Integer, b AS Integer = 7) AS Integer
  RETURN a + b
END FUNC

DOC
  FUNC opener
  DESC opens a file
END DOC
EXPORT FUNC opener(p AS String) AS RES fs::File
  RETURN fs::open(p, "read")
END FUNC
```

```
$ mfb doc . && grep -o '<code>EXPORT[^<]*</code>' doc.html
Wrote documentation to doc.html
<code>EXPORT FUNC ident(x AS T) AS T</code>
<code>EXPORT FUNC withDefault(a AS Integer, b AS Integer) AS Integer</code>
<code>EXPORT FUNC opener(p AS String) AS fs.File</code>
<code>EXPORT TYPE Box</code>
$ mfb build -q . && mfb pkg doc ./d5.mfp --out p.html && grep -o '<code>EXPORT[^<]*</code>' p.html
(the same four lines)
```

- Observed: as above (exit 0 for both).
- Expected:
  `EXPORT FUNC ident OF T(x AS T) AS T`,
  `EXPORT FUNC withDefault(a AS Integer, b AS Integer = 7) AS Integer`,
  `EXPORT FUNC opener(p AS String) AS RES fs::File`,
  `EXPORT TYPE Box OF T`.

Contrast: a plain non-template function with no defaults
(`EXPORT FUNC pick(xs AS List OF Integer, m AS Map OF String TO Integer) AS Integer`)
and a function-typed parameter (`f AS FUNC(Integer) AS Integer`) render correctly.
HTML escaping in the signature is also correct.

## Root Cause

`src/ast/serialize/decls.rs:Function::signature_line` writes only the visibility,
`ISOLATED`, the name, each `param.name AS param.type_name`, and `AS return_type`. It
never reads `Function::template_params`, `Param::default`, `Param::state_type`,
`Function::return_resource` or `Function::return_state_type`
(`src/ast/types.rs:Function`, `Param`). The type strings are the parser's
normalized spelling (`fs.File`), not the source spelling.
`src/ast/serialize/decls.rs:TypeDecl::signature_line` writes only
`<visibility><TYPE|UNION|ENUM> <name>` and drops the type's template parameters.

## Goal

- The four declarations above render the expected strings in both `mfb doc` and
  `mfb pkg doc`, and the `.mfp` doc section stores them that way.

### Non-goals (must NOT change)

- The DOC header overload-matching rules ("STATE T clause and parameter names are
  omitted" in a header), which are a separate normalized form.
- The page's HTML escaping and layout.

## Blast Radius

- `src/doc/mod.rs:from_source` (via `source_decl_meta`): `mfb doc`. Fixed by this bug.
- `src/ir/docs.rs` (the `.mfp` doc section): `mfb pkg doc` and any importer
  tooling. Fixed by this bug. The doc-section bytes of packages built before the fix
  keep the old strings until they are rebuilt.
- `src/ast/tests/serialize_and_signatures.rs`: pins today's strings for the simple
  cases only. Those stay correct.

## Fix (bug-staging-61, agent A)

`Function::signature_line` and `TypeDecl::signature_line` (`src/ast/serialize/decls.rs`)
are the one rendering, shared by `mfb doc` (`doc::from_source`) and the `.mfp` doc
section (`ir::docs`), so both pages and the stored strings change together. They now
render, from the AST fields, `template_params` (`OF T` / `OF (A, B)`, via
`template_params_source`), each `Param::state_type` and default, `return_resource` and
`return_state_type`, and a type's `INCLUDES` (a dropped clause of the same class; the
bug doc did not list it). Types are spelled through `source_type` (`.` to `::`, the rule
`ParameterType::display` states, bug-605).

Reuse check (asked for by the brief): the formatter (`src/fmt.rs`) is a text re-indenter
that never renders AST declarations, and the AST serialize path renders JSON
(`template_params_json`, `param_state_json_suffix`), so no source-form renderer for
these clauses existed; the JSON helpers are the structure, `template_params_source` and
`source_type` sit beside them in `ast/serialize/mod.rs`.

A default is any expression and the AST keeps no expression-to-source renderer (a second
renderer over ~20 expression forms and their precedence is what this must not become), so
the parser records the default's spelling once where it reads it: new field
`Param::default_source`, filled by `FileParser::source_text_since` from the token line and
column range of the default (set only through `parse_source_with`; a multi-line default is
joined with single spaces). The field is not serialized, so no `.ast` golden moves.

Measured: the bug's `d5` reproduction, `mfb doc .` and `mfb pkg doc ./d5.mfp`, print the
four expected lines (the pre-fix binary printed the four wrong ones). The 18 checked-in
`golden/*.mfp` package goldens (`find tests -path '*golden*' -name '*.mfp'`) rebuilt with
the fixed compiler are byte-identical (`cmp`), so no `.mfp` golden moves. Packages
published before the fix keep their old strings until rebuilt (as the bug doc says).

Goldens expected to move: none found; the full gates are the coordinator's.

Spec: `mfb spec tooling doc-html` (signature rendering).
