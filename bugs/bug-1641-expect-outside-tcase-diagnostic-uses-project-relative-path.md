# bug-1641: `TESTING_EXPECT_OUTSIDE_TCASE` renders a project-relative path (`src/main.mfb:3`) with no source window while every other diagnostic renders the invoked path

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostic location; inconsistent with every other located diagnostic)

Status: Open
Regression Test: (proposed) golden `tests/syntax/testing/testing-placement-invalid` — its `build.log` must render `tests/syntax/testing/testing-placement-invalid/src/main.mfb:2` with the three-line source window and caret, as every other `-invalid` golden does; plus a unit test in `src/testing/desugar/mod.rs` asserting the joined path

Found by: bug hunt 2026-11-11 (H)

`validate_expect_placement` (`src/testing/desugar/placement.rs`) reports an assertion builtin
used outside a `TCASE` body through `rules::show_diagnostic` with `Path::new(&file.path)`,
where `file.path` is the AST file's **project-relative** path (`src/main.mfb`). Every other
front-end pass joins the project directory first (`src/ir/shape/calls.rs:emit` —
`self.project_dir.join(&self.file)`; the parser gets the on-disk path from
`FileParser::new(path, …)`). Two observable consequences when the project is built from any
directory other than its root (`mfb build pt2`, `mfb test ../x`, CI):

1. the header names a file that does not exist relative to the cwd (`src/main.mfb:3`), so an
   editor/CI link does not resolve, and
2. the renderer cannot read that path, so per `mfb spec diagnostics rule-codes` ("If the file
   cannot be read … the context block and caret are skipped") the diagnostic is the only
   located error in the build that prints with **no source window and no caret**.

The correct behavior a fix produces: the diagnostic renders exactly like its neighbours —
`<location>/src/main.mfb:3`, three context lines and a caret — for the same invocation.

References:

- `mfb spec diagnostics rule-codes` "Located diagnostics" — a located diagnostic renders a
  source-context window and caret; the window is skipped only when the file cannot be read.
- `mfb spec language test-framework` "Assertion builtins" — `TESTING_EXPECT_OUTSIDE_TCASE`.
- Any other located golden, e.g. `tests/syntax/parser/parser_operator_chain_depth/golden/build.log`
  — renders `tests/syntax/parser/parser_operator_chain_depth/src/main.mfb:2` (the invoked
  location joined), the form every other pass produces.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```
mfb init /tmp/pt2 && cd /tmp
cat > pt2/src/main.mfb <<'EOF'
IMPORT io
FUNC main() AS Nothing
  expectInteger(1, 1)
  io::print("main")
END FUNC
TESTING
  TGROUP "g"
    TCASE "c"
      expectInteger(1, "1")
    END TCASE
  END TGROUP
END TESTING
EOF
mfb build -q pt2
```

- Observed (verbatim, the whole stderr — no `   1 |` window, no caret):
  ```
  src/main.mfb:3 error[2-208-0001 TESTING_EXPECT_OUTSIDE_TCASE]: assertion builtins are valid only inside a TCASE body
                 `expectInteger` is a test assertion and is valid only inside a TCASE body.
  ```
  `ls src/main.mfb` from that cwd: `No such file or directory`.
- Expected:
  ```
     1 | IMPORT io
     2 | FUNC main() AS Nothing
     3 |   expectInteger(1, 1)
       | ^
  pt2/src/main.mfb:3 error[2-208-0001 TESTING_EXPECT_OUTSIDE_TCASE]: …
  ```

Contrast (same binary, same project with line 3 deleted, `mfb test pt2`): the TCASE-level
report renders `pt2/src/main.mfb:8 error[2-208-0008 TESTING_EXPECT_TYPE_MISMATCH]` with the
three-line window and caret. Running from inside the project (`cd pt2 && mfb test`) renders the
placement error as `./src/main.mfb:…` — only there does the relative path happen to resolve.

The golden `tests/syntax/testing/testing-placement-invalid/golden/build.log` pins the
defective form (`src/main.mfb:2 error[2-208-0001 …]` with no window — `grep -c '^ *[0-9]* |'`
on it is 0 — while the golden's own command is `mfb build … tests/syntax/testing/testing-placement-invalid`);
it is the only golden in the tree that renders a `TESTING_EXPECT_*` rule (`grep -rl TESTING_EXPECT_
tests/syntax/*/*/golden/*.log`), so nothing else pins the correct form for this rule. The golden
is wrong by the spec's own rendering rule and must move with the fix.

## Root Cause

`src/testing/desugar/placement.rs:walk_expression` calls
`crate::rules::show_diagnostic(…, std::path::Path::new(path), *call_line, 1, 1)` with `path =
&file.path` (`validate_expect_placement`, lines 19–26), the AST's project-relative source
path. The check runs in `src/cli/build/front_end.rs:front_end` before resolution, which has
the project `location` in scope but does not pass it; `validate_expect_placement(&ast)` takes
only the AST. Census (`grep -rn 'show_diagnostic(' src -A6 | grep 'Path::new('`): this is the
only production site that reports with an unjoined AST path.

## Goal

- `TESTING_EXPECT_OUTSIDE_TCASE` renders with `<location>/<file.path>` and a source window,
  identical in form to the `TESTING_EXPECT_*` diagnostics shape emits.

### Non-goals (must NOT change)

- The rule, detail text, line, and the fail-fast (`return Err(())` before lowering).
- The column: the placement walk has no column; keep `1, 1` as the shape pass does.

## Blast Radius

- `src/testing/desugar/placement.rs:walk_expression` — fixed by this bug.
- `src/testing/desugar/mod.rs` unit tests (`validate_expect_placement(&project)`) — signature
  change if the project dir is threaded through; update.
- `tests/syntax/testing/testing-placement-invalid/golden/build.log` — moves (path + window);
  the intended, spec-defined change.

## Fix Design

Thread the project directory into `validate_expect_placement(ast, location)` and report with
`location.join(&file.path)` (the exact expression `shape::emit` uses). Rejected: making the
renderer search for a relative path under the project root — the renderer has no project
notion and every other pass already joins.

## Phases

### Phase 1 — failing test

- [ ] Re-baseline expectation written first: a unit test in `src/testing/desugar/mod.rs`
      asserting the reported path equals `<dir>/src/main.mfb`; confirm RED. Run the
      `testing-placement-invalid` golden and record the current (wrong) form.

### Phase 2 — the fix

- [ ] Pass `location` from `front_end` and join it in `placement.rs`.

### Phase 3 — regenerate + validate

- [ ] Regenerate only `testing-placement-invalid/golden/build.log` (after `scripts/artifact-gate.sh
      <mfb> all` and a full `scripts/test-accept.sh` per AGENTS.md); diff must be path + window only.

## Validation Plan

- Regression test(s): the Phase 1 unit test and the corrected golden.
- Runtime proof: the reproduction renders the window and `pt2/src/main.mfb:3`.
- Doc sync: none — the spec already states the rendering rule this violates.
- Landing gate: `cargo test testing::desugar`, `scripts/test-accept.sh` (syntax/testing).

## Summary

One call site passes an unjoined path; the only engineering care is the golden re-baseline,
which must change exactly one diagnostic's path and add its window.
