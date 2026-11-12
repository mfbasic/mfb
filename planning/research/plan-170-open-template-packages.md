# plan-170 research: open user templates across package boundaries

Last updated: 2026-11-11
Plan: `planning/completed/plan-170-open-template-package-spike.md`
Status: research record. **Nothing here is implemented.** Every "proposal", "candidate" or
"would" below is a design option, not current behavior. The current contract is
`./mfb spec language templates` §"Current package limitation".

Provenance of every measurement: compiler built from this worktree at `1c9ad0cfab`
(`cargo build --bin mfb`, dev profile; `mfb --version` → `MFBasic Compiler 0.1.0`, Local
Development), host `Darwin arm64` (macOS AArch64), Python 3.14.5. Executables are built at the
default `-O1`. `--ir`/`--nir` inspections use `-O0`, so inlining cannot hide a symbol.
`MFB_HOME` points into the scratch root, so no developer key store or registry takes part.

Replay: extract Appendix A and run it. The extraction command is under the appendix
heading. `python3 /tmp/mfb-template-spike-replay.py target/debug/mfb` → exit 0,
`115/115 checks passed`, in 69.1 s wall time (`time` of the final run; the builds run one after another, and an earlier run on the same host took 24.8 s). `MFB_SPIKE_VERBOSE=1`
prints every command with its exit status and output, with `$ROOT` in place of the
scratch path. Appendix B quotes from that transcript.

## Scope

Question: can an ordinary package publish a template (`FUNC f OF T`, `TYPE Box OF T`,
`UNION Opt OF T`) that an importer specializes over a type only the importer declares? If
not, where is the information lost, and which representation should a future design
investigate?

In scope: today's behavior, measured by probes; the compiler information flow from parse
to native merge; a comparison of five candidate approaches against the plan's §5
criteria; risks; a recommendation and the experiments it needs.

Out of scope (plan §1 non-goals): any compiler, format, manifest, registry or golden
change. No source injection, template serialization, specialization cache or new export
syntax. Two compiler defects were found and filed instead of fixed: bug-1492 and
bug-1493 (see Probe Results).

## Baseline

What the documentation says today, and what the probes show:

| Claim | Source | Measured |
|---|---|---|
| An ordinary library cannot export an open template, and a source dependency is compiled to `.mfp` before its importer. | `./mfb spec language templates` §"Current package limitation" | Holds (probes B, C, E). |
| Template bodies resolve names in their declaring file: its `IMPORT` aliases, `PRIVATE` functions, bindings and types. | same, ¶"A template is written in one file" | Holds within one compilation (probe F). |
| Concrete wrappers are the way to publish a template-backed API. | same, §"Publishing a concrete template-backed API" | Holds (probe D). |
| The type table has no open-template declaration; it holds only concrete instantiations. | `./mfb spec package type-table` (kinds 1–13) | Holds (pkg info of B, E, E2). |
| *Not documented:* `EXPORT` on a template exports the closed instantiations the package itself made (`identity$Integer`, `Box$Integer`). | — | Measured (B2, B3, E2). Two of them form a callable imported overload set (B3). One alone is not callable (bug-1493). Without `EXPORT` on `TYPE Box OF T`, `EXPORT FUNC boxInt(...) AS Box OF Integer` fails with `EXPORT_NAMES_NON_EXPORTED_TYPE` (contrast run in Appendix B.6). So `EXPORT` on a type template is load-bearing for its closed instantiations. |
| *Not documented:* the uninstantiated template body is name-resolved at the definition site but type-checked only when instantiated. | — | Measured (F3, F4). |

## Probe Results

Labels are the replay script's `check` labels. "Measured" means the script asserts the
exit status, stdout and diagnostic text. "Source trace" means the answer comes from reading
the named symbol.

| Case (plan §4) | Probe | Result | Kind |
|---|---|---|---|
| Same-compilation control | A | Local `identity OF T` over the application's `Item` builds, runs and prints `42`. The concrete symbol in `--ir` is `identity$Item` (only that one). | Measured |
| Source dependency | B | Producer `genericlib` (`EXPORT FUNC identity OF T` + `EXPORT FUNC answer`) builds with **exit 0 and no diagnostic**. Its `.mfp` exports only `FUNC answer`. Consumer: exit 1, `main.mfb:10 error[2-201-0011 SYMBOL_UNKNOWN_IDENTIFIER]` "Package `genericlib` does not export `identity`.", raised by the resolver at the call. The cached `build/packages/genericlib.mfp` written by the importer's build lists the same exports. | Measured |
| (added) EXPORT template + own instantiations | B2, B3 | One in-package call `identity(5)` → exports `useIt`, `identity$Integer`. The importer's `instone::identity(3)` gives exit 1 with only `TYPE_UNKNOWN_VALUE` (**bug-1493**). Two in-package calls → `identity$Integer`, `identity$String`. The importer's `insttwo::identity(3)` / `("text")` builds and prints `3`/`text`. The importer's `insttwo::identity(Item[1])` gives exit 1 with only `TYPE_UNKNOWN_VALUE` (**bug-1492**, which also reproduces with plain overloads). | Measured |
| Installed artifact | C | The exact `.mfp` from B, copied to `packages/genericlib.mfp` after the library source is deleted: the consumer gets the identical diagnostic. `mfb pkg info` shows the identical export list, `FUNC answer`. Source and installed forms expose the same interface. | Measured |
| Concrete wrapper | D | `PRIVATE identity OF T` + `EXPORT identityInteger/identityString`: the importer prints `42` and `wrapped`. Exports are only the two wrappers. | Measured |
| Open TYPE / UNION | E, E2 | Local `Box OF Item` and `Opt OF Item` (record + union template) print `5`, `some 6`. Package `typelib` with `EXPORT TYPE Box OF T`, `EXPORT TYPE Some OF T`, `EXPORT UNION Opt OF T` builds with exit 0. It exports only `FUNC answer` and the concrete `TYPE None`. **Type-name availability:** `typelib::Box OF Integer` (a closed argument) and `typelib::Box OF Item` both fail with `SYMBOL_UNKNOWN_TYPE` "Type `typelib.Box OF Integer` is not a built-in or top-level project type". **Constructor resolution:** `typelib::Box[...]` → "Package `typelib` does not export `Box`", and `typelib::Some[...]` → "does not export `Some`". **Signature serialization (E2):** `EXPORT FUNC boxInt(v AS Integer) AS Box OF Integer` exports `TYPE Box$Integer`. The importer can use it by inference (`LET b = closedlib::boxInt(3)`, `b.inner` → `3`) but cannot spell it: `LET b AS closedlib::Box OF Integer` gives `SYMBOL_UNKNOWN_TYPE`. | Measured |
| Declaration environment | F, F2, F3, F4 | Two-file project, where `a_lib.mfb` declares `IMPORT strings AS s`, `PRIVATE LET PREFIX`, `PRIVATE FUNC decorate` and `FUNC tagged OF T(value AS T, width AS Integer = 3)`, and `main.mfb` declares its own `PRIVATE decorate` returning `"WRONG"`. Output: `TAG:3:42`, `TAG:9:x`. The body binds to the declaring file's private helper, global and alias, and the default `3` is applied at the call. `--ir` shows `tagged$Integer`, `tagged$String`, two distinct `#<hash>$decorate` and one `#<hash>$PREFIX`. Package form (F2): the producer builds with exit 0. The package keeps the private global `LET #39e5507f10a7e790$PREFIX AS String` (visibility private) but drops `tagged`. So inventory: a template's private helpers and globals reach the package **only if some concrete code there uses them**. F3: an uninstantiated body naming `undefinedThing` fails at the definition site in both exe and pkg (`SYMBOL_UNKNOWN_IDENTIFIER`). F4: an uninstantiated body `RETURN "not an integer"` in a `... AS Integer` template builds with **exit 0** in both. Instantiating it (`broken(1)`) fails with `main.mfb:2 TYPE_RETURN_MISMATCH`. Package-qualified calls inside a body (`s::upper`) resolve through the declaring file's alias. | Measured |
| Identity and repetition | G, G2 | One local template instantiated for the app's `Item` (two sites) and for `otherpkg::Item` (two sites, in two files) prints `1 2 3` / `4`. `--ir` holds exactly `identity$Item` and `identity$otherpkg$Item`, so the owner is part of the specialization key, and repeated sites dedupe within one compilation. G2: two packages each instantiate a private `identity` for Integer and both run (`101 202`). `-O0 --nir` holds two copies, `38feab7d4bab33ec.dupa.#39e5507f10a7e790$identity$Integer` and `d7d3f453c7f8c862.dupb.#39e5507f10a7e790$identity$Integer`. The merge prefix keeps them apart. **The file-scope private hash is identical** in both packages (`#39e5507f10a7e790`, the hash of the path `src/lib.mfb`). | Measured |
| Built-in comparator | H | `collections::sortBy(items, LAMBDA(a AS Item) -> a.value)` over the importer's `Item` prints `123`, and `collections::contains(items, Item[2])` prints `TRUE`. `--ir` names the instance `#collections_sortBy$Item$Integer`. The compiler-only `#` sigil marks it as the injected collections body instantiated in the importer's compilation. Why it works: source trace in Information Flow, rows 3 and 7. | Measured + source trace |

Filed defects (reproductions in their documents; the replay script asserts today's
behavior, so these assertions flip when the bugs are fixed):

- `bugs/bug-1492-imported-overload-no-match-reports-only-unknown-value.md`: a call that no
  member of an imported overload set accepts reports only `TYPE_UNKNOWN_VALUE`. The spec
  promises the call rule's `TYPE_CALL_ARGUMENT_MISMATCH` (`./mfb spec architecture
  monomorphization`, "No survivor").
- `bugs/bug-1493-lone-exported-template-instantiation-not-callable.md`: a lone exported
  instantiation is not callable (`imported_overload_set` requires ≥2), while two work (B3).

Not filed as defects: these follow from the documented "no open template export"
contract, and the report treats them as design questions (Risks R6, R7):

- `EXPORT` on a template is silently accepted when no instantiation is exported (B, E).
- An importer cannot spell an exported closed instantiation (E2).

## Information Flow

Template declarations traced from source to native merge. "Earliest loss point" is the
first stage after which an open template can no longer be recovered by a later stage.

| # | Stage (symbol) | Information entering | Information leaving | Loss |
|---|---|---|---|---|
| 1 | Parse: `src/ast/items.rs:parse_template_params` | Source text | AST `TYPE`/`UNION`/`FUNC` items carrying `template_params` and visibility (`EXPORT` included) | none |
| 2 | `src/ast/scope_privates.rs:scope_privates` (with `src/internal_name.rs:file_scope_hash`) | AST of this compilation's files | Each `PRIVATE` top-level renamed `#<FNV-1a(project-relative path)>$name`, and its in-file references rewritten. The hash input is **only the relative path**: no package identity (G2, F2 show `#39e5507f10a7e790` for `src/lib.mfb` in three packages). The collision guard reports only *different* paths with one hash. | none, but an identity hazard for any design that brings two packages' source into one compilation (R3) |
| 3 | `src/ast/manifest.rs:parse_project` → `src/codegen/builtins/collections/mod.rs:augmented_project` (→ `registry::inject_late_pass`) | AST + `IMPORT collections` | The collections generic source is added as an `internal` file before resolution. This is the built-in precedent: compiler-owned source enters the importer's compilation | none (built-ins only) |
| 4 | `src/resolver/mod.rs:resolve_project` (pre-monomorph) | AST, and each import's `.mfp` read by `src/resolver/packages.rs:install_package_type_names` | Definition-site **name** checks of every body, including uninstantiated templates (F3). For an import: the visible surface is the `.mfp`'s exported type names, function names and **the base of each mangled export** (`identity` from `identity$Integer`). `src/resolver/resolution/types.rs` refuses other `pkg::x` names ("does not export", B/C/E) | The importer never sees a package's templates: they are absent from the `.mfp` (row 9) |
| 5 | `src/resolver/mod.rs:augment_project` | AST | Built-in companions (`http`, `tls`, `net`, registry packages) injected as `internal` files | none |
| 6 | `src/hir/mod.rs:elaborate` | Augmented AST | Generic HIR; templates still carry `template_params` | none |
| 7 | `src/monomorph/mod.rs:monomorphize_project`: `Monomorphizer::new` / `run` / `instantiate_function` / `instantiate_type` / `into_project` (`src/monomorph/lower/`) | Generic HIR of **this compilation only**, plus the imported packages' concrete export signatures (`src/monomorph/helpers.rs:collect_imported_functions`, `collect_imported_records`, `collect_imported_enums`) | `new` splits `type_templates`/`function_templates` from concrete items. `run` lowers from concrete roots only. Instantiations are keyed by template + concrete type args, with owner-qualified args (`identity$otherpkg$Item`, G). They are bounded by `MAX_TEMPLATE_INSTANTIATION_DEPTH` (256) and `MAX_TOTAL_INSTANTIATIONS` (4096), collision-suffixed through `concrete_symbol_keys` (bug-226), and hosted in the declaring file (bug-911). **Type checks of a template body happen here and only per instantiation** (F4). `into_project` emits no template item at all: the `HirItem::Type`/`Function` arms match only `template_params.is_empty()`, and the rest fall to `_ => {}` | **Earliest loss point.** After `into_project`, an open template and every private helper only it used are gone. Only instantiations reached from this compilation's own concrete roots survive. In F2, `tagged` is dropped, while its private helper `decorate` and global `PREFIX` stay in the package as unexported code: `run` lowers every concrete function, and `into_project` always emits a `HirItem::Binding` |
| 8 | `src/resolver/mod.rs:resolve_augmented`, IR lowering, `src/ir/shape/mod.rs:export_names_non_exported_type_diagnostics`, `ir::verify` | Concrete HIR | Concrete IR. Export-surface rules see `Box$Integer`, never `Box OF T` (E2 contrast) | — (already lost) |
| 9 | `src/binary_repr/writer/mod.rs:lower_package_project` / `lower_project_with_external_functions` | Concrete IR | `.mfp`: `TYPE_TABLE` kinds 1–13, all concrete; `EXPORT_TABLE` with callable kind `1` only (kind `2` is reserved and rejected, `decode_callable_export_kind`); exported types listed only in `ABI_INDEX` (kinds 3/4/5), each export carrying a structural `sigHash` (`src/binary_repr/sections/mod.rs:function_sig_hash` / `type_sig_hash`); `IR` (`MFBR` v6); `GLOBAL_TABLE`. No section, kind or flag can carry an open declaration | Format has no carrier |
| 10 | Importer: `src/cli/build/source_packages.rs:build_source_dependencies` → `build_source_dependency` → `build_project` | A dependency declared by directory | A `.mfp` in `build/packages/` before the importer's own front end starts. The source form therefore goes through rows 1–9 in the dependency's own compilation (B's cached `.mfp` = producer's) | Source deps inherit the `.mfp` loss by construction |
| 11 | Native merge: `src/target/shared/nir/lower.rs:merge_packages` | Executable IR + each `.mfp`'s IR | Package symbols prefixed `<identity-hash>.<pkg>.` (G2). `LinkOnceIndex` dedupes only built-in entries (bug-1094), so identical user instantiations in two packages stay two copies | — |

Why the built-in comparator (H) works: the collections generic **source** enters the
importer's compilation at row 3, so row 7 sees `sortBy`'s template next to the importer's
`Item` and instantiates it there. Ordinary packages enter only at row 4 (export names) and
row 7 (concrete signatures). The privileges the injected file holds are listed under
Candidate Comparison, *Trust boundary*.

## Candidate Comparison

All of this is **proposal-level**. No candidate exists in the compiler today.

The candidates:

- **C1 — Source in a signed package.** A new `.mfp` section carries the exported
  template's source text, plus whatever more of its declaring file it needs.
- **C2 — Serialized resolved generic HIR.** The producer runs rows 1–6 and serializes
  the post-`scope_privates`, post-resolve, pre-monomorph HIR of each exported template.
- **C3 — Generic IR.** The `IR` section gains type variables, and instantiation moves
  below HIR.
- **C4 — Source dependency compiled with its importer.** A directory dependency's
  files join the importer's own compilation instead of being built to `.mfp` first
  (row 10).
- **C5 — Explicit concrete exports only.** Today's model: wrappers (D), plus the
  closed instantiations an `EXPORT` template already publishes (B3, E2).

### The constraint every open candidate must satisfy

An importer-defined `Item` exists only in the importer's compilation. So the
instantiation `identity$Item` can only be produced by the importer's monomorphizer
(row 7), the stage that today sees only this compilation's generic HIR and the
imports' *concrete* signatures (`collect_imported_functions`). Any open candidate must
deliver three things to that stage:

1. a generic body;
2. the body's **declaration environment**: the declaring file's aliases, `PRIVATE`
   helpers, globals and defaults, which F shows the body binds to;
3. the template owner's **identity**, so the instance key and symbol carry it, as
   `identity$otherpkg$Item` already carries the argument's owner (G).

C5 delivers none of these. C4 delivers all three, but only for the source form.

### K1 — Binding time and lookup (helpers, imports, overloads, defaults, private fields, diagnostics)

| Cand. | Disposition |
|---|---|
| C1 | **Obligation.** The importer must re-resolve the shipped text as if inside the declaring file: its `IMPORT` aliases, its `PRIVATE` names, and the package's other files' `PUBLIC` declarations (none of which are exported). Shipping only the template is insufficient. F shows `tagged` reaches `decorate`, `PREFIX` and alias `s` of its file, and the default `= 3` belongs to the declaration too. Two sub-options. (a) Ship the declaring file's whole reachable closure as source, which duplicates code already compiled in the `.mfp` IR (F2: `decorate` and `PREFIX` are in it). (b) Bind non-template references to the package's compiled symbols, which needs a "template-reachable" internal symbol table (R2). Diagnostics: F4 shows type errors surface only at instantiation, so an ill-typed package body is reported in the importer's build. C1 keeps the text, so the renderer can show the package's lines. |
| C2 | **Evidence + obligation.** Names are bound in the producer. Row 2 has already file-scoped privates to `#<hash>$decorate`, and row 4 has resolved aliases, so definition-site lookup holds by construction. Overload selection for calls whose argument types depend on `T` cannot happen until instantiation (`resolve_imported_overload` runs in row 7). The body therefore keeps unresolved overload *sets*, and their members must be serialized as candidates. Private fields: the bug-911 visibility checks key on the declaring file, so the importer must treat a decoded body as a *foreign-package file* with the producer's field visibility. HIR carries line numbers (40 `line: usize` fields in `src/hir/nodes.rs`, `grep -n -E '^\s+(pub(\(crate\))? )?line: usize' src/hir/nodes.rs \| wc -l`) but not source text. Unresolved: whether to ship text for diagnostics (experiment E1 measures how a decoded-body diagnostic renders). |
| C3 | **Rejected for K1.** IR is produced after overload selection, name resolution and the concrete type checks. An IR body generic over `T` cannot defer a `T`-dependent overload choice or `toString(value)` dispatch without carrying HIR-level unresolved calls. That is a partial duplicate of HIR (inventory below). |
| C4 | **Evidence.** Same semantics as one compilation: F holds within one compilation. Only the source form gets it, though; the installed `.mfp` (C) cannot. |
| C5 | **Evidence.** Binding is trivially at the definition site: the package compiles the wrapper (D). It cannot cover the importer's `Item` (B3's `Item` call fails). |

### K2 — Type identity and specialization ownership

| Cand. | Disposition |
|---|---|
| C1 | **Obligation (high risk).** Re-running `scope_privates` on shipped text in the importer hashes the *relative path* only (`file_scope_hash`, row 2). Every package's `src/lib.mfb` privates become `#39e5507f10a7e790$…` (G2/F2), and the collision guard ignores equal paths. So two packages' injected privates would merge **silently** (R3). The hash input would need package identity. Today only the merge does that, for types (`src/ir/package.rs:package_private_type_name`), and with the identity prefix for functions (G2). |
| C2 | **Obligation.** Private names arrive already hashed but still lack package identity, so the importer must rewrite them to the identity-scoped spelling the merge would give them (`<id>.<pkg>.#…$decorate`, G2). Instance key: template owner + canonical owner-qualified args, e.g. `genericlib.identity` × `[app Item]`. Collisions: `mangle_name` is lossy and today resolved first-come per compilation (`concrete_symbol_keys`, bug-226). Across separately compiled units, first-come is order-dependent, so a cross-package instance symbol needs a non-lossy key, such as a hash of the canonical key (R4). Budgets: instantiations triggered by a foreign body count against the importer's `MAX_TEMPLATE_INSTANTIATION_DEPTH`/`MAX_TOTAL_INSTANTIATIONS` (row 7), which bounds a hostile body (K7). Placement: today an instance is emitted into its declaring file (bug-911), and a decoded template needs a synthetic host file per package. |
| C3 | **Rejected.** As for C2, plus `TYPE_TABLE` has no type-variable kind (kinds 1–13, `./mfb spec package type-table`). `IrProject` is consumed by 37 non-test files (inventory), and every one assumes concrete layouts. |
| C4 | **Obligation.** R3 applies in full: two dependencies' identical relative paths collide. Package identity of globals and init order (`./mfb spec language modules-and-packages`: a package's bindings initialize before its importer's) would have to survive merging the files into one compilation. |
| C5 | **Evidence.** Identity holds: instances live in the package and are merge-prefixed (G2). Repetition is not deduplicated across packages: two copies of `identity$Integer` (G2), and `LinkOnceIndex` covers built-ins only (`src/ir/link_once.rs`, bug-1094). |

### K3 — Export graph (template → template, versions, missing bodies, cycles, closed vs open)

| Cand. | Disposition |
|---|---|
| C1/C2 | **Obligation.** An exported template body may call another template of the same package, exported or private. Every template reachable from an exported body must ship, so the export surface becomes a closure computed at package-write time (rows 8–9). A missing body must fail the producer, as `EXPORT_NAMES_NON_EXPORTED_TYPE` does for types (E2 contrast), never surface as an importer `Unknown` (compare bug-1493). A body that names a dependency's template or type pins the producer's dependency version. The importer's closure rule already requires that dependency (`src/manifest/closure.rs:check`), and the lockfile's per-symbol diamond check (`./mfb spec tooling lockfile`) would need a template signature hash. Cycles: source-dependency cycles are already refused (`MAX_SOURCE_DEPENDENCY_DEPTH`, row 10), and template-to-template recursion is bounded by the instantiation caps. Closed vs open: closed instantiations already export (B3, E2), and their relation to an open export of the same name is undecided (R6). |
| C3 | Same obligations as C1/C2. Rejected on K1/K2. |
| C4 | No export graph. All source is local. Versions come from the dependency's own manifest, which the importer would have to honor per file. |
| C5 | **Evidence.** Closed signatures only. An exported closed instantiation is usable but unspellable by the importer (E2, R7). |

### K4 — Distribution (source vs compiled, signing, hashes, versions, lockfiles, reproducibility)

| Cand. | Disposition |
|---|---|
| C1/C2/C3 | **Evidence.** A new section is covered by `packageBinaryHash` and the signature with no header change, the same precedent as `ABI_INDEX` (`./mfb spec package metadata-encoding`). **Obligation:** an old reader retains but ignores unknown section IDs (`./mfb spec package binary-representation`, `read_section_table`). It would therefore report "does not export `identity`" (B/C), a clean failure. But the container's required-flag bits 16–31 are reserved and **not enforced** ("The current reader does not act on the flags field", `./mfb spec package container-format`), and `languageMajor`/`languageMinor` are fixed constants nobody validates (`encode_manifest`). So no current mechanism makes an old compiler *refuse* a package that needs template support. The reader rule must change before any such package ships (R5). C1 additionally needs a language-version gate on the parser: the source is re-parsed by the importer's compiler. C2 needs an HIR wire version: 26 type declarations in `src/hir/nodes.rs`, including `HirItem` 8, `HirStatement` 16 and `HirExpression` 16 variants (inventory). These are internal and have changed across plan-102/106, so the wire version would bump far more often than `MFBR` v6. ABI: `function_sig_hash`/`type_sig_hash` serialize `TYPE_TABLE` entries by kind (1–13, plus an `"opaque"` fallback; `src/binary_repr/sections/abi_serializer.rs:serialize_type_inner`). There is no type-variable kind to hash, so `mfb repo check-abi` needs a template signature hash definition. Reproducibility: everything is deterministic data, and nothing runs at install. |
| C4 | **Rejected.** Source and installed dependencies would behave differently by design. The installed `.mfp` (C) would still refuse what the source form accepts, against the Open Decisions parity default. Registry publishing requires a signed package (`./mfb spec package container-format`, Signature types), so a registry dependency always arrives as an `.mfp` and never as a source directory. C4 therefore never reaches published dependencies. |
| C5 | **Evidence.** No change. Concrete `.mfp`, existing hashes and locks. |

### K5 — Resource and ownership rules

| Cand. | Disposition |
|---|---|
| C1/C2 | **Evidence + obligation.** The resource, ownership, defaultability and isolation checks run on concrete HIR/IR after substitution. `derive_resource_params` is recomputed on the concrete HIR with the imported resource types, and the `ir::verify` passes then run (`src/cli/build/front_end.rs`, the bug-976 block). An instance built in the importer is therefore checked against the importer's concrete `T`, including a `RES` record, and per-instantiation diagnostics follow (bug-1460 shows the current per-instance wording). Imported record layouts reach the importer through `collect_imported_records`. A template body constructing the *producer's* types needs their full layouts and field visibility, which the export surface would have to carry even for non-exported types (R2). Callbacks/`ISOLATED`: a body taking `FUNC(T) AS U` is checked per instance; H shows the built-in precedent working for a lambda over the importer's `Item`. |
| C3 | **Rejected.** `ir::verify` and `resource_escape` assume concrete types. `ParameterType::Var/Arg` appear in only 5 lines across `src/ir`, `src/target` and `src/binary_repr` (inventory), as pass-through arms. Generic IR would need every resource pass made generic or re-run after IR substitution. |
| C4 | **Evidence.** Same as one compilation. |
| C5 | **Evidence.** All checks run in the producer on its own instantiations. |

### K6 — Caching and costs

| Cand. | Disposition |
|---|---|
| all | **UNMEASURED.** No candidate exists, so there is no size or time to measure. Today every build re-monomorphizes and nothing is cached across builds. Package rebuilds already force importer rebuilds, because linking is static. **Invalidation obligation (C1/C2):** an instance in the importer embeds the producer's body *and* the producer's private helpers it calls. Under K1 option (b), a change to a private helper changes behavior without changing any exported signature hash. That is the same as today for concrete exports (a body edit keeps `sigHash`), so this is not a new hazard. But a future instance cache must key on the template payload hash plus the hashes of every helper it binds, not on `sigHash`. **Measurement design** for a prototype: (i) package size, from `mfb pkg info` "binary representation length", with and without the template section, for 1, 10 and 100 exported templates; (ii) importer build time, from `mfb build -v` per-phase timing (the `monomorphize` and `resolve` rows) and `-vv`'s `HIR functions (generic)`/`(concrete)` counters, cold vs warm, for N templates × M importer types; (iii) code size, from the `.nir` function count and executable size versus the C5 wrapper equivalent. |

### K7 — Trust boundary

| Cand. | Disposition |
|---|---|
| C1 | **Obligation.** The importer parses untrusted text, but with the same parser and limits as local source (`TYPE_EXPRESSION_TOO_DEEP`, lexer bracket checks). The `#` sigil is untypeable from source (`mangle_private`), so shipped text cannot forge compiler-only names. The injected file must be **non-internal**: an `internal` file gets privileges ordinary package code must not inherit (list below). |
| C2 | **Obligation (largest new attack surface).** The decoder must reject malformed or deep bodies before any pass sees them: depth caps on decoded expressions, count limits, valid UTF-8, string-pool bounds, as `decode_binary_repr` and `verify_package` do for IR (`./mfb spec package verifier-rules`). It must also reject any `#`-sigil or `__`-prefixed name that is not the package's own scoped private. A serialized HIR could otherwise spell `#collections_*` or an internal-only builtin member that source cannot. |
| C3 | As C2. Rejected earlier. |
| C4 | As local source. No new parser surface. |
| C5 | No new surface. |

What an `internal` (toolchain) file is allowed today, none of which an ordinary package
may inherit (17 files consult the flag, per the inventory):

- `scope_privates` skips it (`src/ast/scope_privates.rs:82`).
- It may call internal-only built-in members (`is_internal_only_call(..) && !file.internal`,
  `src/resolver/resolution/types.rs:228`).
- It is exempt from the export-surface checks (`src/ir/shape/mod.rs:230`, "legitimately
  carry EXPORT declarations").
- It skips the same-file duplicate-overload check (`src/resolver/mod.rs`, `if !file.internal`
  around `:722`).
- Its instantiations are hosted in the first file with widened imports and call-site
  attribution (`into_project`, `internal_origin`).
- Collections calls are rewritten to `__collections_*` (`Monomorphizer::collections_bindings`).

"Works like collections" therefore does not answer K1, K2 or K7.

### Prospective format / API impact

| Cand. | Format | Language/API | Existing concrete packages |
|---|---|---|---|
| C1 | New section (an unused ID, outside the reserved `12`–`14`) + an enforced required-flag bit + language-version validation | `EXPORT FUNC f OF T` gains meaning; a "template-reachable" internal visibility | Unchanged bytes; readable by new readers |
| C2 | New section + HIR wire version + required-flag enforcement + template `sigHash` | Same as C1 | Unchanged |
| C3 | `MFBR` version bump; type-table kind for type variables | Same | Need re-encoding if the `IR` layout changes |
| C4 | None | Source deps behave unlike installed ones | Unchanged |
| C5 | None | Decide R6/R7; fix bug-1493 | Unchanged |

No format tag is reserved by this report.

### Consumer inventory (scoped searches; output retained)

Produced by `/tmp/spike-inventory.py` (verbatim in Appendix C), a pure-Python search that skips files under `tests/`
and `*tests.rs` and counts inline test modules. Run it from the repo root:

```
$ HIR type declarations in src/hir/nodes.rs: 26
$ HirItem variants: 8
$ HirStatement variants: 16
$ HirExpression variants: 16

$ /file\.internal|internal_files|\binternal: (true|false)/ in src -> 17 files
  src/ast/manifest.rs  src/ast/scope_privates.rs  src/audit/collect/project.rs
  src/audit/collect/source.rs  src/doc/mod.rs  src/hir/mod.rs
  src/ir/shape/declarations.rs  src/ir/shape/mod.rs  src/monomorph/lower/instantiate.rs
  src/monomorph/lower/mod.rs  src/monomorph/lower/resolve.rs  src/monomorph/mod.rs
  src/resolver/mod.rs  src/resolver/resolution/body.rs  src/resolver/resolution/types.rs
  src/testing.rs  src/testing/desugar/coverage.rs

$ /\bIrProject\b/ in src -> 37 files   (binary_repr 3, cli/build 2, ir 15, manifest 2,
  os 1, target 13, testutil 1; full list in the script output)

$ /ParameterType::(Var|Arg)\b/ in src/ir src/target src/binary_repr -> 5 lines
  src/ir/package.rs:960  src/ir/package.rs:961  src/ir/resource_escape.rs:817
  src/ir/resource_escape.rs:833  src/ir/verify/resources/defaultability.rs:132

$ /resolved_package_file\(/ in src -> 13 lines   (the shared .mfp resolver, C4's divergence point)
  src/audit/collect/dependencies.rs:33  src/cli/build/native_libs.rs:132
  src/cli/build/packages.rs:101  src/ir/shape/declarations.rs:286,356
  src/manifest/closure.rs:300,596  src/manifest/package.rs:212,310
  src/monomorph/helpers.rs:259,295,341  src/resolver/packages.rs:89

$ /read_package_exports\(|read_package_type_exports\(/ in src -> 8 lines   (C1/C2 import seams)
  src/binary_repr/mod.rs:518,590  src/codegen/engine/validation/validation.rs:738
  src/ir/shape/declarations.rs:297,367  src/monomorph/helpers.rs:345
  src/resolver/packages.rs:101,148

$ /file_scope_hash\(/ in src -> 10 lines   (R3)
  src/ast/scope_privates.rs:46  src/internal_name.rs:140 (+5 in its inline tests)
  src/ir/package.rs:905  src/resolver/mod.rs:728
```

The full `IrProject` list is
`src/binary_repr/{mod,writer/mod,writer/resource_scan}.rs`,
`src/cli/build/{mod,native_libs}.rs`,
`src/ir/{binary/mod,json,link_once,lower/mod,mod,package,shape/mod,test_support,types}.rs`,
`src/ir/verify/{env,link,mod,resources/sendability,types}.rs`,
`src/manifest/{config,package}.rs`, `src/os/mod.rs`, `src/target.rs`,
`src/target/{linux_aarch64,linux_common,linux_riscv64,linux_x86_64,macos_aarch64,package_mfp,win_x86_64}/mod.rs`,
`src/target/shared/{config_fold,lower,nir/lower,nir/mod,runtime/usage,validate/mod}.rs`
and `src/testutil.rs`.

### Dispositions

- **C3 rejected.** IR is post-selection and post-check (K1). It is consumed concretely
  by 37 files, the type table has no type-variable kind, and the resource passes are
  concrete-only (K2, K5). It would partly duplicate HIR. No further experiment is
  recommended.
- **C4 rejected as the general mechanism.** It fails parity with installed and registry
  packages (K4), and it inherits the R3 private-hash collision plus per-package
  init-order and manifest scoping (K2). It is not worth a development-only mode either,
  since parity is the default in Open Decisions.
- **C5 retained as the compatibility baseline**, not as a solution. It cannot specialize
  over importer types (B3's `Item` call). It needs bug-1493 fixed and R6/R7 decided
  either way.
- **C1 and C2 viable.** They are compared in Risks and decided in Recommendation.

## Risks

### Scenario walk-through for the viable candidates

| Scenario | C1 (source) | C2 (resolved generic HIR) | C5 (baseline) |
|---|---|---|---|
| S1: importer-defined `Item` | The importer parses the template and instantiates `identity` with `Item`. The instance symbol must be keyed by template owner + `[app Item]`; today's local key would be `identity$Item`, which collides with an importer-local `identity OF T` (A) unless it carries the owner. | Same instantiation. The template name arrives already package-qualified from the producer, so the owner is in the key. | Impossible (B3 Item → `TYPE_UNKNOWN_VALUE`, bug-1492). |
| S2: private helper (`decorate`, `PREFIX`) | Re-resolution must find the declaring file's privates. Re-hashing the path collides across packages (R3), and shipping the helper's source duplicates the `.mfp` copy (F2). | References arrive as `#39e5507f10a7e790$decorate`. The importer rewrites them to the producer's identity-prefixed compiled symbol `<id>.genericlib.#…$decorate`, which the merge keeps alive (F2 shows it is in the `.mfp`). This needs R2's "template-reachable" marking, so `merge_packages` neither drops nor renames it differently. | Wrapper calls it inside the package (D). |
| S3: imported foreign type (the body names `origin::Thing`, or `T` = `origin.Thing` from a third package) | The importer must have `origin` in its closure (already required, `closure::check`). The body's `origin::` alias is the producer file's binding, which re-resolution must reproduce (`./mfb spec language modules-and-packages` ¶ on template bindings). | Types arrive as canonical `origin.Thing` with the owner kept (`qualify_package_type` precedent). Argument `T = origin.Thing` gives a key `[origin.Thing]`, as `identity$otherpkg$Item` already shows (G). | Producer must export a wrapper over `origin.Thing` (the foreign-type rules). |
| S4: repeated specialization across intermediaries (P and Q both instantiate `genericlib.identity` for `origin.Item`; app imports P and Q) | Each intermediary compiles its own instance into its `.mfp`, so P and Q each carry one, and the merge prefixes keep two copies (G2 precedent). One copy needs a link-once rule keyed by (template owner identity + payload hash, canonical args), extending `LinkOnceIndex`'s structural equality (bug-1094). | Same. | Two copies today (G2). |

### Risk register

- **R1 — Binding to the importer instead of the declaring package.** This is the plan's
  highest correctness risk. Local behavior binds to the declaring file (F: `TAG`, never the
  importer's `WRONG` `decorate`). C1 re-resolution is where this can go wrong. C2 fixes
  binding in the producer. Prototype invariant: E2.
- **R2 — "Template-reachable" internals.** An exported body reaches non-exported helpers,
  globals and types (F2 keeps them as private code). They need a visibility tier that
  is linkable from instances but not nameable by importer source. Without it, C1/C2
  must either make internals public or duplicate them. Unresolved; needs a design decision.
- **R3 — File-scope private hash has no package identity.** `file_scope_hash` hashes only
  the relative path (G2/F2: one hash in three packages), and the collision guard skips
  equal paths. This is harmless today, because privates meet only after the merge's
  identity prefix. It is fatal for C1/C4, and for C2 if names are not re-scoped on decode.
- **R4 — Lossy mangling across units.** `mangle_name` relies on per-compilation first-come
  suffixing (bug-226). Instances made in different compilations need a canonical, non-lossy
  key.
- **R5 — Old readers cannot be forced to refuse.** Unknown sections are ignored, and flags
  and language version are unvalidated (K4). Before any template-carrying package exists,
  a required-flag or version check must ship. Otherwise an old compiler builds against the
  package's concrete surface alone, which is safe today (clean "does not export" error) but
  not guaranteed for future mixed packages.
- **R6 — Incidental closed instantiations are exported.** An `EXPORT` template exports
  whatever instantiations the package's own call sites made (B2, B3). Adding or removing an
  internal call changes the export table and `ABI_INDEX`, against the principle bug-653
  set for overload naming ("adding or removing that helper leaves the package's exports
  byte-for-byte unchanged"). One instantiation alone is uncallable (bug-1493). Owner
  decision needed: export none, export all reached, or require explicit closed exports.
  Any open-template design must decide how an open export coexists with closed ones of
  the same name.
- **R7 — Exported closed instantiations are unspellable.** `closedlib::Box OF Integer` is
  `SYMBOL_UNKNOWN_TYPE` (E2) although `TYPE Box$Integer` is exported. The annotation rule
  in `./mfb spec language modules-and-packages` covers named foreign types, not
  instantiations. Owner decision: either allow `pkg::Template OF Args` to name an exported
  instantiation, or document that it is inference-only.
- **R8 — Definition-site type errors arrive at the importer.** F4: uninstantiated bodies
  are type-checked only per instantiation, so a published template can be ill-typed for
  every `T` and fail in its users' builds. Candidate mitigation (proposal): the producer
  type-checks each exported template once, at a probe instantiation over an opaque
  parameter type. Unresolved; a design question for the language owner.

## Recommendation

**Direction (proposal):** investigate **C2, resolved generic HIR carried in a new `.mfp`
section**, as the representation for exporting open templates. Instantiate it in the
importer's monomorphizer, as a non-internal foreign-package file. Bind its non-template
references to the producer's compiled, identity-prefixed symbols through a new
"template-reachable" visibility tier (R2). Keep **C5** (concrete exports) as the
compatibility baseline. Every existing package keeps working unchanged, and nothing
here changes current behavior.

Why C2 over C1:

- The plan's highest correctness risk is binding to the importer instead of the declaring
  package (R1). C2 binds names in the producer, inside the producer's full environment:
  its files, its dependencies at the producer's resolved versions, and `scope_privates`
  and alias resolution already applied (Information Flow rows 2 and 4). C1 must rebuild
  that environment in the importer from shipped text. That means shipping or describing
  the declaring file's imports, `PRIVATE` names and the package's other files' `PUBLIC`
  names (K1), and re-running a path-only private hash that collides across packages (R3).
- Both need the same new pieces: the template-reachable symbol table (R2), an
  owner-qualified non-lossy instance key (R4), a link-once rule for repeated instances
  (S4), and an enforced reader gate (R5). C2 avoids C1's re-resolution step, and C1's
  remaining advantage (diagnostic snippets from text) can be added to C2 as optional text.
- C2's costs are explicit and bounded. It needs a versioned wire form for 26 HIR types
  (K4) and a hardened decoder that rejects compiler-only names (K7).

Rejected:

- **C3 generic IR**: IR is post-selection and concretely consumed (K1, K2, K5).
- **C4 source dependency compiled with its importer**: fails source/installed parity
  and never reaches registry packages (K4), and inherits R3.
- **C5 alone as the long-term policy**: it cannot specialize over importer-defined types
  (B3's `Item` call). It is adequate only as the baseline.

**Confidence: medium-low.** The boundary trace and the current-behavior findings are
measured. The C2 preference rests on source tracing, not a prototype. The deciding
unknowns are whether resolved generic HIR is self-contained enough to serialize (E1),
and whether the R2 visibility tier can be made linkable without becoming nameable (E2).

**Owner decisions needed before any implementation plan:**

- D1 (R6): export policy for closed instantiations an `EXPORT` template's own call
  sites make. Choose between none, all reached (today) and explicitly listed ones,
  and decide how they coexist with an open export of the same name.
- D2 (R7): whether `pkg::Template OF Args` may name an exported instantiation.
- D3 (R2): the template-reachable visibility tier. What it exposes (link symbol, record
  layout, field visibility), and whether a `PRIVATE` helper may be reached at all, or only
  `PUBLIC` ones.
- D4 (S4/R4): instance ownership. Should each importer own its instances with
  link-once dedupe, or should the template's package own them?
- D5 (R8): whether a producer must type-check an exported template body before publishing.
- D6 (R5): the reader gate (a required-flag enforcement or a binary-repr version bump),
  which must land *before* any template-carrying package is produced.

**Next experiments.** Each is a throwaway prototype on its own branch, under its own
future plan. None is authorized by this report.

- **E1. Self-containedness.** Dump the post-resolve generic HIR of `EXPORT FUNC identity
  OF T` and of the F `tagged` template. List every reference it holds: names, types,
  overload sets, defaults, line spans. Count those not reachable through the `.mfp`'s
  current exports. Pass: the list is finite and each entry maps to an R2 symbol or a
  shipped template.
- **E2. Cross-package definition-site binding (R1).** Run the F project split across a
  package boundary, with `tagged` exported from a package and the importer declaring its
  own `PRIVATE decorate` that returns `"WRONG"`. Required output: `TAG:3:42` / `TAG:9:x`.
- **E3. Identity and dedupe (S4).** Two intermediaries instantiate one exported template
  over `origin.Item`. Count copies in `-O0 --nir` (G2 method). Test R4 with two argument
  tuples whose `mangle_name` output collides.
- **E4. Old reader (R5).** Feed a prototype package to the current compiler. Expected
  today: unknown section ignored, then "does not export `identity`" (B). Confirm, and that
  the proposed gate makes it refuse instead.
- **E5. Hostile payload (K7).** Fuzz the decoder with deep nesting, oversized counts,
  `#collections_*` and `__`-prefixed names, and a body that fans out to the instantiation
  cap. Every case must be a bounded, located refusal.
- **E6. Costs (K6).** Use the K6 measurement design: package size, cold/warm
  `mfb build -v` phase timing and code size versus C5 wrappers.

## Follow-up

### Prerequisite fixes (independent of any feature decision)

- **bug-1493**: a lone exported template instantiation is not callable. Restores parity
  with B3 under today's contract.
- **bug-1492**: an imported overload set's no-match reports only `TYPE_UNKNOWN_VALUE`, not
  the spec's call-rule diagnostic. Needed so that a future importer-side instantiation
  failure is located.
- **Documentation corrections.** The behavior is unchanged; the documentation lacks it.
  The current "Current package limitation" paragraph of `./mfb spec language templates`
  does not say that `EXPORT` on a template publishes the package's own closed
  instantiations (B2/B3/E2), nor that `EXPORT` on a type template is required for such an
  instantiation to appear in an exported signature (E2 contrast). Per the plan's
  Validation Plan, this report records the claim and does not edit the spec. The
  correction belongs with D1, because the wording depends on the policy chosen.

### Future feature work (needs D1–D6 and its own plan)

- A C2 prototype (E1–E6), then an implementation plan with the compiler's runtime,
  function-fixture and full acceptance gates. This spike waives none of them.

### Tests an implementation must satisfy

These are the replay script's cases, with the open-template expectations flipped
(proposal):

- **Runtime:** B/C importer `genericlib::identity(item)` prints `42` in both the source
  and installed forms (parity). E: `typelib::Box OF Item` and `typelib::Opt OF Item`
  construct and `MATCH` (`5`, `some 6`). F as a package (E2 above) prints `TAG:…`. G
  (owner-qualified keys) and G2/E3 (one copy, or a documented two). H is unchanged.
- **Diagnostics:** an importer argument that violates a body constraint (a non-comparable
  `Map` key, a `Nothing` callback result) is reported once, naming the package file and
  line and the instantiation site, as bug-642 does for built-ins. A malformed template
  section is a located `IMPORT_PACKAGE_INVALID`-class refusal. A missing reachable body
  fails the producer (K3).
- **Package compatibility:** every existing concrete `.mfp` reads unchanged. An old
  compiler refuses a template-carrying package rather than silently using its concrete
  part (D6). `mfb repo check-abi` reports a changed template signature. The lockfile
  diamond check covers template exports.

### UNMEASURED

- Package-size growth, importer build-time cost (cold/warm) and code-size growth of any
  candidate: nothing is implemented, and the measurement design is in K6.
- Implementation blast radius beyond the scoped inventories: no effort estimate is
  derived (plan §2).
- Whether resolved generic HIR is serializable without dragging in compilation-global
  state (E1).
- Behavior of every probe on hosts other than macOS AArch64. The probes are
  target-independent front-end behavior; that is a guess, not measured.

## Appendix A — replay script

Extract it with:

```
python3 -c "import re;t=open('planning/research/plan-170-open-template-packages.md').read();open('/tmp/mfb-template-spike-replay.py','w').write(re.search(r'<!-- replay-script -->\n\x60\x60\x60python\n(.*?)\x60\x60\x60\n',t,re.S).group(1))"
python3 /tmp/mfb-template-spike-replay.py target/debug/mfb
```

<!-- replay-script -->
```python
#!/usr/bin/env python3
"""plan-170 replay: open user templates across package boundaries.

Usage: python3 /tmp/mfb-template-spike-replay.py <path-to-mfb>

Creates fresh temporary projects (under a new mkdtemp directory), builds and
runs each probe, and asserts every exit status, runtime value, emitted symbol
and diagnostic recorded in planning/research/plan-170-open-template-packages.md.
Exits 0 only when every assertion holds. MFB_HOME points into the scratch
directory, so the developer's key store and registry auth never take part.
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

MFB = os.path.abspath(sys.argv[1])
ROOT = tempfile.mkdtemp(prefix="mfb-template-spike-")
ENV = dict(os.environ, MFB_HOME=os.path.join(ROOT, "home"))
FAILURES = []
RESULTS = []

ITEM = "TYPE Item\n  value AS Integer\nEND TYPE\n"


def project(dir_, name, kind, files, packages=()):
    """Write ROOT/dir_ as a project; `packages` are manifest dependency entries."""
    path = os.path.join(ROOT, dir_)
    os.makedirs(os.path.join(path, "src"), exist_ok=True)
    manifest = {
        "name": name, "version": "0.1.0", "mfb": "1.0", "kind": kind,
        "description": "plan-170 spike probe",
        "sources": [{"root": "src", "role": "main", "include": ["**/*.mfb"]}],
        "packages": list(packages),
    }
    if kind == "executable":
        manifest["entry"] = "main"
    with open(os.path.join(path, "project.json"), "w") as f:
        json.dump(manifest, f, indent=2)
    for fname, text in files.items():
        with open(os.path.join(path, "src", fname), "w") as f:
            f.write(text)
    return path


def dep(name):
    """A direct source dependency on sibling directory ../<name>; nothing else
    requires it, so `direct: true` and an empty `requiredBy` are the correct
    closure fields (spec tooling project-manifest, Dependency Entries)."""
    return {"name": name, "version": "=0.1.0", "source": f"file:../{name}",
            "direct": True, "requiredBy": []}


VERBOSE = os.environ.get("MFB_SPIKE_VERBOSE") == "1"


def mfb(*args):
    p = subprocess.run([MFB, *args], capture_output=True, text=True, env=ENV)
    out = p.stdout + p.stderr
    if VERBOSE:
        shown = [a.replace(ROOT, "$ROOT") for a in args]
        print(f"$ mfb {' '.join(shown)}  -> exit {p.returncode}\n{out.replace(ROOT, '$ROOT')}")
    return p.returncode, out


def check(label, cond, detail):
    RESULTS.append((label, bool(cond)))
    if not cond:
        FAILURES.append(f"{label}: {detail}")


def build(label, path, expect_exit, contains=()):
    code, out = mfb("build", path)
    check(f"{label} exit", code == expect_exit, f"exit {code}, wanted {expect_exit}\n{out}")
    for needle in contains:
        check(f"{label} contains {needle!r}", needle in out, f"missing {needle!r}\n{out}")
    return out


def run(label, build_out, expect_stdout):
    exe = next((l.split("Wrote executable to ", 1)[1].strip()
                for l in build_out.splitlines() if "Wrote executable to " in l), None)
    check(f"{label} executable", exe is not None, build_out)
    if exe is None:
        return
    p = subprocess.run([exe], capture_output=True, text=True)
    if VERBOSE:
        print(f"$ {exe.replace(ROOT, '$ROOT')}  -> exit {p.returncode}\n{p.stdout}{p.stderr}")
    check(f"{label} run exit", p.returncode == 0, f"exit {p.returncode}\n{p.stdout}{p.stderr}")
    check(f"{label} stdout", p.stdout == expect_stdout, f"got {p.stdout!r}, wanted {expect_stdout!r}")


def exports(label, mfp, expect):
    """The `Exports:` entries `mfb pkg info` lists, in order."""
    code, out = mfb("pkg", "info", mfp)
    check(f"{label} pkg info exit", code == 0, out)
    block = out.split("Exports:", 1)[1].split("Package State:", 1)[0] if "Exports:" in out else ""
    found = [l.strip() for l in block.splitlines() if re.match(r"^  (FUNC|TYPE|LET|MUT) ", l)]
    check(f"{label} exports", found == expect, f"got {found}, wanted {expect}\n{out}")


def ir_names(label, path, pattern):
    code, out = mfb("build", "-O0", "--ir", path)
    check(f"{label} --ir exit", code == 0, out)
    name = os.path.basename(path)
    with open(os.path.join(path, f"{json.load(open(os.path.join(path, 'project.json')))['name']}.ir")) as f:
        return sorted(set(re.findall(pattern, f.read())))


IDENTITY = "FUNC identity OF T(value AS T) AS T\n  RETURN value\nEND FUNC\n"

# --- A. Same-compilation control ------------------------------------------
a = project("local", "local", "executable", {"main.mfb": "IMPORT io\n\n" + ITEM + "\n" + IDENTITY + """
FUNC main() AS Integer
  LET item AS Item = Item[42]
  LET out AS Item = identity(item)
  io::print(toString(out.value))
  RETURN 0
END FUNC
"""})
run("A local", build("A local", a, 0), "42\n")
names = ir_names("A local", a, r'"(identity\$[^"]*)"')
check("A symbol", names == ["identity$Item"], names)

# --- B. Source dependency exporting an open template ----------------------
GENERIC = "EXPORT " + IDENTITY + "\nEXPORT FUNC answer() AS Integer\n  RETURN 7\nEND FUNC\n"
lib = project("genericlib", "genericlib", "package", {"lib.mfb": GENERIC})
build("B producer", lib, 0)       # EXPORT on a template is accepted silently
exports("B producer", os.path.join(lib, "genericlib.mfp"), ["FUNC answer"])
APP = "IMPORT io\nIMPORT genericlib\n\n" + ITEM + """
FUNC main() AS Integer
  LET item AS Item = Item[42]
  LET out AS Item = genericlib::identity(item)
  io::print(toString(out.value))
  RETURN 0
END FUNC
"""
NOT_EXPORTED = ["SYMBOL_UNKNOWN_IDENTIFIER", "Package `genericlib` does not export `identity`.",
                "main.mfb:10"]
b = project("app", "app", "executable", {"main.mfb": APP}, [dep("genericlib")])
build("B consumer", b, 1, NOT_EXPORTED)
exports("B cached", os.path.join(b, "build", "packages", "genericlib.mfp"), ["FUNC answer"])

# --- B2/B3. EXPORT template + the package's own instantiations ---------------
# B2: one in-package instantiation. Exported as `identity$Integer`, but an
# importer's `identity(3)` types Unknown with no root diagnostic (bug-1492).
ONE = "EXPORT " + IDENTITY + "\nEXPORT FUNC useIt() AS Integer\n  RETURN identity(5)\nEND FUNC\n"
TWO = ONE + "\nEXPORT FUNC useText() AS String\n  RETURN identity(\"a\")\nEND FUNC\n"
for label, src, expect in [("one", ONE, ["FUNC useIt", "FUNC identity$Integer"]),
                           ("two", TWO, ["FUNC useIt", "FUNC useText", "FUNC identity$Integer",
                                         "FUNC identity$String"])]:
    lib_dir = project(f"inst{label}", f"inst{label}", "package", {"lib.mfb": src})
    build(f"B-{label} producer", lib_dir, 0)
    exports(f"B-{label} producer", os.path.join(lib_dir, f"inst{label}.mfp"), expect)
p = project("instone-app", "instoneapp", "executable", {"main.mfb": """IMPORT io
IMPORT instone

FUNC main() AS Integer
  LET n AS Integer = instone::identity(3)
  io::print(toString(n))
  RETURN 0
END FUNC
"""}, [dep("instone")])
build("B2 lone instantiation", p, 1, ["main.mfb:5", "TYPE_UNKNOWN_VALUE",
                                      "Initializer for binding `n` does not have a known type."])
p = project("insttwo-app", "insttwoapp", "executable", {"main.mfb": """IMPORT io
IMPORT insttwo

FUNC main() AS Integer
  LET n AS Integer = insttwo::identity(3)
  io::print(toString(n))
  io::print(insttwo::identity("text"))
  RETURN 0
END FUNC
"""}, [dep("insttwo")])
run("B3 two instantiations", build("B3 two instantiations", p, 0), "3\ntext\n")
p = project("insttwo-item", "insttwoitem", "executable", {"main.mfb": "IMPORT io\nIMPORT insttwo\n\n" + ITEM + """
FUNC main() AS Integer
  LET out AS Item = insttwo::identity(Item[1])
  io::print(toString(out.value))
  RETURN 0
END FUNC
"""}, [dep("insttwo")])
ITEM_VS_SET = build("B3 importer Item vs closed set", p, 1, ["main.mfb:"])

# --- C. Installed artifact (the exact .mfp, no library source) ------------
c = project("installed", "installed", "executable", {"main.mfb": APP}, [dep("genericlib")])
os.makedirs(os.path.join(c, "packages"))
shutil.copy(os.path.join(lib, "genericlib.mfp"), os.path.join(c, "packages", "genericlib.mfp"))
shutil.rmtree(lib)
build("C installed consumer", c, 1, NOT_EXPORTED)
exports("C installed", os.path.join(c, "packages", "genericlib.mfp"), ["FUNC answer"])

# --- D. Concrete wrappers ---------------------------------------------------
wrap = project("wraplib", "wraplib", "package", {"lib.mfb": "PRIVATE " + IDENTITY + """
EXPORT FUNC identityInteger(value AS Integer) AS Integer
  RETURN identity(value)
END FUNC

EXPORT FUNC identityString(value AS String) AS String
  RETURN identity(value)
END FUNC
"""})
d = project("wrapapp", "wrapapp", "executable", {"main.mfb": """IMPORT io
IMPORT wraplib

FUNC main() AS Integer
  io::print(toString(wraplib::identityInteger(41) + 1))
  io::print(wraplib::identityString("wrapped"))
  RETURN 0
END FUNC
"""}, [dep("wraplib")])
run("D wrapper", build("D wrapper", d, 0), "42\nwrapped\n")
exports("D wrapper", os.path.join(d, "build", "packages", "wraplib.mfp"),
        ["FUNC identityInteger", "FUNC identityString"])

# --- E. Open TYPE / UNION ---------------------------------------------------
TEMPLATES = """TYPE Box OF T
  inner AS T
END TYPE

TYPE Some OF T
  value AS T
END TYPE

TYPE None
  value AS Nothing
END TYPE

UNION Opt OF T
  Some OF T
  None
END UNION
"""
e = project("typelocal", "typelocal", "executable", {"main.mfb": "IMPORT io\n\n" + ITEM + TEMPLATES + """
FUNC describe(opt AS Opt OF Item) AS String
  MATCH opt
    CASE Some(s)
      RETURN "some " & toString(s.value.value)
    CASE None(n)
      RETURN "none"
  END MATCH
END FUNC

FUNC main() AS Integer
  LET b AS Box OF Item = Box[Item[5]]
  io::print(toString(b.inner.value))
  LET o AS Opt OF Item = Some[Item[6]]
  io::print(describe(o))
  RETURN 0
END FUNC
"""})
run("E local", build("E local", e, 0), "5\nsome 6\n")

EXPORTED_TEMPLATES = (TEMPLATES.replace("TYPE Box", "EXPORT TYPE Box")
                      .replace("TYPE Some", "EXPORT TYPE Some")
                      .replace("TYPE None", "EXPORT TYPE None")
                      .replace("UNION Opt", "EXPORT UNION Opt"))
tlib = project("typelib", "typelib", "package",
               {"lib.mfb": EXPORTED_TEMPLATES + "\nEXPORT FUNC answer() AS Integer\n  RETURN 1\nEND FUNC\n"})
build("E producer", tlib, 0)
exports("E producer", os.path.join(tlib, "typelib.mfp"), ["FUNC answer", "TYPE None"])
for label, body, expect in [
    ("closed-arg", "  LET b AS typelib::Box OF Integer = typelib::Box[1]\n",
     ["SYMBOL_UNKNOWN_TYPE", "Type `typelib.Box OF Integer` is not a built-in or top-level project type.",
      "Package `typelib` does not export `Box`."]),
    ("importer-arg", "  LET b AS typelib::Box OF Item = typelib::Box[Item[2]]\n",
     ["SYMBOL_UNKNOWN_TYPE", "Type `typelib.Box OF Item` is not a built-in or top-level project type.",
      "Package `typelib` does not export `Box`."]),
    ("union", "  LET o AS typelib::Opt OF Item = typelib::Some[Item[3]]\n",
     ["SYMBOL_UNKNOWN_TYPE", "Type `typelib.Opt OF Item` is not a built-in or top-level project type.",
      "Package `typelib` does not export `Some`."]),
]:
    p = project("typeapp-" + label, "typeapp", "executable",
                {"main.mfb": "IMPORT io\nIMPORT typelib\n\n" + ITEM + "\nFUNC main() AS Integer\n" + body + "  RETURN 0\nEND FUNC\n"},
                [dep("typelib")])
    build(f"E consumer {label}", p, 1, expect)

# --- E2. A closed instantiation in an exported signature ---------------------
clib = project("closedlib", "closedlib", "package", {"lib.mfb": """EXPORT TYPE Box OF T
  inner AS T
END TYPE

EXPORT FUNC boxInt(v AS Integer) AS Box OF Integer
  RETURN Box[v]
END FUNC
"""})
build("E2 producer", clib, 0)
exports("E2 producer", os.path.join(clib, "closedlib.mfp"), ["FUNC boxInt", "TYPE Box$Integer"])
# Contrast: without EXPORT on the template, its closed instantiation cannot be
# named by an exported signature, so EXPORT on a TYPE template is load-bearing.
p = project("closedlib-noexport", "closedlibnoexport", "package", {"lib.mfb": """TYPE Box OF T
  inner AS T
END TYPE

EXPORT FUNC boxInt(v AS Integer) AS Box OF Integer
  RETURN Box[v]
END FUNC
"""})
build("E2 contrast unexported template", p, 1, [
    "lib.mfb:5", "EXPORT_NAMES_NON_EXPORTED_TYPE",
    "EXPORT FUNC `boxInt` names `Box OF Integer` in its return type, but `Box OF Integer` is not exported"])
p = project("closedapp", "closedapp", "executable", {"main.mfb": """IMPORT io
IMPORT closedlib

FUNC main() AS Integer
  LET b = closedlib::boxInt(3)
  io::print(toString(b.inner))
  RETURN 0
END FUNC
"""}, [dep("closedlib")])
run("E2 inferred", build("E2 inferred", p, 0), "3\n")
p = project("closedapp2", "closedapp2", "executable", {"main.mfb": """IMPORT io
IMPORT closedlib

FUNC main() AS Integer
  LET b AS closedlib::Box OF Integer = closedlib::boxInt(3)
  io::print(toString(b.inner))
  RETURN 0
END FUNC
"""}, [dep("closedlib")])
build("E2 spelled", p, 1, ["SYMBOL_UNKNOWN_TYPE",
                           "Type `closedlib.Box OF Integer` is not a built-in or top-level project type."])

# --- F. Declaration environment ----------------------------------------------
LIBFILE = """IMPORT strings AS s

PRIVATE LET PREFIX AS String = "tag"

PRIVATE FUNC decorate(text AS String) AS String
  RETURN s::upper(PREFIX) & ":" & text
END FUNC

FUNC tagged OF T(value AS T, width AS Integer = 3) AS String
  RETURN decorate(toString(width)) & ":" & toString(value)
END FUNC
"""
MAINFILE = """IMPORT io

PRIVATE FUNC decorate(text AS String) AS String
  RETURN "WRONG"
END FUNC

FUNC main() AS Integer
  io::print(tagged(42))
  io::print(tagged("x", 9))
  RETURN 0
END FUNC
"""
f = project("envlocal", "envlocal", "executable", {"a_lib.mfb": LIBFILE, "main.mfb": MAINFILE})
run("F local", build("F local", f, 0), "TAG:3:42\nTAG:9:x\n")
names = ir_names("F local", f, r'"name": "([^"]*(?:tagged|decorate|PREFIX)[^"]*)"')
check("F symbols", [n for n in names if n.startswith("tagged")] == ["tagged$Integer", "tagged$String"], names)
check("F file-scoped privates", sum(1 for n in names if re.match(r"#[0-9a-f]{16}\$decorate$", n)) == 2
      and any(re.match(r"#[0-9a-f]{16}\$PREFIX$", n) for n in names), names)

elib = project("envlib", "envlib", "package",
               {"lib.mfb": LIBFILE.replace("FUNC tagged", "EXPORT FUNC tagged")
                + "\nEXPORT FUNC answer() AS Integer\n  RETURN 1\nEND FUNC\n"})
build("F package producer", elib, 0)
exports("F package producer", os.path.join(elib, "envlib.mfp"), ["FUNC answer"])
code, out = mfb("pkg", "info", os.path.join(elib, "envlib.mfp"))
check("F package keeps private global", re.search(r"LET #[0-9a-f]{16}\$PREFIX AS String", out)
      and "visibility: private" in out, out)

# Definition-site checks on an uninstantiated template
for label, kind, vis in [("exe", "executable", ""), ("pkg", "package", "EXPORT ")]:
    files = {"main.mfb" if kind == "executable" else "lib.mfb":
             vis + "FUNC broken OF T(value AS T) AS Integer\n  RETURN undefinedThing\nEND FUNC\n"
             + ("\nFUNC main() AS Integer\n  RETURN 0\nEND FUNC\n" if kind == "executable"
                else "\nEXPORT FUNC answer() AS Integer\n  RETURN 1\nEND FUNC\n")}
    p = project(f"badname-{label}", f"badname{label}", kind, files)
    build(f"F3 unresolved name ({label})", p, 1,
          ["SYMBOL_UNKNOWN_IDENTIFIER", "Identifier `undefinedThing` is not declared in this scope."])
    files = {k: v.replace("RETURN undefinedThing", 'RETURN "not an integer"') for k, v in files.items()}
    p = project(f"badtype-{label}", f"badtype{label}", kind, files)
    build(f"F4 type error, uninstantiated ({label})", p, 0)
    if kind == "executable":
        files = {k: v.replace("  RETURN 0\nEND FUNC\n", "  RETURN broken(1)\nEND FUNC\n") for k, v in files.items()}
        p = project("badtype-used", "badtypeused", kind, files)
        build("F4 type error, instantiated", p, 1, ["main.mfb:2"])

# --- G. Identity and repetition ----------------------------------------------
project("otherpkg", "otherpkg", "package", {"lib.mfb": """EXPORT TYPE Item
  value AS Integer
END TYPE

EXPORT FUNC make(v AS Integer) AS Item
  RETURN Item[v]
END FUNC
"""})
g = project("identapp", "identapp", "executable", {
    "main.mfb": "IMPORT io\nIMPORT otherpkg\n\n" + ITEM + "\n" + IDENTITY + """
FUNC main() AS Integer
  LET mine AS Item = identity(Item[1])
  LET theirs AS otherpkg::Item = identity(otherpkg::make(2))
  LET again AS Item = identity(Item[3])
  io::print(toString(mine.value) & " " & toString(theirs.value) & " " & toString(again.value))
  io::print(toString(useElsewhere()))
  RETURN 0
END FUNC
""",
    "second.mfb": """IMPORT otherpkg

FUNC useElsewhere() AS Integer
  LET t AS otherpkg::Item = identity(otherpkg::make(4))
  RETURN t.value
END FUNC
"""}, [dep("otherpkg")])
run("G identity", build("G identity", g, 0), "1 2 3\n4\n")
names = ir_names("G identity", g, r'"(identity\$[^"]*)"')
check("G symbols", names == ["identity$Item", "identity$otherpkg$Item"], names)

W = "PRIVATE " + IDENTITY + """
EXPORT FUNC NAME(value AS Integer) AS Integer
  RETURN identity(value) + DELTA
END FUNC
"""
project("dupa", "dupa", "package", {"lib.mfb": W.replace("NAME", "viaA").replace("DELTA", "100")})
project("dupb", "dupb", "package", {"lib.mfb": W.replace("NAME", "viaB").replace("DELTA", "200")})
j = project("dupapp", "dupapp", "executable", {"main.mfb": """IMPORT io
IMPORT dupa
IMPORT dupb

FUNC main() AS Integer
  io::print(toString(dupa::viaA(1)) & " " & toString(dupb::viaB(2)))
  RETURN 0
END FUNC
"""}, [dep("dupa"), dep("dupb")])
run("G2 two packages", build("G2 two packages", j, 0), "101 202\n")
code, out = mfb("build", "-O0", "--nir", j)
check("G2 --nir exit", code == 0, out)
nir = open(os.path.join(j, "dupapp.nir")).read()
syms = sorted(set(re.findall(r"[0-9a-f]{16}\.dup[ab]\.#[0-9a-f]{16}\$identity\$Integer", nir)))
check("G2 one copy per package", len(syms) == 2 and ".dupa." in syms[0] and ".dupb." in syms[1], syms)

# --- H. Built-in source generic over an importer record ----------------------
h = project("builtinapp", "builtinapp", "executable", {"main.mfb": "IMPORT io\nIMPORT collections\n\n" + ITEM + """
FUNC main() AS Integer
  LET items AS List OF Item = [Item[3], Item[1], Item[2]]
  LET sorted AS List OF Item = collections::sortBy(items, LAMBDA(a AS Item) -> a.value)
  MUT text AS String = ""
  FOR EACH it IN sorted
    text = text & toString(it.value)
  NEXT
  io::print(text)
  io::print(toString(collections::contains(items, Item[2])))
  RETURN 0
END FUNC
"""})
run("H builtin", build("H builtin", h, 0), "123\nTRUE\n")
names = ir_names("H builtin", h, r'"name": "([^"]*collections[^"]*)"')
check("H symbol", names == ["#collections_sortBy$Item$Integer"], names)

# ---------------------------------------------------------------------------
for label, ok in RESULTS:
    print(("PASS " if ok else "FAIL ") + label)
print(f"{len(RESULTS) - len(FAILURES)}/{len(RESULTS)} checks passed; scratch {ROOT}")
if FAILURES:
    print("\n".join(FAILURES), file=sys.stderr)
    sys.exit(1)
shutil.rmtree(ROOT)
```

## Appendix B — transcript excerpts

TRAN#!/usr/bin/env python3
"""plan-170 replay: open user templates across package boundaries.

Usage: python3 /tmp/mfb-template-spike-replay.py <path-to-mfb>

Creates fresh temporary projects (under a new mkdtemp directory), builds and
runs each probe, and asserts every exit status, runtime value, emitted symbol
and diagnostic recorded in planning/research/plan-170-open-template-packages.md.
Exits 0 only when every assertion holds. MFB_HOME points into the scratch
directory, so the developer's key store and registry auth never take part.
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

MFB = os.path.abspath(sys.argv[1])
ROOT = tempfile.mkdtemp(prefix="mfb-template-spike-")
ENV = dict(os.environ, MFB_HOME=os.path.join(ROOT, "home"))
FAILURES = []
RESULTS = []

ITEM = "TYPE Item\n  value AS Integer\nEND TYPE\n"


def project(dir_, name, kind, files, packages=()):
    """Write ROOT/dir_ as a project; `packages` are manifest dependency entries."""
    path = os.path.join(ROOT, dir_)
    os.makedirs(os.path.join(path, "src"), exist_ok=True)
    manifest = {
        "name": name, "version": "0.1.0", "mfb": "1.0", "kind": kind,
        "description": "plan-170 spike probe",
        "sources": [{"root": "src", "role": "main", "include": ["**/*.mfb"]}],
        "packages": list(packages),
    }
    if kind == "executable":
        manifest["entry"] = "main"
    with open(os.path.join(path, "project.json"), "w") as f:
        json.dump(manifest, f, indent=2)
    for fname, text in files.items():
        with open(os.path.join(path, "src", fname), "w") as f:
            f.write(text)
    return path


def dep(name):
    """A direct source dependency on sibling directory ../<name>; nothing else
    requires it, so `direct: true` and an empty `requiredBy` are the correct
    closure fields (spec tooling project-manifest, Dependency Entries)."""
    return {"name": name, "version": "=0.1.0", "source": f"file:../{name}",
            "direct": True, "requiredBy": []}


VERBOSE = os.environ.get("MFB_SPIKE_VERBOSE") == "1"


def mfb(*args):
    p = subprocess.run([MFB, *args], capture_output=True, text=True, env=ENV)
    out = p.stdout + p.stderr
    if VERBOSE:
        shown = [a.replace(ROOT, "$ROOT") for a in args]
        print(f"$ mfb {' '.join(shown)}  -> exit {p.returncode}\n{out.replace(ROOT, '$ROOT')}")
    return p.returncode, out


def check(label, cond, detail):
    RESULTS.append((label, bool(cond)))
    if not cond:
        FAILURES.append(f"{label}: {detail}")


def build(label, path, expect_exit, contains=()):
    code, out = mfb("build", path)
    check(f"{label} exit", code == expect_exit, f"exit {code}, wanted {expect_exit}\n{out}")
    for needle in contains:
        check(f"{label} contains {needle!r}", needle in out, f"missing {needle!r}\n{out}")
    return out


def run(label, build_out, expect_stdout):
    exe = next((l.split("Wrote executable to ", 1)[1].strip()
                for l in build_out.splitlines() if "Wrote executable to " in l), None)
    check(f"{label} executable", exe is not None, build_out)
    if exe is None:
        return
    p = subprocess.run([exe], capture_output=True, text=True)
    if VERBOSE:
        print(f"$ {exe.replace(ROOT, '$ROOT')}  -> exit {p.returncode}\n{p.stdout}{p.stderr}")
    check(f"{label} run exit", p.returncode == 0, f"exit {p.returncode}\n{p.stdout}{p.stderr}")
    check(f"{label} stdout", p.stdout == expect_stdout, f"got {p.stdout!r}, wanted {expect_stdout!r}")


def exports(label, mfp, expect):
    """The `Exports:` entries `mfb pkg info` lists, in order."""
    code, out = mfb("pkg", "info", mfp)
    check(f"{label} pkg info exit", code == 0, out)
    block = out.split("Exports:", 1)[1].split("Package State:", 1)[0] if "Exports:" in out else ""
    found = [l.strip() for l in block.splitlines() if re.match(r"^  (FUNC|TYPE|LET|MUT) ", l)]
    check(f"{label} exports", found == expect, f"got {found}, wanted {expect}\n{out}")


def ir_names(label, path, pattern):
    code, out = mfb("build", "-O0", "--ir", path)
    check(f"{label} --ir exit", code == 0, out)
    name = os.path.basename(path)
    with open(os.path.join(path, f"{json.load(open(os.path.join(path, 'project.json')))['name']}.ir")) as f:
        return sorted(set(re.findall(pattern, f.read())))


IDENTITY = "FUNC identity OF T(value AS T) AS T\n  RETURN value\nEND FUNC\n"

# --- A. Same-compilation control ------------------------------------------
a = project("local", "local", "executable", {"main.mfb": "IMPORT io\n\n" + ITEM + "\n" + IDENTITY + """
FUNC main() AS Integer
  LET item AS Item = Item[42]
  LET out AS Item = identity(item)
  io::print(toString(out.value))
  RETURN 0
END FUNC
"""})
run("A local", build("A local", a, 0), "42\n")
names = ir_names("A local", a, r'"(identity\$[^"]*)"')
check("A symbol", names == ["identity$Item"], names)

# --- B. Source dependency exporting an open template ----------------------
GENERIC = "EXPORT " + IDENTITY + "\nEXPORT FUNC answer() AS Integer\n  RETURN 7\nEND FUNC\n"
lib = project("genericlib", "genericlib", "package", {"lib.mfb": GENERIC})
build("B producer", lib, 0)       # EXPORT on a template is accepted silently
exports("B producer", os.path.join(lib, "genericlib.mfp"), ["FUNC answer"])
APP = "IMPORT io\nIMPORT genericlib\n\n" + ITEM + """
FUNC main() AS Integer
  LET item AS Item = Item[42]
  LET out AS Item = genericlib::identity(item)
  io::print(toString(out.value))
  RETURN 0
END FUNC
"""
NOT_EXPORTED = ["SYMBOL_UNKNOWN_IDENTIFIER", "Package `genericlib` does not export `identity`.",
                "main.mfb:10"]
b = project("app", "app", "executable", {"main.mfb": APP}, [dep("genericlib")])
build("B consumer", b, 1, NOT_EXPORTED)
exports("B cached", os.path.join(b, "build", "packages", "genericlib.mfp"), ["FUNC answer"])

# --- B2/B3. EXPORT template + the package's own instantiations ---------------
# B2: one in-package instantiation. Exported as `identity$Integer`, but an
# importer's `identity(3)` types Unknown with no root diagnostic (bug-1492).
ONE = "EXPORT " + IDENTITY + "\nEXPORT FUNC useIt() AS Integer\n  RETURN identity(5)\nEND FUNC\n"
TWO = ONE + "\nEXPORT FUNC useText() AS String\n  RETURN identity(\"a\")\nEND FUNC\n"
for label, src, expect in [("one", ONE, ["FUNC useIt", "FUNC identity$Integer"]),
                           ("two", TWO, ["FUNC useIt", "FUNC useText", "FUNC identity$Integer",
                                         "FUNC identity$String"])]:
    lib_dir = project(f"inst{label}", f"inst{label}", "package", {"lib.mfb": src})
    build(f"B-{label} producer", lib_dir, 0)
    exports(f"B-{label} producer", os.path.join(lib_dir, f"inst{label}.mfp"), expect)
p = project("instone-app", "instoneapp", "executable", {"main.mfb": """IMPORT io
IMPORT instone

FUNC main() AS Integer
  LET n AS Integer = instone::identity(3)
  io::print(toString(n))
  RETURN 0
END FUNC
"""}, [dep("instone")])
build("B2 lone instantiation", p, 1, ["main.mfb:5", "TYPE_UNKNOWN_VALUE",
                                      "Initializer for binding `n` does not have a known type."])
p = project("insttwo-app", "insttwoapp", "executable", {"main.mfb": """IMPORT io
IMPORT insttwo

FUNC main() AS Integer
  LET n AS Integer = insttwo::identity(3)
  io::print(toString(n))
  io::print(insttwo::identity("text"))
  RETURN 0
END FUNC
"""}, [dep("insttwo")])
run("B3 two instantiations", build("B3 two instantiations", p, 0), "3\ntext\n")
p = project("insttwo-item", "insttwoitem", "executable", {"main.mfb": "IMPORT io\nIMPORT insttwo\n\n" + ITEM + """
FUNC main() AS Integer
  LET out AS Item = insttwo::identity(Item[1])
  io::print(toString(out.value))
  RETURN 0
END FUNC
"""}, [dep("insttwo")])
ITEM_VS_SET = build("B3 importer Item vs closed set", p, 1, ["main.mfb:"])

# --- C. Installed artifact (the exact .mfp, no library source) ------------
c = project("installed", "installed", "executable", {"main.mfb": APP}, [dep("genericlib")])
os.makedirs(os.path.join(c, "packages"))
shutil.copy(os.path.join(lib, "genericlib.mfp"), os.path.join(c, "packages", "genericlib.mfp"))
shutil.rmtree(lib)
build("C installed consumer", c, 1, NOT_EXPORTED)
exports("C installed", os.path.join(c, "packages", "genericlib.mfp"), ["FUNC answer"])

# --- D. Concrete wrappers ---------------------------------------------------
wrap = project("wraplib", "wraplib", "package", {"lib.mfb": "PRIVATE " + IDENTITY + """
EXPORT FUNC identityInteger(value AS Integer) AS Integer
  RETURN identity(value)
END FUNC

EXPORT FUNC identityString(value AS String) AS String
  RETURN identity(value)
END FUNC
"""})
d = project("wrapapp", "wrapapp", "executable", {"main.mfb": """IMPORT io
IMPORT wraplib

FUNC main() AS Integer
  io::print(toString(wraplib::identityInteger(41) + 1))
  io::print(wraplib::identityString("wrapped"))
  RETURN 0
END FUNC
"""}, [dep("wraplib")])
run("D wrapper", build("D wrapper", d, 0), "42\nwrapped\n")
exports("D wrapper", os.path.join(d, "build", "packages", "wraplib.mfp"),
        ["FUNC identityInteger", "FUNC identityString"])

# --- E. Open TYPE / UNION ---------------------------------------------------
TEMPLATES = """TYPE Box OF T
  inner AS T
END TYPE

TYPE Some OF T
  value AS T
END TYPE

TYPE None
  value AS Nothing
END TYPE

UNION Opt OF T
  Some OF T
  None
END UNION
"""
e = project("typelocal", "typelocal", "executable", {"main.mfb": "IMPORT io\n\n" + ITEM + TEMPLATES + """
FUNC describe(opt AS Opt OF Item) AS String
  MATCH opt
    CASE Some(s)
      RETURN "some " & toString(s.value.value)
    CASE None(n)
      RETURN "none"
  END MATCH
END FUNC

FUNC main() AS Integer
  LET b AS Box OF Item = Box[Item[5]]
  io::print(toString(b.inner.value))
  LET o AS Opt OF Item = Some[Item[6]]
  io::print(describe(o))
  RETURN 0
END FUNC
"""})
run("E local", build("E local", e, 0), "5\nsome 6\n")

EXPORTED_TEMPLATES = (TEMPLATES.replace("TYPE Box", "EXPORT TYPE Box")
                      .replace("TYPE Some", "EXPORT TYPE Some")
                      .replace("TYPE None", "EXPORT TYPE None")
                      .replace("UNION Opt", "EXPORT UNION Opt"))
tlib = project("typelib", "typelib", "package",
               {"lib.mfb": EXPORTED_TEMPLATES + "\nEXPORT FUNC answer() AS Integer\n  RETURN 1\nEND FUNC\n"})
build("E producer", tlib, 0)
exports("E producer", os.path.join(tlib, "typelib.mfp"), ["FUNC answer", "TYPE None"])
for label, body, expect in [
    ("closed-arg", "  LET b AS typelib::Box OF Integer = typelib::Box[1]\n",
     ["SYMBOL_UNKNOWN_TYPE", "Type `typelib.Box OF Integer` is not a built-in or top-level project type.",
      "Package `typelib` does not export `Box`."]),
    ("importer-arg", "  LET b AS typelib::Box OF Item = typelib::Box[Item[2]]\n",
     ["SYMBOL_UNKNOWN_TYPE", "Type `typelib.Box OF Item` is not a built-in or top-level project type.",
      "Package `typelib` does not export `Box`."]),
    ("union", "  LET o AS typelib::Opt OF Item = typelib::Some[Item[3]]\n",
     ["SYMBOL_UNKNOWN_TYPE", "Type `typelib.Opt OF Item` is not a built-in or top-level project type.",
      "Package `typelib` does not export `Some`."]),
]:
    p = project("typeapp-" + label, "typeapp", "executable",
                {"main.mfb": "IMPORT io\nIMPORT typelib\n\n" + ITEM + "\nFUNC main() AS Integer\n" + body + "  RETURN 0\nEND FUNC\n"},
                [dep("typelib")])
    build(f"E consumer {label}", p, 1, expect)

# --- E2. A closed instantiation in an exported signature ---------------------
clib = project("closedlib", "closedlib", "package", {"lib.mfb": """EXPORT TYPE Box OF T
  inner AS T
END TYPE

EXPORT FUNC boxInt(v AS Integer) AS Box OF Integer
  RETURN Box[v]
END FUNC
"""})
build("E2 producer", clib, 0)
exports("E2 producer", os.path.join(clib, "closedlib.mfp"), ["FUNC boxInt", "TYPE Box$Integer"])
# Contrast: without EXPORT on the template, its closed instantiation cannot be
# named by an exported signature, so EXPORT on a TYPE template is load-bearing.
p = project("closedlib-noexport", "closedlibnoexport", "package", {"lib.mfb": """TYPE Box OF T
  inner AS T
END TYPE

EXPORT FUNC boxInt(v AS Integer) AS Box OF Integer
  RETURN Box[v]
END FUNC
"""})
build("E2 contrast unexported template", p, 1, [
    "lib.mfb:5", "EXPORT_NAMES_NON_EXPORTED_TYPE",
    "EXPORT FUNC `boxInt` names `Box OF Integer` in its return type, but `Box OF Integer` is not exported"])
p = project("closedapp", "closedapp", "executable", {"main.mfb": """IMPORT io
IMPORT closedlib

FUNC main() AS Integer
  LET b = closedlib::boxInt(3)
  io::print(toString(b.inner))
  RETURN 0
END FUNC
"""}, [dep("closedlib")])
run("E2 inferred", build("E2 inferred", p, 0), "3\n")
p = project("closedapp2", "closedapp2", "executable", {"main.mfb": """IMPORT io
IMPORT closedlib

FUNC main() AS Integer
  LET b AS closedlib::Box OF Integer = closedlib::boxInt(3)
  io::print(toString(b.inner))
  RETURN 0
END FUNC
"""}, [dep("closedlib")])
build("E2 spelled", p, 1, ["SYMBOL_UNKNOWN_TYPE",
                           "Type `closedlib.Box OF Integer` is not a built-in or top-level project type."])

# --- F. Declaration environment ----------------------------------------------
LIBFILE = """IMPORT strings AS s

PRIVATE LET PREFIX AS String = "tag"

PRIVATE FUNC decorate(text AS String) AS String
  RETURN s::upper(PREFIX) & ":" & text
END FUNC

FUNC tagged OF T(value AS T, width AS Integer = 3) AS String
  RETURN decorate(toString(width)) & ":" & toString(value)
END FUNC
"""
MAINFILE = """IMPORT io

PRIVATE FUNC decorate(text AS String) AS String
  RETURN "WRONG"
END FUNC

FUNC main() AS Integer
  io::print(tagged(42))
  io::print(tagged("x", 9))
  RETURN 0
END FUNC
"""
f = project("envlocal", "envlocal", "executable", {"a_lib.mfb": LIBFILE, "main.mfb": MAINFILE})
run("F local", build("F local", f, 0), "TAG:3:42\nTAG:9:x\n")
names = ir_names("F local", f, r'"name": "([^"]*(?:tagged|decorate|PREFIX)[^"]*)"')
check("F symbols", [n for n in names if n.startswith("tagged")] == ["tagged$Integer", "tagged$String"], names)
check("F file-scoped privates", sum(1 for n in names if re.match(r"#[0-9a-f]{16}\$decorate$", n)) == 2
      and any(re.match(r"#[0-9a-f]{16}\$PREFIX$", n) for n in names), names)

elib = project("envlib", "envlib", "package",
               {"lib.mfb": LIBFILE.replace("FUNC tagged", "EXPORT FUNC tagged")
                + "\nEXPORT FUNC answer() AS Integer\n  RETURN 1\nEND FUNC\n"})
build("F package producer", elib, 0)
exports("F package producer", os.path.join(elib, "envlib.mfp"), ["FUNC answer"])
code, out = mfb("pkg", "info", os.path.join(elib, "envlib.mfp"))
check("F package keeps private global", re.search(r"LET #[0-9a-f]{16}\$PREFIX AS String", out)
      and "visibility: private" in out, out)

# Definition-site checks on an uninstantiated template
for label, kind, vis in [("exe", "executable", ""), ("pkg", "package", "EXPORT ")]:
    files = {"main.mfb" if kind == "executable" else "lib.mfb":
             vis + "FUNC broken OF T(value AS T) AS Integer\n  RETURN undefinedThing\nEND FUNC\n"
             + ("\nFUNC main() AS Integer\n  RETURN 0\nEND FUNC\n" if kind == "executable"
                else "\nEXPORT FUNC answer() AS Integer\n  RETURN 1\nEND FUNC\n")}
    p = project(f"badname-{label}", f"badname{label}", kind, files)
    build(f"F3 unresolved name ({label})", p, 1,
          ["SYMBOL_UNKNOWN_IDENTIFIER", "Identifier `undefinedThing` is not declared in this scope."])
    files = {k: v.replace("RETURN undefinedThing", 'RETURN "not an integer"') for k, v in files.items()}
    p = project(f"badtype-{label}", f"badtype{label}", kind, files)
    build(f"F4 type error, uninstantiated ({label})", p, 0)
    if kind == "executable":
        files = {k: v.replace("  RETURN 0\nEND FUNC\n", "  RETURN broken(1)\nEND FUNC\n") for k, v in files.items()}
        p = project("badtype-used", "badtypeused", kind, files)
        build("F4 type error, instantiated", p, 1, ["main.mfb:2"])

# --- G. Identity and repetition ----------------------------------------------
project("otherpkg", "otherpkg", "package", {"lib.mfb": """EXPORT TYPE Item
  value AS Integer
END TYPE

EXPORT FUNC make(v AS Integer) AS Item
  RETURN Item[v]
END FUNC
"""})
g = project("identapp", "identapp", "executable", {
    "main.mfb": "IMPORT io\nIMPORT otherpkg\n\n" + ITEM + "\n" + IDENTITY + """
FUNC main() AS Integer
  LET mine AS Item = identity(Item[1])
  LET theirs AS otherpkg::Item = identity(otherpkg::make(2))
  LET again AS Item = identity(Item[3])
  io::print(toString(mine.value) & " " & toString(theirs.value) & " " & toString(again.value))
  io::print(toString(useElsewhere()))
  RETURN 0
END FUNC
""",
    "second.mfb": """IMPORT otherpkg

FUNC useElsewhere() AS Integer
  LET t AS otherpkg::Item = identity(otherpkg::make(4))
  RETURN t.value
END FUNC
"""}, [dep("otherpkg")])
run("G identity", build("G identity", g, 0), "1 2 3\n4\n")
names = ir_names("G identity", g, r'"(identity\$[^"]*)"')
check("G symbols", names == ["identity$Item", "identity$otherpkg$Item"], names)

W = "PRIVATE " + IDENTITY + """
EXPORT FUNC NAME(value AS Integer) AS Integer
  RETURN identity(value) + DELTA
END FUNC
"""
project("dupa", "dupa", "package", {"lib.mfb": W.replace("NAME", "viaA").replace("DELTA", "100")})
project("dupb", "dupb", "package", {"lib.mfb": W.replace("NAME", "viaB").replace("DELTA", "200")})
j = project("dupapp", "dupapp", "executable", {"main.mfb": """IMPORT io
IMPORT dupa
IMPORT dupb

FUNC main() AS Integer
  io::print(toString(dupa::viaA(1)) & " " & toString(dupb::viaB(2)))
  RETURN 0
END FUNC
"""}, [dep("dupa"), dep("dupb")])
run("G2 two packages", build("G2 two packages", j, 0), "101 202\n")
code, out = mfb("build", "-O0", "--nir", j)
check("G2 --nir exit", code == 0, out)
nir = open(os.path.join(j, "dupapp.nir")).read()
syms = sorted(set(re.findall(r"[0-9a-f]{16}\.dup[ab]\.#[0-9a-f]{16}\$identity\$Integer", nir)))
check("G2 one copy per package", len(syms) == 2 and ".dupa." in syms[0] and ".dupb." in syms[1], syms)

# --- H. Built-in source generic over an importer record ----------------------
h = project("builtinapp", "builtinapp", "executable", {"main.mfb": "IMPORT io\nIMPORT collections\n\n" + ITEM + """
FUNC main() AS Integer
  LET items AS List OF Item = [Item[3], Item[1], Item[2]]
  LET sorted AS List OF Item = collections::sortBy(items, LAMBDA(a AS Item) -> a.value)
  MUT text AS String = ""
  FOR EACH it IN sorted
    text = text & toString(it.value)
  NEXT
  io::print(text)
  io::print(toString(collections::contains(items, Item[2])))
  RETURN 0
END FUNC
"""})
run("H builtin", build("H builtin", h, 0), "123\nTRUE\n")
names = ir_names("H builtin", h, r'"name": "([^"]*collections[^"]*)"')
check("H symbol", names == ["#collections_sortBy$Item$Integer"], names)

# ---------------------------------------------------------------------------
for label, ok in RESULTS:
    print(("PASS " if ok else "FAIL ") + label)
print(f"{len(RESULTS) - len(FAILURES)}/{len(RESULTS)} checks passed; scratch {ROOT}")
if FAILURES:
    print("\n".join(FAILURES), file=sys.stderr)
    sys.exit(1)
shutil.rmtree(ROOT)

## Appendix C — consumer inventory script

Save it as `/tmp/spike-inventory.py` and run `python3 /tmp/spike-inventory.py` from the repo root.

```python
"""plan-170 phase 2 consumer inventory: every count the report's Candidate
Comparison cites. Pure Python (no rg dependency); run from the repo root.
Excludes test-only files (`*/tests/*`, `*tests.rs`)."""
import os, re

def rust_files(*roots):
    for root in roots:
        for d, _, files in os.walk(root):
            if "/tests" in d.replace(os.sep, "/") + "/" and "/tests/" in d.replace(os.sep, "/") + "/":
                continue
            for f in files:
                if f.endswith(".rs") and not f.endswith("tests.rs"):
                    yield os.path.join(d, f)

def search(pattern, *roots):
    rx = re.compile(pattern)
    hits = []
    for path in sorted(rust_files(*roots)):
        for n, line in enumerate(open(path, encoding="utf-8"), 1):
            if rx.search(line):
                hits.append(f"{path}:{n}")
    return hits

nodes = open("src/hir/nodes.rs").read()
print("$ HIR type declarations in src/hir/nodes.rs:",
      len(re.findall(r"^pub(\(crate\))? (enum|struct) ", nodes, re.M)))
for e in ["HirItem", "HirStatement", "HirExpression"]:
    body = re.search(r"^pub(\(crate\))? enum %s\b[^{]*\{(.*?)^\}" % e, nodes, re.S | re.M).group(2)
    print(f"$ {e} variants:", len(re.findall(r"^    [A-Z][A-Za-z0-9]*\s*[({,]", body, re.M)))

QUERIES = [
    ("internal-file consumers", r"file\.internal|internal_files|\binternal: (true|false)", ["src"], True),
    ("IrProject consumers", r"\bIrProject\b", ["src"], True),
    ("ParameterType::Var/Arg in ir/, target/, binary_repr/", r"ParameterType::(Var|Arg)\b", ["src/ir", "src/target", "src/binary_repr"], False),
    ("resolved_package_file( callers", r"resolved_package_file\(", ["src"], False),
    ("package export readers", r"read_package_exports\(|read_package_type_exports\(", ["src"], False),
    ("file_scope_hash( callers", r"file_scope_hash\(", ["src"], False),
]
for label, pattern, roots, by_file in QUERIES:
    hits = search(pattern, *roots)
    shown = sorted({h.rsplit(":", 1)[0] for h in hits}) if by_file else hits
    unit = "files" if by_file else "lines"
    print(f"\n$ /{pattern}/ in {' '.join(roots)} -> {len(shown)} {unit}")
    for h in shown:
        print("  " + h)
```
