> **Cause (coordinator, phase 55).** `resolver/resolution/mod.rs`'s import loop checks `top_level_visible_in_file`/`function_visible_in_file` by plain name, but `ast/scope_privates.rs` already renamed a PRIVATE declaration to `#<hash>$name`, so a same-file PRIVATE of the import's name is missed (a PUBLIC one is caught). Fix: the check sees the file's PRIVATE spelling of the binding (or the plain-name set `scope_privates` already has); a PRIVATE in another file does not conflict.

# bug-1849: the import-binding conflict check misses a same-file PRIVATE declaration of the import's name (a PUBLIC one in another file is refused)

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (invalid program accepted; inconsistent with the PUBLIC case)

Status: Fixed (bug-staging-74, agent B)
Regression Test: tests/syntax/project/private-top-level-shadows-import-invalid (five imports each beside a same-file PRIVATE LET / FUNC / TYPE / ENUM / MUT of its binding: five
`SYMBOL_DUPLICATE_IMPORT`, one per import line, none for a sixth import with no PRIVATE of its name) and tests/rt-behavior/scope/private-in-other-file-does-not-shadow-import-rt
(a PRIVATE `io` and `up` in another file: builds and prints `15 X`)

Found by: bug hunt 2026-11-11 (e7)

The spec forbids an import binding that collides with "a top-level declaration visible
in the file". The resolver enforces it for PUBLIC declarations — a `LET io AS Integer`
in **another** file makes `IMPORT io` in main.mfb fail `SYMBOL_DUPLICATE_IMPORT` — but
not for a PRIVATE declaration in the **same** file, which is the most visible
declaration there is. `IMPORT io` beside `PRIVATE LET io AS Integer = 7` builds, and
so do `IMPORT strings AS up` beside `PRIVATE LET up` and `IMPORT io` beside
`PRIVATE FUNC io()`. The program then runs with both meanings live: `io::print` is the
package and `io` / `io()` is the binding.

**Correct behavior:** `SYMBOL_DUPLICATE_IMPORT` ("Import alias `io` conflicts with a
visible top-level declaration.") at the IMPORT line, exactly as for the PUBLIC case.

References:

- `./mfb spec language modules-and-packages` Rules — "An import alias must not conflict
  with another imported package name or alias, a top-level declaration visible in the
  file, or a built-in package name."
- `./mfb spec language bindings-and-scope` — "Visible means PUBLIC/EXPORT anywhere in
  the project, or PRIVATE in the same file."

## Failing Reproduction

mfb at HEAD 57f6705b0e (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

Accepted, `/tmp/bughunt/multifile/p18/src/main.mfb`:

```
IMPORT strings AS up
IMPORT io
PRIVATE LET up AS Integer = 7
PRIVATE FUNC io() AS Integer
  RETURN 8
END FUNC
FUNC main() AS Nothing
  io::print(toString(up) & " " & up::upper("x") & " " & toString(io()))
END FUNC
```

- Observed: `Wrote executable`, exit 0; the program prints `7 X 8`.
- Expected: two `SYMBOL_DUPLICATE_IMPORT` errors (lines 1 and 2).

Contrast (refused today), `/tmp/bughunt/multifile/p16/`: `src/a.mfb` holds
`LET io AS Integer = 1`; `src/main.mfb` holds `IMPORT io`:

```
./src/main.mfb:1 error[2-201-0008 SYMBOL_DUPLICATE_IMPORT]: import is declared more than once
               Import alias `io` conflicts with a visible top-level declaration.
```

So the check exists, and the PRIVATE same-file case — strictly more visible — slips
through.

## Root Cause

`src/resolver/resolution/mod.rs` (the per-file import loop, just before
`resolve_imported_package`) tests
`self.top_level_visible_in_file(file, binding) || self.function_visible_in_file(file, binding)`.
Both helpers (`src/resolver/mod.rs:top_level_visible_in_file`,
`function_visible_in_file`) look `binding` up in `self.top_levels` / `self.functions`,
which are keyed by the **post-rename** symbol names. `src/ast/scope_privates.rs` has
already renamed the PRIVATE `io` to `#<hash>$io` before resolution, so the plain key
`io` is absent and the check answers "no conflict". The PUBLIC declaration keeps its
plain name, which is why the cross-file case is caught.

## Goal

- An IMPORT whose binding equals a PRIVATE top-level LET/MUT/FUNC/TYPE/ENUM/UNION/
  RESOURCE declared in the same file is `SYMBOL_DUPLICATE_IMPORT` at the IMPORT line.
- A PRIVATE declaration of that name in a **different** file does not affect the import
  (it is not visible here).

### Non-goals (must NOT change)

- Accepting the PUBLIC-in-another-file case (it is a conflict per spec and stays one).
- Changing which name wins at use sites; after the fix the program is rejected.

## Blast Radius

- `src/resolver/resolution/mod.rs` import loop — fixed by this bug (also probe the
  file's own mangled name: `mangle_private(file_hash, binding)`, or keep a per-file set
  of declared PRIVATE plain names on `HirFile`).
- `top_level_visible_in_file` / `function_visible_in_file` other callers — unaffected
  unless they are also handed a plain user spelling; audit with
  `grep -n '_visible_in_file' src/resolver`.
- `SYMBOL_SHADOWS_TOP_LEVEL_BINDING` for locals — already handles the PRIVATE same-file
  case (verified: a local named like a same-file PRIVATE LET is refused); unaffected.

## Fix Design

In the import loop compute the file's PRIVATE spelling of `binding`
(`crate::internal_name::mangle_private(&file_scope_hash(&file.path), binding)`) and test
it alongside the plain name. Alternatively carry the plain-name set of a file's PRIVATE
declarations out of `scope_privates` on the AST/HIR file and consult it. The first needs
no new state; the second is clearer. Either way the message stays as today.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the p18 fixture under `tests/syntax/imports/`; confirm it builds today.
- [ ] Audit the `_visible_in_file` callers.

Acceptance: the fixture fails for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Make the conflict check see the file's PRIVATE declarations.

Acceptance: p18 reports two `SYMBOL_DUPLICATE_IMPORT`; p16 unchanged; p17-style
programs in the fixtures are rejected.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Run the syntax tier; no existing fixture should declare a PRIVATE name equal to
      one of its imports (grep `tests/` to confirm before running).

Acceptance: landing tier green.
Commit: —

## Validation Plan

- Regression test(s): the fixture above.
- Runtime proof: `mfb build -q /tmp/bughunt/multifile/p18` exits 1 with the two errors.
- Doc sync: none expected.
- Landing gate: `scripts/test-accept.sh` syntax tier.
- Full tier: scheduled background run.

## Open Decisions

- None.

## Summary

The conflict check runs on post-rename symbol tables but is handed a pre-rename user
spelling, so it can only ever see PUBLIC collisions. Small, local fix in the resolver.

## Fix (bug-staging-74, agent B)

Reproduced on main: the invalid fixture builds (`Wrote executable`). `Resolver::user_spelling_visible_in_file` (`resolver/mod.rs`) is the one lookup for a USER spelling (an import
binding as written): it probes the name itself (PUBLIC/EXPORT, kept under their own names) and the file's own PRIVATE spelling `mangle_private(file_scope_hash(file.path), name)`,
the key `scope_privates` gave a PRIVATE declaration. The existing `top_level_visible_in_file` / `function_visible_in_file` stay for names already in the post-rename spelling (their
other callers in `resolution/body.rs` resolve references `scope_privates` already swept: audited with `grep -rn '_visible_in_file' src`). A PRIVATE of another file has another hash
and is never found. `file_private_name` also replaces the inline derivation `resolve_function` used for bug-912.

Second site found while writing the other-file case (a false positive the new lookup would otherwise have introduced): the import loop also runs after monomorphization, over
`HirFile::imports`, which that pass widens with every other file's imports for each file that hosts a generated body. A foreign binding is no declaration of the hosting file,
so the visible-declaration check is made for the file's OWN imports only (`position < file.own_imports.len()`: `own_imports` is the 1:1 snapshot of the declared list and the widening
only appends). The own-binding checks (duplicate binding, built-in alias) are unchanged.

Goldens expected to move: none found. The only existing fixtures naming `SYMBOL_DUPLICATE_IMPORT` are `tests/syntax/project/import-alias-conflicts` and `tests/syntax/project/self-is-an-ordinary-identifier`
(`grep -rl SYMBOL_DUPLICATE_IMPORT tests`); both are run by the targeted accept below.
