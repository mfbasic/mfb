# bug-1506: a gated builtin (`compress::crc32`, `strings::lineBreaks`, …) called only in a MATCH guard, a CASE value, a function-level `TRAP` body or a parameter default fails the build unlocated — "NIR call target '#compress_crc32' does not resolve"

> **Cause (coordinator, phase 38).** Two hand-written twin walkers (`registry/ast_scan.rs:item_callees` and `hir_scan.rs:hir_item_callees`, plus their `item_types` twins) skip the same positions: `Function.trap`, `Param.default`, `MatchCase.guard`, and match pattern values. Same defect class as 1508 and 1510: a walker of a Match op that omits part of what the op evaluates. Fix: every walker visits every expression a Match / Function carries.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; unlocated internal error)

Status: Fixed
Regression Test: `src/codegen/registry/tests/scan_positions.rs` (`the_ast_scan_sees_every_expression_position`, `the_hir_scan_sees_every_expression_position`: a callee, a constructed record and an annotated type in each position, read off both views) and `tests/rt-behavior/control-flow/gated-builtin-in-every-position-rt` (one DIFFERENT gated builtin per position: `crc32` in a guard, `lineBreaks` in a `CASE a, b` value and in a computed single `CASE` value, `deflate` in a function-level `TRAP`, `inflate` in a parameter default; golden: the values the `IF` twin prints)

Found by: bug hunt 2026-11-11 (a5)

A builtin member whose body is a **gated helper** — injected into the project only when
the program is seen to call it (`HelperGate::WhenUsed`, e.g. `compress::crc32`,
`compress::deflate`/`inflate`/`zlib*`/`gzip*`, `crypto::argon2id`,
`strings::lineBreaks`, the `strings` scalar-seam members, `canvas::pollMouse`,
`tls::listen`) — is not injected when its **only** call sits in one of four syntactic
positions. The program then type-checks and lowers a call to a function that was never
added, and the native back end stops with
`error: NIR call target '#compress_crc32' does not resolve` — no file, no line.

The four positions: a `MATCH … CASE … WHEN <guard>`, a `CASE` value (`CASE a, <expr>`
or `CASE 0 + <expr>`), a function-level `TRAP(e) … END TRAP` body, and a parameter
default (`FUNC f(x AS Integer = <expr>)`). It happens in `mfb build` and in
`mfb test` (a guard inside a `TCASE` body fails the same way).

**The single correct behavior a fix produces:** every program below builds and runs
exactly as the same call does in an `IF` condition (`compress::crc32([1b, 2b])` is
`3066839698`).

References:

- `mfb man compress crc32` — `compress::crc32(data AS List OF Byte, [running AS Integer]) AS Integer`;
  nothing restricts where it may be called.
- `mfb spec language pattern-matching` (guards: `CASE Rect(r) WHEN r.w = r.h`),
  `mfb spec language error-model` §8.4 (a function-level handler is an ordinary statement block),
  `mfb spec language functions` (parameter defaults).
- Same class as bug-1965 (codegen `module_analysis` walkers skip guards) and bug-118/bug-328
  (guard traversal), at an earlier layer: this one is the builtin-source injection gate.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64). Each
program is a whole `src/main.mfb` of an `mfb init` project.

Guard (`/tmp/bughunt/walkers/c/r1`):

```
IMPORT io
IMPORT compress
FUNC main() AS Nothing
  LET n = 3
  MATCH n
    CASE 3 WHEN compress::crc32([1b, 2b]) > 0 : io::print("guard")
    CASE ELSE : io::print("else")
  END MATCH
END FUNC
```

- Observed (exit 1): `error: NIR call target '#compress_crc32' does not resolve`
- Expected: builds; prints `guard`.

Function-level TRAP body (`/tmp/bughunt/walkers/c/r2`):

```
IMPORT io
IMPORT compress
FUNC main() AS Nothing
  LET n = toInteger("zz")
  io::print(toString(n))
  RETURN
TRAP(e)
  io::print(toString(compress::crc32([1b, 2b])))
  RETURN
END TRAP
END FUNC
```

- Observed (exit 1): `error: NIR call target '#compress_crc32' does not resolve`
- Expected: builds; prints `3066839698`.

Parameter default (`/tmp/bughunt/walkers/c/r3`):

```
IMPORT io
IMPORT compress
FUNC f(x AS Integer = compress::crc32([1b, 2b])) AS Integer
  RETURN x
END FUNC
FUNC main() AS Nothing
  io::print(toString(f()))
END FUNC
```

- Observed (exit 1): `error: NIR call target '#compress_crc32' does not resolve`
- Expected: builds; prints `3066839698`.

CASE value (`/tmp/bughunt/walkers/c/r4`): `CASE 1, compress::crc32([1b, 2b]) : io::print("pat")`
in the same `MATCH n` — same error. `CASE 0 + compress::crc32(...)` — same error.

`mfb test` (`/tmp/bughunt/walkers/tc`): a `TCASE` whose body is
`MATCH n / CASE 3 WHEN compress::crc32([1b]) > 0 : expectInteger(1, 1) / CASE ELSE : …`,
with no other `crc32` call in the project — `mfb test .` prints
`Error: NIR call target '#compress_crc32' does not resolve`.

The generated matrix (`/tmp/bughunt/walkers/tools/gen.py all`, results in
`/tmp/bughunt/walkers/matrix1.txt`, `-O3` in `matrix_o3.txt`) shows the same failure for
`len(strings::lineBreaks("a b"))` in exactly the same four positions
(`'#strings_lineBreaks' does not resolve`) — all four positions at the default `-O1`; the
`TRAP`-body and default rows also re-run and fail at `-O3`.

Contrast (build and run correctly today, same HEAD): the call in an `IF` condition, a
`MATCH` scrutinee, an inline `TRAP` handler body (`LET v = toInteger("zz") TRAP(e)` /
`io::print(toString(compress::crc32(...)))` / `RECOVER 0`), a `RECOVER` value, a lambda
body, a nested lambda body, a `WITH` field value, a top-level `LET`, a `FOR` bound or
`STEP`, a `WHILE` or `LOOP UNTIL` condition, and a `TCASE` body statement — all build and
run correctly (the value positions print `3066839698`; `matrix1.txt` / `matrix_o3.txt` rows
`<position>_crc32`).

## Root Cause

The gated helpers are injected by the registry passes (`Registry::synthetic_files` and
`codegen/registry/late_pass.rs:late_pass_files`), which open a `HelperGate::WhenUsed(names)`
gate when `ProjectView::references_any(names)` finds the callee in `ProjectView::callees`.
That set is filled by two hand-written twin walkers, one per pipeline:

- AST: `src/codegen/registry/ast_scan.rs:item_callees` / `stmt_callees` / `expr_callees`
  (`ProjectView::of_ast`, `absorb_ast_file`);
- HIR: `src/codegen/registry/hir_scan.rs:hir_item_callees` / `hir_stmt_callees` /
  `hir_expr_callees` (`ProjectView::of_hir`).

Both skip the same positions:

| position | `item_callees` / `hir_item_callees` |
| --- | --- |
| `Function.trap` body | `Item::Function(f) => f.body…` only; `f.trap` never walked |
| parameter defaults (`Param.default`) | `f.params` never walked |
| `MatchCase.guard` | `Statement::Match` arm walks the scrutinee and `case.body` only |
| `MatchPattern::Literal` / `OneOf` values | same arm; patterns never walked |

The `item_types` / `hir_item_types` twins (the `annotated` set behind
`HelperGate::WhenCalledOrNamed`) have the same `MATCH` omission (guard and pattern values),
and `hir_item_types` additionally skips parameter defaults (the AST twin walks them). The
`constructed` set (`HelperGate::WhenUsedOrConstructed`, e.g. `canvas::Picture`) is filled by
the same `*_callees` walkers, so a record constructed only in those positions has the same
hazard (not reproduced: the canvas gates need a `Mode.Canvas` program).

## Goal

- Every program above builds at `-O0..-O3` and prints the `IF`-twin's output, in both
  `mfb build` and `mfb test`.

### Non-goals (must NOT change)

- Do not make the gates unconditional (inject every helper whenever the package is
  imported): the gates exist to keep unrelated programs' generated code unchanged, which the
  artifact gates pin.

## Blast Radius

- `ast_scan.rs:item_callees`, `stmt_callees`; `hir_scan.rs:hir_item_callees`,
  `hir_stmt_callees` — the four positions above; fixed by this bug.
- `ast_scan.rs:stmt_types`, `hir_scan.rs:hir_stmt_types`, `hir_scan.rs:hir_item_types`
  (defaults) — same omission for the `annotated` set; fix together.
- Siblings with the guard already handled: `testing/desugar/placement.rs:walk_statement`
  (guards yes; patterns and defaults no — `expect*` misplacement there is not checked, not
  reproduced).

## Fix Design

Walk `f.trap`, every `param.default`, `case.guard` and every `MatchPattern::Literal`/`OneOf`
value in all four walkers. Better: route both twins through one shared AST/HIR
traversal so a position added to one cannot be missed by the other (bug-328's rationale for
the NIR `NirVisitor`).

## Validation Plan

- Regression test: the proposed rt-behavior fixture (one function per position, plus a
  `TCASE` variant under `tests/` for `mfb test`).
- Runtime proof: each repro above prints `3066839698` / `guard` / `pat`-or-`else`.
- Landing gate: `scripts/artifact-gate.sh <mfb> all` must be unchanged for programs that do
  not use a gated helper.

## Summary

Low-risk walker completion in two twin files; the risk is only in keeping the twins aligned.

## Fix (bs57)

The cause was as filed: four hand-written walkers (`ast_scan.rs:item_callees`/`item_types`, `hir_scan.rs:hir_item_callees`/`hir_item_types`, each with its own statement and expression walk) each enumerated positions and each skipped some. No shared AST or HIR traversal existed, so the fix adds ONE per tree and removes the four enumerations: `src/ast/visit.rs` and `src/hir/visit.rs` (`Visitor` plus `walk_*`, every `walk_*` descending into every child: parameter defaults, the function-level `TRAP` body, a case's pattern values and `WHEN` guard, lambda parameters). The registry scans are now `Visitor`s that override only the nodes they read (a `Call`/`Constructor` expression for callees; a function return type, parameter, binding, `LET`, type declaration and union pattern for annotations). The HIR `TESTING` payload is the AST node, so `hir::visit::Visitor::visit_testing` hands it to the AST scan.

Behavior moves beyond the filed bug, all toward "see the position": the HIR `annotated` set now walks parameter defaults (the AST one already did), and a lambda parameter's default is now walked by the callee scan.

Spec: `architecture frontend` (the project view's coverage). Existing goldens expected to move: none. A program that called a gated builtin only in these positions did not build, so none is committed; a golden moves only if a type or callee that appears solely in a parameter default, pattern value or guard opens a gate that stayed shut before (a guess, not measured: the full artifact gate is the coordinator's to run).
