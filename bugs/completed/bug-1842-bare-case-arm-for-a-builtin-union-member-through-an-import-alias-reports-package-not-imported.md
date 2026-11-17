# bug-1842: under `IMPORT json AS j`, the bare payload-less arm `CASE j::JsonNull` is refused with the false diagnostic `SYMBOL_UNKNOWN_IMPORT: Package `json` is used but not imported in this file.` — the file does import json (as `j`); the bound arm `CASE j::JsonNull(n)` and the plain-import bare arm `CASE json::JsonNull` are accepted

> **Cause (coordinator, phase 39).** `normalize_qualified_builtin_type` rewrites `j.JsonNull` to the package spelling `json.JsonNull` (the author's binding is lost), then `resolve_identifier` asks `imports.get("json")` and reports a false `SYMBOL_UNKNOWN_IMPORT`. Same family as 1841/1840 (written spelling vs canonical identity under `IMPORT ... AS`): the resolution step must decide on the spelling the author wrote or on the canonical identity consistently, not mix them.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; the diagnostic names a condition that is not true)

Status: Fixed (bug-staging-58, agent B)
Regression Test: tests/rt-behavior/packages/alias-import-builtin-bare-case-arm-rt (prints `nullnum`)

Found by: bug hunt 2026-11-11 (R)

`json::Json` is a builtin union whose `JsonNull` member carries no payload, so `mfb spec
language pattern-matching` lets it be matched with a bare arm, and `CASE json::JsonNull`
under `IMPORT json` compiles and runs (measured). Written through an import alias the same
arm is refused, and the refusal is a lie about the file's imports:

```
./src/main.mfb:5 error[2-201-0014 SYMBOL_UNKNOWN_IMPORT]: package-qualified symbol uses an unknown import
               Package `json` is used but not imported in this file.
```

The author wrote `j::JsonNull`, never `json::`; the file's second line is `IMPORT json AS
j`. The bound spelling `CASE j::JsonNull(n)` is accepted, as are `j::JsonNull[]` and `LET v
AS j::JsonNull`, so only the bare-arm (identifier) path mishandles the alias. This is the
builtin twin of bug-1703 (user-package bare arm through an alias → `TYPE_MATCH_NOT_EXHAUSTIVE`)
with a different failure: there the alias is never canonicalized, here it is canonicalized
too early and then re-checked as if it were the author's spelling.

**The single correct behavior a fix produces:** `CASE alias::Member` for a payload-less
builtin union member is the same arm as `CASE pkg::Member` — accepted, counted as covering
the member, and dispatching to it at run time; no diagnostic.

References:

- `mfb spec language pattern-matching` — bare arm for a field-less union member.
- `mfb spec language modules-and-packages` — "IMPORT packageName AS aliasName binds the package to aliasName in the importing file."
- bug-480 Defect B1 (completed) — the parser-side builtin type normalization that this path runs through; bug-1703 (open) — the user-package sibling.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
IMPORT json AS j
FUNC kind(v AS j::Json) AS String
  MATCH v
    CASE j::JsonNull
      RETURN "null"
    CASE j::JsonNum(n)
      RETURN "num"
    CASE j::JsonStr(s)
      RETURN "str"
    CASE j::JsonBool(b)
      RETURN "bool"
    CASE j::JsonArr(a)
      RETURN "arr"
    CASE j::JsonObj(o)
      RETURN "obj"
  END MATCH
END FUNC
FUNC main() AS Integer
  io::print(kind(j::parse("null")) & kind(j::parse("1")))
  RETURN 0
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:5 error[2-201-0014 SYMBOL_UNKNOWN_IMPORT]: package-qualified symbol uses an unknown import
                 Package `json` is used but not imported in this file.
  ```
  exit 1.
- Expected: builds; prints `nullnum`.

Contrast cases, all measured:

- Same program with `IMPORT json` and `json::` everywhere (bare `CASE json::JsonNull`): builds, prints `nullnum`.
- Alias with the bound arm `CASE j::JsonNull(n)` (plus `CASE ELSE`): builds, prints `null`.
- Alias in other type-headed positions — `LET v AS j::JsonNull = j::JsonNull[]`, `LET w AS j::Json = v`: builds, prints `null`.
- A builtin ENUM through an alias in a bare arm — `IMPORT net AS n`, `CASE n::PingStatus.Ok`: builds, prints `ok` (the enum head goes through the `pkg::Enum.Member` member-access path, not the bare-identifier path).
- A user package through an alias, bare arm `CASE s::Point`: different symptom (`TYPE_MATCH_NOT_EXHAUSTIVE`), bug-1703.

## Root Cause

A bare arm is not a `MatchPattern::Union`: `src/ast/stmt.rs:parse_match_pattern` builds the
union pattern only when `(binding)` follows; otherwise the arm falls through to
`parse_expression`, and the qualified identifier is parsed by the arm in
`src/ast/expr/mod.rs` (~line 699) that calls
`src/ast/expr/type_names.rs:normalize_qualified_builtin_type`. That normalizer resolves the
binding to its package first ("`binding` is what the author wrote; the registry is keyed by
package") and, because `json.JsonNull` is a builtin value type, returns the
PACKAGE-qualified spelling `json.JsonNull` — the author's `j` is gone. The resolver then
sees `Identifier("json.JsonNull")`; `src/resolver/resolution/body.rs:resolve_identifier`
hands it to `resolve_package_qualified_name`, which looks the root up in the file's
binding → package map with `imports.get("json")`, finds no binding named `json`, and reports
`SYMBOL_UNKNOWN_IMPORT` — the message is built from the rewritten root, which is why it
names `json` rather than anything the author typed.

The plain import is immune because binding == package. The bound arm is immune because
`MatchPattern::Union` is resolved as a TYPE (`src/resolver/resolution/types.rs:resolve_leaf`,
whose `imports.values()` test accepts a canonical root — the over-acceptance that is
bug-1841). `IMPORT net AS n` / `CASE n::PingStatus.Ok` is immune because the member-access
head `n.PingStatus` is normalized by the same function but the resolver then checks the
enum head through `qualified_builtin_type`, not through `imports.get`.

## Goal

- The program above builds under `IMPORT json AS j` and prints `nullnum`; `CASE j::JsonNull`
  counts as covering `JsonNull` in the exhaustiveness check.
- `SYMBOL_UNKNOWN_IMPORT` is never emitted naming a package root the author did not write.

### Non-goals (must NOT change)

- The bug-480 B1 normalization of a builtin type in expression position (the fix is to keep
  the written root available for the import check, or to run the check before the rewrite —
  not to drop the rewrite, which would resurrect the unlocated `NIR local reference
  'net.PingStatus' does not resolve` it was added for).
- `SYMBOL_UNKNOWN_IMPORT` for a genuinely un-imported `json::JsonNull` (file has no
  `IMPORT json` line at all) must stay — and once bug-1841 is fixed, also for `json::JsonNull`
  written under `IMPORT json AS j` alone.

## Blast Radius

- `src/ast/expr/mod.rs` qualified-identifier arm → `normalize_qualified_builtin_type` + `src/resolver/resolution/body.rs:resolve_identifier` — fixed by this bug.
- `src/ast/expr/type_names.rs:normalize_qualified_type_name` (type annotations, constructor heads, bound `CASE` patterns) — same erasure of the written root; not observed to fail here because those positions are resolved as types, but it is the representation bug-1841 needs fixed too, so one fix should serve both.
- `src/ir/verify/matching.rs:check_match_exhaustive` (`fold_match_coverage`) — downstream of the resolver; once the arm resolves, the canonical `json.JsonNull` matches the union's variant spelling, so no change expected (the plain import already passes through it).

## Outcome

- RED at the branch base: the program of the doc is refused with `SYMBOL_UNKNOWN_IMPORT ... Package `json` is used but not imported in this file.` at the bare `CASE j::JsonNull` arm.
- Fix: `src/resolver/resolution/types.rs:is_imported_canonical_type` (the test `resolve_leaf` already made inline) is shared by `resolve_identifier`, so an identifier the parser rewrote to a canonical `json.JsonNull` resolves where the file imports `json` under any binding. The un-imported `json::JsonNull` stays refused (no binding maps to `json`), and under `IMPORT json AS j` alone `json::JsonNull` is refused by bug-1841's parser rule.
- Spec: `mfb spec language modules-and-packages` (same bullet as bug-1841).
- Existing goldens expected to move: none.
