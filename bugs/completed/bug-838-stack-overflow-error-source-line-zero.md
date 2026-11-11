# bug-838: `ErrStackOverflow` carries `source.line = 0`, `source.char = 0` — no usable origin location

## Cause (coordinator, bug-staging-42)

**Rule (owner decision 2026-10-05, which settles the Open Decision):** an error raised with no source location
takes the location of the call that propagated it, so `ErrStackOverflow`'s `source` is the call site that
overflowed (line 3 in the repro), never `0:0`. The raise point stays at the callee's entry and the caller's TRAP
still catches it (Non-goal).
**Where:** `emit_stack_overflow_block` (`src/codegen/runtime/stack_limit.rs`) raises via `raise_error_bare` with
`current_loc` at its default 0:0. The caller's error-propagation path after a call is where the call's
location is known.
**Fix changes:** the caller's post-call error path stamps its call location on an error whose location is
unset (line 0), for every error, not only ErrStackOverflow. Update the `stack_limit`/error spec sentence. The
Goal line's "declaration line" is superseded by the owner decision; correct the doc.
**Deletes:** nothing expected. A fix that special-cases the stack-overflow code at the call site is rejected.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostic metadata)

Status: Fixed (bug-staging-42, agent A)
Regression Test: tests/rt-behavior/control-flow/stack-overflow-error-source-rt, tests/rt-behavior/native/native-link-error-source-rt

**Owner decision (2026-10-05):** `ErrStackOverflow`'s `source` is the actual location of the call that overflowed. In
the repro that is line 3, the recursive call site, not line 2 (the `FUNC` definition) and
never `0:0`.

When unbounded recursion raises `ErrStackOverflow` (7-701-0002), the caught `Error` has
`e.source.filename = "src/main.mfb"` but `e.source.line = 0` and `e.source.char = 0`.
That is true for direct recursion, for mutual recursion called through a function value,
and on a worker thread. Every other runtime-generated error tested in this session
carries a real location: the division at 44:25, toInt at 55:11, error() at 9:8, and
package errors at lib.mfb:6:22.

The single correct behavior is an open owner decision. The error should carry a real
`ErrorLoc`: either the declaration line of the function whose entry check fired, or the
call site that could not be entered. It should never be line 0.

This is classed UNCLEAR. The spec says where the error is raised, but not what
`e.source` must hold for it.

References:

- `src/docs/spec/language/04_types.md` §4.4: "A runtime-generated error (divide-by-zero,
  overflow, a failing built-in or package helper) carries the source location of the
  failing expression."
- `src/docs/spec/language/06_functions.md` (Recursion): "raises `ErrStackOverflow`
  (7-701-0002) at the entry of the function being called, before it binds anything".
- bugs/completed/bug-789-recursion-exhaustion-crashes-native-program.md (introduced the check).

## Failing Reproduction

```basic
IMPORT io
FUNC down(n AS Integer) AS Integer
  RETURN down(n + 1) + 1
END FUNC
FUNC main() AS Nothing
  LET a = down(0) TRAP(e)
    io::print(toString(e.code) & "@" & e.source.filename & ":" & toString(e.source.line) & ":" & toString(e.source.char))
    RECOVER 0
  END TRAP
END FUNC
```
Built and run in /tmp/hardening/B01/t/em1 (the same program with more cases).

- Observed: `77010002@src/main.mfb:0:0`
- Expected: a nonzero line, either `2` (the `FUNC down` entry) or `3` (the recursive call site).

## Root Cause

`src/codegen/runtime/stack_limit.rs:emit_stack_overflow_block` calls
`raise_error_bare("ErrStackOverflow")`
(`src/codegen/error/emission/builder_error_emission.rs`). That happens in a cold block
reached from the function prologue, where the builder's current source location has not
been set to any statement yet. The stamped `ErrorLoc` is therefore line/char 0.

## Goal

- `e.source` is the call site that overflowed (owner decision 2026-10-05, which supersedes the
  "declaration line" recommendation this line first carried): in the repro, line 3, the recursive call. Never `0:0`.
  More generally, an error raised with no source location takes the location of the call that propagated it.

### Non-goals

- The raise point (entry of the callee, caller's TRAP catches) must not change.

## Validation Plan

- An rt fixture printing `e.source`. Then the full suite. Then document the chosen
  location in 06_functions.md.

## Open Decisions

- Callee declaration line (recommended) vs. caller call site. Also decide whether a
  `stack_limit` spec sentence should state the choice.

## Summary

This is metadata only. Control flow is unaffected.

## Resolution (bug-staging-42, agent A)

**Rule restored.** An error raised with no source location takes the location of the call that propagated it, for
every error, not only `ErrStackOverflow`. The stamp lives at the caller's post-call error path:

- `emit_locate_call_error` / `emit_locate_call_error_if_failed`
  (`src/codegen/error/emission/builder_error_emission/locate.rs`) load the call site's file/line/column into MFB
  argument registers 4-6 and call the new per-module helper `_mfb_rt_locate_error`
  (`emit_locate_error_body`, lowered by `fail_status::lower_locate_error_helper`, gated in `module_finish` ahead of
  the re-stamp and the park it calls). A call site with no location of its own (line 0) emits nothing.
- The helper looks at the error itself: a parked block whose `ErrorLoc` is missing or has line 0 is swapped for a
  copy with the call site's `ErrorLoc` (`_mfb_rt_restamp_parked_error`); a loose error with no `ErrorLoc` is stamped
  and parked (`StampedCallSite`), as a runtime helper's error is; anything located is returned unchanged.
- Call sites: `emit_call` (both checked error branches, and the raw result an inline `TRAP` materializes),
  `emit_function_value_call` (checked) and `emit_function_value_call_raw`, and `emit_callback_failure_exit`
  (a HOF member's failing callback). These are the paths a user function's error propagates through; runtime
  helper calls already stamp their own call site.
- `emit_stack_overflow_block` now raises with an explicitly unset location (it used to inherit whatever
  `current_loc` was left, which measured 0:0), so the call site's stamp applies. The raise point is unchanged
  (callee entry; the caller's `TRAP` catches it).

The same rule now also locates a `LINK` wrapper's failure, which arrived loose with no `ErrorLoc` (measured under the
debugger: `bp _mfb_rt_locate_error` showed `x0 = 1`, `x3 = 0` for a failing `nanosleep` wrapper).

Specs: `language/04_types` §4.4 (the rule, with citations) and `language/06_functions` (Recursion). Man:
`mfb man errors` (rendered after the build).

**RED -> GREEN.** The repro printed `77010002@src/main.mfb:0:0` for direct, function-value and lambda recursion
before the fix (`target/release/mfb build /tmp/bs42a/so -q && ./build/so.out`, pre-change build); after it,
`3:10`, `9:10`, `3:10`. The new fixture prints `direct 77010002@src/main.mfb:10:10`, the function-value cycle at one of
its two call sites, the lambda and worker cases at `10:10`, and a `FAIL` keeps its own `22:8`. The LINK fixture prints
the wrapper call (`36:11`) and, propagated out of another function, the inner wrapper call (`31:10`).

**Expected golden moves (not regenerated).** Code moves at every user-function call site's error path (the locate
call: two immediates, a filename address, a `bl`) and at every inline-`TRAP`ped user/function-value call (a tag test
first), and every module that has such a call gains `_mfb_rt_locate_error`. So: essentially every `.ncode`/
`.ncodesum`/`.nplan`/`.nobj`/`.mir` native golden and every `tests/byte-identity/*` `.ncode` artifact.
`.ast`/`.ir` goldens do not move (codegen only). Runtime-visible: any golden printing an error's location for a stack
overflow or a `LINK` failure (a `Location:` banner line or an `e.source` print) now shows the call site instead of
`0:0`/nothing.

`bash scripts/test-fast.sh --test rt_callback_failure_reaches_trap --artifact collections --accept stack-overflow-error-source-rt
--accept native-link-error-source-rt --accept stack-overflow-rt`: fmt/check/build/accept green, the callback test 7/7, the
LINK thunk sweep (now including the new fixture) green on every backend; the only failures are the five
`collections_codegen_cover_rt` `.ncode` sha256 goldens (every target built) and bug-1308's six `.ir` replays.
