# bug-1743: `mfb dbg` `breakerror` (`be any`, `be <code>`) never stops on a user `FAIL error(code, msg)`, trapped or not, while `mfb man debug breakpoints` says it stops on every newly raised error

> **Cause (coordinator, phase 46).** A user `FAIL` (`NirOp::Fail` → `emit_error_value_exit`) stores the `Error` block and branches to the error exit without calling `_mfb_rt_park_error`, the only place the debugger's `breakerror` watch looks (`src/debugger/breakpoints/errors.rs:PARK_ERROR`). Fix: make the FAIL path reach the same park point, but ONLY in builds made for the debugger (debug info on), so release code and every release-code golden stay byte-identical; if that is impossible, STOP and report which goldens would move.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (debugger misses the stop it documents)

Status: Open
Regression Test: (proposed) tests/cli/cli_dbg breakerror case: `be any` on a program whose only raise is `FAIL error(4242, …)` stops with `--[BE] … E: 4242`

Found by: bug hunt 2026-11-11 (M). The symptom was already reported informally in the
untracked `debugger-report.md` (bs25-agent-b, bs27-agent-l, bs32-agent-b1: "`be any`
stopped at an inline `toInt` raise but at neither user `FAIL`"). It was never filed.

`breakerror` stops only on errors that go through the runtime park
`_mfb_rt_park_error`: errors raised by built-ins and runtime helpers. A user
`FAIL error(<code>, <message>)` builds its `Error` value and leaves the function
through the error-value exit, which never calls the park. So `be any` and
`be <code>` run straight past every error the program itself raises. That holds
whether a `TRAP` catches the error or it ends the program. Errors the user writes
are the ones a user is most likely to want to stop on.

The user-facing man page lists what `breakerror` does not catch. The only `FAIL`
item there is "FAIL e, which raises an Error you already hold … they hand on an
error that already exists rather than raising a new one". `FAIL error(4242, "too big")`
raises a new error the program did not hold before, so by the man page it should
stop. The spec (`mfb spec tooling debugger` § breakerror) is more literal: "an error
re-raised from an `Error` value (`FAIL e`, …) which stores its block in the slot
directly". That covers every `FAIL`, because `error(...)` is itself an `Error` value,
but it does not say that every user `FAIL` is invisible either.

Correct behavior (the side I believe is right): `be any` / `be 4242` stop at a
`FAIL error(4242, …)` with `--[BE] T: 0 … F: (boom) … E: 4242`, and `show error`
shows code, message and location. If the owner decides instead that FAIL stays
unwatched, the man page and the spec must both say plainly that a user `FAIL`
(including `FAIL error(...)`) never stops `breakerror`. Today the man page implies
the opposite.

References:

- `mfb man debug breakpoints` § Stopping on an error: "breakerror (be) stops the
  program when a thread raises an error you name, at the moment it is raised", and the
  "What breakerror does not catch" list.
- `mfb spec tooling debugger` § `breakerror` (last paragraph, "Errors the watch
  cannot see").

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`, copied and signed with
`scripts/sign-debugger.sh`), macOS aarch64. `mfb init e1`, `src/main.mfb`:

```basic
IMPORT io

FUNC boom(n AS Integer) AS Integer
  IF n > 5 THEN
    FAIL error(4242, "too big")
  END IF
  RETURN n
END FUNC

FUNC safe(n AS Integer) AS Integer
  RETURN boom(n)
TRAP
  RETURN -1
END TRAP
END FUNC

FUNC main() AS Integer
  io::print("a " & toString(safe(9)))
  io::print("b " & toString(boom(9)))
  RETURN 0
END FUNC
```

```
$ mfb build --debug -O0 -q .
$ printf 'be any\nrun\nq\n' | mfb dbg build/e1.out
Launched build/e1.out as process 96723; paused before its first instruction.
DBG> be any
Stopping when a thread raises any error.
DBG> run
a -1
Thread:   0x00000000
Error:    4242
Message:  too big
Location: src/main.mfb:5:10
--[EX] Program exit (255) - type "show report" to see the performance and memory report
```

`be 4242` behaves the same. A `bp _mfb_rt_park_error` in the same session is never hit.

- Observed: no `--[BE]` stop for the trapped raise (`a -1`) or for the uncaught one
  that ends the program with status 255.
- Expected: a `--[BE] T: 0 P: … F: (boom) _mfb_fn_boom+0x… E: 4242` stop before
  `a -1` is printed, and another before the uncaught exit.

Contrast in the same shape: a built-in raise does stop. With
`FUNC boom(s AS String) AS Integer` / `RETURN toInteger(s)`, `be any` gives
`--[BE] T: 0 P: 0x00000001028348ac F: (boom) _mfb_fn_boom+0x13c E: errorCode::ErrInvalidFormat (77050003)`,
and `show error` gives the location. In that program a sibling
`FAIL error(errorCode::ErrNotFound, "nf")` in `boom2` again did not stop.

## Root Cause

- `src/debugger/breakpoints/errors.rs:PARK_ERROR`: the watch is a debugger
  breakpoint at the entry of `_mfb_rt_park_error`, the only place it looks.
- `src/codegen/engine/control/builder_control/statement_dispatch.rs`
  (`NirOp::Fail { error }` → `emit_error_value_exit`): a user `FAIL` stores the
  `Error` block in the result slot and branches to the error exit with no park
  call. In `dis boom2` the only `bl _mfb_rt_park_error` sites are the
  `_mfb_arena_alloc` out-of-memory branches (`_mfb_str_error_allocation`), not the
  FAIL path.

Fix options:
1. Make a `--debug` build's `FAIL` call a no-op hook (or the park itself, when the
   block is fresh) with the code in the argument register, and have the debugger
   watch that hook too.
2. Give the debugger a second watched symbol at the error-value exit.

Either way, keep a re-raised `FAIL e` that is already parked from stopping twice,
if that is the intended contract.

## Goal

- The repro stops twice with `E: 4242` under `be any` and under `be 4242`. `show error`
  at each stop names `src/main.mfb:5:10`.

### Non-goals (must NOT change)

- Non-`--debug` builds: no new calls or symbols.
- The built-in raise stops, which already work.

## Blast Radius

- `src/docs/man/debug/02_breakpoints.md` ("What breakerror does not catch") and
  `src/docs/spec/tooling/10_debugger.md` § `breakerror`: update with the fix.
- `PROPAGATE` and cleanup re-raises: they hand on an existing error. Out of scope.
