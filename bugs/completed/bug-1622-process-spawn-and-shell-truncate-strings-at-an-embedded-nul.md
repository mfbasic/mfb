# bug-1622: `process::spawn` / `process::shell` silently truncate an argument, command, `cwd` or env value at an embedded NUL

> **Cause (coordinator, phase 35).** Rule: `process::spawn`/`shell` pass exactly the String they were given or fail: a NUL cannot be represented in a C string, so an argv entry, command, `cwd` or env value containing one is `ErrInvalidArgument` (bug-1621's `ErrInvalidArgument` for an unrepresentable env name is the sibling), never silently truncated.
> Place: `src/codegen/builtins/process/gen_unix/spawn.rs:emit_copy_to_cstring` copies `len` bytes and appends a NUL without scanning; `func_spawn.rs` and `gen_unix/spawn.rs` build argv and the cwd through it, `func_shell.rs:lower_process_shell_helper_posix` copies the `sh -c` operand with its own inline loop, and the env builder (bug-1608's parent-side build) passes the map Strings.
> Fix: ONE NUL check in the parent before anything is built, over every String that becomes a C string (argv entries, command, cwd, env values), raising `ErrInvalidArgument` with the existing wording style; the Windows builders (UTF-16 `CreateProcessW`) are checked by the same pre-scan if they share the parent-side entry. Document in `mfb man process spawn`/`shell` and the spec.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (silent truncation of what the child runs)

Status: Fixed (bug-staging-54, agent A)
Regression Test: tests/runtime/rt_process_spawn_embedded_nul.rs `an_embedded_nul_in_any_spawned_string_is_an_invalid_argument` (shell command, an argument, the program name, cwd, env value, env name: each 77050002; a clean spawn still runs)
Found by: bug hunt 2026-11-11 (G)

MFBASIC Strings carry explicit lengths and may hold `\0`. The process package copies each
argv element, the shell command line, the `cwd` and each env name/value into a C string
and hands it to the host, which stops at the first NUL — so the child receives a shorter
string than the program passed, and the call reports success. For `process::shell` that
changes *which commands run*: `"echo kept\0; echo dropped"` runs only `echo kept`. For a
`cwd` of `"d\0junk"` the child runs in `d`.

`fs` rejects exactly this input (`fs::open`/`openFile` raise `ErrInvalidArgument` for an
embedded NUL, `mfb man fs`: "A path that names something on disk must be non-empty and
contain no NUL character; otherwise the call raises ErrInvalidArgument"), and
`mfb spec language lexical-structure` says the NUL boundary behavior is member-specific.
`process` has no documented boundary at all, and its man page promises the opposite of
truncation.

**Correct behavior:** an embedded NUL in any argv element, the shell command, `cwd`, or an
env name/value raises `ErrInvalidArgument` before anything is spawned.

References:

- `mfb man process spawn` — "the remaining elements are passed as the child's arguments
  verbatim … an argument that contains spaces or shell metacharacters reaches the program
  as one literal argument."
- `mfb spec language lexical-structure` (§ string NUL boundary, `02_lexical-structure.md`).
- Note: `mfb spec stdlib os` documents NUL truncation for `os::setEnv`/`getEnv` names and
  values as the intended contract there; this bug does not cover `os`.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb`), macOS aarch64:

```
IMPORT io
IMPORT process

FUNC main() AS Nothing
  RES p = process::shell("echo kept\0; echo dropped")
  io::write("shell -> " & process::receive(p))
  process::receive(p) TRAP(e)
    io::print("then end of output " & toString(e.code))
    RECOVER ""
  END TRAP
  RES q = process::spawn(["printf", "[%s]\\n", "a\0b", "c"])
  io::write("spawn -> " & process::receive(q))
  io::write("spawn -> " & process::receive(q))
END FUNC
```

- Observed:
  ```
  shell -> kept
  then end of output 77030004
  spawn -> [a]
  spawn -> [c]
  ```
- Expected: `process::shell` raises `ErrInvalidArgument` (77050002); so does
  `process::spawn`.

Same truncation measured for the four-argument form: `cwd = "d\0junk"` → child `pwd`
prints `/private/tmp/bughunt/sys/work/d`; env `{ "Z" := "a\0b" }` with `envReplace = TRUE`
→ `/usr/bin/env` prints `Z=a`.

## Root Cause

`src/codegen/builtins/process/gen_unix/spawn.rs:emit_copy_to_cstring` copies `len` bytes
and appends a NUL without scanning for an interior NUL; `func_spawn.rs` and
`gen_unix/spawn.rs` build argv and the cwd string through it, and
`func_shell.rs:lower_process_shell_helper_posix` copies the `sh -c` operand with its own inline
byte loop (same shape, no NUL scan), and `emit_child_apply_env`
passes the map's String bytes to `setenv`. No caller checks for `\0`. (The Windows builders
convert to UTF-16 for `CreateProcessW`; whether they stop at the NUL was not measured.)

## Goal

- Each of the four inputs is scanned for `\0` in the parent before forking; a hit raises
  `ErrInvalidArgument`, nothing is spawned and no fds leak.

### Non-goals (must NOT change)

- `os::setEnv`/`os::getEnv` NUL behavior (separately documented in the os spec).
- Strings without NUL are passed exactly as today.

## Blast Radius

- `process::spawn` (both overloads), `process::shell` — fixed by this bug.
- `process::send` / `sendBytes` — write by length over a pipe; NUL is data there, not
  affected.

## Validation Plan

- Regression test: the program above expecting `77050002` for each case, plus the cwd and
  env variants.
- Doc sync: `mfb man process spawn` / `shell` — add the NUL rule and `ErrInvalidArgument`
  row; `mfb spec language lexical-structure` NUL-boundary sentence lists `process` with
  `fs`.

## Fix

One rule, one pre-scan, in `src/codegen/builtins/process/gen_shared.rs`, run first
thing in every spawn body before anything is allocated, built or forked (so nothing
leaks): every String that becomes a C string for the child is checked for NUL and a
hit is `ErrInvalidArgument`.

- `emit_reject_nul_in_list` — the argv `List OF String` (program name and every
  argument): `process::spawn` (both overloads).
- `emit_reject_nul_in_string` — one `String`: the `spawn` working directory and the
  `shell` command line.
- `emit_validate_env_map` (bug-1621's `emit_validate_env_names`, renamed now that it
  checks values too) — a name that is empty, holds `=` or holds NUL, and a value that
  holds NUL.
- All share `emit_branch_on_nul_byte`. They make no call and take plain registers, so
  the Windows arms (no vregs) run the same walks with `mfb_arg(0..4)` — the POSIX
  (`func_spawn.rs`/`func_shell.rs` `_posix`) and Windows (`lower_process_spawn_helper_win`,
  `lower_process_shell_helper_win`) entries call the same helpers.

`process::shell` now declares `ErrInvalidArgument` (it had no invalid-argument exit
before). Docs: `mfb man process spawn` and `mfb man process shell` state the rule;
`mfb spec language lexical-structure` (NUL boundary) lists `process` beside `fs`;
`mfb spec stdlib os` no longer says a spawn env key/value is "its bytes up to the
first NUL".

Measured: `/tmp/bs54a/nul` probe (the test's program) at the base commit printed
`shell ran kept`, `argv ran [a][c]`, `program ran x`, `cwd ran /private/tmp`,
`env value ran Z=a`, `env name ran Z=v` (the RED test, `cargo test --release --test
rt_process_spawn_embedded_nul`, failed with exactly that list); after: six
`... 77050002` lines and `clean ran no nul here` (macOS). Windows: compile-tested only
(`mfb build --target windows-x86_64` of the probe, and its `-ncode` carries the
`*_argv_nul_*`/`*_cwd_nul_*`/`*_cmd_nul_*`/`*_envvalue_nul_*` walks in `spawn`,
`spawnEnv` and `shell`); not run on box 206 (not a platform-specific bug).

### Goldens expected to move (the coordinator proves and regenerates)

- Every `.ncode`/`.ncodesum` (all five targets) of a program that links
  `_mfb_rt_process_process_spawn`, `_spawnEnv` or `_shell`: the pre-scan walks at the
  top of each body, `shell`'s new `ErrInvalidArgument` exit, and the extra NUL compare
  in the env-name walk.
- Any golden that renders `process::shell`'s declared errors (a man/registry dump):
  `ErrInvalidArgument` added (guess; not located).
