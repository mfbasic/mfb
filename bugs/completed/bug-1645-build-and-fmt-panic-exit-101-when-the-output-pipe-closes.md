# bug-1645: `mfb build` and `mfb fmt` panic (exit 101, "failed printing to stdout: Broken pipe") when their output reader closes early — `mfb fmt <project> | head -n1` leaves most files unformatted

> **Cause (coordinator, phase 43).** `println!`/`eprintln!` in `mfb fmt` (`format_path`), `mfb build` (`Wrote …`, phase/codegen reporter) and `rules::report_suppressed_diagnostics`/`show_general_diagnostic` panic on EPIPE; bug-787 fixed only `spec` (and `man` has its own helper). Fix: one shared fallible-write helper used by `spec`, `man`, `fmt`, `build` and `rules`, so a closed output never aborts work or changes the exit code (other write errors stay errors).

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (internal error reaches the user; a formatting run is cut short by its progress chatter)

Status: Fixed (bug-staging-62)
Regression Test: `tests/cli/cli_closed_output.rs` (fmt and build, closed stdout and stderr), modelled on `tests/cli/cli_spec_closed_stdout.rs` (bug-787): closed-reader stdout and stderr for `build` (diagnostics and `Wrote …`) and `fmt` (`Formatted …`); every source file is still rewritten; exit is the command's normal code

Found by: bug hunt 2026-11-11 (H)

bug-787 made `mfb spec` tolerate a closed output pipe ("a broken pipe ends the output quietly",
`src/cli/spec.rs`), matching `mfb man` (`src/cli/man.rs:1117`: "`println!` would panic on the
broken pipe"), and `mfb spec tooling cli-reference` records both as "0 ok (also a closed output
pipe)". The other commands still use `println!`/`eprintln!` for their progress and summary
lines, which panic on `EPIPE`:

- `mfb build`: `println!("Wrote executable to …")` (`src/cli/build/mod.rs:716` and the sibling
  `Wrote …` lines), `eprintln!("Building …")` / `phase …` / `codegen: …` (reporter, same file),
  `rules::report_suppressed_diagnostics` (`eprintln!`, `src/rules/mod.rs`), and
  `rules::show_general_diagnostic` (`eprintln!`). A `mfb build 2>&1 | head -n 5` on a project
  with many diagnostics exits 101 with a Rust panic instead of 1.
- `mfb fmt`: `println!("Formatted {}")` per file (`src/cli/fmt.rs:145`) sits inside the per-file
  loop, so the panic aborts the loop: the remaining files are **not formatted**. A user who
  pipes the (long) `Formatted …` listing through `head`, `less -F`, or a logger that exits
  early gets a half-formatted project and exit 101.

The located-diagnostic renderer itself already ignores write errors (`let _ = writeln!(…)` in
`rules::show_diagnostic`), so the panics come only from the progress/summary prints.

The correct behavior a fix produces: a closed stdout/stderr never aborts a command's work or
changes its exit code — `fmt` rewrites every file it would have rewritten, `build` finishes and
exits 0/1 as the build dictates — exactly the quiet-EPIPE handling `man`/`spec` have.

References:

- `mfb spec tooling cli-reference` "Commands and Exit Codes" — `build`: "0 ok; 2 bad flags; 1
  build failed"; `fmt`: "0 ok; 2 bad flags; 1 not-formatted (--check) or error". 101 is not a
  documented exit code of any command.
- `mfb spec tooling fmt` "Behavior and exit codes" — per-file rewrite; nothing about the listing
  being load-bearing.
- `bugs/completed/bug-787-spec-output-panics-on-broken-pipe.md` — the same defect fixed for
  `spec` only ("Other output failures must remain errors").

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb`), macOS aarch64 (zsh; `pipestatus`).

`fmt`:

```
mfb init fp4
for f in a b c d e f g h; do printf 'func %s() as Integer\nreturn 1\nend func\n' $f > fp4/src/$f.mfb; done
printf 'import io\nfunc main() as Nothing\nio::print("a")\nend func\n' > fp4/src/main.mfb
mfb fmt fp4 | head -n1; echo "exit=${pipestatus[1]}"
grep -l '^func' fp4/src/*.mfb | wc -l; grep -l '^FUNC' fp4/src/*.mfb | wc -l
```

- Observed:
  ```
  Formatted /private/tmp/…/fp4/src/a.mfb

  thread 'mfb' (…) panicked at …/library/std/src/io/stdio.rs:1165:9:
  failed printing to stdout: Broken pipe (os error 32)
  note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
  exit=101
         7
         2
  ```
  7 of 9 files still lowercase; only `a.mfb` and `b.mfb` were rewritten.
- Expected: all 9 files formatted, exit 0, no panic text.

`build` (stderr reader closes; project `pdeep` holds the 500-deep parenthesis file from
bug-1640, i.e. >100 diagnostics):

```
mfb build -q pdeep 2>&1 | head -n1 >/dev/null; echo "exit=${pipestatus[1]}"
```

- Observed: `exit=101` (twice in a row).
- Expected: `exit=1`.

Contrast (same binary): `mfb spec tooling | head -n1` → exit 0; `mfb man io | head -n1` → exit 0;
`mfb audit pa | head -n1` and `mfb audit --format json pa | head -n1` → exit 0 (audit already
writes through a fallible writer); a *closed* descriptor (`mfb build -q pv >&-`) → exit 0, so
only the broken-pipe (`EPIPE`) path is affected.

## Root Cause

`println!`/`eprintln!` panic on any write error (`std::io::stdio` "failed printing to stdout").
`src/cli/fmt.rs:format_path` (lines 141–159), `src/cli/build/mod.rs` (`Wrote …`, `Building …`,
`phase …`, `codegen: …`), `src/rules/mod.rs:report_suppressed_diagnostics` and
`show_general_diagnostic` use them. bug-787's fix introduced a fallible-write helper in
`src/cli/spec.rs` (and `man.rs` has its own) but did not retrofit the other commands.

## Goal

- No command panics on `EPIPE`; `fmt`'s rewrite loop and `build`'s pipeline run to completion
  regardless of the state of stdout/stderr; exit codes stay as specified.

### Non-goals (must NOT change)

- Non-`EPIPE` write failures remain errors where the spec says so (bug-787's rule).
- Output text and ordering.

## Blast Radius

(`grep -rn 'println!\|eprintln!' src/cli --include='*.rs'`)

- `src/cli/fmt.rs` — fixed by this bug (the listing lines; the `error:` lines too).
- `src/cli/build/mod.rs` progress/`Wrote` lines, `src/rules/mod.rs:report_suppressed_diagnostics`,
  `show_general_diagnostic` — fixed by this bug.
- `src/cli/spec.rs`, `src/cli/man.rs` — already quiet; unaffected.
- `mfb test` — the pass/fail tree is printed by the child test executable; a closed reader gives
  the child `EPIPE` and `mfb test` adopts its non-zero exit (observed exit 1, no panic) — out of
  scope here.

## Fix Design

One shared helper (e.g. `cli::out::println`/`eprintln` wrapping `writeln!` on a locked handle,
ignoring `ErrorKind::BrokenPipe`, as `man.rs` does) used by every command's progress and summary
print. Rejected: `signal(SIGPIPE, SIG_DFL)` at startup — it would kill `fmt` mid-rewrite, the
very outcome to avoid, and does nothing for a closed stderr.

## Phases

### Phase 1 — failing tests

- [ ] Closed-reader tests for `build` (stderr with many diagnostics; stdout with `Wrote`) and
      `fmt` (project with ≥3 files; assert every file rewritten); confirm RED (exit 101).

### Phase 2 — the fix

- [ ] Introduce the helper; replace the `println!`/`eprintln!` sites listed above.

### Phase 3 — validation

- [ ] `cargo test --test cli_spec_closed_stdout` still green; new tests green; `.testrun` and
      `build.log` goldens unchanged (output text is identical).

## Validation Plan

- Regression test(s): Phase 1.
- Runtime proof: the two reproductions exit 0/1 with no panic text and all files formatted.
- Doc sync: `mfb spec tooling cli-reference` — extend the "also a closed output pipe" note to
  `build`/`fmt` (or state it once for every command).
- Landing gate: `cargo test --test cli_fmt_nesting_depth --test cli_spec_closed_stdout` plus the
  new tests.

## Summary

The same `println!`-on-`EPIPE` panic bug-787 fixed for `spec` remains in `build` and `fmt`; for
`fmt` it is not cosmetic because the panic lands inside the rewrite loop.

## Resolution (bug-staging-62)

New `src/out.rs` (`#[macro_use]`, declared first in `main.rs`): `tolerate_closed_pipe` (BrokenPipe is
success, any other error passes through) plus `out_println!`/`out_print!`/`err_println!`/`err_print!`
macros that replace every `println!`/`eprintln!`/`print!`/`eprint!` under `src/cli/**` and in
`src/rules/mod.rs` (non-test files), so the rule holds for every command, not only build/fmt.
`cli::spec::output_spec` and `cli::man::print_markdown` now call the same `tolerate_closed_pipe`.
A non-EPIPE stdout failure prints `error: failed writing output: ...` to stderr and exits 1 (the `mfb man`
behavior); a non-EPIPE stderr failure exits 1 silently. Spec: `mfb spec tooling cli-reference`
"A closed output pipe is never a failure of any command".
Existing goldens expected to move: none (output text and order are unchanged; the macros write the same bytes).
Unit tests that call printing functions under the harness now write to the real stdout instead of the harness capture
(noise only; the harness capture hooks `print!`, not `io::stdout()`).
