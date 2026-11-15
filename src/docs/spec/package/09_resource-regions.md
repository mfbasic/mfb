# Resource regions

Resource cleanup is derived from typed bindings, nested scopes, and each function's encoded `resource_owners` map. A `Float` owner can transfer cleanup responsibility to another binding; it is not necessarily the binding that first introduces the handle. There are no explicit `RESOURCE_ENTER`, `RESOURCE_LEAVE`, or `RESOURCE_CLOSE` nodes. Native lowering reconstructs cleanup using these ownership decisions. Explicit close and scope cleanup are distinct operations; their source-level contract belongs to `./mfb spec language resource-management`. [[src/ir/binary/mod.rs:encode_function]] [[src/ir/binary/mod.rs:decode_resource_owners]]

A `Float` owner names its target collection by binding name. When an importer merges the package, a target that is one of the package's own globals is renamed with the global itself — to its identity-prefixed `<id>.<package>.<name>` (or the linked definition's name) — so the merged function's resource still floats to that module-level collection and is closed by the module owner at teardown, exactly as in-project; a local target keeps its name. [[src/ir/package.rs:prefix_package_symbols]]

Concretely for the encoding: because regions are nested in the IR tree, every exit path is bounded by its enclosing region — there are no PC ranges to reconstruct and no "jump into a cleanup region" to reject. The compiler-generated drop is not itself encoded as an op; it is reconstructed at merge/lower time, keyed off the binding's resource type and the close function recorded in `RESOURCE_TABLE`. The structured Binary Representation therefore makes the lifetime directly verifiable from each binding's type and scope.

The implicit-drop model above is the only mechanism: the package format has no per-function cleanup table (MFPC 3 removed the always-empty one, see `functions`).

## Derived secondary-close audit

Which package functions can record a secondary close failure is derived from the package's own two views of its resources, never stored: a function qualifies when its IR body holds a binding or value of a resource type whose `RESOURCE_TABLE` entry has the close-may-fail flag. The walk is the writer's own resource-type scan over the decoded IR. `mfb pkg info` lists those functions under `Resource Close Audit` and `mfb audit` reports each as `AUDIT-RESOURCE-SECONDARY-CLOSE`. [[src/binary_repr/builder.rs:secondary_close_functions]] [[src/binary_repr/writer/resource_scan.rs:ops_use_type]]

The resource → close-function mapping that the lexical drop relies on lives in `RESOURCE_TABLE` (see `native-bindings`): each entry maps a resource `typeId` to a `closeFunctionId` and flags (native/standard/sendable/close-may-fail).

## See Also

* ./mfb spec language resource-management — the source-level resource model
* ./mfb spec memory — runtime value and resource representation
