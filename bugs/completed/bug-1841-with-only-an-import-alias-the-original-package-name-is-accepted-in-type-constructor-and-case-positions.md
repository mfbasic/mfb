# bug-1841: with only `IMPORT zoo AS z` in the file, the original spelling `zoo::Point` is accepted in every type position (param, return, `List OF`, `TYPE` field, `UNION` member), in a constructor (`zoo::Point[1, 2]`, `WITH zoo::Point[…]`), in an enum-member read (`zoo::Suit.Hearts`) and in `CASE zoo::Point(p)` / `CASE zoo::Suit.Hearts` arms — while a call `zoo::double(2)`, a constant `zoo::Base` and a function value `zoo::double` are refused with `SYMBOL_UNKNOWN_IMPORT`

> **Cause (coordinator, phase 39).** `resolve_leaf` (`resolver/resolution/types.rs`) tests `imports.values().any(|p| p == root)` (does ANY binding map to the package) instead of whether the written root is a binding key, so the already-canonical `zoo.Point` passes under `IMPORT zoo AS z`. Calls/values are immune because `resolve_package_qualified_name` does `imports.get(root)` on the keys. Fix: the leaf check asks the same question (is the written root a binding).

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (invalid program accepted; the import-binding rule is enforced for some positions and not others)

Status: Fixed (bug-staging-58, agent B)
Regression Test: tests/syntax/packages/alias-import-original-name-invalid (golden `build.log`: one located `SYMBOL_UNKNOWN_IMPORT` per `zoo::`/`json::` spelling, none for `z::`/`j::`); unit tests `src/ast/tests/written_package_root.rs`

Found by: bug hunt 2026-11-11 (R)

`mfb spec language modules-and-packages`: "IMPORT packageName AS aliasName binds the package
to aliasName in the importing file. The original package name is not also introduced by
that import; use a second import only if both names are needed." The compiler enforces that
for a call, a constant read and a function value — `zoo::double(2)` under `IMPORT zoo AS z`
is `SYMBOL_UNKNOWN_IMPORT: Package `zoo` is used but not imported in this file.` — but
accepts the un-imported spelling everywhere a TYPE is named and in the type-headed
expression forms: annotations in every position, `TYPE` fields, `UNION` members,
constructors, `WITH` targets, enum-member reads, and union/enum `CASE` patterns. The program
builds and runs. The same spellings with NO import of the package at all are correctly
refused, so the alias is what opens the hole: binding `z` to `zoo` silently also admits
`zoo::` for types. The result is a file whose `IMPORT` lines no longer describe what it
uses (the rule the spec states), and a rename of the alias that leaves half the file
compiling. A builtin package behaves the same: `IMPORT json AS j` admits `LET v AS
json::Json = …`.

**The single correct behavior a fix produces:** under `IMPORT zoo AS z` alone, every
`zoo::Name` — type, constructor, enum member, CASE pattern — is refused with the same
located `SYMBOL_UNKNOWN_IMPORT` the call form already gets; `z::Name` keeps working.

References:

- `mfb spec language modules-and-packages` — the IMPORT … AS rule quoted above.
- bug-632 (completed) — introduced the parser-side canonicalization of an imported user type to `<package>.<Name>` that this bug rides on.
- bug-480 Defect B1 (completed) — `resolve_package_qualified_name`, the gate that does fire for calls.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64,
`MFB_HOME=/tmp/bughunt/alias/home`). Package `zoo` (`mfb init-pkg`, built to `zoo.mfp`,
`mfb pkg add file:///…`) exports `TYPE Point (x, y AS Integer)`, `TYPE Circle (radius AS
Float)`, `TYPE Dot` (no fields), `UNION Shape = Circle | Point | Dot`, `ENUM Suit = Clubs,
Diamonds, Hearts, Spades`, `FUNC describe(p AS Point) AS String`, `FUNC double(n AS
Integer) AS Integer`, `LET Base AS Integer = 10`.

Program 1 — type positions:

```
IMPORT io
IMPORT zoo AS z
FUNC f(p AS zoo::Point) AS zoo::Point
  RETURN p
END FUNC
FUNC main() AS Integer
  LET p AS List OF zoo::Point = [z::Point[1, 2]]
  io::print(z::describe(f(z::Point[3, 4])))
  RETURN 0
END FUNC
```

- Observed: builds (`Wrote executable to ./build/aliased.out`), runs, prints `P(3,4)`.
- Expected: `SYMBOL_UNKNOWN_IMPORT: Package `zoo` is used but not imported in this file.` at lines 3 and 7, as the no-import twin (program 5 below) gets.

Program 2 — declarations and patterns:

```
IMPORT io
IMPORT zoo AS z
TYPE H
  p AS zoo::Point
END TYPE
UNION U
  zoo::Point
  H
END UNION
FUNC main() AS Integer
  LET h = H[z::Point[1, 2]]
  LET u AS U = h
  MATCH u
    CASE zoo::Point(p)
      io::print("p")
    CASE H(x)
      io::print("h")
  END MATCH
  RETURN 0
END FUNC
```

- Observed: builds, prints `h`.
- Expected: `SYMBOL_UNKNOWN_IMPORT` at lines 4, 7 and 14.

Program 3 — expression forms, each a separate build (one line in `main`):

| line | observed | expected |
| --- | --- | --- |
| `LET p = zoo::Point[1, 2]` | builds, `P(1,2)` | SYMBOL_UNKNOWN_IMPORT |
| `LET p = WITH zoo::Point[1, 2] { x := 5 }` | builds, `P(5,2)` | SYMBOL_UNKNOWN_IMPORT |
| `io::print(toString(zoo::Suit.Hearts))` | builds, `Hearts` | SYMBOL_UNKNOWN_IMPORT |
| `MATCH s … CASE zoo::Suit.Hearts` (s is `z::Suit.Hearts`) | builds, `h` | SYMBOL_UNKNOWN_IMPORT |
| `MATCH s … CASE zoo::Circle(c)` (s is `z::Circle[1.0]`) | builds, `c` | SYMBOL_UNKNOWN_IMPORT |
| `io::print(toString(zoo::double(2)))` | `./src/main.mfb:4 error[2-201-0014 SYMBOL_UNKNOWN_IMPORT] … Package `zoo` is used but not imported in this file.` | (correct) |
| `io::print(toString(zoo::Base))` | SYMBOL_UNKNOWN_IMPORT | (correct) |
| `z::apply(zoo::double, 3)` | SYMBOL_UNKNOWN_IMPORT | (correct) |
| `MATCH s … CASE zoo::Dot` (bare arm) | SYMBOL_UNKNOWN_IMPORT | (correct) |

Program 4 — builtin twin:

```
IMPORT io
IMPORT json AS j
FUNC main() AS Integer
  LET v AS json::Json = j::JsonNull[]
  io::print(j::stringify(v))
  RETURN 0
END FUNC
```

- Observed: builds, prints `null`. Expected: `SYMBOL_UNKNOWN_IMPORT` at line 4.

Program 5 — contrast, no import of `zoo` at all (`IMPORT io` only, package still declared
in `project.json`): `LET p AS zoo::Point = zoo::Point[1, 2]` → two located
`SYMBOL_UNKNOWN_IMPORT` errors at line 3 (one for the annotation, one for the constructor).
The gate exists; the alias disables it.

Program 6 — contrast, an unknown root (`LET p AS nope::Point = z::Point[1, 2]`):
`SYMBOL_UNKNOWN_IMPORT: Package `nope` is used but not imported in this file.`

## Root Cause

Two cooperating facts:

1. The canonical identity of an imported user type is spelled with the PACKAGE name
   (`zoo.Point`, bug-632), and the parser rewrites a type-position spelling to it:
   `src/ast/expr/type_names.rs:normalize_qualified_type_name` turns `z.Point` into
   `zoo.Point` when `z` is a binding. A spelling whose root is NOT a binding (`zoo.Point`)
   is "left alone" — but left alone it already IS the canonical spelling, so from this point
   on the two are indistinguishable. The same normalizer runs for constructor heads
   (`src/ast/expr/type_names.rs:536`), union `CASE` patterns
   (`src/ast/stmt.rs:parse_match_pattern`, the bug-480 B1 rewrite), and the identifier head
   of `pkg::Enum.Member` (`src/ast/expr/mod.rs:493/699` via
   `normalize_qualified_builtin_type`, which for a builtin rewrites `j.Json` → `json.Json`
   and leaves `json.Json` as written).
2. The resolver's type leaf check, `src/resolver/resolution/types.rs:resolve_leaf`, accepts a
   `<root>.<Name>` type when `imports.values().any(|package| package == root) &&
   self.types.contains(type_)` — i.e. it asks whether ANY binding in the file maps to the
   package named by the root, not whether the root itself is a binding (the map is
   binding → package, and it tests the values). With `IMPORT zoo AS z` the values contain
   `zoo`, so `zoo.Point` passes without ever reaching `resolve_package_qualified_name`.
   Constructor heads and union patterns resolve through the same type path; the enum-member
   head is lowered by `src/ir/lower/typing.rs:qualified_imported_enum`, whose
   `context.current_imports.get(binding)` fails for `zoo` but the fall-through spelling
   `zoo.Suit` is again already canonical, so lowering and codegen succeed.

Calls, constants and function values are immune because `resolve_callable` /
`resolve_identifier` (`src/resolver/resolution/body.rs`) pass the WRITTEN callee to
`resolve_package_qualified_name`, which does `imports.get(root)` on the keys. The bare
`CASE zoo::Dot` arm is a `Literal(Identifier)` and takes the identifier path, which is why
it alone among the patterns is refused.

## Goal

- Under `IMPORT zoo AS z` alone, each of the lines in Programs 1–4 is refused with a located
  `SYMBOL_UNKNOWN_IMPORT: Package `zoo` is used but not imported in this file.` (or
  `json` for the builtin twin), one per offending spelling, exactly as Program 5 is.
- `z::Point`, `z::Suit.Hearts`, `CASE z::Circle(c)`, `WITH z::Point[…]` all keep working.
- A file that imports the package twice (`IMPORT zoo` and `IMPORT zoo AS z`) keeps accepting both spellings.

### Non-goals (must NOT change)

- The canonical type identity (`zoo.Point`) and the bug-632 rewrite: the fix is to carry (or
  re-derive) the WRITTEN root to the resolver's check — e.g. record the source root beside the
  canonical name, or have `resolve_leaf` test `imports` keys — not to de-canonicalize types.
- Builtin companions (`builtins/<pkg>.mfb`) naming their own types without an import — the
  `resolve_package_qualified_name` self-reference exemption stays.
- Do not weaken the call-position gate to match.

## Blast Radius

- `src/resolver/resolution/types.rs:resolve_leaf` — fixed by this bug (the `imports.values()` test).
- `src/ast/expr/type_names.rs:normalize_qualified_type_name` / `normalize_qualified_builtin_type`, `src/ast/stmt.rs:parse_match_pattern`, `src/ast/expr/mod.rs` qualified-identifier arm — the sites that erase the written root; whichever representation the fix picks has to preserve it through these.
- `src/ir/lower/typing.rs:qualified_imported_enum` — same binding-vs-package blind spot for the enum head; will stop being reachable with the un-imported spelling once the resolver refuses it.
- `src/resolver/resolution/body.rs:resolve_callable` / `resolve_identifier` — correct today; the regression test must keep asserting they still refuse `zoo::double` / `zoo::Base`.
- Two-file projects: `a.mfb` with `IMPORT zoo AS z` and `main.mfb` with no import — `z::Point` and `zoo::Point` in `main.mfb` are both refused today (measured), so the leak is strictly within the aliasing file.

## Outcome

- RED at the branch base (old `target/release/mfb build -q` over a copy of the fixture): `SYMBOL_UNKNOWN_IMPORT` only on the call/constant/function-value/bare-arm lines (45-47, 27); every type position, constructor, `WITH`, enum read and `CASE zoo::Point(p)` built.
- Cause note, measured against the code: the note's fix for bug-1841 (make `resolve_leaf` ask whether the WRITTEN root is a binding) cannot be made in `resolve_leaf`: the parser has already rewritten `z::Point` to `zoo.Point` (`normalize_qualified_type_name`), so the resolver receives the identical canonical type for `z::Point` and `zoo::Point` (the committed golden `tests/rt-behavior/packages/alias-import-bare-case-arm-rt/golden/alias_import_bare_case_arm_rt.ast` carries `shapes.Circle` for both `CASE s::Circle(c)` and `CASE shapes::Circle(c)`). The written root is visible in exactly one place for every spelling, `FileParser::finish_qualified_name`, so the one rule lives there: `check_written_package_root` refuses a root that is no binding of the file but is the package some alias binding maps to, with the `SYMBOL_UNKNOWN_IMPORT` text name resolution gives an un-imported package. The three docs (1841, 1842, 1840) do NOT share one code site, but they share one rule: a written name is mapped to its canonical identity once, and the canonical identity (not the spelling) is what later stages ask about. 1841 = the written root is vetted where it is read (parser); 1842 = the resolver's identifier path accepts the canonical `package.Name` type identity the parser produced (`is_imported_canonical_type`, shared with `resolve_leaf`); 1840 = lowering maps the written enum head to its canonical identity whether or not the member exists (`qualified_imported_enum_head`).
- Fix: `src/ast/expr/type_names.rs:check_written_package_root`, called from `finish_qualified_name` (every `name::member` the parser reads: types, constructors, patterns, enum heads, calls, constants, function values, `CLOSE BY`, function aliases). A speculative union-`CASE` probe that backtracks is deduplicated by token index (`FileParser::refused_package_roots`). A file that imports the package twice (`IMPORT zoo` and `IMPORT zoo AS z`) keeps both spellings; an un-imported root is still name resolution's.
- Spec: `mfb spec language modules-and-packages` (the `IMPORT ... AS` bullet).
- Existing goldens expected to move: none (grep of every `.mfb` under tests/examples/packages/repository/benchmark/tools for a file that aliases a package and also writes its original name: only the new fixture).
