# bug-1903: a second `--target` or `-O` is silently accepted and the last one wins, unlike every other single-valued build flag

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (CLI parser gap)

Status: Open
Regression Test: (proposed) src/cli/build/tests/ — `parse_build_options(["--target=linux-x86_64","--target","linux-aarch64"])` and `["-O0","-O3"]` are `Err("mfb build accepts at most one …")`; same for `parse_test_options`

Found by: bug hunt 2026-11-11 (U)

`mfb build` and `mfb test` reject a repeated single-valued flag with
`mfb <cmd> accepts at most one <flag> option` (exit 2) for `--sign`, `--app`,
`--app-debug`, `--debug`, `--config`, `-q`/`-v` and the `[location]` positional. The two
flags they share through `parse_common_option` — `--target` and `-O`/`--optimize` —
are the exception: a second occurrence overwrites the first with no diagnostic. A
script that appends `--target linux-aarch64` to a command line that already carries
`--target=linux-x86_64` (or `-O3` after `-O0`) builds for whichever came last, writes
the same `build/<name>-glibc.out` / `-musl.out` names either way, and exits 0, so the
wrong architecture is not visible from the output line.

**Correct behavior:** a second `--target` (either spelling) is
`mfb <cmd> accepts at most one --target option`, and a second `-O` level is
`mfb <cmd> accepts at most one -O option`, exit 2, matching the sibling flags.

References:

- `./mfb spec tooling cli-reference` build flags table: `--sign`, `--app`,
  `--app-debug`, `--debug`, `--config` are each "at most one"; `--target os-arch` and
  `-O <0..3>` carry no such clause and no last-wins rule either, so the duplicate's
  meaning is unspecified. The convention every other single-valued flag follows is the
  intended contract (owner may instead choose to document last-wins; then the spec
  must say so).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64, `h` from
`mfb init h`:

```
mfb build -q --target=linux-x86_64 --target linux-aarch64 h; echo rc=$?; file h/build/*
mfb build -q -O0 -O3 h; echo rc=$?
mfb test --target linux-x86_64 --target linux-aarch64 h; echo rc=$?
mfb build -q --config release --config release h
```

- Observed:
  ```
  Wrote executable to h/build/h-glibc.out
  Wrote executable to h/build/h-musl.out
  rc=0
  h/build/h-glibc.out: ELF 64-bit LSB shared object, ARM aarch64, ...
  h/build/h-musl.out:  ELF 64-bit LSB shared object, ARM aarch64, ...
  Wrote executable to h/build/h.out
  rc=0
  Wrote test executable to h/build/h-glibc.out
  Wrote test executable to h/build/h-musl.out
  rc=0
  error: mfb build accepts at most one --config option
  ```
- Expected: the first three are `accepts at most one …` usage errors (exit 2), like
  the `--config` contrast on the last line.

## Root Cause

`src/cli/build/options.rs:parse_common_option` assigns `*target = Some(…)` and the
`-O` level unconditionally; it never checks whether `target` is already `Some` or the
level was already set. `parse_build_options` / `parse_test_options` keep their own
duplicate checks for the other flags but delegate these two.

## Goal

- Both spellings of each flag count toward one occurrence; a second is rejected, in
  `mfb build` and `mfb test`.

### Non-goals (must NOT change)

- Single occurrences in every spelling (`--target x`, `--target=x`, `-target x`,
  `-O 2`, `-O2`, `-O=2`, `--optimize 2`, `--optimize=2`).

## Blast Radius

- `src/cli/build/options.rs:parse_common_option` — fixed; it is the single parser for
  both commands.
- `mfb audit` / `mfb fmt` — do not take `--target`; unaffected.
