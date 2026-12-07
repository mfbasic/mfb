# Monomorphization

The monomorphizer takes the augmented generic HIR after initial resolution[[src/monomorph/]]
and produces a fully **concrete** HIR: every template type and template function
is expanded into a concrete declaration per instantiation, each resolved call to
an overloaded `FUNC` is rewritten to a single mangled callee symbol, and
registry-designated source-generic `collections::` calls are
internalized. The rest of the pipeline consumes this concrete HIR, never the
original. Because the pass *introduces* new declarations and rewrites names, the
build runs the resolver again immediately afterward (see
`./mfb spec architecture frontend`).
[[src/monomorph/mod.rs:monomorphize_project_checked]]

This pass owns **user `FUNC` overload resolution and symbol mangling**. Those
callees are already mangled before the second resolver pass and type checking.
Registry-defined built-in calls also have signature and named-argument layout
selection outside this pass, including trailing-default handling; see
`./mfb spec language functions`.
[[src/codegen/builtins/mod.rs:select_param_name_overload]]

## Pipeline position

```text
AST -> augment/elaborate/resolve -> generic HIR -> MONOMORPHIZE -> concrete HIR -> resolve again -> entry validation -> shape pass -> IR -> IR verifier
```

`monomorphize_project_checked` builds a `Monomorphizer`, calls `run` to lower the
seed (non-template) types and functions, then `into_project` to emit the result.
Any diagnostic sets `had_error`, and `monomorphize_project_checked` reports the
outcome as one of three. `Concrete` is the project. `Refused` (a template whose known
argument types do not bind, an ambiguous template overload, an instantiation limit)
stops the front end at the refusal. `RefusedOverUncheckedArgument` is a refused
template call whose argument has a type this pass cannot vouch for: a type with an
`Unknown` part (a binding whose initializer is ill-typed) or a lambda (typed from a
body that `ir::verify` judges). The error behind such a refusal belongs to the later
checks, so the front end keeps the partial project, in which every refused call stays
as written, skips the second resolver pass (it would call a refused template "not a
top-level function", a cascade of the refusal already rendered), still runs entry
validation, the shape pass, lowering and `ir::verify`, and fails the build whatever
they found. The refusal is rendered first; the error it hid (a lambda body's own
error, an initializer's arity or argument error) follows at its own line, so a
refusal never stands in for the root error behind it.
[[src/cli/build/front_end.rs:front_end]] [[src/monomorph/mod.rs:MonomorphOutcome]]

## Symbol scheme: `$`-delimited concrete names

The pass uses one string form for every generated symbol — a base name followed
by `$`-joined, sanitized type tokens. This is the symbol form that IR,
package metadata, package merge, and the linker all consume.
[[src/monomorph/helpers.rs:mangle_name]]

```text
mangle_name(name, [T1, T2])      -> name$<san(T1)>$<san(T2)>
sanitize_type_name(t)            -> every char not [A-Za-z0-9_] becomes '$'
```

`sanitize_type_name` maps each non-alphanumeric, non-underscore character to `$`,
so a structured type string flattens to a `$`-only-delimited token.
[[src/monomorph/helpers.rs:sanitize_type_name]] For example `List OF Integer` →
`List$OF$Integer`, and a template instantiation `box<Integer>` mangles to
`box$Integer`.

The scheme has three producers:

| Producer | Form | When |
|----------|------|------|
| Template instantiation | `name$Arg1$Arg2` | generic FUNC/TYPE expanded for inferred args |
| Parameter overload | `name$ParamType1$ParamType2` | name shared by ≥2 FUNC (or built-in-named) |
| Return-type overload | `name$ParamTypes$AS$ReturnType` | overload set differing only by return type |
| State overload | `name$Base$STATE$State…` | a sibling shares the parameter types and differs by a `STATE` clause |

A return-type-disambiguated symbol appends an `AS` segment then the return type
(`args.push("AS"); args.push(return_type)`). Because `AS` is a reserved keyword
and can never be a parameter type, this segment can never collide with a
parameter-distinguished mangled name.
[[src/monomorph/helpers.rs:overload_concrete_name]]

A parameter's slot in a member's identity is its **full declared type, `STATE`
clause included** (bug-1200): `FUNC p(x AS fs::File STATE A)` and `FUNC p(x AS
fs::File STATE B)` are two members, keyed apart by `overload_key` (`p(fs.File
STATE A) AS String`). A mangled name spells each parameter's type without its
clause, except when a sibling shares the member's parameter types and differs from
it by a `STATE` clause: then it spells the full types (`p$fs$File$STATE$A`,
`p$fs$File$STATE$B`). `STATE` is a reserved keyword and never a type name, so the
segment cannot collide; every other member — `STATE`-free, or with no such sibling —
keeps the name it had before the clause was part of the identity, so no existing
overload's symbol or export name moves. [[src/hir/nodes.rs:signature_type]]
[[src/monomorph/helpers.rs:param_bases_eq]]

**An `EXPORT` counts only its `EXPORT` siblings.** Both "shared by ≥2" and
"differing only by return type" are measured, for an `EXPORT` function, over the
`EXPORT` members of its name; a `PUBLIC`/`PRIVATE` member counts the whole set. An
export's concrete symbol is its name in the `.mfp` export table and ABI index, and
importers see only exports, so a hidden sibling must not rename it: `EXPORT f(String)`
beside `PUBLIC f(Integer, Integer)` is emitted as `f` (the PUBLIC one as
`f$Integer$Integer`), and adding or removing that helper leaves the package's exports
byte-for-byte unchanged. A non-exported member is mangled whenever any sibling exists,
so its symbol cannot equal an export's. Intra-package calls are unaffected: they
resolve through `overload_names`, which maps each declaration to the symbol it was
given. [[src/monomorph/lower/mod.rs:overload_names]]

**A `PRIVATE` member's set is its file's.** File-private scoping renames a `PRIVATE
FUNC f` to `#<hash>$f`, and every reference to `f` inside that file with it, but
leaves the file's own `PUBLIC`/`EXPORT FUNC f` declarations named `f`.
[[src/ast/scope_privates.rs:scope_privates]] The overload set of the file-scoped
name is therefore built as the `PRIVATE` declarations plus those same-file
siblings, each keeping the name it was declared under: a call inside the file
selects among all of them and is rewritten to the chosen member's own symbol,
while the set a bare `f` names from any other file never holds a `PRIVATE`
member. A `PRIVATE` member counts that whole file-scoped set, so it is mangled
(`#<hash>$f$String`) whenever a same-file sibling exists; the `PUBLIC`/`EXPORT`
siblings are counted and named by the bare name's set alone, so a `PRIVATE`
helper never renames them — `EXPORT r(Integer)` beside `PRIVATE r(String)` is
exported as `r`. When the file's `PRIVATE f` is a template and its `PUBLIC f` is
not (or the reverse), the file-scoped name reaches the `PUBLIC` declaration too,
instantiated or called under its own name.
[[src/monomorph/lower/mod.rs:overload_names]]
[[src/monomorph/lower/resolve.rs:resolve_overload]]
[[src/monomorph/lower/resolve.rs:template_name]]

Imported-overload resolution recovers base names by **splitting on `$`** — it
groups a package's exported `Func`/`Sub` symbols by the substring before the
first `$`. [[src/monomorph/helpers.rs:collect_imported_functions]]

`sanitize_type_name` flattens a RENDERED type into a symbol-safe token; the
grammar it renders from is canonical in
`./mfb spec architecture type-name-encoding`. Template binding does not parse —
it matches `ParameterType` variants, so a new type shape reaches it as a new
variant rather than a new prefix test.

## Template instantiation

Generic declarations are keyed `name<arg1,arg2>` (a comma-joined dedup key,
distinct from the `$`-mangled emit symbol). The first use of a key triggers
expansion; later uses reuse the already-emitted concrete declaration via
`emitted_function_keys` / `emitted_type_keys`.

Fresh template expansion is bounded on two independent axes. **Depth:** at most
256 active instantiation frames — a chain that recursively creates distinct
concrete templates beyond that limit is rejected with
`TYPE_INSTANTIATION_TOO_DEEP` instead of recursing until the host stack overflows.
**Breadth:** at most `MAX_TOTAL_INSTANTIATIONS` (a few thousand) concrete
declarations — functions plus user types — across the whole project, counted by
the shared `total_instantiations` counter. The depth cap bounds a single
recursion *path*; a generic that recurses through ≥2 type-widening self-calls
(e.g. `recurse<T>` → `recurse<List OF T>` + `recurse<Set OF T>`) instead fans out
into an exponential *tree* of distinct keys the depth cap never collapses, so the
breadth budget rejects it with `TYPE_INSTANTIATION_BUDGET_EXCEEDED`. Either limit
latches `instantiation_limit_reached`, which halts all further expansion after a
single bounded diagnostic rather than re-reporting on every one of the
(exponentially many) sibling leaves.

### Functions — `instantiate_function`

For a call to a template function: [[src/monomorph/lower/instantiate.rs:instantiate_function]]

1. Look up every template of the base name (a name may carry several: a template
   overloads by signature like a plain `FUNC`, bug-913); non-template names return
   `None` (the call falls through to overload resolution). A plain overload of the
   name whose parameter types match the call exactly wins: `None` again.
2. For each template, **bind** it (`bind_template`): more arguments than
   parameters do not bind (`TYPE_CALL_ARITY_MISMATCH` for a lone template; fewer is
   allowed — trailing defaults — but when the name has several candidates a
   template whose unsupplied parameter has no default does not bind). **Bind**
   the declared parameter types — each parameter's whole signature type, its
   `STATE` clause included (`HirParam::signature_type`), so a template parameter
   named only in the clause is bound from the argument's own clause (bug-2601;
   the binder's `Stateful` arm fires for a clause that names a variable, a clause
   that names none meets its argument as a plain `FUNC`'s does) — against the
   actual argument types (each mapped
   through `template_view`, which re-expands an already-mangled concrete type
   back to its `name OF args` view at any depth — inside a collection, a thread
   handle, a user generic's arguments, a `RES` marker and a `FUNC` type's
   parameters and result alike, so a function argument `FUNC(Box$Integer) AS
   Boolean` and a value argument `List OF Box$Integer` reach the binder as one
   spelling of one type (bug-1545)) by the generic binding rule below, binding
   template parameters in `substitutions`; the first argument that does not fit
   reports `TYPE_CALL_ARGUMENT_MISMATCH` (`cannot infer template arguments from
   <its type>`, the type in that same source spelling) for a lone template.
   [[src/monomorph/lower/types.rs:template_view]] Every
   template parameter must be bound (a parameter not reachable from any argument
   cannot be inferred). Named arguments are reordered into each template's own
   parameter order first (bug-196).
3. A name with one template and no plain overload reports its binding failure as
   above. Otherwise the call selects among the templates that bind: none —
   `TYPE_CALL_ARGUMENT_MISMATCH` when the name has no plain overload either (else
   the plain overload set reports); one — that template; several — the **most
   specific** (`most_specific`): template `a` is at least as specific as `b` when
   `b`'s parameter patterns bind `a`'s own parameter types, so `f OF T(x AS List OF
   T)` beats `f OF T(x AS T)` for `f([1])`. No single strictly most specific
   template is `TYPE_OVERLOAD_AMBIGUOUS`.
4. The instantiation key is `name<args>` for a name with one template, and
   `name(<param types>)<return><args>` — the template's identity — for a name with
   several, so two templates instantiated at the same arguments stay two concrete
   functions (`unique_concrete_symbol` suffixes the second symbol). Each
   instantiation symbol maps back to the called name in the bug-697 render table,
   so a downstream diagnostic about the call names `f`, never `f$Integer`.
5. Mangle the concrete name, charge one against the total-instantiation budget
   (`TYPE_INSTANTIATION_BUDGET_EXCEEDED` once exhausted) and reject expansion past
   the 256-frame depth limit (`TYPE_INSTANTIATION_TOO_DEEP`), then lower the body
   under the substitution and cache it.
   Lowering a function lowers its parameter defaults too, each in an empty scope with
   the parameter's concrete type as the expected type (bug-1514), so a template call
   in a default is instantiated before the post-monomorph resolve sees it.
   [[src/monomorph/lower/instantiate.rs:lower_function_inner]]
   A `STATE` clause is a type position of its own: a parameter's, a function's
   return, a top-level binding's, and the one wrapping a type nested in another
   (`List OF RES fs::File STATE Box OF String`, a record field's) are all run
   through `concrete_type`, so the payload of a clause that names a template
   record (`STATE Box OF String`) is instantiated like any other use of the type
   (bug-1924). [[src/monomorph/lower/types.rs:concrete_type]]
   [[src/monomorph/lower/instantiate.rs:lower_binding]]

### Types — `instantiate_type`

`instantiate_type(name, args)` mangles the concrete name, records the
`concrete -> (base, args)` mapping in `type_instantiations` (used by
`template_view` to invert mangling), and on first use lowers the template
under the per-parameter substitution after the same total-instantiation budget
and 256-frame depth cap used for functions. [[src/monomorph/lower/instantiate.rs:instantiate_type]] A constructor
instantiates its type either from the expected (contextual) type, or by binding
field types against the constructor argument types by the template binding rule:
each argument against the field it fills — the field it names (a by-field
constructor, written in any order: `Duo[second := "x", first := 7]` is a
`Duo OF (Integer, String)`) or, positionally, the field at its index.
[[src/monomorph/helpers.rs:constructor_arg_field_type]] The expected type names the
instantiation when it is an instantiation of the constructor's own template or of a
template UNION that carries exactly one instantiation of it — `Some[Circle[1.0]]` under
`Opt OF Shape` is `Some OF Shape`, the instantiation a `CASE Some(s)` over that union
binds — so its arguments are lowered against the instantiated fields (`Circle[1.0]` is
wrapped into `Shape` like any record field, bug-1563); a union carrying the template
more than once, or not at all, leaves the arguments to decide.
[[src/monomorph/lower/types.rs:expected_constructor_instantiation]] Each argument type reaches
the binder through `template_view`, as a call's actuals do, so a field that is
itself a template instantiation over the record's parameter (`kid AS Wrap OF T`,
`kids AS List OF Wrap OF T`) binds `T` from an argument already lowered to its
mangled nominal (`Node[w]` with `w AS Wrap OF Integer`, bug-1561). A constructor
whose parameters no argument binds is `TYPE_CALL_ARGUMENT_MISMATCH` at the
constructor (`Constructor `Box` cannot infer template argument(s) `T` from its
arguments`), the rule an uninferrable template call reports, never an unknown type
for the declared template.

### Where an instantiation is emitted

`into_project` emits each generated instantiation — function or type — into the
source file that **declares its template**, after that file's own items (types
before functions, each sorted by concrete name). Every later stage keyed on a
declaration's file therefore sees the scope the template body was written in:
the post-monomorph resolve binds the body's import aliases through that file's
`IMPORT`s and reaches that file's `PRIVATE` declarations, the constructor and
field visibility checks treat an instantiated `PRIVATE` type or `PRIVATE` field
as that file's, a diagnostic raised in the body cites that file and line, and
`IrFunction::file` — the `ErrorLoc.filename` of a runtime failure in the body —
names it. The result does not depend on the order of the source files.
[[src/monomorph/lower/mod.rs:into_project]]

A template the toolchain declares — a built-in package's injected source, the
prelude's `Pair`/`Partition` — has no user file. Its instantiations are emitted
into the project's **first** source file, and a function among them is marked
`HirFunction::internal_origin` and carries its own call-site attribution (see
"Diagnostics inside a built-in package's body"). It also carries the injected file its
template was written in (`HirFunction::origin_file`, `builtins/collections.mfb`), and IR
lowering stamps `IrFunction::file` — so the `ErrorLoc.filename` of a runtime failure in
the body, which is that file's line — with it, exactly as for a non-generic injected
helper, never with the hosting user file.[[src/ir/lower/decls.rs:lower_function]]

A hosted body can name a package its file never imported: a type argument is
spelled where the call is written, as the canonical `<package>.<Type>`, and a
built-in package's body keeps calling that package's helpers. So the resolution
scope (`HirFile::imports`) of every file that hosts an instantiation, and always
of the first file, is widened with the other files' imports, in source-file
order. The hosting file's **own bindings win**: an alias it binds means, in its
template bodies, the package it bound. A foreign import whose alias is already
taken there is added under the binding `#<package>`, which no source can spell,
unless the file already imports that package — a package-qualified type resolves
through any binding of its package. `HirFile::own_imports` is never widened.
The mangled symbol of an instantiation and a package's export table do not
depend on where the instantiation is emitted.
[[src/monomorph/lower/mod.rs:into_project]] [[src/hir/nodes.rs:HirFile]]

## Template binding: the builtin generic rule

A template call binds its type parameters by the SAME rule a builtin generic call
does (owner ruling 2026-10-18, bug-1022): `bind_template_arguments` reclassifies
each declared parameter type's template-parameter leaves as type variables
(`with_vars`) and calls the registry's `bind_arguments` under
`Generic::Template`. Constructor-field inference (a generic record built with no
expected type) and template specificity (`most_specific`) bind through it too.
[[src/monomorph/helpers.rs:bind_template_arguments]] [[src/codegen/registry/unify.rs:bind_arguments]]

The rule, specified in full in `./mfb spec architecture type-inference` (rule 3):
the final destination is the bucket. A collection argument fixes `T` in any
position and between two collections the first fixes it; a member of a union `T`
fits it (a bare value is wrapped, a collection of members converted — lowering
does both at the instantiated parameter type, `UnionWrap` and
`union_conversion`); a union never fits a member `T`, and `T` is never widened to
make a call fit. An empty `[]` fixes nothing: `T` comes from the other
arguments, and binds `Unknown` only when no argument supplies it (the degenerate
`flatten$Unknown` instantiation width-agnostic native ops rely on). So
`pick(aSquare, shapes)`, `both(shapes, squares)`,
`collections::merge(shapeMap, squareMap, TRUE)` and `addAll([], shapes)` bind
`T = Shape`, while `pick(aShape, squares)`, `both(squares, shapes)` and
`merge(squareMap, shapeMap, TRUE)` are `TYPE_CALL_ARGUMENT_MISMATCH`.

What differs from a registry signature is only how a leaf matches and what a
variable records (`Generic`): a template's leaves are declared types and match
by identity, except that a resource argument's own `STATE` clause is set aside
(`resource_base_eq`, the relation a non-generic call's argument check uses), so
`FUNC bump OF T(x AS fs::File STATE Cur, v AS T)` called as `bump(f, 5)` with a
`fs::File STATE Cur` argument binds `T = Integer`, and a bare `x AS fs::File` is
the opt-out for a template exactly as for a plain FUNC. Whether the clause agrees
with a `STATE` parameter is judged once, by the verifier, on the instantiated
call (`TYPE_STATE_MISMATCH`). [[src/codegen/registry/unify.rs:resource_base_eq]]
[[src/ir/verify/calls.rs:check_argument_state_agreement]] A variable keeps an argument's `RES` ownership marker, because the
instantiation is built from it — a `List OF RES fs.File` argument binds
`T := RES fs.File`, a callback over its elements declares `FUNC(fs.File)`, and
the two agree modulo the marker at any depth, keeping the marked binding (the verifier's
`compatible` likewise compares a callable's parameters modulo the marker); and an
argument of unknown type fits none of the built-in container shapes. A
template parameter met only in a callback's result binds `Nothing` like any
other type. [[src/codegen/registry/unify.rs:Generic]] [[src/ir/verify/compat.rs:compatible]]
See `./mfb spec language templates` for the source-level template semantics this
implements.

## `expression_type`: the local inference engine

`expression_type(expr, context)` computes the argument types fed into unification
and overload resolution. [[src/monomorph/lower/types.rs:expression_type]] It is a small,
context-driven inference pass — not a general type checker — and returns `None`
when a type cannot be determined locally.

| Expression | Inferred type |
|------------|---------------|
| string / number / boolean literal | `String` / `Integer` or `Float` (by `.`) / `Boolean` |
| `NOTHING` | `Nothing` |
| identifier | `context.locals`, then a concrete function's signature type, then the globals (every top-level `LET`/`MUT`: its declared type, or an unannotated one's initializer type, settled to a fixpoint before lowering so a global that names another untyped global still types, bug-1972) [[src/monomorph/lower/types.rs:infer_unannotated_global_types]] |
| constructor | `Error`, or a known record name (a user `Ok` is an ordinary record, bug-945) |
| list literal | `List OF <first element>` else `List OF Unknown` |
| map literal | `Map OF <key> TO <value>` |
| member access | an enum member (`Color.Blue`, or an imported package's `pkg::Suit.Clubs`) is its enum type; otherwise the record field's declared type |
| call | a call through a binding of function type (a local, a parameter, or a top-level `LET` — a binding shadows a function of its name) is the `R` of its `FUNC(...) AS R`, so `LAMBDA(x AS Float) -> k(x)` is `FUNC(Float) AS Float` and `[f(1)]` is `List OF String` (bug-1767, bug-1972) [[src/monomorph/lower/types.rs:func_value_result]]; otherwise the concrete callee's declared return type; for an imported package's function — `binding.name`, or the `binding.name$Types` member overload resolution selected — its export's package-qualified return type (`imported_call_return_type`, bug-1039), so `ident(pA::make())` binds `T = pA.Thing` and an untyped `LET m = pA::make()` records `pA.Thing` |
| lambda | `FUNC(params) AS <body type>`; assignment-bodied → `AS Nothing` |
| binary | `Boolean` for comparisons/logicals, `String` for `&`, else numeric promotion |
| unary | `Boolean` for `NOT`, else the operand type |
| trapped | the inner expression's type |

The `FunctionContext` carries only SCOPE-local state: `locals` and
`enclosing_return`. Everything program-wide is read live off the monomorphizer
at each query — a function's return and signature types from `concrete_functions`
(via `function_signature_types`), an imported package function's return type
from `imported_functions` [[src/monomorph/lower/resolve.rs:imported_call_return_type]], a record's fields from `concrete_types`
(`TYPE` declarations only), and an explicitly-typed top-level binding's declared
type from `globals`, which is derived once when the monomorphizer is built.
Nothing is snapshotted into the context, so a newly-mangled callee is visible to
later inference the moment `instantiate_function` records it; no patch step is
needed. Every scope boundary — both `IF` arms, each `MATCH` case, a loop body, a
lambda, a trap handler — clones the context, and the clone is just the locals.

The context is extended as statements are lowered: `LET` records the bound type,
`FOR` promotes the loop variable's numeric type, `FOR EACH` strips `List
OF`/`Map OF` to the element/entry type, match-`Union` patterns and lambda params
bind their declared types, and the `RETURN` slot is typed by `enclosing_return`.

A match-`Union` pattern that names a `TYPE` template (`CASE Some(s)`) carries no
arguments of its own, so `union_pattern_type` takes them from the scrutinee: it
types the lowered scrutinee with `expression_type`, walks that concrete union's
members and, recursively, its `INCLUDES`, in `concrete_types`, and keeps the
members whose `type_instantiations` entry names that template. Exactly one match
becomes the pattern's type and the binding's; none, or more than one, is
reported as `TYPE_MATCH_PATTERN_MISMATCH` in template spellings. Any other
pattern goes through `concrete_type` like every other type position.
[[src/monomorph/lower/types.rs:union_pattern_type]]
[[src/monomorph/lower/types.rs:collect_union_instantiations]]

## Overload resolution

A call is lowered in `lower_expression`'s `Call` arm, which tries, in order:

```text
1. instantiate_function          (template generic expansion)
2. resolve_general_builtin_override  (overridable built-in, gap-fill only)
3. resolve_overload              (ordinary user overload set)
4. resolve_imported_overload     (imported package overload)
5. <unchanged callee>            (bare name; codegen/builtins dispatch)
```

None of the four runs when the callee names a binding in scope — a parameter,
`LET`/`MUT`, loop variable, `CASE` or `TRAP` binding, or lambda parameter. A local
shadows a top-level function of the same name, so `pick(2)` through a local
`pick` calls the local even when `pick` is also an overloaded function. The
scope's bound names are tracked in `FunctionContext::bound` whether or not the
binding's type is known.

### `resolve_overload`

`resolve_overload(name, arg_types, expected, line)`: [[src/monomorph/lower/resolve.rs:resolve_overload]]

- Returns `None` for an overridable built-in name (those route through
  `resolve_general_builtin_override`) or for a name with ≤1 declaration.
- Filters candidates by `params_match` — **exact arity and exact positional type
  equality, no coercion**. [[src/monomorph/helpers.rs:params_match]] Each
  parameter is its full declared type, `STATE` clause included (bug-1200), met by
  `state_param_accepts`: the argument's resource base is the parameter's, and a
  stateful parameter's clause is the argument's, while a bare resource parameter
  accepts any state or none — the verifier's agreement rule
  (`check_argument_state_agreement`) as a relation.
  [[src/codegen/registry/unify.rs:state_param_accepts]] An argument whose type is
  only partly known also fits every parameter that fills in its unknown parts: a
  bare `[]` (`List OF Unknown`) keeps each member taking a list there, nested
  lists included, so a sole such member is selected and several are
  `TYPE_OVERLOAD_AMBIGUOUS`. A built-in package's own set is excluded — its call
  is judged under the public name by the shape pass.
  [[src/monomorph/helpers.rs:untyped_argument_fits]] So `p(fa)` with `fa` a
  `fs::File STATE A` selects `FUNC p(x AS fs::File STATE A)` beside `FUNC p(x AS
  fs::File STATE B)` or `FUNC p(x AS Integer)`, and an argument whose `STATE` no
  member declares matches no member: the ordinary no-match, a resolution error.
  Selection does not rank, so a bare `FUNC p(x AS fs::File)` beside `FUNC p(x AS
  fs::File STATE A)` leaves `p(fa)` matching both (`TYPE_OVERLOAD_AMBIGUOUS`)
  while any other state selects the bare one. An imported set applies the same
  clause rule on qualifier-free types (`normalize_qualifiers`). Default values never
  distinguish or fill within an overload set, so every parameter must be supplied.
  A member declares an instantiation of a template record as written (`Box OF
  String`, also inside a `STATE` clause) while a lowered argument carries the
  concrete `Box$String`, so the arguments are compared in the declaration's
  spelling (`template_views`, the inverse of `concrete_type`) at each of the three
  places a plain member is compared with a call's arguments — here,
  `resolve_general_builtin_override` and the plain-beats-template check of
  `instantiate_function` (bug-2600). The no-match diagnostic then names the
  argument types in that spelling too. [[src/monomorph/lower/types.rs:template_views]]
- The survivors go through `select_call_overload`, the ONE selection rule a
  same-project set and an imported set share (bug-1038); only the type comparison
  differs (`params_match`'s per-parameter `param_type_matches` here,
  `types_compatible` over `normalize_type` for an imported set).
  [[src/monomorph/lower/resolve.rs:select_call_overload]]
- No survivor → a project set reports `TYPE_OVERLOAD_NO_MATCH` here, naming the
  call's argument types and every member (`f(Integer)` against `` `f(Integer,
  Integer) AS Integer` `` and `` `f(String) AS Integer` ``): once its members are
  mangled the bare name would read as undeclared. The set is the name's whole
  set: its template members take part, each spelled with its type parameters
  (`` `f OF T(List OF T) AS Integer` ``), whether the plain members are one or
  several. A template member gets the call first
  (`TemplateCall::Declined` hands it on when none binds); a template refusal
  already reported (`TemplateCall::Refused`) resolves the call no further, so
  it is not reported twice.
  [[src/monomorph/lower/instantiate.rs:TemplateCall]] A set a built-in package
  declares (its companion source) is left to `ir::verify`'s call rule, which
  still sees the bare name and names the accepted types
  (`TYPE_CALL_ARITY_MISMATCH`, `TYPE_CALL_ARGUMENT_MISMATCH`). An imported set is
  reported here too, in the call rule's own words, because the bare name its call
  would keep is no export (the exports are `pick$Integer`, `pick$String`): the call
  would type `Unknown` and no later pass could name it (bug-1492). It is
  `TYPE_CALL_ARITY_MISMATCH` when no member takes that many arguments and
  `TYPE_CALL_ARGUMENT_MISMATCH` otherwise, at the call, naming the argument types
  and every exported member (`ov::pick(Integer) AS Integer`); the build stops
  there, with no `TYPE_UNKNOWN_VALUE` for the binding the call initializes.
  [[src/monomorph/lower/resolve.rs:report_call_no_match]]
- One survivor → that overload's mangled symbol via the `overload_key`.
- Several survivors → a **return-type overload set** (identical parameter types,
  differing return). The call's **expected (contextual) type** must uniquely
  select one — a member with no return type is selected only where no value is
  expected; otherwise `TYPE_OVERLOAD_AMBIGUOUS`. Its message names what selects
  the member: the expected type when the survivors share their parameter types,
  the argument types when they do not (an untyped `[]` against two element
  types).

The per-overload map key is `overload_key` = `name(p1,p2) AS ReturnType`, so a
return-type set maps each member to its own distinct concrete symbol.
[[src/monomorph/helpers.rs:overload_key]] A name belongs to a return-type set when ≥2 of
its declarations share parameter types (`param_types_eq`), which forces the
`AS`-segment in their concrete names. [[src/monomorph/helpers.rs:param_types_eq]]

### Built-in-named overrides

`resolve_general_builtin_override` fires for a user FUNC whose name is an
overridable general built-in (even a sole declaration). The built-in is
authoritative for the types it already supports: an override is selected **only
when** `general::resolve_call` rejects the argument types (the gap-fill rule). A
non-matching call keeps the bare built-in name for codegen dispatch.
[[src/monomorph/lower/resolve.rs:resolve_general_builtin_override]] The check is
kind-aware: it passes the resolver a `TypeKinds` oracle that answers from each
declaration's kind (a source `ENUM`, or an imported package's), so a built-in
that supports enums stays authoritative for them while a record override keeps
its gap-fill dispatch.
[[src/codegen/builtins/mod.rs:resolve_call_return_type_with_kinds]] A user FUNC whose name is an
overridable built-in is *always* force-mangled at registration so its codegen
symbol never equals the built-in's dispatch name.

Whether a name overloads a built-in is read off the name its source **declared**
(bug-1040): a file's `PRIVATE FUNC len` and every in-file call to it are spelled
`#<hash>$len`, and that spelling is internal. Such a call's candidates are the
file's own `len` declarations plus the built-in, exactly as a `PUBLIC` override's
are: the built-in answers the types it supports, and the call is rewritten to the
built-in's bare `len` for codegen dispatch; the file-scoped set fills the rest. A
function-value reference follows the same rule. (Other files' declarations of
`len` stay shadowed inside the file, as for any PRIVATE name.)
[[src/monomorph/lower/resolve.rs:overridden_builtin]]

### Function-value references

A bare name in value position (`HirExpression::Identifier`) that names an
overload set is rewritten to one member's concrete symbol by
`resolve_function_reference`; it has no arguments, so the expected type alone
selects. [[src/monomorph/lower/resolve.rs:resolve_function_reference]]

- The set is the one a direct call resolves against: the project's declarations
  of the name with ≥2 members (`function_overloads`), or an imported package's
  `EXPORT` members of `binding.name` (an `imported_functions` group of ≥2, or a sole
  mangled export). A single
  declaration, an unknown name, or a name a local binding shadows is left
  unchanged.
- An overridable built-in name follows the gap-fill rule instead
  (`resolve_builtin_override_reference`): its user overrides are always
  force-mangled, so the reference is rewritten to the one override whose callable
  type is the expected one, but only when the built-in rejects that type's
  parameter types; otherwise the bare name stays for IR lowering's built-in
  reference handling, and nothing is reported here.
  [[src/monomorph/lower/resolve.rs:resolve_builtin_override_reference]]
  A bare built-in name left this way is a value only if it is a general
  predicate whose `FUNC(E) AS Boolean` the position selects; any other
  built-in, bare or package-qualified, is refused by the shape pass at the
  identifier as `TYPE_UNKNOWN_VALUE` (`mfb spec language functions`), so it
  never reaches native lowering as a local no bind introduces.
  [[src/ir/shape/expressions.rs:check_builtin_value]]
- The expected type and each member's callable type are first made concrete with
  `concrete_type`, so a generic body's `FUNC(T) AS T` is compared after
  substitution and a user generic compares by its instantiated nominal. A member
  without an `AS` clause has the callable type `… AS Nothing`.
  [[src/monomorph/helpers.rs:reference_signature]]
- A member is selected when its parameter count, each parameter type (ignoring a
  top-level `RES` marker), and its return type equal the expected `FUNC` type's,
  and it is `ISOLATED` whenever the expected type is (an isolated member may stand
  in a plain `FUNC` slot, never the reverse). Imported members compare their
  package types with `types_compatible` over `normalize_type`, as an imported call
  does. [[src/monomorph/helpers.rs:callable_matches]]
- Exactly one selected member → the identifier becomes its concrete symbol (the
  `overload_names` entry, or the package-qualified mangled export name).
- No expected type → `TYPE_OVERLOAD_AMBIGUOUS`, listing the members' callable
  types. An expected type no member has — a different `FUNC` type or a non-callable
  type — → `TYPE_OVERLOAD_NO_MATCH`. Both are reported here, while the set is
  visible; the bare name left behind would otherwise reach the post-monomorph
  resolver after every member was mangled and read as undeclared.

Parameter names and defaults are not part of the comparison, and the reference
never coerces: the selected member's type is exactly the expected one (or its
isolated form).

### Expected-type propagation

The expected (contextual) type that selects among return-type overloads, and
among the members of an overloaded function referenced as a value, is threaded
through `lower_expression`'s `expected_type` parameter and set at these sites:

| Site | Source of expected type |
|------|-------------------------|
| `LET … AS T = …`, top-level `LET`/`MUT … AS T` | the declared type `T` (template parameters substituted, inside `FUNC(...)` types too) [[src/monomorph/helpers.rs:substitute_type_params]] |
| assignment `x = …` | the target local's type |
| `h.state = …` | the handle's `STATE` type |
| `RETURN <call>` / `RETURN <name>` / `RETURN <constructor>` | the enclosing function's return type (only when the operand is a call, a bare name or a constructor) |
| call argument slot | the selected parameter's declared type — **only when the argument is a call, a bare name or a constructor** [[src/monomorph/helpers.rs:arg_slot_expected]] |
| list / set literal element | the `List OF` / `Set OF` element of the surrounding expected type |
| map literal key / value | the literal's spelled key / value type — only for a call, bare-name or constructor operand |
| typed constructor field | the field's declared type |
| `WITH` update field | the updated field's declared type — only for a call, bare-name or constructor operand |
| inline `<expr> TRAP(e) … END TRAP` | the trap's own expected type, unchanged, for the guarded expression; and the same type for the handler's `RECOVER` value (an inline `TRAP` has the type of the expression it guards) [[src/monomorph/lower/body.rs:lower_expression]] |

The argument-slot expectation is supplied only when the callee names **exactly
one** user function (`single_signature_params` returns `None` for an overloaded,
package, or unknown callee, and a callee that is a local binding supplies none),
because that is the only place a return-type set nested as an argument, or an
overloaded function passed as a callback, can resolve.
[[src/monomorph/lower/resolve.rs:single_signature_params]] Literals (a constructor is not one: it consults the expected type to pick its template instantiation) always keep their own
inferred typing, never an expected type, in the argument-slot, return, map-entry
and `WITH` positions. [[src/monomorph/helpers.rs:consults_expected]] A callback
passed to an overloaded, package or built-in callee therefore has no expected
type; an overloaded function passed there is `TYPE_OVERLOAD_AMBIGUOUS` and is
written through an annotated binding instead.

## Imported overloads across the package boundary

Overloads exported by an imported package are resolved against compiled `.mfp`
metadata, since the importer has no AST for them.
[[src/monomorph/helpers.rs:collect_imported_functions]]

`collect_imported_functions` runs once at construction. For each distinct
imported package (under whichever binding a file imports it) it:

1. Records the qualifier prefixes `binding.` and `package.` of a built-in import
   for later normalization.
2. Reads the package's exports.[[src/binary_repr/]]
3. Keeps only `Func` exports, groups them by base name (split on `$`).
4. Records `(param_types, mangledName, return_type, isolated)` under
   `package.base` for every export. A group of ≥2 is an overload set
   (`imported_overload_set`), and so is a sole export whose name is not its base
   name — a template instantiation is exported mangled (`identity$Integer`), so a
   call keeping the bare name would name no export (bug-1493); a sole export under
   its own name is no set, and a call to it keeps its bare name. A call selects from a set by `param_types`, then by `return_type`
   against its expected type; a value reference to the set (`LET f AS FUNC(…) AS … =
   pkg::name`) also needs the return type and isolation (see "Function-value
   references").

The set is keyed by PACKAGE because import bindings are per file: one alias may
name different packages in different files (bug-914). A `binding.member` callee
reaches its set through the binding of the file being lowered
(`imported_overload_set`, from each file's own import bindings; a global
initializer is lowered in its own file), and the rewrite target is
`binding.mangledName` with that same binding, which the post-monomorph resolver
maps per file. [[src/monomorph/lower/resolve.rs:imported_overload_set]]

`resolve_imported_overload(callee, arguments, arg_types, expected)` then selects the
candidate with `select_call_overload`, exactly as `resolve_overload` does: the
candidates whose arity and per-position `types_compatible` match, then — when
several remain — the one whose declared return type the call's expected type is
(bug-1038: `LET s AS String = rp::pick(1)` picks the package's `String` member of
a return-type overload set), returning that `binding.mangledName` target. A call no
candidate accepts is reported there (see "No survivor" above).
[[src/monomorph/lower/resolve.rs:resolve_imported_overload]] `types_compatible` is token-wise
equality with `Unknown` as a wildcard on either side.
[[src/monomorph/lower/resolve.rs:types_compatible]] A partly-unknown argument also
fits as it does a same-project member (`untyped_argument_fits`), nested lists
included. [[src/monomorph/helpers.rs:untyped_argument_fits]] The match must be **unique**: because
`Unknown` (from an untyped `[]` literal) matches any element type, a call like
`f([])` against exports `f(List OF Integer)` and `f(List OF String)` matches both
and is `TYPE_OVERLOAD_AMBIGUOUS` — annotate the argument
(`LET empty AS List OF String = []`) to select one. Taking the first candidate
would silently bind the call to whichever overload the package exported first. Both the declared parameter type and the
actual argument type are first run through `normalize_type`, which strips every
known qualifier prefix so an importer's `sqlite.Db` matches the package's bare
`Db`. [[src/monomorph/lower/resolve.rs:normalize_type]]

## `collections::` internalization

A call whose callee is `binding.member` where `binding` is bound to the built-in
`collections` package (or an alias) and `member` is a collections function is
looked up by member and arity in `registry::rewrite_target_for_arity`. A matching
source-generic member is rewritten to its sigil-internalized implementation
(such as `#collections_sort`) before instantiation. Native-direct members keep
their qualified builtin target. A call whose argument count is outside the
member's arity (`(min, max)` over its overloads, defaulted trailing parameters
counted as optional) is not rewritten: it keeps its public name, so the builtin
arity rule reports it as written (``Call to `collections.merge` has 2
argument(s), expected 3.``) rather than naming an instance of the generic body
(bug-936). [[src/codegen/registry/lookup.rs:rewrite_target_for_arity]]
[[src/monomorph/lower/resolve.rs:collections_internal_callee]] The set of collections binding
names is computed once from the imports (`collections::collections_bindings`).
Non-collections calls return the callee unchanged.

### Diagnostics inside a built-in package's body

An instantiation of a built-in package's template is emitted into the project's
first source file (see "Where an instantiation is emitted"), so the file it is
checked in is that file while its statements keep the line numbers of the package
source. A rule that fails while checking the body — an operator the
element type does not support (`collections::sort` over `Boolean`), a
comparability requirement (`collections::distinct` over a `FUNC`) — would cite a
line past the end of the user's file. So an instantiation of a template declared in
an internal (built-in package) file records every user call that reaches it,
`HirFunction::instantiated_at`: the call's file and line and the member as the user
spells it (`registry::public_member_for_rewrite` maps `#collections_sort` back to
`collections::sort`). A later call that reuses the cached instantiation appends its
own site, and an instantiation made from inside such a body inherits the outermost
user call, so a nested helper is attributed to it too.
[[src/monomorph/lower/instantiate.rs:user_instantiation_site]] [[src/hir/nodes.rs:InstantiationSite]]

The three passes that can report inside the body relocate to those sites: the
monomorphizer's own `report` (to the current site), `ir::shape`'s `emit`, and
`ir::verify`'s `emit`, which reads the sites from `LinkSpans::instantiation_sites`
because the IR carries no call position. Each emits the diagnostic once per site,
at the call's line, with the detail prefixed by "In the body of `collections::sort`,
instantiated by this call:"; several declarations of one body that fail the same
rule the same way are one report at that site, not one each. A record the
toolchain's own template is instantiated into (the prelude's `Pair`, `Partition`;
`HirTypeDecl::toolchain_origin`, `LinkSpans::toolchain_types`) is no declaration of the
user's and has no source line, so `ir::verify`'s declaration rules over a type's fields
skip it: its field types are type arguments checked where the user spelled them. [[src/ir/verify/mod.rs:TypeEnv]]
[[src/ir/lower_link.rs:LinkSpans]] The same public spelling replaces the internal
`__collections_sort` in the call-level arity and inference messages
`instantiate_function` reports.

## See Also

* ./mfb spec architecture frontend — pass ordering and the double resolve
* ./mfb spec architecture ir — what consumes the concrete HIR
* ./mfb spec architecture type-name-encoding — the type-string grammar these algorithms parse
* ./mfb spec language templates — source template semantics
* ./mfb spec language functions — overload source rules
* ./mfb spec architecture type-inference — the broader inference model
