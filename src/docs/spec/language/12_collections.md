# 12. Collections (owned, binding-driven mutability)

All access is via free functions — **no indexing brackets, no key brackets**. Brackets construct values; functions read and update them.

A list, map or set literal may span lines: a newline inside its unclosed `[`/`{` is not a statement separator, a `'` comment may end any line inside it, and one trailing comma before the closer is allowed (`[⏎  "AED",⏎  "AFN",⏎]`). The value is identical to the one-line literal. The rule is lexical and is owned by `./mfb spec language lexical-structure` §2.6.

List literals use the declared or otherwise expected `List OF T` element type when one is available; otherwise the element type is inferred from the first item. Every element must be compatible with that element type. This allows annotated lists of union members, such as `LET shapes AS List OF Shape = [Circle[5], Rect[2, 3]]`. A list or map VALUE of members is accepted there too — `LET shapes AS List OF Shape = circles` with `circles AS List OF Circle` — as a converted copy whose elements are tagged as the union; the reverse (a `List OF Shape` where a `List OF Circle` is expected) is a type mismatch (`./mfb spec language types` §4.3).

**Bare-literal synthesis is asymmetric.** With no expected `List` type, the element type is taken from the **first** element only; every later element must then be *expression-compatible* with that fixed type. The check is one-directional — there is no join or numeric widening across elements — so element order matters. `[1, 2.0]` infers `List OF Integer` and **rejects** `2.0` (`TYPE_LIST_ELEMENT_MISMATCH`), while `[2.0, 1]` infers `List OF Float` and accepts the `Integer`, because an `Integer` is expression-compatible with `Float` but not the reverse. See type-inference (`./mfb spec architecture type-inference`) for the directional compatibility rule. Element-type inference direction is computed during type inference, but the mismatch itself is rejected on the IR by the semantic verifier. [[src/ir/lower/typing.rs:expression_type]] [[src/ir/verify/mod.rs]] [[src/ir/verify/values.rs:check_value_depth]]

```basic
LET list  = [1, 2, 3]                          ' List OF Integer (literal)
LET first = collections::get(list, 0)           ' read (fallible -> auto-propagates)
LET list2 = collections::append(list, 4)        ' new immutable snapshot
LET safe  = collections::getOr(list, 99, 0)     ' read with default, never fails

LET m  = Map OF String TO Integer { "a" := 1, "b" := 2 }   ' literal
LET a  = collections::get(m, "a")               ' read (fallible)
LET m2 = collections::set(m, "c", 3)            ' new map
LET n  = len(list)

LET s  = Set OF Integer { 1, 2, 3 }             ' literal (duplicates collapse)
LET s2 = collections::add(s, 4)                 ' new set (idempotent insert)
LET has = collections::contains(s, 2)           ' membership test

MUT pts AS List OF Vec3 = []
pts = collections::append(pts, v)               ' in-place append on the mutable buffer
```

- `collections::get` can fail (missing key / out-of-range index fails with an `Error`) and therefore auto-propagates. Use `collections::getOr(coll, key, default)` for the common defaulted read.
- A collection bound with `LET` is an immutable snapshot. Update functions such as `collections::append` and `collections::set` may read it and produce a new collection value, but assigning back to the same `LET` binding or otherwise modifying it is a compile-time error.
- A collection bound with `MUT` is a locally mutable buffer. When the result of an update function is assigned back to the same `MUT` binding, such as `pts = collections::append(pts, v)` (a *self-update*), the update is performed destructively in place instead of allocating a replacement collection. This is a guarantee, not an optimization the compiler may skip: it holds at every optimization level, and the cost of a self-update is proportional to the elements it adds, removes or moves — or, for an operation that must test or rewrite every element (`filter`, `sort`, `transform`, …), the elements it tests — never to the size of the part of the collection it leaves alone. So a loop that grows or trims a `MUT` list one element at a time is linear, not quadratic. [[src/codegen/collection/assign/self_update/mod.rs:try_inplace_self_update]]
- Update helpers are semantically pure functions. `collections::append(pts, v)` by itself computes and discards a result; it has no lasting effect unless the result is assigned, returned, passed, or otherwise consumed. Only the assignment back to the same `MUT` binding updates in place. The guarantee never breaks value semantics: a binding such as `LET keep = pts` taken before the update still holds the old value, and a `FOR EACH` over the binding walks the value it began with. The sites the guarantee covers and the per-operation cost are in `./mfb spec memory collections` (Self-updates).
- Update functions on `MUT` collections preserve ownership semantics at boundaries: passing or returning the collection freezes it into an immutable owned value (§14).
- Containers own their contents. Adding a value to a collection stores an owned value in the collection, never a non-owning reference to an external binding. The one exception is a resource handle: a `List` element or `Map` value may hold a **pointer** to a resource (a copy of the one handle pointer). The resource itself is owned by a *scope*, not by the collection; the collection closes nothing (§15.6).
- A map never holds two entries with equal keys. A `Map OF K TO V { ... }` literal that names the same **constant** key twice (a literal, or a negated numeric literal) is a compile-time error, `TYPE_DUPLICATE_MAP_KEY`, reported at the literal. Two constant keys are the same key when their VALUES are equal under the map's key equality, however they are spelled: `1.0` and `1.00` (or `1e0`) are one `Float` key, `1.50` and `1.5` one `Fixed` or `Money` key, while `Float` keys compare bitwise, so `0.0` and `-0.0` are two. [[src/ir/map_keys.rs:constant_map_key]] [[src/ir/verify/values.rs:check_value_depth]] Keys that are not constants are judged at run time: the literal evaluates every key and value in source order and then inserts the entries in order, and when a key equals an earlier one (with the same equality `collections::set` uses, so `Float` keys compare bitwise and `0.0` and `-0.0` are two keys) the literal raises `ErrInvalidArgument` (77050002) and no map is built. Like a raising operator, it is a raise site: an inline `TRAP` on the expression catches it, and it makes an enclosing function fallible (`./mfb spec language error-model`). A literal with fewer than two keys, or whose keys are all constants (necessarily distinct), cannot raise this error. [[src/ir/map_keys.rs:map_literal_keys_can_collide]] [[src/codegen/collection/layout/builder_collection_layout/map_literal.rs:lower_checked_map_literal]]
- A `LET` collection does not allow replacement of its elements. Ordinary data elements have value semantics; a `RES` element points to the same resource and mutable `STATE` as other holders (§15.6).

The global `len` is always available. Every other helper lives in the
`collections` package and requires `IMPORT collections` (a built-in package, so
no manifest dependency is needed). The package members fall into two
implementation groups. [[src/codegen/builtins/collections/mod.rs]]

**Native members** — code-generated list/map primitives whose
IR target is dequalified back to the bare native name:
`collections::get`, `collections::getOr`, `collections::set`,
`collections::append`, `collections::prepend`, `collections::insert`,
`collections::removeAt`, `collections::removeKey`, `collections::keys`,
`collections::values`, `collections::hasKey`, `collections::contains`,
`collections::forEach`, `collections::transform`, `collections::filter`,
`collections::reduce`, `collections::sum`, `collections::find`,
`collections::mid`, `collections::replace`, `collections::repeat`. The `find`/`mid`/`replace` members
here are the **List** overloads only; their `String` overloads live in
`strings::`. The **Set** members `collections::add` (idempotent insert),
`collections::remove` (no-op when absent), and `collections::toList` (elements in
insertion order) are native too, and `collections::contains` gains a `Set OF T`
overload alongside its `List OF T` one. [[src/codegen/builtins/collections/mod.rs:register]]

**Source generics** — generic MFBASIC functions defined in a bundled MFBASIC
source companion and injected when the package is imported. [[src/codegen/builtins/collections/mod.rs]]
A call `collections::sort(x)` is rewritten to `__collections_sort(x)` during
monomorphization and instantiated like any generic function:
`collections::sort`, `collections::sortBy`, `collections::take`,
`collections::drop`, `collections::reduceRight`, `collections::any`,
`collections::all`, `collections::findIndex`, `collections::findLastIndex`,
`collections::groupBy`, `collections::mapValues`, `collections::flatten`,
`collections::zip`, `collections::chunks`, `collections::window`,
`collections::distinct`, `collections::merge`, `collections::partition`. The
set-algebra generics `collections::toSet`, `collections::union`,
`collections::intersection`, `collections::difference`,
`collections::symmetricDifference`, `collections::isSubset`,
`collections::isSuperset`, and `collections::isDisjoint` are source generics too:
each is pure (returns a new value, mutates nothing) and instantiated only for a
comparable element type.

Comparability/orderability constraints (enforced on the IR by the semantic verifier):

- `collections::contains`, `collections::find`, and `collections::replace`
  require a **comparable** element type.
- A `Map OF K TO V` key type `K` must be comparable, enforced by
  the semantic verifier ("Map key type"); a resource
  handle may never be a `Map` key. [[src/ir/verify/operands.rs:check_map_key_comparable]]
  A declared `Set`/`Map` type breaking the rule is reported once per declaration:
  when an `AS T` binding, local or top-level, is initialized by a `Set`/`Map`
  literal of exactly `T`, the literal reports it, and otherwise the declaration
  does. [[src/ir/verify/operands.rs:check_declared_binding_type]]
- A type is comparable when it is `Boolean`, `Byte`, `Error`, `ErrorLoc`,
  `Fixed`, `Float`, `Integer`, `Money`, `Scalar`, `Nothing`, `String`, an `ENUM`, or a `TYPE`
  record whose fields are all comparable. `List`, `Set`, `Map`, function values,
  resources, threads, and `UNION` types are not comparable. A
  `Set OF T` therefore requires a comparable element type `T`, exactly as a
  `Map` key does. [[src/ir/verify/operands.rs:is_comparable_seen]]
- `collections::sort`/`collections::sortBy` order their elements/keys with the
  `<` operator, so the element (or key) type must be orderable; `distinct`
  relies on `contains` and therefore requires a comparable element type.

`collections::zip` produces a `List OF Pair OF (A, B)`, and
`collections::partition` produces a `Partition OF T`. `Pair OF (A, B)` (fields
`first`, `second`) and `Partition OF T` (fields `matched`, `unmatched`) are
compiler-owned generic record templates in the always-in-scope builtin prelude; [[src/ast/manifest.rs:builtin_prelude_file]] they are constructed and field-accessed
like ordinary records. `MapEntry OF K TO V` (fields `key`, `value`) is the
compiler-owned record yielded when iterating a `Map` with `FOR EACH`.

The names `toMap`, `zipWith`, and `filterEntries` are reserved but not exported.

The native collection memory layout — one uniform contiguous header + lookup
table + packed data region for both `List` and `Map` — is specified by the
memory spec, "Collections" (`./mfb spec memory collections`).

`FOR EACH` over `List OF T` visits items left to right. `FOR EACH` over `Set OF T` yields each element `T` once, in insertion order. `FOR EACH` over `Map OF K TO V` visits `MapEntry OF K TO V` values in the map's implementation-defined stable iteration order.

## See Also

* ./mfb spec memory collections — the native `List`/`Map` memory layout
* ./mfb man collections — collection built-in help
* ./mfb spec language types — collection type forms and defaults
* ./mfb spec architecture type-inference — directional expression-compatibility rule behind bare list-literal element synthesis
