# bug-1927: `mfb dbg` `be` stops twice for one `ErrStackOverflow` (first with `Location: src/main.mfb:0:0`, then inside `_mfb_rt_restamp_parked_error`), and stops a `LINK` failure inside `_mfb_rt_locate_error` instead of the function that raised it

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: LOW
Class: Correctness (debugger reports one raise twice, and at the wrong place)

Status: Open
Regression Test: (proposed) tests/cli/cli_dbg breakerror case: unbounded recursion under `be any` stops exactly once, in the user function, and `show error` there names the call site (not `0:0`); a failing `LINK` call stops with `F:` naming the MFBASIC caller

Found by: bug hunt 2026-11-11 (e4)

The bug-838 fix added `_mfb_rt_locate_error`. When an error reaches a call site with no
location (`ErrStackOverflow` from a callee's entry check, a `LINK` thunk's failure), the
call site gives it its own line and column. To do that, the helper parks the error again:
it calls `_mfb_rt_restamp_parked_error` for an already-parked block, or parks a loose one
itself. `breakerror` watches the park (`_mfb_rt_park_error`), so it sees these re-parks as
new raises:

1. **Stack overflow: two stops for one raise.** The first stop is at the overflow, in
   `deep`, and `show error` there says `Location: src/main.mfb:0:0`. The second `run`
   stops again with the same code at `F: _mfb_rt_restamp_parked_error+0x3c`, a runtime
   helper. Only there does `show error` give the real location `src/main.mfb:7:14`.
2. **`LINK` failure: the stop is in a runtime helper.** A `SUCCESS_ON` failure stops at
   `F: _mfb_rt_locate_error+0xa8`, with `bt` frame #0 in the helper. The MFBASIC function
   that made the failing call is frame #1.

`mfb man debug breakpoints`: breakerror "stops the program when a thread raises an error
you name, at the moment it is raised: the thread is back in the function that raised it,
and no TRAP has run yet". It lists the cases breakerror does not catch or catches
differently, and neither case is among them. `mfb man debug inspecting`: `show error`
shows "where in your source it was raised".

Correct behavior: one stop per raise. The stop is in the MFBASIC function where the error
surfaces: `deep` for the overflow (the caller whose call could not complete), and the
function holding the `LINK` call. `show error` at that stop gives the location the program
reports (`src/main.mfb:7:14`). The located re-park is not a second raise.

References:

- `mfb man debug breakpoints` § Stopping on an error, § What breakerror does not catch.
- `mfb spec tooling debugger` § `breakerror` ("for a watched one it writes a second
  breakpoint of its own at the thread's lr and runs until that thread reaches it — back in
  the raising function").
- bugs/completed/bug-838-stack-overflow-error-source-line-zero.md (introduced
  `_mfb_rt_locate_error`; owner decision: the error takes the location of the call that
  propagated it).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, copied and signed with
`scripts/sign-debugger.sh`), macOS aarch64.

Case 1, project `p11`, `src/main.mfb`:

```basic
IMPORT io

FUNC deep(n AS Integer) AS Integer
  IF n = 0 THEN
    RETURN 0
  END IF
  RETURN 1 + deep(n - 1)
END FUNC

FUNC main() AS Integer
  io::print(toString(deep(100)))
  io::print(toString(deep(100000000)))
  RETURN 0
END FUNC
```

```
$ mfb build --debug -O0 -q .
$ printf 'be any\nrun\nshow error\nrun\nshow error\nbt 3\nq\n' | mfb dbg build/p11.out
DBG> be any
Stopping when a thread raises any error.
DBG> run
100
--[BE] T: 0 P: 0x00000001022bc870 F: (deep) _mfb_fn_deep+0x100 E: errorCode::ErrStackOverflow (77010002)
DBG> show error
Thread 0's error in flight (the Error at 0x00000070016a0000):
Code: 77010002 (errorCode::ErrStackOverflow)
Message: "The call depth exceeded the thread\'s stack. …"
Location: src/main.mfb:0:0
DBG> run
--[BE] T: 0 P: 0x00000001022c6588 F: _mfb_rt_restamp_parked_error+0x3c E: errorCode::ErrStackOverflow (77010002)
DBG> show error
Thread 0's error in flight (the Error at 0x00000070016a01e0):
Code: 77010002 (errorCode::ErrStackOverflow)
Message: "…"
Location: src/main.mfb:7:14
DBG> bt 3
* thread #0, task = 'MFB Main'
  * frame #0: 0x00000001022c6588 p11.out`_mfb_rt_restamp_parked_error + 60
    frame #1: 0x00000001022c6510 p11.out`_mfb_rt_locate_error + 120
    frame #2: 0x00000001022bc80c p11.out`deep + 156
```

The program run on its own reports `Location: src/main.mfb:7:14`.

Case 2: `tests/rt-behavior/native/native-link-error-source-rt` copied to `p13` (a `LINK`
`nanosleep` wrapper with `SUCCESS_ON status = 0`, called with `-1`):

```
DBG> be any
DBG> run
--[BE] T: 0 P: 0x0000000102d240e8 F: _mfb_rt_locate_error+0xa8 E: errorCode::ErrNativeBindingCallFailed (77030008)
DBG> bt
* thread #0, task = 'MFB Main'
  * frame #0: 0x0000000102d240e8 native_link_error_source_rt.out`_mfb_rt_locate_error + 168
    frame #1: 0x0000000102d189c0 native_link_error_source_rt.out`main + 264
    frame #2: 0x0000000102d186f8 native_link_error_source_rt.out`_main + 568
```

- Observed: case 1 stops twice, the first time with location `0:0`. Both cases stop with
  `F:` in a runtime helper.
- Expected: one `--[BE] … F: (deep) _mfb_fn_deep+0x…` stop with `Location:
  src/main.mfb:7:14`. For case 2, `F: (main) _mfb_fn_main+0x…` with `Location:
  src/main.mfb:36:11`.

Contrast: a built-in raise (`toInteger("zz")`, in `p3`) stops once, in the user function,
with the right location (`--[BE] … F: (conv) _mfb_fn_conv+0x158`, `Location: src/main.mfb:4:11`).

## Root Cause

- `src/codegen/error/emission/builder_error_emission/locate.rs:emit_locate_error_body`:
  for a parked block with line 0 it calls `_mfb_rt_restamp_parked_error`
  (`src/codegen/error/emission/fail_status.rs:lower_restamp_parked_error_helper`), which
  parks a new block through `_mfb_rt_park_error`. For a loose error it parks it there.
  Either way the park's caller, the `lr` breakerror runs back to, is a runtime helper.
- `src/debugger/breakpoints/errors.rs` (`PARK_ERROR`): the watch is the park entry alone,
  and it treats every park as a new raise and the park's caller as the raiser.

Fix options: (a) the debugger skips a park whose return address is in
`_mfb_rt_restamp_parked_error` / `_mfb_rt_locate_error` as the raiser and runs on to the
first MFBASIC frame. For the restamp, it recognizes the re-park of the block it already
reported (same code, the old block being freed) and reports it once, after the restamp, so
`show error` has the location. (b) Codegen: let the locate helpers re-stamp in place
without a second park. That changes the error-block ABI, so (a) is likely the smaller fix.

## Goal

- Case 1: exactly one `--[BE]` stop, `F: (deep)`, `show error` → `src/main.mfb:7:14`.
- Case 2: `F: (main)` and `F: (sleepTwice)` for the two raises, one stop each.

### Non-goals (must NOT change)

- The located error the program reports (bug-838's contract).
- Built-in raises, which already stop once in the right place.

## Blast Radius

- `src/codegen/error/emission/builder_error_emission.rs` (the `RESTAMP_PARKED_ERROR_SYMBOL`
  call at a runtime helper's call site): any helper error re-stamped there may stop twice
  in the same way. Not measured.
- `mfb man debug breakpoints` and `mfb spec tooling debugger` § `breakerror`: if the
  owner keeps the two stops, both pages must list them.
