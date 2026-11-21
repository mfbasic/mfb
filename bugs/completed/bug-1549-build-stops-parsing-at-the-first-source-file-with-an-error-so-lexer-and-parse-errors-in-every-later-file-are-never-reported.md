# bug-1549: `mfb build` stops parsing at the first source file with a lexer/parse error, so errors in every later file are never reported (and which file is "first" is filename order)

> **Cause (coordinator, phase 41).** `src/ast/manifest.rs:parse_project` uses `?` on each `parse_file(...)`, which returns `Err(())` after printing that file's diagnostics, so the first failing file ends the loop. Fix: parse every selected file, collect the failure, and fail once after the loop (diagnostics in file order); the pipeline still stops before resolution.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (diagnostics; a multi-file project reveals its syntax errors one file per build)

Status: Fixed (bug-staging-60, agent A)
Regression Test: tests/syntax/parser/multi-file-errors-all-files-reported-invalid (`aaa.mfb` and `main.mfb` each with one parse error, `util.mfb` with an unterminated string)

Found by: bug hunt 2026-11-11 (c5)

`src/ast/manifest.rs:parse_project` parses the selected source files in sorted order and
uses `?` on each `parse_file(...)` result. `parse_file` returns `Err(())` whenever its
`had_error` flag is set (after printing that file's diagnostics), so the first file that has
*any* lexer or parser error ends the loop: the remaining files are never read, lexed or
parsed, and their errors are invisible until the first file is fixed. A lexer error in
`util.mfb` (unterminated string, stray `$`) is thus silently suppressed by an unrelated parse
error in `main.mfb` that sorts before it; fixing `main.mfb` then reveals the `util.mfb` error
on the next build, one file per iteration. Because `collect_selected_source_files` sorts the
paths, *which* file's errors a user sees is decided by filename order, not by anything in the
code.

The correct behavior a fix produces: every selected file is lexed and parsed; all files'
lexer/parser diagnostics are printed (in file order); the build then fails once. Parse
failures still stop the pipeline before resolution/type-checking, exactly as now.

References:

- `mfb spec architecture frontend` "The parser … collects .mfb files, sorts them, and parses
  each file. For each source file: 1. read … 2. lexer … 3. parser …" — the contract is
  per-file, with no "stop at the first failing file" clause.
- bug-1643 — the same one-file-ends-the-run shape in `mfb fmt`.
- bug-1887 / bug-1886 — intra-file cascades; this bug is the inter-file suppression.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```
mfb init mf
cat > mf/src/main.mfb <<'EOF'
IMPORT io
FUNC main() AS Nothing
  io::print(helper())
  LET x = 1 +
END FUNC
EOF
cat > mf/src/util.mfb <<'EOF'
FUNC helper() AS String
  LET s = "unterminated
  RETURN s
END FUNC
EOF
mfb build -q mf 2>&1 | grep -E 'error\['
```

- Observed:

```
mf/src/main.mfb:4 error[1-102-0001 MFB_PARSE_EXPECTED_EXPRESSION]: parser expected an expression
mf/src/main.mfb:5 error[1-102-0005 MFB_PARSE_UNEXPECTED_TOKEN]: parser found an unexpected token
```

  `util.mfb` is not mentioned. With the `main.mfb` error removed (`LET x = 1` → delete the
  line), the next build reports only
  `mf/src/util.mfb:2 error[1-101-0002 MFB_LEX_UNTERMINATED_STRING]: string literal is unterminated`.
- Expected: both files' diagnostics in one build — the two `main.mfb` lines above **and**
  the `util.mfb:2 MFB_LEX_UNTERMINATED_STRING` line.

Further measured cases (same binary):

| Files | Observed |
| --- | --- |
| `main.mfb` parse error + `util.mfb` lexer error (`"ok" $`) | only `main.mfb` reported |
| `main.mfb` parse error + `util.mfb` parse error (`RETURN 1 +`) | only `main.mfb` reported |
| clean `main.mfb` + `aaa.mfb` parse error + `util.mfb` parse error | only `aaa.mfb` reported (sorts first) |
| clean `main.mfb` + `util.mfb` lexer error | `util.mfb:2 MFB_LEX_UNTERMINATED_STRING` reported — the error itself is fine; it is only hidden behind an earlier file |
| `SYMBOL_UNKNOWN_IDENTIFIER` in util + two `TYPE_BINDING_MISMATCH` in main | only `util.mfb:5 SYMBOL_UNKNOWN_IDENTIFIER` reported — a resolver-stage failure stops the pipeline before the type stage (staged pipeline, not per-file; `TYPE_BINDING_MISMATCH` in *both* files is reported for both, measured). Contrast only; not a defect of this bug. |

## Root Cause

`src/ast/manifest.rs:parse_project`:

```rust
for source_file in collect_selected_source_files(...)? {
    files.push(parse_file(project_dir, &source_file.actual_path, ..., &package_type_names)?);
}
```

`src/ast/parser.rs:FileParser::parse_file` ends with `if self.had_error { Err(()) } else {
Ok(ParsedFile {...}) }` (diagnostics were already printed via `report`). The `?` on the first
`Err` returns from `parse_project` before the loop reaches the later files. Lexer errors are
reported inside the same per-file call (the lexer runs in `parse_file`), so they are
suppressed the same way.

## Goal

- The repro prints the `main.mfb` diagnostics and the `util.mfb` diagnostic in a single
  `mfb build`, then fails (exit 1).
- A project with N files that each contain one syntax error reports N errors, not 1.

### Non-goals (must NOT change)

- Diagnostic text, codes, ordering within a file, or the intra-file recovery rules.
- Parse failure must still prevent resolution/type-checking of the (partial) AST — no
  follow-on `SYMBOL_*` noise from a file that failed to parse.
- Build exit code and the `-ast` output for clean projects.

## Blast Radius

- `src/ast/manifest.rs:parse_project` — fixed here.
- `src/ast/manifest.rs:collect_selected_source_files` `?` — I/O enumeration failures;
  unaffected (a missing root is a project error, not a per-file one).
- `mfb test`, `mfb doc`, `mfb audit` — share `parse_project` (grep `parse_project(`), so they
  gain the same behavior for free; nothing else to change.
- bug-1643 (`format_path` returns on first failing file) — same shape, separate fix.

## Fix Design

Replace the `?` with: parse every file, collect `Ok` results, remember whether any file
failed, and return `Err(())` after the loop if so. The lexer/parser already print as they go,
so no diagnostic buffering is needed and file order is preserved. Rejected: continuing into
resolution with the successfully-parsed subset — that would produce misleading
unresolved-symbol errors for declarations living in the failed file.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the `tests/syntax/parser/multi-file-errors-all-files-reported-invalid/` fixture
      (three files as in the repro + `aaa.mfb`) with the expected diagnostics listing all
      three files; confirm the golden fails today (only `aaa.mfb` lines present).

Acceptance: the fixture fails with the single-file output.
Commit: —

### Phase 2 — the fix

- [ ] Loop over all files in `parse_project`, defer the `Err`.

Acceptance: the fixture passes; existing `tests/syntax/**` goldens unchanged (they are
single-file).
Commit: —

### Phase 3 — validation

- [ ] `scripts/artifact-gate.sh <mfb> all` and `scripts/test-accept.sh` — confirm no golden
      gains lines (any multi-file `*-invalid` fixture that gains a second file's errors is the
      fix working; inspect each).

Acceptance: gates green or every diff is an added later-file diagnostic.
Commit: —

## Validation Plan

- Regression test(s): the new multi-file fixture.
- Runtime proof: the repro's `mfb build` output lists both files.
- Doc sync: `mfb spec architecture frontend` — add one sentence: "Every selected file is
  parsed even after an earlier file fails; the build stops before resolution."
- Landing gate: `cargo test --test syntax_*` (parser goldens), artifact gate.
- Full tier: scheduled background run.

## Open Decisions

- Whether the resolver should likewise continue across files (the type-error row above).
  Recommended: file separately; it is a different pipeline stage with its own stop rule.

## Summary

A loop-control fix in `parse_project`; the engineering risk is nil, the user-facing gain is
that a multi-file project's syntax errors show up in one build instead of one per build.

## Fix (bug-staging-60, agent A)

`parse_project` (`src/ast/manifest.rs`) matches each `parse_file` result instead of `?`-returning
it: an `Err` sets a `failed` flag, the loop moves on to the next file, and the project returns
`Err(())` once after the last file, before the prelude/augmentation and everything after parsing
(so resolution still never sees a partial project). Each file's diagnostics print while it is
parsed, so they come out in file order. `mfb test`, `mfb doc`, `mfb audit` share the function.

Measured: the fixture is RED on the unfixed compiler (only `aaa.mfb` is reported) and now reports
`aaa.mfb:4`, `main.mfb:4` and `util.mfb:2 MFB_LEX_UNTERMINATED_STRING`. Existing goldens expected
to move: none (the fixture is the only multi-file source tree under `tests/` whose golden carries
an `MFB_PARSE_`/`MFB_LEX_` rule: `grep -rlE 'MFB_PARSE_|MFB_LEX_' tests --include=build.log` then
counting `*.mfb` per fixture).
