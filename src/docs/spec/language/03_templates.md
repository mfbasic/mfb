# 3. Templates

MFBASIC supports monomorphized templates, not runtime generics.

**Current package limitation.** Open user templates are available only within
the compilation that owns their source. An ordinary library cannot export an
open template for specialization over an importer-defined type. This also
applies to source dependencies: they are compiled to `.mfp` before the importer,
which receives concrete declarations rather than the template source. This is a
current restriction, not a promise about a future language version.
[[src/cli/build/source_packages.rs:build_source_dependencies]]
[[src/monomorph/lower/mod.rs:into_project]]

Template parameters may appear only on `TYPE`, `UNION`, and `FUNC` declarations. A template is not a runtime entity and is not emitted to binary representation as an open declaration. Every used instantiation is resolved during compilation into a concrete declaration before IR, binary representation, package metadata, or native lowering is produced.

Built-in type constructors such as `List`, `Map`, and `Thread` are compiler-owned templates. User code may define templates with the same `OF` syntax where allowed.

A template with one parameter is written `OF T`. A template with more than one is written with a parenthesized list, at the declaration and at every use: `TYPE Pairing OF (A, B)`, `FUNC flip OF (A, B)(p AS Pairing OF (A, B)) AS Pairing OF (B, A)`, `LET p AS Pair OF (Integer, String)`. A bare `OF T` takes exactly one argument and never reads past a comma, so a template-typed parameter may sit anywhere in a parameter list, `FUNC(Box OF Integer, Integer) AS Integer` is a two-parameter function type, and a multi-argument template nests without ambiguity (`Holder OF Pairing OF (Integer, String)`). The bare multi-argument spelling `Pair OF Integer, String` is a parse error (`MFB_PARSE_UNEXPECTED_TOKEN`) that names the parenthesized form, reported at the comma wherever no enclosing list could own it. [[src/ast/expr/type_names.rs:parse_type_name_inner]] [[src/ast/items.rs:parse_template_params]]

In a type position a use of a project type supplies exactly as many type arguments as its declaration takes — a template's parameter count, zero for any other type. `Box` (bare), `Box OF (Integer, String)` for `TYPE Box OF T`, `Pairing OF Integer` for `TYPE Pairing OF (A, B)`, and `Pt OF Integer` or `Integer OF String` for a non-template are each one `SYMBOL_UNKNOWN_TYPE` at the use line, naming the head and both counts ("`Box` takes 1 type argument, 2 given"); a nested `Box OF Integer OF String` is reported at its inner `Integer OF String`. The check runs in the resolver before monomorphization, so no instantiation is attempted with a mismatched list. A constructor (`Box[value := 3]`) and a `CASE` pattern infer their type arguments, so a bare template name is complete there. A template parameter used as a head and a package-qualified head are not counted here. [[src/resolver/resolution/types.rs:check_type_argument_count]] [[src/resolver/resolution/types.rs:resolve_inferred_type]]

```basic
TYPE Stack OF T
  items AS List OF T
END TYPE

FUNC push OF T(s AS Stack OF T, value AS T) AS Stack OF T
  RETURN WITH s { items := collections::append(s.items, value) }
END FUNC

FUNC printValue OF T(value AS T) AS Nothing
  io::print(toString(value))
END FUNC
```

Template arguments are inferred only from explicit argument, parameter, field, and expected result types. A constructor under an expected type that is an instantiation of a template union carrying it takes that instantiation (`LET g AS Opt OF Shape = Some[Circle[1.0]]` is `Some OF Shape`, and the `Circle` is wrapped into the `Shape` field; `show(Some[Rect[2.0]])` for `show(o AS Opt OF Shape)` likewise). A constructor with no such expected type binds the same way: each argument against the field it fills, whether the field is a bare `T`, a container of `T`, or another template instantiated over `T` (`TYPE Node OF T` with `kid AS Wrap OF T` builds from a `Wrap OF Integer` without an annotation). A template constructor whose parameters no argument determines (`TYPE Box OF T` with no field naming `T`, built as `Box[1]`) is `TYPE_CALL_ARGUMENT_MISMATCH` at the constructor. The compiler binds each template parameter by structurally matching declared types against the concrete types at each use site; the matching algorithm, symbol mangling, and instantiation mechanics are specified in `./mfb spec architecture monomorphization`. There is no general inference engine, no trait system, no variance, no higher-kinded types, no boxing, and no runtime template dispatch.

A template is written in one file and every instantiation of it belongs to that file, wherever the use that caused it is written. The names in a template body resolve as they do for any other declaration of the file: an import alias means the package that file's `IMPORT` bound it to, and the file's `PRIVATE` functions, bindings, types and fields are reachable. A compile diagnostic or a runtime `Error.source` inside the body names the declaring file. Only the type arguments come from the use site, so a file may instantiate another file's template with its own `PRIVATE` type or with a type of a package only it imports.

A template call binds its parameters by the same rule as a built-in generic call: the final destination is the bucket. A collection argument fixes `T` wherever it is written, and between two collections the first fixes it; a member of a union `T` fits it (a value is wrapped, a collection of members converted); a union never fits a member `T`; and `T` is never widened to make a call fit. An empty `[]` fixes nothing, so `T` comes from the other arguments. With `UNION Shape` of `Square` and `Circle`, `pick OF T(x AS T, xs AS List OF T)` accepts `pick(aSquare, shapes)` (`T = Shape`) and refuses `pick(aShape, squares)` (`T = Square` from the list), and `both OF T(a AS List OF T, b AS List OF T)` accepts `both(shapes, squares)` and refuses `both(squares, shapes)`, each refusal `TYPE_CALL_ARGUMENT_MISMATCH`. [[src/monomorph/helpers.rs:bind_template_arguments]] [[src/codegen/registry/unify.rs:bind_arguments]] A parameter whose type names no template parameter binds nothing and meets its argument as a plain FUNC's does: `FUNC bump OF T(x AS fs::File STATE Cur, v AS T)` accepts `bump(f, 5)` for a `fs::File STATE Cur` argument (`T = Integer`), a bare `fs::File` parameter accepts any state, and a disagreeing `STATE` is `TYPE_STATE_MISMATCH`. A template parameter named in a parameter's `STATE` clause is bound from the argument's own clause like one named in its type: `FUNC peek OF T(f AS fs::File STATE Box OF T) AS T` called with a `fs::File STATE Box OF String` is `T = String`, and two templates of a name that differ only in their clause are two overloads. An argument whose clause does not fit the pattern (`STATE Other`), or that carries none, binds nothing, so a `T` named only there stays unbound and the call is `TYPE_CALL_ARGUMENT_MISMATCH`. [[src/codegen/registry/unify.rs:resource_base_eq]]

A template parameter of a built-in binds `Nothing` like any other type, so `collections::contains(List OF Nothing, NOTHING)` binds `T = Nothing`. Two positions refuse it. The first is a callback's result type (`transform`'s `FUNC(T) AS U`): a `Nothing`-returning callback does not satisfy a value-producing callback parameter (§6). The second is a slot of a thread handle, where a `Nothing` resource plane means "no resource plane". A refused binding is `TYPE_CALL_ARGUMENT_MISMATCH`. [[src/codegen/registry/unify.rs:unify_at]]

A lambda argument's result type is its body's type, so a template parameter that appears only in a callback's result (`sortBy`'s `U`, a user `FUNC pick OF (T, U)(xs AS List OF T, k AS FUNC(T) AS U)`) binds from a body that calls a `FUNC`-typed local, parameter or top-level binding exactly as from a body that calls a named `FUNC`: the call has the result type that binding's `FUNC(...) AS R` declares. [[src/monomorph/lower/types.rs:expression_type]]

A plain `FUNC`-typed callback parameter (`forEach`/`transform`/`filter`/`reduce`/`sortBy`/… , `json::parse`'s reviver) matches an `ISOLATED FUNC` argument of the same shape — isolation widens in one direction, the same rule §6 states for every other callable-type position. A plain `FUNC` argument never satisfies a parameter that itself requires `ISOLATED` (`thread::start`'s worker).

Template predicates such as comparability, copyability, defaultability, or resource restrictions are checked against each concrete instantiation:

```basic
FUNC getOrDefault OF (K, V)(items AS Map OF K TO V, key AS K, defaultValue AS V) AS V
  IF collections::hasKey(items, key) THEN
    RETURN collections::get(items, key)
  END IF

  RETURN defaultValue
END FUNC
```

The `K` parameter above must be comparable because every concrete `Map` key type must be comparable. The requirement is checked when `getOrDefault` is instantiated, not through a separate bound or trait declaration.

## Publishing a concrete template-backed API

A package can publish explicitly named, non-template wrappers for its supported
types. Calls from those wrappers instantiate the private template while the
package itself is compiled; importers call the exported wrappers:
[[src/monomorph/lower/instantiate.rs:instantiate_function]]

```basic
PRIVATE FUNC identity OF T(value AS T) AS T
  RETURN value
END FUNC

EXPORT FUNC identityInteger(value AS Integer) AS Integer
  RETURN identity(value)
END FUNC

EXPORT FUNC identityString(value AS String) AS String
  RETURN identity(value)
END FUNC
```

These exports do not let an importer instantiate `identity` for its own record.
Any package-owned type named by an exported signature must itself meet the
export-visibility rules in `./mfb spec language modules-and-packages`.

Compiler-owned source generics are a separate mechanism: built-in `collections`
source is injected into the importing compilation before monomorphization.
Ordinary dependencies have no corresponding source-injection interface.
See `./mfb spec architecture monomorphization` for the built-in routing.
[[src/ast/manifest.rs:parse_project]]
[[src/codegen/builtins/collections/mod.rs:augmented_project]]

## See Also

* ./mfb spec architecture monomorphization — the unification, mangling, and instantiation algorithm that expands templates
