# bug-1701: misuse of an imported record in the importer's own source is judged only by the merged-project gate — hidden-field read/construct/`WITH` and `LET` of an imported thread handle render as one bare line (`error: src/main.mfb:5: RULE: …`, no rule id, no snippet, first error only), and `t.nope` on an imported record gets no `TYPE_UNKNOWN_FIELD` at all

> **Cause (coordinator, phase 44).** The importer's own source path (`ir::verify::collect_source_diagnostics`) does not know an imported record's field set, field visibility or an imported function's resource return type, so these are caught only by the merged-project gate (`ir::verify::check`) as one bare line. Fix: give the source path the imported package's type surface (fields, visibility, return kinds) from the same package interface the resolver already installs, so the existing located rules fire; do not add imported-record special cases to the rules.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Diagnostics (located rule missing on the source path; a second error in the same file is never shown)

Status: Fixed (bug-staging-63; the `MATCH`-exhaustiveness symptom was not separately reproduced)
Regression Test: `tests/syntax/packages/imported-record-field-misuse-invalid` (source-directory dependency) and `tests/syntax/packages/imported-thread-handle-let-invalid`; both fail with the pre-fix reference compiler (`/tmp/main-dbg-target/release/mfb`, `bash scripts/test-accept.sh <mfb> <dir> <name>`: mismatch) and pass with this tree. Proposed shape: a `file:` package exporting `TYPE Tagged` with `PRIVATE secret` and `FUNC mkTagged()`; the consumer reads `t.secret`, `WITH t { secret := 9 }`, constructs `pkg::Tagged[…]`, and reads `t.nope`, expecting one located, snippet-rendered diagnostic per line (both `.mfp` and source-directory dependency forms)

Found by: bug hunt 2026-11-11 (K)

Within one project, reading a field the type does not have, or a `PRIVATE` field from another
file, is a located diagnostic with the standard rendering (snippet, `error[2-203-0036
TYPE_MEMBER_NOT_VISIBLE]`, every error in the file). Against an *imported* record the same
mistakes are not seen by the source path (`ir::verify::collect_source_diagnostics`); they are
caught only by the merged-project gate (`ir::verify::check`, bug-1062's one-line
`located_message`), so the importer gets:

- `error: src/main.mfb:5: TYPE_MEMBER_NOT_VISIBLE: Field `shapes.Tagged::secret` is not visible from this file.` — one bare line, no rule id, no snippet, no `./` path prefix, and **only the first** such error (a `WITH t { secret := 9 }` on the next line is not reported until the first is fixed);
- for `t.nope` (field that does not exist) nothing at all from the field rule — only the cascade `TYPE_CALL_ARGUMENT_MISMATCH: Call to `toString` has argument type(s) (Unknown)`; in-project the same line gets `TYPE_UNKNOWN_FIELD: record `Tagged` has no member `nope`.` beside it;
- `LET h = thread::start(pkg::work, 5)` (worker exported by a package) → bare `error: src/main.mfb:28: TYPE_RESOURCE_REQUIRES_RES: …`; the in-project twin renders `./src/main.mfb:7 error[2-203-0082 TYPE_RESOURCE_REQUIRES_RES]` with the snippet;
- `MATCH h` without covering a non-exported variant → bare `error: src/main.mfb:5: TYPE_MATCH_NOT_EXHAUSTIVE: …`.

The bare rendering also hides every *other* error in the file: in the first reproduction the
`t.nope` cascade on line 7 pre-empts both hidden-field errors (source path first), and once it
is fixed the two hidden-field errors appear one at a time.

**The single correct behavior a fix produces:** the source path knows an imported record's
field set and field visibility (and an imported function's resource return type), so each of
these is a located, snippet-rendered diagnostic reported together with the file's other
errors — identical to the in-project twin.

References:

- `mfb spec language types` §4.2 — `TYPE_UNKNOWN_FIELD` "record Pt has no member z", reported at the access; a PUBLIC/PRIVATE field "is hidden from importers … an importer cannot read it, set it in a constructor, or update it with WITH".
- `mfb spec diagnostics` — rendering of located diagnostics (rule id, snippet).
- bug-1062 (completed) — gave the merged gate its `file:line:` prefix; it explicitly left "which imported signatures the source path sees" out of scope. This bug is that scope.
- bugs 848/849/1201 (completed) — the hidden-field rules this concerns.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

Package `shapes` (`mfb init-pkg`, built to `shapes.mfp`, added with `mfb pkg add file:///…`):

```
EXPORT ENUM Color
  Red, Green, Blue
END ENUM
EXPORT TYPE Point
END TYPE
EXPORT UNION Shape
  Point
END UNION
EXPORT TYPE Tagged
  name AS String
  color AS Color
  shape AS Shape
  PRIVATE secret AS Integer
END TYPE
EXPORT FUNC mkTagged(name AS String, c AS Color, s AS Shape) AS Tagged
  RETURN Tagged[name := name, color := c, shape := s, secret := 7]
END FUNC
```

Consumer A:

```
IMPORT io
IMPORT shapes
FUNC main() AS Integer
  LET t = shapes::mkTagged("t", shapes::Color.Red, shapes::Point[])
  io::print(toString(t.secret))
  LET u = WITH t { secret := 9 }
  io::print("ok")
  RETURN 0
END FUNC
```

- Observed (entire stderr after `uses shapes - [Unsigned]`):
  `error: src/main.mfb:5: TYPE_MEMBER_NOT_VISIBLE: Field `shapes.Tagged::secret` is not visible from this file.`
  Line 6's `WITH` is not reported. Deleting line 5 yields, alone:
  `error: src/main.mfb:5: TYPE_MEMBER_NOT_VISIBLE: `WITH` cannot set hidden field `secret` of `shapes.Tagged` from this file.`
- Expected: two snippet-rendered diagnostics, `./src/main.mfb:5 error[2-203-0036 TYPE_MEMBER_NOT_VISIBLE] …` and `./src/main.mfb:6 …`, as the in-project twin below renders.

Consumer B (`t.nope`):

```
  LET t = shapes::mkTagged("t", shapes::Color.Red, shapes::Point[])
  io::print(toString(t.nope))
```

- Observed: only `./src/main.mfb:5 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH] … Call to `toString` has argument type(s) (Unknown) …`.
- Expected: additionally `TYPE_UNKNOWN_FIELD: record `shapes.Tagged` has no member `nope`.` at line 5 (the in-project twin prints both rules).

Consumer C (imported ISOLATED worker; package `consts` exports `ISOLATED FUNC work(t AS
ThreadWorker OF String TO Integer, n AS Integer) AS Integer`):

```
  LET h = thread::start(k::work, 5)
```

- Observed: `error: src/main.mfb:28: TYPE_RESOURCE_REQUIRES_RES: binding `h` holds resource `Thread OF String TO Integer`; bind it with `RES`, not `LET`/`MUT`.`
- In-project twin (`work` declared in the same project): `./src/main.mfb:7 error[2-203-0082 TYPE_RESOURCE_REQUIRES_RES]: resource must be bound with RES` with snippet.

The same results were measured with the dependency declared as a source directory
(`"source": "file:../shapes"`) — the gate, not the `.mfp` decode, is the cause.

In-project twin for A/B (`mfb init vis`, two files):

```
' lib.mfb
TYPE Tagged
  name AS String
  PRIVATE secret AS Integer
END TYPE
FUNC mk() AS Tagged
  RETURN Tagged[name := "n", secret := 1]
END FUNC
' main.mfb
  LET t = mk()
  io::print(toString(t.secret))
```

- Observed: `./src/main.mfb:4 error[2-203-0036 TYPE_MEMBER_NOT_VISIBLE]: type member is not visible from this scope` + snippet + `Field `Tagged::secret` is not visible from this file.`

## Root Cause

- Hidden fields: `ir::verify`'s `field_visibility` table is seeded only from the project's
  own type table (`src/ir/verify/env.rs`, the `field_visibility.insert(ParameterType::declared(&ty.name), hidden)` loop over `project.types`); the `imported_types` seeding in `src/ir/verify/mod.rs:collect_diagnostics_with` fills `field_types`/`record_decls`/`enums`/`unions` but never `field_visibility`, so `members.rs:hidden_from_here` answers "visible" for every imported record on the source path. The merged gate sees the full merged type table and catches it, rendering through `Diagnostic::located_message` (`src/ir/verify/mod.rs`), which is one line and stops at the first error (`check` returns `Err(d.located_message())` of the first error-severity diagnostic).
- `t.nope`: `members.rs`'s member-access rule returns early at `let Some(target_type) = self.infer_type(target, locals) else { return }` — hypothesis: on the source path a `LET t = pkg::mkTagged(...)` binding's type is not inferable because the imported signature is not in verify's env (`source_external_signatures` hands lowering only a subset, per bug-1062's note), so the access is "left unchecked". Confirm by annotating `LET t AS shapes::Tagged = …` and re-running.
- `LET h = thread::start(pkg::work, …)`: same signature gap — the source path cannot type the call's return as a `Thread`, so `TYPE_RESOURCE_REQUIRES_RES` fires only in the merged gate.

## Goal

- Each misuse above is reported by the source path, located, snippet-rendered, alongside every other error in the file; the merged gate becomes a backstop that does not fire for these.

### Non-goals (must NOT change)

- The merged gate's one-line rendering for genuinely source-less diagnostics (decoded `.mfp` internals) stays.
- Field visibility semantics (bugs 848/849/1201) are unchanged.

## Blast Radius

- `src/ir/verify/env.rs` `field_visibility` seeding — fixed by this bug (seed from `ImportedTypeDef` fields' visibility; the `.mfp` type table must carry it — check `ImportedTypeField`).
- `src/cli/build/front_end.rs:source_external_signatures` — the imported-signature subset; widening it is the bug-1062 "not in scope" item and the correctness risk here (thread-return-union test named in its comment).
- `src/ir/verify/matching.rs` exhaustiveness on imported unions — same gate-only rendering observed (`TYPE_MATCH_NOT_EXHAUSTIVE` bare) when the scrutinee comes from an imported call.

## Fix Design

Seed `field_visibility` from imported types (requires the `.mfp` type table to carry field
visibility — `pkg info` shows `visibility:` for globals, check `TYPE_TABLE` for fields), and
make imported function return types available to verify's `infer_type` on the source path.
Rejected: rendering the merged gate's diagnostics with snippets — that still stops at the
first error and still runs after the source path has already failed the build.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Fixture with the four lines above, golden build.log expecting four located diagnostics.

Commit: —

### Phase 2 — the fix

- [ ] Seed visibility for imported records; expose imported signatures to source-path inference.

Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/test-accept.sh`; `tests/syntax/resources/imported-func-value-state-located-invalid` (bug-1062) must keep its located output.

Commit: —

## Validation Plan

- Regression test: the fixture.
- Runtime proof: Consumer A prints two snippet diagnostics in one run.
- Doc sync: none expected.

## Open Decisions

- Whether `.mfp` `TYPE_TABLE` already encodes per-field visibility (if not, format bump).

## Summary

Risk sits in widening what the source path knows about imported packages; the rules themselves exist and are correct.

## Fix (bug-staging-63)

Both halves of the Cause note were confirmed by measurement and fixed where the rule lives, with no imported-record special case in any rule.

1. The `.mfp` type table DOES carry per-field visibility (`BinaryReprTypeField.visibility`, `spec package type-table`), so no
   format change: the field was decoded and thrown away (`#[allow(dead_code)]`, "not read since plan-107-D"). It now rides
   `ir::ImportedTypeField.visibility` (`manifest::package::imported_type_field`). `ir::verify::collect_diagnostics_with` seeds an
   imported record through the new `TypeEnv::seed_imported_record` (`src/ir/verify/env.rs`), the same tables `TypeEnv::build` fills for a
   local one: `records` (the complete field set `record_fields` needs; a record absent from it is "unresolved" and every access
   is left unchecked, which is why `t.nope` printed no `TYPE_UNKNOWN_FIELD` even for an annotated binding), `record_field_lists`,
   `field_visibility` and `type_homes` (declaring package). Union variants go through the same helper.
2. `front_end` handed lowering only the imported signatures returning an imported RESOURCE, "because verify lacked the definitions".
   It holds them now (bug-554/1013 seeds, and item 1), so the restriction is its own stated rule applied as written: a signature
   goes to the source path when its return type names only types verify is handed the definition of (imported records, unions,
   enums, resources, or no user type at all). That types `LET t = shapes::mkTagged(...)` and `thread::start(consts::work, 5)`.
   `rt-behavior/threads/thread-return-union`, the test the comment named, passes (`test-accept.sh ... thread-return-union`).

Measured (this tree's `target/debug/mfb build -q`, doc repro): the four hidden-field/`nope`/constructor lines and the thread
`LET` are each `error[2-203-...]` with a snippet, all together in one run (before: one bare `error: src/main.mfb:5: ...` line, first
error only, `/tmp/main-dbg-target/release/mfb`). `t.nope` also keeps the `TYPE_CALL_ARGUMENT_MISMATCH (Unknown)` cascade on its
`toString`, as the in-project twin does per this doc. The merged gate is unchanged and still the backstop for source-less diagnostics.
Regression sweep: `bash scripts/test-accept.sh target/debug/mfb <dir> <the 110 fixture names whose project.json declares packages>`
passed except the one below; `mfb audit` (the same front end) of examples/yaml-json, examples/browser/{app,fetch,display},
examples/audio and packages/{jwt,zip,yaml}/oracle/probe exits 0 with this tree as with the reference.

Existing goldens expected to move: ONE. `tests/syntax/resources/imported-func-value-state-located-invalid/golden/build.log`
(bug-1062; both commands). Its program (`LET j = stpkg::bump` then `j(f)`, a bare file passed to an imported `STATE Cur` parameter)
was chosen because "only the merged-project gate can judge it (the source path does not hold that imported signature)": that
premise is exactly what this bug removes. The source path now judges it: `mfb build -ast -ir` exits 1 with the located
`error[2-203-0129 TYPE_STATE_MISMATCH]` and snippet instead of exit 0 with the AST/IR written, and `mfb build` prints the located
snippet form instead of the bare `error: src/main.mfb:10: TYPE_STATE_MISMATCH: ...` line. The behavior that fixture protects
(the merged gate's `file:line:` rendering, bug-1062, spec "located_message") still needs a program only the merged gate can
judge; picking one is the coordinator's call, so the fixture was left untouched and this is reported. The same golden is what the one failing unit test in `scripts/test-fast.sh` reports
(`codegen::engine::tests::builtins_codegen::build_replay::replay_shard_22`: "imported-func-value-state-located-invalid: got
[\"TYPE_STATE_MISMATCH\"] exit 1, golden [] exit Some(0)"); every other test of that run passed (6914 passed, 1 failed). Not run: the full
`test-accept`/`artifact-gate` tiers (rules).
Spec: `architecture flows` (step 9), `package type-table`.
