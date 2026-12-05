# Native IR (NIR)

The Native IR is the last shared, target-independent representation before
per-target code generation. `lower_module` lowers an `IrProject` into a
`NirModule`; the structure mirrors the shared IR almost one-for-one, with three
classes of change layered on top: builtin calls are split into **native-direct**
vs **runtime-call** routing, native `LINK` functions are turned into
call-routing imports plus a load-time initializer, and every emitted entity is
assigned its final, mangled link symbol. The shared IR it lowers from is
`./mfb spec architecture ir`; the concrete `_mfb_fn_` callee names it consumes
originate in `./mfb spec architecture monomorphization`.
[[src/target/shared/nir/mod.rs:NirModule]] [[src/target/shared/nir/lower.rs:lower_module]]

By the time `lower_module` runs, imported packages have already been decoded and
merged into the `IrProject` (see `merge_packages`), so every function flows
through this one lowering and there are no package-level imports left to resolve.
[[src/target/shared/nir/lower.rs:merge_packages]]

### Link once (bug-1094)

A package build compiles every builtin it imports into its own `.mfp`, so a builtin
reached from the program and from a package (or from two packages) arrives as more
than one copy. Each package's own functions and globals are renamed to its identity
(`<id>.<package>.<name>`) before they are merged, and its types to `<package>.<Name>`,
so no two copies would ever meet by name. Before that renaming the merge decides, per
package, which of its builtin entries — the functions, bindings and types whose names
pass `is_builtin_internal` — are **the same** as the definition already linked under
that name: the executable's own copy, or else the first package's.

"The same" is structural. The package's entry, with every name it reaches resolved the
way this merge resolves it, must encode to exactly the bytes of the linked definition
in the `.mfp` wire form (which records every IR node), once the local names each
function binds itself (parameters, `LET`/`MUT` and generated temporaries, loop, match
and `TRAP` binders) are renamed canonically in binding order. Each unit numbers its
generated locals from its own counter, so this is what lets two lowerings of one
builtin meet; the renaming is one bijection between the two functions' bound names,
every name a function does not bind (a global, function, type or field) must match as
written, and a function with a bound name used before its binding, or used where a type
name is read, is never the same as anything.
[[src/ir/link_once/canonical.rs:canonical_function]] A reference the package keeps
under its own identity can never equal one the linked copy spells otherwise, so an
entry that reaches anything not linked is not linked either; that is repeated until
nothing more drops out. A linked entry takes the linked definition's name, so the
merge keeps one definition, and one storage slot and one initializer for a global;
the global initializes with the unit that defined it first. Every other entry is
renamed exactly as before, so a copy that differs in any way (another compiler
version's body, a paired helper chunk, a different free name) is
linked as its own instance. The rule runs at every `-O` level and does not change
the `.mfp` format. [[src/ir/link_once.rs:link_once]]
[[src/ir/package.rs:prefix_package_symbols]]

**A `type` field in the tables below is a rendering, not the representation.**
NIR nodes carry `ParameterType`, the same variant tree the shared IR carries; the
`-nir` dump and the `.ncode` goldens print `ParameterType::name()` because a JSON
dump needs a string. Nothing in NIR or in a target backend recovers structure by
splitting that string — the shape is read off the variant
([architecture type-name-encoding](./mfb spec architecture type-name-encoding)).
The one apparent exception is `mov_imm`'s `"type"` attribute, which is not a type
at all: it is the immediate encoder's width/interpretation class, and its tokens
are enumerated by `target::shared::abi::immediate_class`.

## Module shape

```text
NirModule {
  target          : String                  // e.g. "macos-aarch64"
  build_mode       : NativeBuildMode          // console | macos-app | linux-app | windows-app
  project          : String
  entry            : Option<NirEntryPoint>
  globals          : Vec<NirGlobal>
  types            : Vec<NirType>            // type | union | enum
  imports          : Vec<NirImport>         // LINK call-routing entries
  runtime_helpers  : Vec<RuntimeHelper>     // helper groups this module needs
  functions        : Vec<NirFunction>
  link_functions   : Vec<IrLinkFunction>    // carried verbatim from IR
  link_cstructs    : Vec<IrCStruct>
  native_resources : Vec<IrNativeResource>
  native_libraries : NativeLibraryTable
  stdin_log_cap   : u64
  max_buffer_bytes : u64
  debug           : DebugOptions
}
```

If the project has any global bindings, `lower_functions` prepends a synthetic
private `func` (returning `Nothing`) named `#mfb_init_globals_<project>` whose body is one `StoreGlobal`
per binding; it runs before user code to materialize global initializers. The name starts with the
internal sigil `#`, which no user identifier can contain, so a user `FUNC __mfb_init_globals_<project>`
is an ordinary, distinct function, and the initializer's symbol is in the internal `_mfb_ifn_` namespace.
The function carries one `file` (the first binding's), so each binding's value is lowered with
every location-bearing node stamped with that binding's own file (`NirSourceLoc::file`, the stamp leaf inlining
also uses): an error a later file's initializer raises names that file, not the function's.
[[src/target/shared/nir/lower.rs:lower_binding_value]]
[[src/target/shared/nir/lower.rs:lower_functions]]
[[src/target/shared/nir/lower.rs:lower_global_initializer]]
[[src/target/shared/nir/symbols.rs:global_initializer_name]]

The module the backend consumes (and the `-nir` dump) is the one the Opt1 seam
returns, so at `-O1` and above it holds only the functions some root reaches:
call-graph DCE drops the rest, mutually recursive orphans included. The roots
are the entry, the global initializer above, every function a global's
initializer value names, and the builtin helpers emitted native code enters by
symbol rather than by a NIR call (`natively_called_helpers_for`): each helper
declares the builtin members whose emission brings the code that branches to it —
a `crypto` member's lowering, or `canvas.startGraphics`, whose graphics-thread
trampoline enters the canvas render loop — and is a root only in a module that
calls one (a package's declared helpers are kept as a set, found by repeating the
walk until it names no new one). An import the program never calls therefore
keeps none of them, and a canvas program keeps only the part of `canvas` it
reaches. The process-global canvas state, the graphics thread's arena slice and
each app backend's canvas hooks are gated on the module calling any `canvas::`
runtime helper, not on a presenting one, or dropping a value through one. The
object plan also emits what no NIR call names: the runtime call those window
hooks branch to by symbol, `canvas.signalRedraw` (`APP_TOOLKIT_CALLS`), and the
resource closes a drop of a global or binding of a declared record or union
reaches through its record fields — a `canvas::DrawItem` reaches the image and
font closes (`produced_resource_closes`). From there a direct call, a function
value (`FunctionRef`/`Closure`) and a parameter default keep their callee. At
`-O0` every lowered function is kept. A by-symbol caller missing from the root
list fails the build (`internal relocation target … is not defined`) rather
than producing a binary.
[[src/optimizer/opt1/callgraph.rs:eliminate]]
[[src/optimizer/opt1/plans/globals.rs:reachable_from]]
[[src/codegen/registry/lookup.rs:natively_called_helpers_for]]
[[src/codegen/runtime/canvas/entry.rs:render_loop_symbol]]
[[src/codegen/runtime/canvas/entry.rs:GRAPHICS_START_MEMBERS]]
[[src/codegen/engine/analysis/module_analysis/mod.rs:module_uses_canvas]]
[[src/codegen/runtime/canvas/surface.rs:APP_TOOLKIT_CALLS]]
[[src/target/shared/plan/symbols.rs:produced_resource_closes]]

## Op set

`NirOp` is the statement vocabulary inside a function body. Lowering from `IrOp`
is structural (`lower_op` recurses through nested bodies via `lower_ops`); the
only renames are `IrOp::AssignGlobal` -> `StoreGlobal` (with an empty `type_`
and a wrapped value) and otherwise a 1:1 mapping.
[[src/target/shared/nir/lower.rs:lower_op]] [[src/target/shared/nir/mod.rs:NirOp]]

| Op | JSON `"op"` | Fields | Notes |
|----|-------------|--------|-------|
| `Bind` | `bind` | `mutable`, `name`, `type`, `value?` | `LET`/`MUT` local binding |
| `StoreGlobal` | `storeGlobal` | `name`, `type`, `value?` | global init + `IrOp::AssignGlobal` (empty `type`) |
| `Assign` | `assign` | `name`, `value` | reassign a `MUT` local |
| `StateAssign` | `stateAssign` | `resource`, `value` | replace a `RES` binding's `STATE` payload |
| `Return` | `return` | `value?` | |
| `ExitLoop` | `exitLoop` | `loop` (`for`/`do`/`while`) | |
| `ContinueLoop` | `continueLoop` | `loop` | |
| `ExitProgram` | `exitProgram` | `code` | |
| `Fail` | `fail` | `error` | raise into the enclosing `TRAP`/result |
| `Eval` | `eval` | `value` | evaluate for effect, discard result |
| `If` | `if` | `condition`, `then[]`, `else[]` | |
| `Match` | `match` | `value`, `cases[]` | cases carry pattern + optional guard |
| `While` | `while` | `loop`, `condition`, `body[]` | pre-test loop |
| `For` | `for` | `name`, `type`, `start`, `end`, `step`, `body[]` | header `loc` drives increment-overflow origin (not serialized) |
| `DoUntil` | `doUntil` | `condition`, `body[]` | post-test loop |
| `ForEach` | `forEach` | `name`, `type`, `iterable`, `body[]` | |
| `Trap` | `trap` | `name`, `body[]` | error-handler region |

`LoopKind` serializes as the lowercase strings `for` / `do` / `while`.
[[src/ast/types.rs:LoopKind]]

A `Match` case is a `NirMatchPattern` (`Else`, `Value(v)`, or `OneOf([v…])`),
an optional guard value, and a body. Patterns serialize with `"kind"` of
`else` / `value` / `oneOf`. [[src/target/shared/nir/mod.rs:NirMatchPattern]]

The code generator lowers a `Match` one of three ways. When every arm is
unguarded and each pattern is a literal `Integer`/`Byte`, an enum member (its
ordinal) or a union member (its tag word) — `CASE ELSE`, if present, last — the
match is *key-literal*: its key is computed once (a union's tag word loaded once)
and dispatched before any arm. With at least 4 distinct keys filling at least
40 % of a span of at most 1024 (and `|min| ≤ 2047`), it rebases the key by the
smallest key, branches unsigned-above to the default — the `CASE ELSE` arm, or the
match end — and dispatches through one `br_table` whose holes also name the
default (plan-171-F, every level). A key-literal match the table does not take
whole is, at `-O1` and above, a *sparse switch* (plan-191-A, the "Switch lowering
strategies" row) when it has at least 4 distinct keys or its keys form a bit test:
`optimizer::switch_lowering::plan_clusters` partitions the sorted keys into the
fewest clusters, each a single key, a sub-range that passes the table rule above
(its own bounded `br_table`), or a *bit test* — keys within 64 consecutive values
going to at most three arms (at least 3 keys for one arm, 5 for two, 6 for three),
dispatched as `1 << (key - base)` (`lslv`) and-ed with one mask per arm, `base` 0
when every key is already in `0..=63`. The clusters are searched by a balanced
binary search on their lower bounds (a signed `key >= pivot` takes the right
half) down to leaves of at most 3 clusters, tested in key order; a leaf ends in a
branch to the default. A cluster whose bounds the search has already established
drops its bounds compare, and a single key the search has pinned is a plain
branch. A key outside `0..=2047` is compared through a register (`mov_imm` of its
two's-complement bits), never as a `cmp_imm`. Each arm then follows under its own
label in source order. A key named by two arms belongs to the first, as in source
order. Every other `Match` — any guard, a `String`/`Float`/`Fixed`/`Money`/record
scrutinee, a key-literal match with fewer than 4 keys and no bit test, and every
non-table key-literal match at `-O0` — is a chain: the scrutinee stored once, then
per arm a reload, the compare and a branch to the next arm. All three run the same
arm bodies (binds, guard, body).
[[src/codegen/engine/control/builder_control/match_table.rs:classify_match_table]]
[[src/codegen/engine/control/builder_control/match_table.rs:sparse_switch]]
[[src/codegen/engine/control/builder_control/match_table.rs:lower_match_table]]
[[src/codegen/engine/control/builder_control/match_switch.rs:emit_switch]]
[[src/optimizer/switch_lowering.rs:plan_clusters]]
[[src/codegen/engine/control/builder_control/match_table.rs:lower_match_arm]]

## Value taxonomy

`NirValue` is the expression vocabulary. Most variants are a structural copy of
the matching `IrValue`. Two variants carry no IR counterpart and are *introduced*
during NIR lowering: `RuntimeCall` (a builtin routed to a runtime helper, see
below) and `Global` gains a `type_` field that lowering fills with an empty
type — rendered as an empty string in the dump (the IR `Global` is just a
name). [[src/target/shared/nir/lower.rs:lower_value]]
[[src/target/shared/nir/mod.rs:NirValue]]

| Value | JSON `"kind"` | Shape |
|-------|---------------|-------|
| `Const` | `const` | `type`, `value` (both strings) |
| `Local` | `local` | `name` |
| `LocalRef` | `localRef` | `name`, `type` — address of a slot (a reference), to capture a `MUT` into a non-escaping callback env |
| `Global` | `global` | `name`, `type` (`type` empty after lowering) |
| `FunctionRef` | `functionRef` | `name`, `type` |
| `Closure` | `closure` | `name`, `type`, `captures[]` |
| `Capture` | `capture` | `index`, `type`, `byRef` (emitted only when true) |
| `Call` | `call` | `target`, `args[]` — user fn or native-direct builtin |
| `CallResult` | `callResult` | `target`, `args[]` — fallible call returning a Result |
| `Checked` | `checked` | `type`, `value`, `observe` — evaluate `value` with its domain-error exits captured, yielding a `#Result OF <type>`; the operator twin of `CallResult`. `value` is call-free. With `observe` a `Float` result is also checked for finiteness (an observation boundary); without it the capture covers domain errors only. |
| `RuntimeCall` | `runtimeCall` | `helper`, `target`, `args[]` — **NIR-only**, builtin routed to a runtime helper |
| `Constructor` | `constructor` | `type`, `args[]` |
| `UnionWrap` | `unionWrap` | `union`, `member`, `value` |
| `UnionExtract` | `unionExtract` | `type`, `value` |
| `ResultIsOk` | `resultIsOk` | `value` |
| `ResultValue` | `resultValue` | `value` |
| `ResultError` | `resultError` | `value` |
| `WithUpdate` | `with` | `type`, `target`, `updates[]` (`field`/`value`) |
| `ListLiteral` | `list` | `type`, `values[]` |
| `SetLiteral` | `set` | `type`, `values[]` |
| `MapLiteral` | `map` | `type`, `entries[]` (`key`/`value`) |
| `MemberAccess` | `memberAccess` | `target`, `member` |
| `Binary` | `binary` | `op`, `left`, `right` |
| `Unary` | `unary` | `op`, `operand` |

`Call`, `CallResult`, `RuntimeCall`, `Binary`, and `Unary` each carry a
`NirSourceLoc { line, column, file }` for runtime-error attribution. `file` is
`0` for the owning `NirFunction::file`; a non-zero value is an interned path
(`source_file_id` / `source_file_name`) that leaf-function inlining sets on the
nodes it moves out of another source file, and the error emission uses it for
`ErrorLoc.filename` in place of the function's file. The `loc` is *not*
serialized to JSON. (`NirOp::For` carries one too, for its increment overflow;
`NirValue::source_loc` / `NirOp::source_loc` name every node that has one.)
Every file these locations name gets a string data object, collected by a
`NirVisitor` walk over the emitted functions' bodies rather than from the
function list: a helper inlined into another file's caller and then dropped
leaves nodes naming a file no surviving function owns (bug-1119).
[[src/codegen/memory/data/data_objects/string_values.rs:collect_source_file_values]]
[[src/target/shared/nir/mod.rs:NirSourceLoc]] [[src/target/shared/nir/mod.rs:source_file_id]] [[src/codegen/error/emission/builder_error_emission.rs:error_filename]]

### Traversal seam

Analyses that recurse over `NirOp`/`NirValue` share one traversal: the
`NirVisitor` trait and its `walk_ops`/`walk_op`/`walk_value` free functions in
[[src/target/shared/nir/visit.rs]]. An analysis implements the trait, overrides
only the nodes it cares about, and inherits complete recursion for the rest;
adding a `NirOp`/`NirValue` variant is a compile error in the one `walk_*`
function rather than a silent gap across the many collectors. The `walk_op`
recursion for `Match` visits the scrutinee, the pattern's values, the
`WHEN … WHERE` **guard**, and the body — walking the guard is a load-bearing
invariant: a runtime call or platform import used only in a guard still executes. The IR value tree has the analogous depth-bounded
`visit_value`/`visit_value_mut` seam beside `IrValue` in
[[src/ir/value.rs]]. A rewriting pass over NIR uses the mutable twin,
`walk_ops_values_mut` / `walk_value_mut` (children before parents, the same
complete order), rather than hand-writing its own recursion.
[[src/target/shared/nir/visit.rs:walk_ops_values_mut]] Scope-sensitive analyses that thread a per-branch constants
map, and the code-emitting lowering passes, keep that state themselves and are
written directly against the enums rather than the shared seam. Such a hand-written
walker takes a `Match` case's expressions from `NirMatchCase::values` (the pattern's
value or each `OneOf` entry, then the guard; `values_mut` for a rewrite) rather than
spelling the pattern and guard out: the module analyses that decide which runtime data
a module needs (the Float error messages, per-call error strings, the stdin log, the
type-name and Unicode tables) skipped the guard and the `OneOf` list that way, and a
feature used only there failed the build with an unlocated "has no data object"
(bug-1965).
[[src/target/shared/nir/mod.rs:NirMatchCase]] [[src/codegen/engine/analysis/module_analysis/mod.rs:ops_use_call]]

## Call routing: native-direct vs runtime-call

The one semantically interesting rewrite happens in `lower_value` for
`IrValue::Call`. After the args are lowered, the target name decides the routing:

1. `is_native_direct_call(target)` -> keep as `NirValue::Call`. These builtins
   are lowered inline by the backend (no helper). The set includes every
   `native_builtin_target`, plus a fixed list: `len`, the `fs.path*` family,
   the numeric coercions (`toByte`/`toFixed`/`toFloat`/`toInteger`/`toString`), the
   `is*` predicates, and the `math.abs`/`math.min`/… inline-math group.
   [[src/target/shared/runtime/usage.rs:is_native_direct_call]]
2. Otherwise `helper_for_call(target)` -> if it returns a `RuntimeHelper`,
   rewrite to `NirValue::RuntimeCall { helper, target, args, loc }`. The helper
   families are listed in `./mfb spec architecture native`; the symbol the backend calls is
   `_mfb_rt_<helper>_<sanitized-target>` (`./mfb spec memory runtime-helper-abi`).
   [[src/target/shared/runtime/mod.rs:helper_for_call]]
   [[src/target/shared/runtime/mod.rs:RuntimeHelper]]
3. Otherwise (a user function) -> stay `NirValue::Call`; the backend mangles
   `target` to `_mfb_fn_…` at code-gen time.

`CallResult` retains its fallible-call form while receiving the same
default-argument fixups as `Call` (`./mfb spec memory fallible-call-abi`).

### Builtin default-argument rewrites

Filesystem calls receive omitted trailing arguments in both `Call` and
`CallResult` lowering: [[src/target/shared/nir/lower.rs:apply_default_args]]

```text
fs.openFile(path)          -> append Const String "read"         (mode default)
fs.openFileNoFollow(path)  -> append Const String "read"
fs.openWithin(root, path)  -> append Const String "read"
fs.createTempFile()        -> append RuntimeCall fs.tempDirectory  (dir default)
```

The injected `fs.tempDirectory` is itself a `RuntimeCall` (helper `Fs`), so the
0-arg temp-file form resolves the system temp directory at runtime.

## Symbol mangling

NIR is where final link symbols are assigned. All fragments are sanitized by
`symbol_fragment`: every byte outside `[A-Za-z0-9]`, including `_`, becomes
`_XX` with uppercase hexadecimal digits. Runtime helpers instead use
`symbol_for_call`, which replaces non-alphanumeric/non-underscore characters
with `_`. [[src/target/shared/runtime/mod.rs:symbol_for_call]]
[[src/target/shared/nir/symbols.rs:symbol_fragment]]

| Entity | Helper | Form |
|--------|--------|------|
| User function | `function_symbol` | `_mfb_fn_<fragment(name)>` |
| Internal (sigil `#…`) function | `function_symbol` | `_mfb_ifn_<fragment(rest)>` |
| Global | `global_symbol` | `_mfb_global_<fragment(project)>_<fragment(name)>` |
| Global initializer | `global_initializer_name` | NIR name `#mfb_init_globals_<fragment(project)>`, symbol `_mfb_ifn_<fragment(mfb_init_globals_<fragment(project)>)>` |
| Runtime helper call | (backend) | `_mfb_rt_<helper>_<sanitized(target)>` |
| `LINK` thunk | `link_thunk_symbol` | `_mfb_linker_<escaped(alias)>_<escaped(name)>` (the same byte-escape rule) |
| `LINK` init | `LINK_INIT_SYMBOL` | `_mfb_linker_init` |

`function_symbol` keys off `internal_name::strip_sigil`: a sigil-prefixed
(`#`) name lands in the reserved `_mfb_ifn_` namespace so a compiler-injected
builtin can never collide with a user function (always `_mfb_fn_`).
[[src/target/shared/nir/symbols.rs:function_symbol]]
[[src/target/shared/nir/symbols.rs:global_symbol]]
[[src/internal_name.rs:strip_sigil]]
How these symbols are emitted and relocated is `./mfb spec linker
symbols-and-relocations`.

## Native LINK routing

`link_routing_imports` walks `ir.link_functions` and, for each, emits a
`NirImport` whose `name` is `alias.func` and whose `symbol` is its
`link_thunk_symbol`. This re-uses the ordinary import-resolution path so a call
to a native function dispatches to its generated marshaling thunk. A re-export
alias (`ir.link_aliases`) gets a second import routing to the same thunk, under
the bare alias name. [[src/target/shared/nir/lower.rs:link_routing_imports]]
[[src/target/shared/nir/mod.rs:link_thunk_symbol]]

`LINK_INIT_SYMBOL` (`_mfb_linker_init`) names the per-program load-time
initializer that resolves native libraries and symbols before `main`
through the selected platform loader.
[[src/target/shared/nir/mod.rs:LINK_INIT_SYMBOL]] See `./mfb spec linker
package-linking` and `./mfb spec language native-libraries`.

## `mfb-nir` JSON (`mfb build --nir`)

`NirModule::to_json` emits the stable, versioned debug form. The envelope is
fixed at `"format": "mfb-nir"`, `"version": 1`. The `globals` key is omitted
entirely when there are no globals. Source locations and the `For` header `loc`
are intentionally dropped; `Capture.byRef` is emitted only when true.
[[src/target/shared/nir/json.rs:to_json]]

```json
{
  "format": "mfb-nir",
  "version": 1,
  "target": "macos-aarch64",
  "buildMode": "console",
  "project": "demo",
  "entry": { "name": "main", "returns": "Nothing", "accepts_args": false },
  "globals": [
    { "name": "counter", "symbol": "_mfb_global_demo_counter",
      "visibility": "private", "mutable": true, "type": "Integer", "value": null }
  ],
  "types": [
    { "kind": "type", "visibility": "public", "name": "Point",
      "fields": [ { "visibility": null, "name": "x", "type": "Integer" } ] }
  ],
  "imports": [
    { "package": "link", "name": "libm.cbrt", "symbol": "_mfb_linker_libm_cbrt",
      "kind": "func", "isolated": false, "params": [], "returns": "" }
  ],
  "runtimeHelpers": ["io"],
  "functions": [
    { "name": "main", "visibility": "public", "kind": "func",
      "isolated": false, "params": [], "returns": "Nothing",
      "body": [
        { "op": "eval", "value": {
            "kind": "runtimeCall", "helper": "io",
            "target": "io.print", "args": [
              { "kind": "const", "type": "String", "value": "hi" } ] } }
      ] }
  ]
}
```

`"buildMode"` reflects `NativeBuildMode::as_str()` (`console`, `macos-app`, `linux-app`, or `windows-app`).
`union` types serialize with `includes`/`variants` and `enum` types with
`members` instead of `fields`. [[src/target/shared/nir/json.rs:to_json]]

## See Also

- `./mfb spec architecture ir` — the shared IR that NIR lowers from
- `./mfb spec architecture monomorphization` — source of `_mfb_fn_` callee names
- `./mfb spec architecture native` — per-target code generation downstream of NIR
- `./mfb spec architecture artifacts` — the `--nir` artifact among build outputs
- `./mfb spec memory runtime-helper-abi` — `_mfb_rt_*` runtime-call ABI
- `./mfb spec memory fallible-call-abi` — `CallResult` calling convention
- `./mfb spec memory native-calling-convention` — register/stack rules for calls
- `./mfb spec linker symbols-and-relocations` — how NIR symbols are emitted
- `./mfb spec linker package-linking` — `LINK` thunks and `_mfb_linker_init`
- `./mfb spec language native-libraries` — `LINK` source-level semantics
- `./mfb spec package ir-section` — encoded IR carried in packages, merged pre-NIR
