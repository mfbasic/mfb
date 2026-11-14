# bug-1928: `mfb dbg` `be any` stops a worker's error only once when the caller's `thread::waitFor` has an inline `TRAP`; the docs promise a second stop in the waiting thread, which happens under a function-level `TRAP` or none

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (debugger misses a stop it documents)

Status: Open
Regression Test: (proposed) tests/cli/cli_dbg breakerror case: `LET r = thread::waitFor(t) TRAP(e) … END TRAP` on a failing worker stops twice under `be any`: `T: 1` in the worker, then `T: 0` in the waiting function

Found by: bug hunt 2026-11-11 (e4)

`mfb man debug breakpoints` (What breakerror does not catch): "An error a thread started
with `thread::start` raises stops once in that thread, and again in the thread that
receives it from `thread::waitFor`." The spec says it the same way: "A worker's error that
`thread::waitFor` passes to its caller is parked twice — by the worker and again in the
caller — so it stops twice."

That holds when the `waitFor` is under a function-level `TRAP` or no `TRAP`. With an inline
`TRAP` on the `waitFor`, the caller never parks the error. The inline handler gets the
worker's error as a loose error, so `be any` stops only once, in the worker, and the
handler runs with no stop in the waiting thread.

Correct behavior (the side I believe is right, since the docs state it and the other two
shapes do it): the inline-trapped `waitFor` stops a second time, in the waiting function,
before the handler runs. Otherwise, if the owner decides the inline form stays unwatched,
the man page and the spec must say so.

References:

- `mfb man debug breakpoints` § What breakerror does not catch ("An error from another thread").
- `mfb spec tooling debugger` § `breakerror`, last paragraph.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, copied and signed with
`scripts/sign-debugger.sh`), macOS aarch64. Project `p9`, `src/main.mfb`:

```basic
IMPORT io
IMPORT thread

ISOLATED FUNC worker(w AS ThreadWorker OF Nothing TO Integer, s AS String) AS Integer
  RETURN toInteger(s) + 1
END FUNC

FUNC waitIt() AS Integer
  RES a AS Thread OF Nothing TO Integer = thread::start(worker, "zz")
  RETURN thread::waitFor(a)
TRAP(e)
  io::print("func trap " & toString(e.code))
  RETURN -2
END TRAP
END FUNC

FUNC waitInline() AS Integer
  RES a AS Thread OF Nothing TO Integer = thread::start(worker, "yy")
  LET r = thread::waitFor(a) TRAP(e)
    io::print("inline trap " & toString(e.code))
    RECOVER -3
  END TRAP
  RETURN r
END FUNC

FUNC main() AS Integer
  io::print(toString(waitIt()))
  io::print(toString(waitInline()))
  RETURN 0
END FUNC
```

```
$ mfb build --debug -O0 -q .
$ printf 'be any\nrun\nrun\nrun\nrun\nq\n' | mfb dbg build/p9.out   (worker banners on stderr left out)
DBG> be any
Stopping when a thread raises any error.
DBG> run
--[BE] T: 1 P: 0x0000000104a609f4 F: (worker) _mfb_fn_worker+0x140 E: errorCode::ErrInvalidFormat (77050003)
DBG> run
--[BE] T: 0 P: 0x0000000104a61968 F: (waitIt) _mfb_fn_waitIt+0xe78 E: errorCode::ErrInvalidFormat (77050003)
DBG> run
func trap 77050003
-2
--[BE] T: 1 P: 0x0000000104a609f4 F: (worker) _mfb_fn_worker+0x140 E: errorCode::ErrInvalidFormat (77050003)
DBG> run
inline trap 77050003
-3
--[EX] Program exit (0) - type "show report" to see the performance and memory report
```

- Observed: `waitIt` (function `TRAP`) stops twice, in the worker and then in `waitIt`.
  `waitInline` (inline `TRAP`) stops only in the worker.
- Expected: a fourth stop, `--[BE] T: 0 … F: (waitInline) … E: errorCode::ErrInvalidFormat (77050003)`,
  before `inline trap 77050003` is printed.

`bp _mfb_rt_park_error` in place of `be any` confirms it. The inline-trapped `waitFor` in
`p7` reaches the park once (T: 1). The untrapped `waitFor` in `p8` reaches it twice
(T: 1 from `worker`, T: 0 from `main+912`).

## Root Cause

- Untrapped and function-`TRAP` path: `src/codegen/engine/builder/builder_emit_helpers.rs`
  (the `target == "thread.waitFor"` branch) calls
  `src/codegen/error/emission/builder_error_emission.rs:emit_finalize_worker_error_source`,
  which ends in `emit_park_error_call(ParkedErrorSource::WorkerArenaCopy)`. That is the
  caller's park the debugger sees.
- Inline-`TRAP` path: `src/codegen/memory/arena/builder_arena_transfer/result.rs`
  (`materialize_current_result` with `worker_error_source`) turns every non-`Ok` tag into
  the loose `RESULT_ERR_TAG` and goes to the inline handler's wrap with no park, so
  `_mfb_rt_park_error` is never called in the waiting thread.

## Goal

- The repro prints a `--[BE] T: 0 … F: (waitInline)` stop before `inline trap 77050003`.

### Non-goals (must NOT change)

- The handler's `e` (code, message, location) and the program's output.
- The bug-841 `os::exit` pass-through that the inline path checks first.

## Blast Radius

- Other inline-`TRAP` shapes that wrap a loose error without parking it. Not searched
  beyond `waitFor`. A `toInteger` raise under an inline `TRAP` does stop (`p3`, `conv`),
  because the helper parks it itself.
