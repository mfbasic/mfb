# bug-1621: `process::spawn` with a `cwd` it cannot enter runs the child anyway, in the parent's directory; env names `setenv` refuses are dropped silently

> **Cause (coordinator, phase 25).** Rule: `process::spawn` reports a child it could not set up as `ErrSpawnFailed` through the self-pipe (the existing exec-failure path), and refuses invalid arguments with `ErrInvalidArgument` before acting.
> Place: `src/codegen/builtins/process/gen_unix/spawn.rs:emit_spawn_tail` (child: `chdir` result ignored, "best-effort" comment) and `emit_child_apply_env` (each `setenv` result ignored); no parent-side key validation.
> Fix: a failing `chdir` takes the exec-failure path (errno to the self-pipe, `_exit`); env keys that are empty or contain `=` raise `ErrInvalidArgument` in the parent before fork (one validation shared by Unix and Windows). An empty `cwd` still inherits.
> Deletes: the "best-effort" comment and the discarded results.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: HIGH
Class: Correctness (silent wrong working directory / environment for a child)

Status: Open
Regression Test: (proposed) tests/rt-behavior/process/spawn-bad-cwd-fails-rt
Found by: bug hunt 2026-11-11 (G)

The four-argument `process::spawn(args, cwd, env, envReplace)` applies `cwd` and `env` in
the fork child before `execvp`, and ignores both results. When `chdir(cwd)` fails — the
directory does not exist, is a file, or may not be searched — the child still execs and
runs in the **parent's** working directory, with no error anywhere. A program that spawns
`["rm", "-rf", "build"]` or `["git", "clean", "-fdx"]` in a computed directory that turns
out not to exist runs it against whatever directory the parent happens to be in.

The same "best-effort" treatment covers the environment: a map key `setenv` refuses (an
empty name, or one containing `=`) is dropped without a trace, so with `envReplace = TRUE`
the child silently runs with fewer variables than the caller passed.

**Correct behavior:** a `cwd` the child cannot enter makes `process::spawn` raise
`ErrSpawnFailed` (no child program runs), the same route an exec failure takes today; an
environment entry the host cannot represent raises (`ErrInvalidArgument` before forking,
matching `os::setEnv`, which already rejects an empty name or one with `=`).

References:

- `mfb man process spawn` — `cwd`: "The working directory to switch to before running the
  child"; "an exec failure in the child … is reported back to the parent over a
  close-on-exec self-pipe and surfaces as ErrSpawnFailed, not as a silently running child."
- `mfb man os setEnv` — "A name that is empty or contains = is rejected with
  ErrInvalidArgument, since the host uses = to separate a name from its value."
- On Windows the same call hands `cwd` to `CreateProcessW` as `lpCurrentDirectory`, which
  fails the whole spawn for a bad directory (by reading
  `src/codegen/builtins/process/gen_windows/environment.rs:emit_win_build_cwd`; not
  measured) — so the Unix result also disagrees with the other platform.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb`), macOS aarch64, run from
`/tmp/bughunt/sys/work` (contains a regular file `d/file` and a mode-000 directory
`noperm`):

```
IMPORT io
IMPORT process

FUNC main() AS Nothing
  LET env AS Map OF String TO String = Map OF String TO String {}
  FOR EACH dir IN ["/no/such/dir", "d/file", "noperm"]
    RES p = process::spawn(["pwd"], dir, env, FALSE) TRAP(e)
      io::print("spawn cwd raised " & toString(e.code))
      RECOVER process::shell("echo '<none>'")
    END TRAP
    io::write("cwd " & dir & " -> " & process::receive(p))
  NEXT
END FUNC
```

- Observed:
  ```
  cwd /no/such/dir -> /tmp/bughunt/sys/work
  cwd d/file -> /tmp/bughunt/sys/work
  cwd noperm -> /tmp/bughunt/sys/work
  ```
- Expected: `spawn cwd raised 77080001` three times (then `cwd … -> <none>`).

Environment half:

```
LET e2 AS Map OF String TO String = Map OF String TO String { "A=B" := "1" }
RES p2 = process::spawn(["/usr/bin/env"], "", e2, TRUE)
' and the same with { "" := "2" }
```

- Observed: `/usr/bin/env` prints nothing and exits 0 (the one entry was dropped); a
  control map `{ "Y" := "2" }` prints `Y=2`.
- Expected: `ErrInvalidArgument` from `process::spawn`.

Contrast: a valid `cwd` (`"d"`) works (`/private/tmp/bughunt/sys/work/d`); a missing
program (`["/no/such/prog"]`) correctly raises `77080001`.

## Root Cause

`src/codegen/builtins/process/gen_unix/spawn.rs:emit_spawn_tail` — the child-side block
is commented "A chdir/env failure is best-effort: the subsequent execvp still runs and any
real failure surfaces via the self-pipe as ErrSpawnFailed." The `chdir` call's return
value is never tested, so `execvp` succeeds in the inherited directory and the self-pipe
sees nothing. `emit_child_apply_env` likewise discards each `setenv` result, and nothing on
the parent side validates the map keys before forking.

## Goal

- `chdir` failure in the fork child writes its errno to the self-pipe and `_exit`s, so the
  parent raises `ErrSpawnFailed` and no program runs.
- A map key that is empty or contains `=` raises `ErrInvalidArgument` before the fork
  (Unix and Windows alike).

### Non-goals (must NOT change)

- An empty `cwd` still means "inherit the parent's directory".
- Merge/replace semantics and Windows case-folding of names.

## Blast Radius

- `gen_unix/spawn.rs:emit_spawn_tail` (`chdir`) and `emit_child_apply_env` (`setenv`) —
  fixed by this bug.
- `process::shell` — takes no cwd/env; unaffected.
- `gen_windows/environment.rs:emit_win_build_env_block` — check whether it skips or keeps
  an `=`-bearing / empty key (not measured).

## Validation Plan

- Regression test: the three-directory program above plus the two env maps, expecting
  `77080001` / `77050002`.
- Doc sync: `mfb man process spawn` — state that an unusable `cwd` raises `ErrSpawnFailed`
  and an invalid env name raises `ErrInvalidArgument` (add it to the errors table).
