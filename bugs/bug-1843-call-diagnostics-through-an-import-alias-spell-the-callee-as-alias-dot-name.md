# bug-1843: through `IMPORT zoo AS z`, call diagnostics name the callee as `z.double` — the alias joined with the internal dot — while the sibling constructor/type/symbol diagnostics for the same file say `zoo.Point` / "Package `zoo`", so one file's errors spell the same package three ways and none of them is the source spelling `z::double`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostic text; inconsistent naming, internal spelling leaks)

Status: Open
Regression Test: (proposed) tests/syntax/packages/alias-import-call-diagnostics-invalid — a `file:` package exporting `double(Integer)` and an overloaded `describe`; consumer `IMPORT zoo AS z` with `z::double(1, 2)`, `z::double("s")` and an ambiguous `z::describe(…)`; golden `build.log` names the callee with one agreed spelling (the source form `z::double`, per the bug-1675 direction) and the plain-import twin names it `zoo::double`

Found by: bug hunt 2026-11-11 (R)

For a misuse of an imported function, the arity, argument-type and ambiguous-overload
diagnostics print the callee as the IR target string. Under a plain import that is
`zoo.double` (the package with the internal dot — the spelling bug-1675 already objects to
for types). Under an import alias it is `z.double`: the author's binding, but still with the
dot, so it is neither the source spelling (`z::double`) nor the canonical one. In the same
build the constructor, binding-mismatch and unknown-symbol diagnostics for the same package
say `zoo.Point` and "Package `zoo`" — they resolve the alias; the call diagnostics do not.
A reader of an aliased file therefore sees `z.double`, `zoo.Point` and `zoo` for one
package, and neither `z.double` nor `zoo.Point` is anything they can type.

**The single correct behavior a fix produces:** every diagnostic that names an imported
symbol uses one spelling rule — the source form as written in the file (`z::double`,
`z::Point`) — so the alias and plain-import twins differ only in the binding, and the
internal dot never appears.

References:

- bug-1675 (open) — type-mismatch diagnostics spell a package type with the internal dot; this is the callee-side counterpart and should land under the same rendering rule.
- `src/ir/verify/matching.rs` bug-632 comment — "anything a user reads spells a type the way source writes it" (the stated contract for diagnostic text).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64,
`MFB_HOME=/tmp/bughunt/alias/home`). Package `zoo` (`.mfp`, `mfb pkg add file:///…`)
exports `FUNC double(n AS Integer) AS Integer`, `FUNC describe(p AS Point)`,
`FUNC describe(c AS Circle)`, `FUNC describe(n AS Integer)`, `TYPE Point (x, y AS Integer)`.

Each row is one `main` body line in a file whose imports are `IMPORT io` / `IMPORT zoo AS z`
(aliased) or `IMPORT io` / `IMPORT zoo` (plain, `z::` → `zoo::`); the detail line is quoted
verbatim.

| line | aliased | plain |
| --- | --- | --- |
| `z::double(1, 2)` | `Call to `z.double` has 2 argument(s), expected 1 to 1.` | `Call to `zoo.double` has 2 argument(s), expected 1 to 1.` |
| `z::double("s")` | `Argument 1 for `z.double` has type String, expected Integer.` | `Argument 1 for `zoo.double` has type String, expected Integer.` |
| `z::describe(found)` (`found` untyped) | `Call to `z.describe` matches 3 overloads; annotate the argument types …` | `Call to `zoo.describe` matches 3 overloads; …` |
| `z::Point[1]` | `Constructor `zoo.Point` has 1 argument(s), expected 2.` | same |
| `LET p AS z::Point = z::Circle[1.0]` | `Binding `p` has initializer type zoo.Circle, expected zoo.Point.` | same |
| `z::nope(1)` | `Package `zoo` does not export `nope`.` | same |

- Observed: the three call diagnostics spell the callee `z.double` / `z.describe`; the
  other three spell the package `zoo` for the same alias.
- Expected: one spelling rule across the table — the source form (`z::double`,
  `z::Point`, `z::Circle`) in the aliased column and `zoo::…` in the plain column.

## Root Cause

The call rules format the IR call target string directly: `src/ir/verify/calls.rs` (the
`"Call to `{target}` has {argc} argument(s)…"` arm at ~line 110 and the
`"Argument {} for `{target}` has type…"` arms at ~201/241), `src/ir/verify/compat.rs`
(~218/303), and `src/ir/shape/calls.rs` (`"Argument {} for `{callee}`…"` at ~119/393). The
target is the callee as lowered from source — the written binding joined with `.`
(`z.double`), see `src/ir/lower/typing.rs:canonical_import_name`, which is applied for
RESOLUTION but the un-canonicalized spelling is what the diagnostic receives — while the
constructor and binding-mismatch rules print a `ParameterType`, whose name was canonicalized
by the parser (`src/ast/expr/type_names.rs:normalize_qualified_type_name`) to
`zoo.Point`, and the resolver prints the import's package name. Three producers, three
spellings. None passes through `crate::internal_name::display_name` or a `::`-rendering
helper.

## Goal

- Every diagnostic naming an imported function or type renders it in source form with `::`,
  using the binding the file wrote (`z::double`, `z::Point`); the plain-import twin renders
  `zoo::double`, `zoo::Point`.
- No diagnostic text contains `<binding>.<name>` or `<package>.<name>` for a user package.

### Non-goals (must NOT change)

- The IR target strings themselves (`zoo.double`) — they are the linkage identity, and the
  package IR/`.mfp` formats key on them; only the rendering changes.
- The rule codes, lines and the rest of each message.
- Builtin spellings (`collections.find`, `toString`) are a separate question (bug-1675
  decides); this bug is about user packages and their aliases.

## Blast Radius

- `src/ir/verify/calls.rs`, `src/ir/verify/compat.rs`, `src/ir/shape/calls.rs` call-rule
  format strings — fixed by this bug (route the target through one display helper that maps
  the lowered target back to the file's binding and `::`).
- `src/ir/verify/compat.rs` constructor / binding-mismatch arms and
  `src/resolver/resolution/*` symbol messages — already consistent with each other
  (`zoo.Point` / `zoo`); should move to the same helper so the alias is shown, otherwise
  the alias and plain files still disagree with each other.
- bug-1675 — shares the rendering helper; land together or make this one depend on it.
- Goldens under `tests/syntax/**/golden/build.log` that contain `` `<pkg>.<fn>` `` in a
  call diagnostic — re-baselined only after the full gate (`scripts/artifact-gate.sh <mfb>
  all`), per AGENTS.md.
