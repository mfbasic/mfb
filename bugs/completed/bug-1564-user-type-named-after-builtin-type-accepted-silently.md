# bug-1564: a user `TYPE`/`UNION`/`ENUM` named after a built-in type (`Integer`, `String`, `Boolean`, `Float`, `List`, `Map`, `Error`) is accepted silently and then unusable; the one reserved name that is refused (`Pair`) is reported at `<builtin prelude>:1`

> **Cause (coordinator, phase 36).** Rule: a top-level `TYPE`/`UNION`/`ENUM` whose name is already a built-in type name is `SYMBOL_DUPLICATE_TOP_LEVEL`, located at the user's declaration.
> Place: `src/resolver/mod.rs`, the declaration pass (`insert_top_level` checks only `self.top_levels`); the built-in names live in `BUILTIN_TYPES` and are seeded into `self.types` only, so no collision is seen. `Pair`/`Partition` are located in the prelude file because it is merged after the user's files (`src/ast/manifest.rs:builtin_prelude_file`).
> Fix: one collision check against the reserved set (every bare `BUILTIN_TYPES` entry plus the compiler-owned templates the doc lists) at the user's declaration; the `Pair` location is fixed by the same check. First grep `tests/` and `src/codegen/builtins/**/*.mfb` for a declaration of such a name (the doc's Phase 1).
> Deletes: nothing.

Last updated: 2026-11-16
Effort: small (<1h)
Severity: MED
Class: Footgun (invalid program accepted; misleading downstream diagnostics; wrong diagnostic location)

Found by: bug hunt 2026-11-11 (D)

Status: Fixed (phase 36, agent B)
Regression Test: tests/syntax/scope/builtin-type-name-redeclared-invalid (one `TYPE Integer`, one `ENUM Float`, one `UNION Map`, one `TYPE Error`, one `TYPE Pair`; each expects `SYMBOL_DUPLICATE_TOP_LEVEL` at the user's line)

`TYPE Integer … END TYPE`, `TYPE String`, `TYPE Boolean`, `TYPE List`, `UNION Map`, `ENUM Float`
and `TYPE Error` all compile without a diagnostic at the declaration. The declaration is
not usable, and what the user sees next is wrong in a different way each time:

- `TYPE String { a AS Integer }` then `LET t = String[1]` / `t.a` →
  `TYPE_FIELD_ACCESS_REQUIRES_RECORD: field access requires a record value, got `String``.
- `TYPE Integer { a AS Integer }` → `TYPE_RECURSIVE_RECORD_REQUIRES_INDIRECTION: Record `Integer`
  refers to itself without passing through a List, Map, or UNION` — the field's `Integer` is
  now taken as the user record.
- `TYPE Error { a AS Integer }` then `Error[1]` → `TYPE_READ_ONLY_RECORD_CONSTRUCTOR` ("`Error`
  is a read-only built-in record"), then `TYPE_UNKNOWN_FIELD: record `Error` has no member `a``.
- `ENUM Float { A, B }` builds and runs: `LET x AS Float = 1.5` is still the primitive while
  `Float.B` is the enum — two types under one name in one file.

By contrast `TYPE Pair` (reserved per `mfb spec language types` §4.7) is refused with
`SYMBOL_DUPLICATE_TOP_LEVEL`, but the located line is `./<builtin prelude>:1` — a file the user
never wrote — with the user's declaration only in the message ("was already declared in
src/main.mfb:2").

**The single correct behavior a fix produces:** a top-level `TYPE`, `UNION` or `ENUM` whose name
is a built-in type name (every entry of the resolver's `BUILTIN_TYPES`, plus the compiler-owned
templates `List`, `Set`, `Map`, `MapEntry`, `Pair`, `Partition`, `Thread`, `ThreadWorker`) is
`SYMBOL_DUPLICATE_TOP_LEVEL` (or a dedicated reserved-name rule) located at the user's
declaration line, and the prelude collision is reported at the user's line too.

References:

- `mfb spec language types` §4.7 — "The names `Pair` and `Partition` are reserved: a user `TYPE`
  may not redeclare them." §4.1 names the primitives; §4.4 says `Error`/`ErrorLoc` are
  "compiler/runtime-generated read-only record shapes".
- `mfb spec language modules-and-packages` — "The same signature twice in one file is
  `SYMBOL_DUPLICATE_TOP_LEVEL` whatever the two visibilities are."
- bugs/completed/bug-945 — the owner ruling that *non*-reserved result spellings are ordinary
  names; this bug is the complementary gap for the names that *are* built-in types.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
TYPE Integer
  a AS String
END TYPE
ENUM Float
  A, B
END ENUM
FUNC main AS Integer
  LET x AS Float = 1.5
  LET n AS Integer = 3
  LET r = Integer["s"]
  io::print(toString(x) & toString(n) & toString(Float.B) & r.a)
  RETURN 0
END FUNC
```

- Observed: no diagnostic at lines 2–7; the only report is
  `./src/main.mfb:13 error[2-203-0034 TYPE_FIELD_ACCESS_REQUIRES_RECORD]: field access requires a record value, got `Integer``.
  With line 11–13 removed the program builds and prints `1.50B` — `Float` is both the
  primitive and the enum.
- Expected: `SYMBOL_DUPLICATE_TOP_LEVEL` at line 2 (`Integer`) and line 5 (`Float`); nothing
  downstream.

`TYPE Pair { a AS Integer }`:

- Observed: `./<builtin prelude>:1 error[2-201-0010 SYMBOL_DUPLICATE_TOP_LEVEL]: … Top-level symbol
  `Pair` was already declared in src/main.mfb:2.`
- Expected: located at `src/main.mfb:2`, naming the built-in prelude as the prior declaration.

Contrast: `TYPE Pt` twice in one file is `SYMBOL_DUPLICATE_TOP_LEVEL` at the second
declaration; a user `TYPE Ok` / `TYPE Result` is legal (bug-945) and works.

## Root Cause

`src/resolver/mod.rs` — the `HirItem::Type` arm of the declaration pass calls
`insert_top_level(file, &type_decl.name, …)`, which checks only `self.top_levels` (user
declarations seen so far), then inserts the name into `self.types`. The built-in names are
seeded into `self.types` from `BUILTIN_TYPES` (`src/resolver/mod.rs:BUILTIN_TYPES`, "It seeds
the resolver's known-type set") but never into `top_levels`, so no collision is detected;
`self.types` is a set, so the second insert is a no-op and every later lookup resolves the
name to whichever meaning the consuming pass tries first (primitive in type positions,
record in constructor positions).

`Pair`/`Partition` are real declarations in the builtin prelude file
(`src/ast/manifest.rs:builtin_prelude_file`), which is merged *after* the user's files, so
the prelude's declaration is the "second" one and the diagnostic is located there with the
user's file in the message — roles reversed.

## Goal

- Every built-in type name and compiler-owned template name is refused as a user top-level
  type name, at the user's line.
- The prelude collision is located at the user's line.

### Non-goals (must NOT change)

- `Ok`, `Result`, `Err` (bug-1562) stay ordinary names.
- A user *function* or *binding* named like a built-in type (if currently legal) is out of
  scope; only `TYPE`/`UNION`/`ENUM` declarations.
- Package-qualified built-in types (`fs.File`, `color.Color`) — a user `TYPE File` must stay
  legal, since the built-in is only reachable qualified.

## Blast Radius

- `src/resolver/mod.rs` declaration pass (`HirItem::Type`) — fixed by this bug.
- `insert_top_level` callers for `UNION`/`ENUM` (same arm — `TypeDeclKind`) — fixed together.
- `RESOURCE` declarations (`HirItem::Resource`) — audit in Phase 1 for the same gap
  (`RESOURCE Integer CLOSE BY …`).
- Prelude merge order — the location fix; audit whether a user file can precede the prelude
  in any build path (packages).

## Fix Design

In `insert_top_level` (or at the `HirItem::Type` arm), before the `top_levels` lookup, refuse a
name that is a *bare* `BUILTIN_TYPES` entry (no `.`) or a compiler-owned template name, with
`SYMBOL_DUPLICATE_TOP_LEVEL` worded "`Integer` is a built-in type". For the prelude: process
the prelude's declarations first (or treat `file.internal` declarations as the "previous"
side when reporting) so the user's line is the located one.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the fixture with one declaration per kind and the expected rule at each line.
- [ ] Audit `RESOURCE` and `LINK`-declared type names for the same gap.

Acceptance: fixture fails (no diagnostics, or wrong location for `Pair`).
Commit: —

### Phase 2 — the fix

- [ ] Reserved-name check in the resolver; prelude-first ordering or location swap.
- [ ] Spec: `mfb spec language types` §4.7 sentence extended to "built-in type names".

Acceptance: fixture passes; `tests/syntax/scope/*` otherwise unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

Acceptance: only the new fixture's goldens are added.
Commit: —

## Validation Plan

- Regression test(s): the fixture above.
- Runtime proof: the repro no longer builds; `tests/rt-behavior/generics/*` still build.
- Doc sync: §4.7 reserved-names sentence.
- Landing gate: scope syntax harness, spec citation sweep, artifact gate.
- Full tier: scheduled background run.

## Open Decisions

- Whether `AttributedString`, `ErrorLoc` and other non-primitive bare built-ins join the
  reserved set (recommended: every bare `BUILTIN_TYPES` entry, since each resolves
  unqualified from any file). Owner.

## Summary

Small resolver check; the only risk is a fixture or builtin companion source that already
declares such a name (Phase 1 grep over `tests/` and `src/codegen/builtins/**/*.mfb`).

## Fix (phase 36, agent B)

Phase 1 grep (`grep -rnE "^\s*(PUBLIC\s+|PRIVATE\s+)?(TYPE|UNION|ENUM|RESOURCE)\s+(<every bare BUILTIN_TYPES
entry, List, Set, Map, MapEntry, Thread, ThreadWorker, Pair, Partition>)\b"` over `tests src packages
examples repository benchmark`, `.mfb` sources): no declaration of such a name. The Rust test sources that
build one are `tests/runtime/rt_shadowing_type_name_diagnostics.rs` (below) and two unit tests whose
programs never reach the resolver's declaration pass (`builtins/tests/marshal_record_refusals.rs`, a
registry render test). RESOURCE audit: `RESOURCE Integer CLOSE BY …` had the same gap (accepted at the
declaration; measured with `/tmp/main-dbg-target/release/mfb`: only `RESOURCE_CLOSE_SIGNATURE` at the LINK
line), so the check covers it too (the Goal: "refused as a user top-level type name").

- `src/resolver/mod.rs:insert_top_level_type` (the `HirItem::Type` and `HirItem::Resource` arms): a
  declaration whose name is a bare `BUILTIN_TYPES` entry, a `types::BUILTIN_TYPE_CONSTRUCTORS` head
  (the list `split_user_generic` already used, now one constant), or a type the prelude declares
  (read off the prelude file, not listed) is `SYMBOL_DUPLICATE_TOP_LEVEL` at the user's line:
  "Top-level type `Integer` is already a built-in type." The prelude's own declarations are exempt,
  so `TYPE Pair` is now located at the user's line (the prelude merge order is unchanged).
  A qualified entry (`net.Address`) is skipped: it is the built-in companion's own declaration
  (first measured run without that: `IMPORT net` alone failed at `builtins/net.mfb:33`; every
  builtin package then imported cleanly).
- Regression: `tests/syntax/scope/builtin-type-name-redeclared-invalid` (TYPE Integer, ENUM Float,
  UNION Map, TYPE Error, TYPE Pair, RESOURCE Byte each refused at its line; TYPE File builds). RED
  with `/tmp/main-dbg-target/release/mfb`: the only report was `./<builtin prelude>:1`. The RESOURCE
  case still shows the downstream `RESOURCE_CLOSE_SIGNATURE` at its LINK function (the close-op check
  reads the resource table, not the resolver's), pinned as observed.
- Spec `mfb spec language types` §4.7, man `mfb man types` (Defining types).

### The existing test this changes (AGENTS "Never edit a test/golden to pass")

`tests/runtime/rt_shadowing_type_name_diagnostics.rs`, five assertions:
1. Written by c713b60c6c (plan-111-C Phase 1, 2026-08-29), when plan-111 re-keyed the name-keyed type
   tables by `ParameterType`, to prove a type shadowing a built-in spelling was not split.
2. Protects: a record/union/enum shadowing a built-in spelling keeps its cycle, constructor-arity,
   variant and member checks after the re-keying.
3. Dependents: `ParameterType::declared`'s doc (`src/types.rs`) and `ir/package.rs:scope_private_types`'s
   doc name the case; no spec text says `TYPE Integer` is legal (`grep -rn -i shadow src/docs/spec/language`).
4. Proof it is wrong: this doc's coordinator Cause rule (a top-level type named like a built-in type is
   `SYMBOL_DUPLICATE_TOP_LEVEL` at the declaration) and `mfb spec language types` §4.7's existing
   reservation of `Pair`/`Partition`; the same file's fourth case pinned that such a record's field read is
   rejected (`TYPE_FIELD_ACCESS_REQUIRES_RECORD`), i.e. the declaration was never usable.
Only the five assertions on the now-refused programs changed (each now expects
`SYMBOL_DUPLICATE_TOP_LEVEL`; the union case expects exactly that one code); the correct-constructor
case and the two plan-132 D1 cases (`TYPE Address`/`AudioDevice`/`TermSize`) are unchanged and pass.

Goldens expected to move: none besides the new fixture's own (no existing fixture declares such a name,
grep above); the diagnostic is new only for programs that do.
