# bug-1840: through `IMPORT pkg AS alias`, a non-existent enum member `alias::Suit.Joker` is never reported as `TYPE_UNKNOWN_ENUM_MEMBER` — a LET gets only the downstream `TYPE_UNKNOWN_VALUE`, and in a MATCH arm, comparison or call argument the program dies with the unlocated `error: NIR local reference 'z.Suit' does not resolve`

> **Cause (coordinator, phase 39).** `ir/lower/typing.rs:qualified_imported_enum` rewrites `z.Suit` to `zoo.Suit` only when the member exists and otherwise keeps the written spelling, expecting resolution to report it; nothing does, and `check_member_access` looks up the enum by the written name, misses, and stays silent. Same family as 1841/1842. Fix: the written head is mapped to the canonical enum identity regardless of the member, so the member check runs and reports `TYPE_UNKNOWN_ENUM_MEMBER`.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (diagnostic missing / replaced by an unlocated internal error; the plain-import twin is correct)

Status: Fixed (bug-staging-58, agent B)
Regression Test: tests/syntax/packages/alias-import-unknown-enum-member-invalid (golden `build.log`: located `TYPE_UNKNOWN_ENUM_MEMBER` at the LET, the MATCH arm, the comparison and the call argument; no NIR line)

Found by: bug hunt 2026-11-11 (R)

Naming a member an imported enum does not declare is a front-end error with a line
and a code: `zoo::Suit.Joker` under `IMPORT zoo` reports `./src/main.mfb:4
error[2-203-0044 TYPE_UNKNOWN_ENUM_MEMBER]: enum member does not exist — ENUM
`zoo.Suit` has no member `Joker`.` in every position (LET initializer, MATCH arm,
`=` operand, call argument). Written through an import alias (`IMPORT zoo AS z`,
`z::Suit.Joker`) that rule never fires. A LET initializer is refused only by the
cascading `TYPE_UNKNOWN_VALUE` ("Initializer for binding `s` does not have a known
type"), which does not say what is wrong; every other position escapes the front end
entirely and the build dies with the bare, unlocated

```
error: NIR local reference 'z.Suit' does not resolve
```

(exit 1, no file, no line, no rule code). The valid member (`z::Suit.Hearts`) works in
every position through the alias, so the alias is resolved on the success path only.

**The single correct behavior a fix produces:** `alias::Enum.Member` is checked exactly as
`pkg::Enum.Member` is — an undeclared member is reported as a located
`TYPE_UNKNOWN_ENUM_MEMBER` naming the enum and the member, in every expression position,
and nothing reaches NIR unresolved.

References:

- `mfb spec language modules-and-packages` — "IMPORT packageName AS aliasName binds the package to aliasName in the importing file" (the alias is the package's name for every use in that file).
- `mfb spec language types` §4.4 enums — `EnumType.Member` selection; an undeclared member is a compile-time error.
- bug-554 / bug-632 (completed) — imported enums keyed by their package-qualified identity; the "fails CLOSED" note in `qualified_imported_enum` assumes resolution still reports the unresolved spelling.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64,
`MFB_HOME=/tmp/bughunt/alias/home`).

Package `zoo` (`mfb init-pkg zoo`; `mfb build -q .` → `zoo.mfp`; added to the consumer with
`mfb pkg add file:///…/zoo/zoo.mfp`):

```
EXPORT ENUM Suit
  Clubs, Diamonds, Hearts, Spades
END ENUM
EXPORT FUNC suitName(s AS Suit) AS String
  RETURN toString(s)
END FUNC
```

Consumer, program 1 (call argument):

```
IMPORT io
IMPORT zoo AS z
FUNC main() AS Integer
  io::print(z::suitName(z::Suit.Joker))
  RETURN 0
END FUNC
```

- Observed:
  ```
  error: NIR local reference 'z.Suit' does not resolve
  ```
  exit 1 — no file, no line, no rule code.
- Expected (and observed with `IMPORT zoo` / `zoo::Suit.Joker`):
  ```
  ./src/main.mfb:4 error[2-203-0044 TYPE_UNKNOWN_ENUM_MEMBER]: enum member does not exist
                 ENUM `zoo.Suit` has no member `Joker`.
  ```

Program 2 (MATCH arm) — `LET s AS z::Suit = z::Suit.Hearts` then `MATCH s` / `CASE
z::Suit.Joker` / `CASE ELSE`: same unlocated NIR line. Plain import: located
`TYPE_UNKNOWN_ENUM_MEMBER` at line 6.

Program 3 (comparison) — `io::print(toString(z::Suit.Joker = z::Suit.Hearts))`: same
unlocated NIR line. Plain import: located `TYPE_UNKNOWN_ENUM_MEMBER`.

Program 4 (LET initializer) — `LET s AS z::Suit = z::Suit.Joker`:

- Observed (alias): only
  ```
  ./src/main.mfb:4 error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined
                 Initializer for binding `s` does not have a known type.
  ```
- Expected (plain import prints both): the `TYPE_UNKNOWN_VALUE` line **and**
  `error[2-203-0044 TYPE_UNKNOWN_ENUM_MEMBER] … ENUM `zoo.Suit` has no member `Joker`.`

Contrast cases, all measured:

- `z::Suit.Hearts` (a declared member) through the alias: builds and runs correctly as a LET initializer, `CASE z::Suit.Hearts` arm, `=` operand and call argument (prints `Hearts`).
- A project-local `ENUM Loc = A, B` with `Loc.C`: located `TYPE_UNKNOWN_ENUM_MEMBER` ("ENUM `Loc` has no member `C`.").
- A builtin enum through an alias (`IMPORT crypto AS c`, `c::Hash.Nope`): located `TYPE_UNKNOWN_ENUM_MEMBER` ("ENUM `crypto.Hash` has no member `Nope`.") — builtin enum heads are canonicalized by the parser (`normalize_qualified_builtin_type`), so only the user-package path is affected.

## Root Cause

`src/ir/lower/typing.rs:qualified_imported_enum` is the only place an aliased user-enum head
is rewritten from the written binding (`z.Suit`) to the enum's identity (`zoo.Suit`), and it
deliberately "fails CLOSED": it returns `Some(qualified)` only when the member exists
(`.is_some_and(|members| members.iter().any(|name| name == member))`). Its doc comment says
"Anything else keeps the spelling as written, so resolution still reports it." Nothing does.
`src/ir/lower/expression.rs` (the `HirExpression::MemberAccess` arm) then lowers the target
as `IrValue::Local("z.Suit")`, and the verifier's
`src/ir/verify/members.rs:check_member_access` looks the enum up as
`self.enums.get(&ParameterType::declared(name))` with that WRITTEN name — the table is keyed
`zoo.Suit`, so the lookup misses, the `TYPE_UNKNOWN_ENUM_MEMBER` branch is skipped, and
`infer_type` returns `None`, so the check returns silently. The front end finishes with
either nothing (positions whose own rule tolerates an `Unknown` operand) or the
consequential `TYPE_UNKNOWN_VALUE` (a LET), and the unresolved `z.Suit` local reaches NIR.

The plain spelling is immune only because binding == package there, so the written name and
the table key coincide. The resolver (`src/resolver/resolution/body.rs:resolve_identifier` →
`resolve_package_qualified_name`) is not a backstop: it checks the root `z` is an import and
that `zoo` exports `Suit`, never the member.

## Goal

- `z::Suit.Joker` under `IMPORT zoo AS z` reports a located `TYPE_UNKNOWN_ENUM_MEMBER`
  ("ENUM `zoo.Suit` has no member `Joker`.") in a LET initializer, a MATCH arm, a comparison
  operand and a call argument — the same lines the plain import reports.
- No `NIR local reference … does not resolve` line for any spelling of an undeclared member.

### Non-goals (must NOT change)

- The success path: `z::Suit.Hearts` keeps lowering to `IrValue::Local("zoo.Suit")`.
- The builtin-enum path (`crypto::Hash.Nope`, `c::Hash.Nope`) already reports; leave it.
- Do not make `qualified_imported_enum` return the qualified name for an unknown member
  AND drop the check — the verifier must still see an enum head whose table entry it can
  find, so the member test fires.

## Blast Radius

- `src/ir/lower/typing.rs:qualified_imported_enum` + `src/ir/verify/members.rs:check_member_access` — fixed by this bug (either canonicalize the head regardless of member existence, or make the verifier canonicalize through the file's import bindings before the `enums` lookup).
- `src/ir/verify/matching.rs:check_match_exhaustive` — same written-vs-canonical mismatch for a bare `CASE alias::Variant` arm; already filed as bug-1703, out of scope here.
- `src/ir/lower/typing.rs:expression_type` (`MemberAccess` arm, line ~299 `canonical_import_name(value, …)`) — canonicalizes the head for TYPING; unaffected, but it is why the LET case reaches `TYPE_UNKNOWN_VALUE` rather than nothing.

## Outcome

- RED at the branch base: LET initializer only `TYPE_UNKNOWN_VALUE`; the MATCH arm, comparison and call-argument uses died with the unlocated `NIR local reference 'z.Suit' does not resolve`.
- Fix: `src/ir/lower/typing.rs:qualified_imported_enum_head` maps the written binding to the enum's canonical `<package>.<Name>` identity whenever that enum exists, member or not; lowering (`HirExpression::MemberAccess` arm of `lower_expression_with_expected`) uses it, so `ir::verify::check_member_access` finds the enum and reports `TYPE_UNKNOWN_ENUM_MEMBER`. TYPING (`expression_type`) keeps asking `qualified_imported_enum`, which still requires the member to exist, so a LET of an undeclared member still gets `TYPE_UNKNOWN_VALUE` as the plain import does (the plain-import twin prints both).
- Spec: `mfb spec language modules-and-packages` (same bullet).
- Existing goldens expected to move: none.
