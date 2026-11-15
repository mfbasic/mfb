# 5. Bindings & Scope

Three binding forms on two axes — `LET`/`MUT` choose **mutability**, `RES`
chooses **ownership**:

- **`LET`** — immutable binding (copyable data).
- **`MUT`** — reassignable binding (copyable data).
- **`RES`** — a resource view with scope-managed cleanup (§15), such as a
  `File`, `Socket`, `Listener`, or `Thread`.
  A `RES` binding cannot be reassigned. Parameters, record fields, and
  collection slots may alias the same resource pointer; its owning scope
  retains the close obligation. See §15.

```basic
LET x = 10
MUT total AS Float = 0.0
total = total + 1         ' OK
' x = 5                   ' ERROR: x is immutable
RES f AS fs::File = fs::open("app.db", "read")   ' a resource is bound with RES
```

The binding keyword is **required and enforced**; it *surfaces* a type property,
it does not choose it:

- A resource **must** be bound with `RES`; `LET`/`MUT` on a resource is an error
  (`TYPE_RESOURCE_REQUIRES_RES`).
- `RES` binds **only** resources; `RES` on copyable data is an error
  (`TYPE_RES_REQUIRES_RESOURCE`).
- Each rule judges the keyword written on **that** binding. A `LET f` in a block
  sibling to one declaring `RES f` (before or after it) is an ordinary `LET`: the
  two are independent bindings that never meet (see "Nested blocks clone the
  local set" below).
- A resource appears only in `RES` positions — binding, parameter (`RES f AS
  File`), return (`AS RES fs::File`), a collection element or map value
  (`List OF RES fs::File`), and a record field (`handle AS RES fs::File`). In
  every one of them the marker is required: a **bare** resource binding (local or
  top-level), return, collection slot or record field is an error
  (`TYPE_RESOURCE_REQUIRES_RES`).
- A `RES` binding may carry a `STATE`, a copyable, defaultable record `TYPE` (§15):
  `RES f AS fs::File STATE FileState = …`.

Rules:

- **No implicit declaration.** Using an undeclared name is a compile error
  (`SYMBOL_UNKNOWN_IDENTIFIER`).
- **Top-level initialization order.** A top-level initializer may read only the
  top-level bindings initialized before it; a read of a later one, directly or
  through a function it runs, is `SYMBOL_TOP_LEVEL_FORWARD_REFERENCE`
  (`./mfb spec language modules-and-packages`).
- **Initialization.** A binding must have a type annotation or an initializer;
  neither is `TYPE_BINDING_REQUIRES_TYPE_OR_VALUE`. An immutable `LET` **must**
  have an initializer — `LET x AS T` with no value is `TYPE_LET_REQUIRES_VALUE`.
  A `MUT` *may* omit its initializer, but only when its declared type has a
  defined default value: `MUT x AS T` (no value) starts at `T`'s default, and a
  non-defaultable `T` is `TYPE_MUT_REQUIRES_DEFAULTABLE_TYPE` (enforced on the IR
  by the semantic verifier). [[src/ir/verify/resources/defaultability.rs:is_defaultable]] Every
  collection type (`List`, `Set`, `Map`) is defaultable to its empty form
  regardless of its element/key/value type (§4.10), so a `MUT` binding of a
  collection never needs an initializer. An `ENUM` defaults to its first declared
  variant, so a record of scalars, strings, collections and enums can be declared
  with no initializer and refined with `WITH`. `RES` resources are not defaultable and
  must be bound to a producing expression.
- **Lexical, hierarchical scope.** Inner blocks may read and use bindings from
  enclosing scopes, but may **not** re-declare (shadow) a name already in scope —
  that is a `SYMBOL_DUPLICATE_LOCAL` error — and no local may reuse the name of a
  top-level `LET`/`MUT` visible from its file — `SYMBOL_SHADOWS_TOP_LEVEL_BINDING` —
  or of an `ENUM` visible from its file — `SYMBOL_SHADOWS_ENUM` (see the resolver
  scope model below).
- **Outer `MUT` reassignment.** An inner block may reassign an enclosing `MUT` (same live scope, same cell).
- **Collection representation follows the binding.** A collection bound with `LET` is an immutable, fixed snapshot. A collection bound with `MUT` is a locally mutable, growable buffer while it remains in that live binding. Binding a `MUT` collection to `LET`, such as `LET snap = pts`, creates an immutable snapshot; if `pts` is used afterward the snapshot is an independent copy, and if `pts` is not used afterward the compiler may freeze and move the buffer.
- **Bindings die at `END`/scope exit.**
- **Compile-time constants.** A `LET` bound to a constant expression *is* a constant expression (usable where one is required). There is no separate `CONST`.
- **Module-level state.** A top-level `MUT` is module state: one cell per package instance, set from its declaration before the language entry runs (`./mfb spec memory program-startup`) and live for the whole of that instance. Every started thread gets a fresh instance of the project that declares its entry, so no thread can see another thread's module state (§16). There is no `GLOBAL` keyword, and module state is not an implicit global in the sense of principle 3. It is declared, and only code that can name it under §13 visibility can read or write it. Importers see it only through an explicit `EXPORT MUT`. A self-update of a module-level collection, or of a field of a module-level record, runs in place exactly as it does on a local (`./mfb spec memory collections`, *Self-updates*).

```basic
LET x = 10
IF cond THEN
  LET y = x + 1           ' OK: inner sees outer x
END IF
' io::print(toString(y))       ' ERROR: y died at END IF

MUT total = 0
FOR i = 1 TO 10
  total = total + i       ' OK: reassigns enclosing MUT
NEXT
```

## Resolver scope model

The resolver tracks every in-scope name for a function in **one flat
per-function map** (`name -> Symbol`). Parameters and locals share that single
map — there is no separate parameter namespace and no nested chain of scope
frames. The map is seeded with the function's parameters and then threaded
through the body as statements are resolved.

What introduces a **local** into the map:

- `LET`/`MUT`/`RES` bindings (the `Let` statement form),
- the `FOR` counter variable,
- the `FOR EACH` element variable,
- a `MATCH` case's union-pattern binding (`MATCH … Type(binding)`),
- an inline-`TRAP` handler binding (`expr TRAP(e) ... END TRAP`),
- lambda parameters,
- the function-level `TRAP` binding.

<!-- [[src/resolver/resolution/body.rs:resolve_statement]] [[src/resolver/resolution/body.rs:resolve_expression]] -->


Function parameters are inserted first; a parameter whose name collides with an
earlier parameter is `SYMBOL_DUPLICATE_LOCAL`.
[[src/resolver/resolution/mod.rs:resolve_function]]

### No shadowing of an in-scope local

Re-declaring a name that is **already live** in the function's flat map is
`SYMBOL_DUPLICATE_LOCAL`. Every site that introduces a local checks before it
inserts: a parameter, a `LET`/`MUT`/`RES`, a `FOR` or `FOR EACH` variable, a lambda
parameter, a `MATCH` pattern binding, an inline-`TRAP` binding, and the
function-level `TRAP` binding (which sees the body's top-level locals). There is no
shadowing: an inner binding may not re-use a name still visible from an enclosing
block.

```basic
LET x = 10
LET x = 20                ' ERROR: SYMBOL_DUPLICATE_LOCAL
FOR x = 1 TO 3            ' ERROR: x is already in scope
NEXT
```
[[src/resolver/resolution/body.rs:resolve_statement]]

### No local reuses a visible top-level binding's name

A local introduced at any of those sites whose name equals a top-level `LET`/`MUT`
**visible from its file** is `SYMBOL_SHADOWS_TOP_LEVEL_BINDING`, reported at the
local's line and naming the top-level declaration. Visible means `PUBLIC`/`EXPORT`
anywhere in the project, or `PRIVATE` in the same file. The rule does not cover a
function, type, union, enum or resource name; another file's `PRIVATE`
binding; an imported package's binding (reachable only as `pkg::Name`); a
compiler-internal name; or a local inside a built-in package's source. A name
already live as a local is reported as `SYMBOL_DUPLICATE_LOCAL` instead, and each
binding is checked exactly once — a `MATCH` pattern binding once per `CASE`,
guarded or not.

```basic
LET limit = 5
FUNC f(limit AS Integer) AS Integer   ' ERROR: SYMBOL_SHADOWS_TOP_LEVEL_BINDING
  RETURN limit
END FUNC
```
[[src/resolver/resolution/body.rs:check_new_local]]

### No local reuses a visible enum's name

A local introduced at any of those sites whose name equals an `ENUM` **visible
from its file** (same visibility test as above) is `SYMBOL_SHADOWS_ENUM`, reported
at the local's line and naming the enum's declaration. `Name.Member` reads an enum
member when `Name` is an enum and a field when `Name` is a value, so a local of an
enum's name would make every `Name.Member` in its scope ambiguous. An imported
package's enum (reachable only as `pkg::Name`), another file's `PRIVATE` enum and a
built-in package's enum (`app::Mode`) are not covered. A top-level `LET`/`MUT` of
an enum's name is already `SYMBOL_DUPLICATE_TOP_LEVEL`.

```basic
ENUM Color
  Red, Blue
END ENUM
FUNC f() AS Integer
  LET Color = 3                       ' ERROR: SYMBOL_SHADOWS_ENUM
  RETURN Color
END FUNC
```
[[src/resolver/resolution/body.rs:check_new_local]]

### Straight-line locals persist to later siblings

Within one straight-line block the locals map is mutated in place, so a `LET`
declared earlier is visible to every later sibling statement in the same block:

```basic
LET a = 1
LET b = a + 1             ' OK: a is in scope for the rest of this block
```

### Nested blocks clone the local set

The bodies of `IF`/`ELSE`, `WHILE`, and `DO … UNTIL` are resolved as **nested
blocks**: the resolver clones the current locals map, resolves the body against
the clone, and discards it. Bindings introduced inside such a block therefore do
**not** leak out to following sibling statements. (This is why a name declared in
an `IF` body is gone after `END IF`, while still being unable to collide with —
and not shadow — an outer name, since the clone already contains it.)

`FOR` and `FOR EACH` bodies are likewise resolved against a clone that already
holds the loop variable, so the counter/element and any bindings inside the loop
body do not escape the loop. A `MATCH` case body is resolved against a clone that
holds the case's union binding (when present), so per-case bindings stay local to
the case.
[[src/resolver/resolution/body.rs:resolve_nested_block]]

### MATCH guards see the union binding

A `MATCH` case guard is resolved against its own clone of the locals map, and
when the case uses a union pattern the guard clone has the union binding inserted
**before** the guard expression is resolved. The guard can therefore reference
the bound payload, exactly as the case body can.
[[src/resolver/resolution/body.rs:resolve_statement]]

### The TRAP binding sits on top of the body's locals

A function-level `TRAP` handler is resolved against a **clone of the locals map
that existed after the function body was resolved**, with the trap's error
binding inserted on top. The handler thus sees the function's parameters (and any
function-level locals captured into that map) plus its own error binding, while
the trap binding itself is confined to the handler. An inline `expr TRAP(e) …`
handler works the same way at expression granularity: it clones the locals
visible at that point and adds the handler binding `e`.
[[src/resolver/resolution/mod.rs:resolve_function]] [[src/resolver/resolution/body.rs:resolve_expression]]

## See Also

* ./mfb spec language resource-management — `RES` ownership, `STATE`, and drop semantics referenced throughout
* ./mfb spec language memory-semantics — the lexical scope-drop cleanup that ends bindings at `END`
* ./mfb spec language types — defaultable types behind `MUT x AS T` and collection value semantics
* ./mfb spec architecture frontend — the resolver that implements the flat per-function scope model
