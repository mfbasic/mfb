# bug-1643: `mfb fmt <project>` stops at the first file past the nesting cap — the remaining files are neither formatted nor reported by `--check`, and which ones depends on filename order

> **Cause (coordinator, phase 43).** `format_path` (`src/cli/fmt.rs`) `return Err`s out of its per-file loop on the first `FormatError::NestingTooDeep` or unreadable file, so later files are neither rewritten nor reported by `--check`. The spec makes the nesting case per file. Fix: process every selected file, diagnose and leave the bad one unchanged, exit 1 at the end.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (`--check` reports "nothing unformatted" for files it never looked at; partial, order-dependent rewrite)

Status: Fixed (bug-staging-62)
Regression Test: `tests/cli/cli_fmt_nesting_depth.rs` (`fmt_project_formats_the_good_files_whatever_the_deep_file_sorts`, `fmt_check_project_reports_every_unformatted_file_around_the_deep_one`, `fmt_project_continues_past_an_unreadable_file`) — a project with `adeep.mfb` (1030-deep tower) plus unformatted `main.mfb`/`util.mfb`: `mfb fmt` exits 1 **and** formats the two good files; `mfb fmt --check` exits 1 **and** prints `Not formatted:` for both good files

Found by: bug hunt 2026-11-11 (H)

`format_path` (`src/cli/fmt.rs`) walks the project's selected source files in one loop and
`return Err(...)`s out of the loop on the first `FormatError::NestingTooDeep` (and on the first
unreadable file). Every file after it in `selected_source_paths` order is skipped silently:

- in normal mode they stay unformatted while files sorted before the bad one were rewritten, so
  the result of one `mfb fmt` depends on whether the pathological file sorts first or last;
- in `--check` mode they are never compared, so the run prints no `Not formatted:` line for
  them and the `FMT_CHECK_FAILED` summary never fires for them — a CI gate that greps for
  `Not formatted:` (or counts them) is told the project is clean apart from the deep file.

`mfb spec tooling fmt` "Behavior and exit codes" specifies the nesting case **per file**
("Per file: Emit `MFB_PARSE_BLOCK_TOO_DEEP` at the crossing line; **the file** is not written
(in either mode)"), alongside the per-file `Rewrite in place only if the formatted text
differs` / `Print Not formatted: <path> per file that would change` rows; nothing in the
contract makes one file's failure end the run. bug-502 (which added the cap) tested a single
file and did not decide the project case.

The correct behavior a fix produces: every selected file is processed; a too-deep file is
diagnosed and left unchanged; the others are formatted (or, under `--check`, reported) exactly
as if the bad file were absent; the process exits 1.

References:

- `mfb spec tooling fmt` "CLI: flags, selection, exit codes" — the per-file table quoted above.
- `mfb spec tooling cli-reference` "`fmt`, `doc`, `audit` Flags" — "with --check it writes
  nothing, prints Not formatted: <path>, and on any unformatted file emits the FMT_CHECK_FAILED
  diagnostic and exits 1."
- `bugs/completed/bug-502-mfb-fmt-overwrites-source-unbounded.md` — origin of the cap.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```
mk() { rm -rf $1; mfb init $1 >/dev/null
  printf 'import io\nfunc main() as Nothing\nio::print("a")\nend func\n' > $1/src/main.mfb
  printf 'func helper() as Integer\nreturn 1\nend func\n' > $1/src/util.mfb
  python3 -c "
print('IMPORT io\nFUNC bad() AS Nothing')
for i in range(1030): print('IF TRUE THEN')
print('io::print(\"deep\")')
for i in range(1030): print('END IF')
print('END FUNC')" > $1/src/$2; }
mk fpA adeep.mfb; mfb fmt fpA >/dev/null 2>&1; echo "exit=$?"; head -1 fpA/src/main.mfb fpA/src/util.mfb
mk fpZ zdeep.mfb; mfb fmt fpZ >/dev/null 2>&1; echo "exit=$?"; head -1 fpZ/src/main.mfb fpZ/src/util.mfb
mk fpC adeep.mfb; mfb fmt --check fpC 2>&1 | grep -c 'Not formatted'
```

- Observed:
  - `fpA` (deep file sorts first): `exit=1`; `main.mfb` still `import io`, `util.mfb` still
    `func helper() as Integer` — **not formatted**.
  - `fpZ` (deep file sorts last): `exit=1`; `main.mfb` is `IMPORT io`, `util.mfb` is
    `FUNC helper() AS Integer` — **formatted**. Same project content, opposite outcome.
  - `fpC --check`: `0` lines of `Not formatted:` although two files are unformatted; stderr is
    only the `MFB_PARSE_BLOCK_TOO_DEEP` diagnostic and `error: '…/adeep.mfb' is nested too
    deeply to format`.
- Expected: in both `fpA` and `fpZ`, `main.mfb` and `util.mfb` formatted, `adeep.mfb`
  untouched, exit 1; under `--check`, `Not formatted: …/main.mfb` and `Not formatted: …/util.mfb`
  plus the deep-file diagnostic, exit 1.

Contrast: a single-file invocation (`mfb fmt adeep.mfb`) behaves per spec; a project whose
files are all within the cap formats every file.

## Root Cause

`src/cli/fmt.rs:format_path` — inside `for file in &files`, the `NestingTooDeep` arm does
`return Err(format!("'{}' is nested too deeply to format", …))` after rendering the
diagnostic, and the read failure uses `?` the same way, so the loop ends at the first bad
file. `selected_source_paths` returns the files in a deterministic sorted order, which is why
the surviving set depends on the bad file's name.

## Goal

- One pass over every selected file; per-file failures are diagnosed and remembered; the loop
  continues; the exit status is 1 if any file failed (or, under `--check`, differed).

### Non-goals (must NOT change)

- The cap, the diagnostic text, atomic rewrite, and single-file behavior.
- Do not downgrade the too-deep case to a warning or format the deep file partially.

## Blast Radius

- `src/cli/fmt.rs:format_path` — the `NestingTooDeep` arm and the `read_to_string` `?` — fixed by
  this bug.
- `run_fmt_command` (same file) — consumes `Result<bool, String>`; needs the "some file failed"
  signal in addition to "changed/unformatted".
- `tests/cli/cli_fmt_nesting_depth.rs` — single-file cases stay green.

## Fix Design

Collect per-file failures (`Vec<String>` or a counter) instead of returning; after the loop,
print the collected `error:` lines and return a tri-state (changed, failed) so the caller exits
1 when either `check && changed` or `failed`. Rejected: pre-scanning files for depth before
formatting any — it doubles the I/O and still leaves the read-failure path to fix.

## Phases

### Phase 1 — failing test

- [ ] Add the project-level cases to `tests/cli/cli_fmt_nesting_depth.rs` (both sort orders,
      both modes); confirm RED (good files untouched / unreported).

### Phase 2 — the fix

- [ ] Continue the loop on a per-file failure; aggregate the exit status.

### Phase 3 — validation

- [ ] `cargo test --test cli_fmt_nesting_depth`; the spec's per-file table needs no change —
      add one sentence to `mfb spec tooling fmt` stating that a per-file failure does not stop
      the run.

## Validation Plan

- Regression test(s): the Phase 1 cases.
- Runtime proof: the reproduction formats/reports the good files in both orders.
- Doc sync: `src/docs/spec/tooling/fmt` — the one sentence above.
- Landing gate: `cargo test --test cli_fmt_nesting_depth`, `cargo test fmt`.

## Summary

A `return` inside a per-file loop turns one hostile file into a silently partial format and a
false-clean `--check`; the fix is to aggregate instead of return.

## Resolution (bug-staging-62)

`format_path` now remembers per-file failures (read, nesting cap, write) and continues; the failures
come back together as the `Err` after the last file (one `error:` line each), `--check` still emits
`FMT_CHECK_FAILED` when other files differ, and the exit is 1. The write-failure arm shares the rule
(it also used `?`). Spec: `mfb spec tooling fmt` "One file's failure never ends the run".
Existing goldens expected to move: none (no golden covers `mfb fmt`; the single-file unit tests in
`src/cli/fmt/tests` still hold because a single failing file still returns that `Err`).
