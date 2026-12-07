# 13. Modules & Packages

**Project source = one package.** The `.mfb` files selected by the current
project's `project.json` together form that project's source package.
Directories inside a source root do not create package boundaries or package
namespaces. Additional packages are introduced only through the importing
project's `project.json` `packages` array.

Visibility (default is `PUBLIC`): [[src/ast/types.rs:Visibility]]
- `PRIVATE` — file-local (opt in explicitly). A `PRIVATE` top-level declaration is
  scoped to its own file: two files may each declare a `PRIVATE` symbol of the same
  name without colliding (the compiler renames each to a file-unique internal name
  before resolution). Every reference to it inside its file follows the rename: a
  value or call reference a local does not shadow, a `DOC` header naming it
  (`./mfb spec language documentation`), and the name in every type position, each
  type string passing through one token rewrite — a parameter of a `FUNC`, a `LINK`
  function or a `LAMBDA`, a return, binding or `STATE` annotation, a record field, a
  union's members and `INCLUDES` entries, a constructor, a `CASE` pattern, a
  collection literal's element types, a thread type's message, `RES` and output
  planes. [[src/ast/scope_privates.rs:rewrite_item_refs]]
  [[src/ast/scope_privates.rs:rewrite_param]] [[src/ast/scope_privates.rs:rewrite_type_str]]
  Where a file's own `PRIVATE` declaration shares a name with a
  project `PUBLIC` declaration, the `PRIVATE` one wins *within that file* and the
  compiler emits a `PRIVATE_SHADOWS_PUBLIC` warning. A `PRIVATE FUNC` beside a
  `PUBLIC`/`EXPORT FUNC` of the same name **in the same file** is an overload of it,
  not a replacement: only the `PRIVATE` declaration is file-local, the
  `PUBLIC`/`EXPORT` one stays visible to the other files (and, for an `EXPORT`, in
  the package's export table) under its own name, and a call inside the file
  selects among all of the file's own declarations of the name by the ordinary
  overload rule (`./mfb spec language functions`). The same signature twice in one
  file is `SYMBOL_DUPLICATE_TOP_LEVEL` whatever the two visibilities are. Another
  file's `PUBLIC` declarations of the name stay hidden inside a file that declares
  it `PRIVATE`. [[src/ast/scope_privates.rs:scope_privates]]
  [[src/resolver/mod.rs:insert_function]]
- `PUBLIC` (default) — visible to all files in the same package, hidden from importers.
- `EXPORT` — visible to importers. `EXPORT` is the flag that writes a symbol into
  the compiled `.mfp` public API, so it is **valid only in a `kind: "package"`
  project**; a top-level `EXPORT` in an executable is rejected with
  `EXPORT_IN_EXECUTABLE` (use `PUBLIC` — the default — for project-wide visibility
  in an executable).

Within a single build, `PUBLIC` and `EXPORT` are treated **identically** by
the visibility check: [[src/resolver/mod.rs:visible_from]] [[src/ir/shape/calls.rs:type_visible]] both are visible across
files in the project, and only `PRIVATE` is file-local. The `PUBLIC`/`EXPORT`
distinction matters only for what is written into the compiled `.mfp` package
(the exported-symbol flag), not for in-project name resolution. This is why a
cross-file reference to a `PRIVATE` declaration fails unless the declaration is
`PUBLIC`/`EXPORT` or the project is built as a single file.

Top-level `LET`, `MUT`, `FUNC`, `TYPE`, `UNION`, `ENUM`, and `RESOURCE` may use `PRIVATE`, `PUBLIC`, or `EXPORT`. [[src/ir/lower_link.rs:native_resources]] Fields in `TYPE` declarations may also use `PRIVATE`, `PUBLIC`, or `EXPORT`; omitted field visibility is the containing type's: `EXPORT` in an `EXPORT TYPE`, `PUBLIC` in an unmarked (`PUBLIC`) type, and `PRIVATE` in a `PRIVATE TYPE`, so another file cannot read, construct or `WITH`-update an unmarked field of a `PRIVATE TYPE` even when a function hands it a value of that type. An explicit marker always wins: a `PRIVATE TYPE` may still mark a field `PUBLIC` or `EXPORT`. A `PUBLIC` field is hidden from importers like a `PRIVATE` one: an importer cannot read it, set it in a constructor, or update it with `WITH` (`./mfb spec language types`). [[src/ir/verify/env.rs:visible_from_here]] [[src/ir/verify/env.rs:build]] [[src/binary_repr/writer/type_payload.rs:put_field_payload]]

A package's exported surface may not name a type the package declares without `EXPORT`: an `EXPORT TYPE` field (at any field visibility), an `EXPORT UNION` variant's field, an `EXPORT FUNC` parameter or return type, or an `EXPORT LET`/`MUT` type that reaches one — through `List`, `Set`, `Map`, `RES`, `FUNC` and `Thread` types — fails the package build with `EXPORT_NAMES_NON_EXPORTED_TYPE` at the exporting declaration, because the compiled package's type table carries only exported types and no importer could resolve the name. A union's variant record itself need not be exported, and a type imported from another package may be re-exported. [[src/ir/shape/mod.rs:export_names_non_exported_type_diagnostics]]

Any top-level `FUNC` declaration may use `ISOLATED`, at any visibility —
`PRIVATE`, `PUBLIC` (the default) or `EXPORT`. Imported package constructors are addressed as `package::identifier` when constructing values, but constructors for records with hidden fields are callable only from scopes that can see every required field.

Exported top-level `MUT` is allowed only when written explicitly as `EXPORT MUT`; it is package state visible to importers and must be surfaced by audit tooling. A top-level `MUT` without `EXPORT` is private or package-local according to its visibility annotation and remains discouraged for shared state.

Top-level bindings initialize before `main`, and an imported package's bindings initialize before those of every project that imports it — its consumer's and any other package's — so a top-level `LET`/`MUT` initializer may read a package's `EXPORT`ed binding (`LET limit = pkg::Limit`) or call a package function that reads its own globals, and sees their initialized values. Within one project, bindings initialize in source-file order, then declaration
order within each file. The source-file order is the final ascending display-path
sort across all selected files, not filesystem traversal or `sources[]` entry
order; `./mfb spec tooling source-selection` owns the selection algorithm.
[[src/ast/manifest.rs:collect_selected_source_files]]
[[src/ast/manifest.rs:parse_project]] [[src/ir/package.rs:order_bindings_dependencies_first]] A builtin package's own top-level bindings — the tables and limits its injected source declares, such as `json`'s parse-depth limit or `compress`'s CRC table — initialize before all of these, so a top-level initializer may call `json::parse`, `compress::crc32` or `color::fromName`. That holds for a package's initializers too: the copy of a builtin that a package carries has its bindings initialized first as well. They are recognized by their internalized names, which no program can spell, with any package identity prefix removed. [[src/ir/package.rs:order_builtin_bindings_first]] [[src/internal_name.rs:is_builtin_internal]]

Initialization is sequential and eager; it does not sort bindings by the
globals their expressions or called functions read, nor lazily initialize a
later binding on demand. Global storage is zeroed before the initializer runs,
and zeroed storage is not a promise that every type has a valid source-level
default value, so **an initializer may read only the bindings initialized before
it**. One that reads its own binding or one initialized after it — by name, or
through a function it calls or a function or `LAMBDA` it hands to a call, at any
depth of calls — is `SYMBOL_TOP_LEVEL_FORWARD_REFERENCE`, one located error at
the reading binding per binding read, naming both (and the function it is read
through). The order judged is the one above: a builtin package's own bindings
first, then source-file order, then declaration order; a binding in a later file
is read forward as surely as a later one in the same file. A function body that
reads a later global is not an initializer and is legal, and so is a `LAMBDA` an
initializer only stores; either runs later, when `main` calls it. A binding's
TYPE does not depend on this order: an unannotated binding's type is inferred
from its initializer wherever it is declared, so a forward read is reported only
by this rule. [[src/ir/verify/init_order.rs:InitOrder]]
[[src/ir/verify/module_init.rs:initializer_reads]]
[[src/ir/lower/typing.rs:infer_binding_types]]
[[src/rules/table/front_end.rs:SYMBOL_TOP_LEVEL_FORWARD_REFERENCE]]
[[src/codegen/engine/function/entry/mod.rs:lower_program_entry]]
[[src/target/shared/nir/lower.rs:lower_global_initializer]]
[[src/optimizer/opt1/globals.rs:substitute_outside_initialization]]

An error an initializer raises is located in the file of the binding that raised
it (`Error.source.filename`, the uncaught report's `Location:`), whichever file
the initializer sequence started in and whether the program was built or run
under `mfb test` (`./mfb spec language error-model` §8.5a, §8.7).
[[src/target/shared/nir/lower.rs:lower_binding_value]]

Top-level initializers run once per program instance, and every started thread
is a fresh instance that runs them again (§16). A top-level initializer
therefore cannot start a thread, directly or through a function it calls or
hands to a call: each worker would start another. It is refused with
`TYPE_MODULE_INIT_STARTS_THREAD` at the binding; start the thread from `main`
or any other function (`./mfb spec threading isolation`).
[[src/ir/verify/module_init.rs:InitializerReach]] [[src/ir/verify/module_init.rs:initializer_starts]]

```basic
LET first AS Integer = readLater()
LET later AS Integer = 5
FUNC readLater() AS Integer
  RETURN later * 2
END FUNC
' After initialization: first = 0, later = 5.
```

A dependency cycle between global reads is not the package-import cycle check:
there is no binding-dependency traversal that diagnoses such a cycle or runs an
initializer twice. Reads use the current stores in the sequence above. If
initializer calls recursively call each other instead, ordinary function
recursion/error rules apply (`./mfb spec language functions`).
[[src/target/shared/nir/lower.rs:lower_global_initializer]]

Double-colon notation is reserved for package access. Dot notation is reserved for field access into data values and enum members:

```basic
IMPORT shapes
IMPORT longPackageName AS shortName

LET s = shapes::Circle[2.0]
io::print(toString(shapes::area(s)))
io::print(toString(s.radius))
```

Rules:

- **Where a name is defined decides whether it needs a prefix.** A name defined
  **locally** — in the current project or, inside a package, by that package —
  needs no prefix. A name reached through an `IMPORT` **requires** one. This holds
  for every kind of name alike: variables and constants, functions, records,
  unions, union variants, enums, enum members, and resource types.

  ```basic
  IMPORT net
  LET u AS net::Url = net::toUrl("http://example.com/")   ' imported: prefix required
  MATCH r.status
    CASE net::PingStatus.Ok                               ' the ENUM is prefixed...
      io::print(toString(r.rttMs))                        ' ...the MEMBER is not
  END MATCH
  ```

  Three consequences the two lines leave implicit:

  - The prefix is the import **binding**, not the package name. `IMPORT net AS n`
    makes it `n::PingStatus.Ok`.
  - It governs the **head of a path**, not its members. `u.host` needs no prefix
    on `host`, and `net::PingStatus.Ok` prefixes the enum, not `Ok`.
  - Inside a package, its own members are local, so they are written bare.

  A package-qualified name in a type position — an annotation, a constructor `pkg::Name[...]`, a pattern — must name a type the package exports: an exported binding, function, constant or enum member written there (`pkg::Names[1]`, `LET x AS pkg::answer`) is `SYMBOL_UNKNOWN_TYPE`, as an in-project non-type is, reported at the use so the value it would type is never `Unknown`. A constructor over a variant record of an exported union that the package does not export is `SYMBOL_UNKNOWN_IDENTIFIER` ("Package `pkg` does not export `Hidden`."): the type table of a package carries only exported types, so no importer can construct it. [[src/resolver/resolution/types.rs:report_package_member_not_a_type]] [[src/resolver/resolution/types.rs:check_package_constructor_exported]]

  A bare imported type is refused with `SYMBOL_UNKNOWN_TYPE`; two packages may
  therefore export the same leaf name without colliding (`http::Stream` and
  `process::Stream` are different types). The one exception is a member that a
  union of the importing package `INCLUDES` from the imported package's union:
  it is reintroduced bare (`./mfb spec language types`, §4.3).
- A package-qualified name has exactly two parts: `package::identifier`.
- Nested package qualifiers are illegal: `a::b::c` is a compile error.
- Record fields use `value.field`. Methods and object-style access do not exist.
- Imports are not transitive for package namespaces. A package cannot export an imported package namespace; foreign types may pass through exported signatures as described below.
- `IMPORT packageName AS aliasName` binds the package to `aliasName` in the importing file. The original package name is not also introduced by that import; use a second import only if both names are needed. Every written `name::member` — in a type, constructor, `CASE` pattern, enum-member head, call, constant, function value, `CLOSE BY` target or function alias — must open with an import binding of the file: under `IMPORT zoo AS z` alone, `zoo::Point` is `SYMBOL_UNKNOWN_IMPORT` exactly as `zoo::double(2)` is, and `z::Point` is the only spelling. The check reads the root as written, in the parser, because a type's canonical identity is spelled with the package (`zoo.Point`) and cannot tell the two spellings apart afterwards. [[src/ast/expr/type_names.rs:check_written_package_root]] Name resolution then accepts a canonical `package.Name` type identity wherever some binding of the file maps to that package, so a payload-less built-in union member through an alias (`CASE j::JsonNull` under `IMPORT json AS j`) is the same arm as `CASE json::JsonNull`. [[src/resolver/resolution/types.rs:is_imported_canonical_type]] An enum-member read through an alias (`z::Suit.Joker`) is checked as the plain spelling is: lowering maps the written binding to the enum's `<package>.<Name>` identity whether or not the member exists, so a member the enum does not declare is `TYPE_UNKNOWN_ENUM_MEMBER` in every expression position, never an unresolved local. [[src/ir/lower/typing.rs:qualified_imported_enum_head]] The binding is the file's alone: two files may bind one alias to different packages, and a template body uses the bindings of the file that declares the template, not of the file that instantiates it (`./mfb spec language templates`).
- An import alias must not conflict with another imported package name or alias, a top-level declaration visible in the file, or a built-in package name; the declarations visible in the file are the project's PUBLIC and EXPORT ones and the file's own PRIVATE ones (a `PRIVATE LET io` beside `IMPORT io` is `SYMBOL_DUPLICATE_IMPORT`; a PRIVATE `io` in another file is not visible and does not conflict). [[src/resolver/mod.rs:user_spelling_visible_in_file]] The complete built-in package set is listed in `./mfb spec language builtin-functions`. [[src/codegen/builtins/mod.rs:is_builtin_import]]
- `[visibility] FUNC alias AS qualified::name` declares a **function alias**. This form exists only as a transparent re-export of a native `LINK` function: the resolver requires the alias target to resolve to a `LINK` (native) function signature and reports `SYMBOL_UNKNOWN_IDENTIFIER` otherwise. [[src/resolver/mod.rs:link_target_signature]] It is not a general mechanism for aliasing arbitrary MFBASIC functions to package-qualified names.

```basic
' shapes package source
EXPORT FUNC area(s AS Shape) AS Float
EXPORT ISOLATED FUNC worker(path AS String) AS Integer
PRIVATE FUNC helper() AS Float
```

```basic
' main.mfb
IMPORT mathstuff
IMPORT shapes

io::print(toString(shapes::area(shapes::Circle[2.0])))
```

The import graph is resolved at compile time. Imports are not transitive: when
the compiler installs a dependency it reads only that package's exported type
names [[src/resolver/packages.rs:install_package_type_names]] and never re-processes
the dependency's own imports, so transitivity does not occur structurally. Source dependency builds detect a project already in the active build chain
and reject cycles; the chain also has a depth limit of 32.
[[src/cli/build/source_packages.rs:build_source_dependencies]]
[[src/cli/build/source_packages.rs:MAX_SOURCE_DEPENDENCY_DEPTH]]

`IMPORT packageName` resolves a package, not an arbitrary source file. The
compiler resolves the first identifier in the import using this order: [[src/resolver/packages.rs:resolve_imported_package]]

1. A built-in package supplied by the toolchain, such as `io`;
   resolution returns immediately.
2. Otherwise the package **must** appear by `name` in the importing project's own
   `project.json` `packages` array. If no such dependency is declared,
   resolution fails immediately with `IMPORT_PACKAGE_NOT_DECLARED` — a
   non-built-in, undeclared package never falls through to the filesystem-probing
   steps below.
3. If the declared dependency has a `source` beginning with `local://`, the
   remainder of the value must be an absolute path (so the usual form is
   `local:///absolute/path`, which strips to `/absolute/path`). The compiler
   checks `/absolute/path/project.json`; the manifest `name` must match the
   import and `kind` must be `package`. A non-absolute remainder (e.g.
   `local://relative`) is an `IMPORT_LOCAL_PATH_INVALID` error. A package that
   uses `local://` cannot be released without replacing that dependency source.
4. Otherwise (declared dependency, no `local://` source), the compiler checks
   `<project_root>/packages/packageName.mfp`. The `name` embedded in that file
   must equal the import's `packageName`; a file that is a different package is
   refused once, at the `IMPORT` line, with `IMPORT_PACKAGE_NAME_MISMATCH` (the
   same rule a source directory's manifest `name` has), and the package then
   exposes no surface, so nothing in the importing file cascades from it.
   [[src/resolver/packages.rs:installed_package_name_matches]]
5. If no `.mfp` exists, the compiler checks
   `<project_root>/packages/packageName/project.json`; the manifest `name` must
   match the import and `kind` must be `package`.
6. Otherwise, the declared package is missing from the package store and the
   import is a compile-time error (`IMPORT_PACKAGE_NOT_INSTALLED`).
[[src/resolver/packages.rs:resolve_imported_package]]

`<project_root>/packages` is the resolved dependency store, similar in role to
`node_modules` in Node projects. It is managed by the package manager. The
compiler does not implicitly import undeclared packages from this directory.

Imports remain non-transitive for **package namespaces**: an importing project
cannot write `basepkg::` merely because a package it declares imports `basepkg` —
that still requires its own `IMPORT basepkg`. Foreign-type references may cross
intermediary packages without introducing that namespace. But a native build merges
exactly the packages `project.json` declares, so the importing project's
`packages[]` must declare a package's **whole dependency closure**: every
package any declared package's own import table names, not only the packages
the project's own source names in an `IMPORT`. This is a declaration/merging
rule, not a visibility one — see `./mfb spec tooling project-manifest` for the
`direct`/`requiredBy` fields that record why each entry is there and the
diagnostics that refuse an inconsistent closure.

## Foreign types in exported signatures

An exported signature can expose a dependency's type through intermediary
packages. Such a type retains its declaring package's identity; it is not a new
type owned by each intermediary. This is **type exposure**, not export of the
originating package's namespace. The `.mfp` representation and reconstruction of
reachable field types are specified in `./mfb spec architecture
binary-representation`.
[[src/manifest/package.rs:package_type_owners]]
[[src/manifest/package.rs:imported_type_def]]

For example, `origin` exports `Item`, `producer` exports `make() AS
origin::Item`, and `consumer` exports `use(value AS origin::Item) AS Integer`.
Each intermediary imports `origin` when declaring that signature. An application
can pass the inferred value between them without naming its type:

```basic
IMPORT producer
IMPORT consumer
' In a function body:
LET item = producer::make()
LET result = consumer::use(item)
```

To write an explicit annotation, the application must also `IMPORT origin` and
write `LET item AS origin::Item = producer::make()` (or use its own import alias).
Importing `producer` does not itself bind `origin`. Regardless of whether source
names the owner, the application's manifest must declare the whole dependency
closure, including `origin`, so its definition is available for merging.
[[src/resolver/resolution/types.rs:resolve_type]]
[[src/manifest/package.rs:qualify_package_type]]
[[src/manifest/closure.rs:check]]

A builtin package's type crosses a package boundary the same way, with no
manifest entry to declare. A package that imports `json` may export
`FUNC render(data AS json::Json) AS String`. It does not export `json.Json`
(`./mfb spec package type-table`); an importer resolves that type from the
compiler's own definition of the builtin, whether or not the importer imports
`json` itself. So an application with no `IMPORT json` can import that package,
call any of its functions, and pass a `json::Json` value from one call into
another. Two things still need the application file's own `IMPORT` of the
builtin: writing the type's name (`LET doc AS json::Json = ...`, otherwise
`SYMBOL_UNKNOWN_IMPORT`), and reading a builtin record's fields (`d.date` on a
`datetime::DateTime` a dependency returned needs `IMPORT datetime`).
[[src/ir/shape/mod.rs:is_builtin_package_type]]

## Source-level API compatibility

Exported parameter names are part of the named-call source contract. Renaming
`value` to `item` breaks a caller using `value := ...` even if ordered parameter
types and the machine calling convention stay the same. Package function
metadata preserves parameter names; this is distinct from function-value types,
which preserve neither names nor defaults (`./mfb spec language functions`).
[[src/binary_repr/writer/mod.rs:encode_functions]]
[[src/ir/lower/call_args.rs:normalize_local_call_arguments]]

Likewise, accessible record field names and enum member names are source-level
API spellings. Renaming them can break member references and named construction.
Renaming an enum member also changes its built-in `toString` result, even when
its ordinal stays the same. Source compatibility, textual-output compatibility,
and binary layout/calling-convention compatibility must be assessed separately;
an unchanged layout alone does not establish compatibility.
[[src/ir/lower/construct.rs:lower_constructor_args]]
[[src/codegen/string/repr/builder_strings/to_string.rs:lower_enum_to_string]]

## 13.1 Package identity, versions, and manifests

A package has a stable identity independent of its local directory name. Source
projects declare identity, source inputs, and dependencies in a project manifest
file named `project.json` at the project root. The required fields a source file
sees are `name` (the import name used by source), `version` (a semantic version
`MAJOR.MINOR.PATCH`), `mfb` (the minimum compatible language version), `sources`
(the selected file/directory roots), and `kind` (`package` for an imported
package). Compiled packages embed the relevant manifest data in the `.mfp` file.

The full manifest field set, dependency entries, semantic-version constraint
ranges, lockfile (`mfb.lock`) policy, and how the package manager installs and
pins dependencies are tooling concerns documented by `./mfb spec architecture
packages`. The on-disk byte encoding of identity/version/entry into the `.mfp`
`MANIFEST` section is owned by `./mfb spec package metadata-encoding`. A package
may import a source package or an `.mfp` package; imported `.mfp` packages must
carry a compatible package-format version, compatible public API metadata, and a
language version the compiler supports.

A **source package** is a dependency named by directory rather than by compiled
artifact — `"source": "file:<project-relative-dir>"`, `"source":
"local:///absolute/dir"`, or no `source` at all, which means
`packages/<name>/`. The build compiles it before resolving any import against
it, so both dependency forms present the identical exported interface to the
importer: the same signatures, exported types, resource types, isolated thread
entries and overload sets.[[src/cli/build/source_packages.rs:build_source_dependencies]]
A source dependency's vendored native libraries (the flat files of its `vendor/`
directory, which its `libraries` locators name) are staged beside its compiled
`.mfp`, in `build/packages/<name>.vendor/`, the same layout `mfb pkg` gives an
installed package in `packages/<name>.vendor/`
[[src/cli/build/source_packages.rs:stage_source_dependency_vendor]]; an imported
unit's library is read from the `.vendor` directory beside whichever `.mfp` the
build resolved it to [[src/cli/build/native_libs.rs:vendor_source_path]].
An installed `packages/<name>.mfp` always wins over the sources beside it. A
package may not be part of its own dependency
graph.[[src/manifest/package.rs:resolved_package_file]]

An **isolated function** is a top-level `FUNC` declared with `ISOLATED`, at any visibility. When an isolated function is used as a thread entry point, the runtime starts it in a fresh instance of the project that *declares* it — the package for an imported entry, the current project for a local one. Starting isolated functions from the same project multiple times creates multiple independent instances; their top-level `MUT` bindings are initialized from their declarations and are not shared with each other, with the parent, or with an importing package.

That per-project instance is provided by **name resolution**, not by partitioning the globals: the worker's arena re-initializes the whole program's writable globals, and it is scoping that keeps a worker from naming anything outside its declaring project and that project's imports. See `./mfb spec language threads` for the full statement of the rule and its consequences.

## See Also

* ./mfb spec architecture packages — manifest fields, version constraints, lockfile, install/pin policy
* ./mfb spec package metadata-encoding — `.mfp` `MANIFEST` byte encoding
* ./mfb spec language threads — isolated-function thread entry points
