# bug-1761: a thread entry declared `AS Nothing` (`ThreadWorker OF Msg TO Nothing`) is rejected by `thread::start` and `thread::waitFor`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; misleading diagnostic)

Status: Open
Regression Test: (proposed) tests/rt-behavior/threads/thread-return-nothing — `Thread OF Integer TO Nothing` and `Thread OF Nothing TO Nothing` workers that print and are collected with `thread::waitFor`, plus a failing one whose error reaches the parent's TRAP

Found by: bug hunt 2026-11-11 (N)

A worker that does its job for its side effects and returns nothing is the most common
thread shape. Written the obvious way, `ISOLATED FUNC w(t AS ThreadWorker OF Integer TO
Nothing, n AS Integer) AS Nothing`, it does not compile. `thread::start(w, 5)` reports
`TYPE_CALL_ARGUMENT_MISMATCH` against `ISOLATED FUNC(ThreadWorker OF Msg TO Out, In) AS
Out`, even though the argument has exactly that shape with `Out = Nothing`. The rejection
then cascades: the binding reports `TYPE_UNKNOWN_VALUE`, and `thread::waitFor(t)` on an
explicitly typed `Thread OF Nothing TO Nothing` is rejected the same way. The same
happens with `Msg = Nothing` (`ThreadWorker OF Nothing TO Nothing`). The only workaround
is to return a dummy value.

**The correct behavior a fix produces:** `Out` binds `Nothing` like any other sendable
type. `thread::start` accepts an `AS Nothing` entry. `thread::waitFor` waits and then
yields `NOTHING`, or propagates the worker's error. A `Thread OF M TO Nothing` handle
works with every other member.

References:

- `mfb spec language threads` (16_threads.md): "Thread boundary types must be
  thread-sendable. Primitive owned values, `String`, `Nothing`, records, … are
  sendable". The entry type is `ISOLATED FUNC(ThreadWorker OF Msg TO Out, In) AS Out`,
  and no rule excludes `Out = Nothing`.
- `mfb spec language functions` §6: `Nothing` is a first-class value type ("binds,
  passes, compares and collects like any other value"). `src/codegen/registry/unify.rs`
  `NothingBinding` cites the owner decision of 2026-09-26: "`Nothing` is a first-class
  type".
- `mfb spec threading worker-and-package-functions`: "worker entry points resolve …
  with `Nothing` results initialized to the canonical zero value". So Nothing-result
  entries are anticipated.
- `mfb man thread waitFor`: "waitFor blocks until the thread behind t finishes, then
  gives you what its function returned … If the thread's function failed … fails the
  same way in your code".
- **Counter-citation (owner decision needed):** `mfb spec language templates`
  (03_templates.md) says a template parameter refuses `Nothing` in two positions: "a
  callback's result type (`transform`'s `FUNC(T) AS U`) … The second is a slot of a
  thread handle, where a `Nothing` resource plane means 'no resource plane'." Read
  literally, those two sentences refuse `Out = Nothing`. But each one's stated reason
  covers only its own case: a *collected* callback result (bug-443), and the *resource*
  plane. Neither `mfb man thread` nor `mfb spec language threads` says a worker cannot
  return `Nothing`, and both list `Nothing` as sendable. I believe the templates sentence
  was written too broadly and the thread contract is the intent. If the owner rules the
  other way, the bug becomes drift instead: the thread man page and spec must say an
  entry cannot be `AS Nothing`, and the `TYPE_CALL_ARGUMENT_MISMATCH` must name the
  reason instead of printing a signature that visibly matches.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64):

```
IMPORT io
IMPORT thread

ISOLATED FUNC nw(w AS ThreadWorker OF Integer TO Nothing, seed AS Integer) AS Nothing
  io::print("worker " & toString(seed + thread::receive(w)))
END FUNC

FUNC main AS Integer
  RES t = thread::start(nw, 5)
  thread::send(t, 1)
  thread::waitFor(t)
  RETURN 0
END FUNC
```

- Observed (build fails, exit 1):
  ```
  ./src/main.mfb:9 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
                 Call to `thread.start` has argument type(s) (ISOLATED FUNC(ThreadWorker OF Integer TO Nothing, Integer) AS Nothing, Integer), expected ISOLATED FUNC(ThreadWorker OF Msg TO Out, In) AS Out, In, Integer, Integer.
  ./src/main.mfb:9 error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined
                 Initializer for binding `t` does not have a known type.
  ./src/main.mfb:11 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
                 Call to `thread.waitFor` has argument type(s) (Thread OF Integer TO Nothing), expected Thread OF Msg TO Out.
  ```
- Expected: the build succeeds and the program prints `worker 6`, then exits 0.

With an explicit `RES t AS Thread OF Nothing TO Nothing = thread::start(nw2, 5)` and
`ISOLATED FUNC nw2(w AS ThreadWorker OF Nothing TO Nothing, …) AS Nothing`, the same
`thread.start` and `thread.waitFor` mismatches are reported.

Contrast cases that work today: `ThreadWorker OF Nothing TO Integer`. A `Nothing`
*message* slot works because `thread::start` has a dedicated overload that spells the
message slot as the concrete `Nothing`
(`thread::start(f AS ISOLATED FUNC(ThreadWorker OF Nothing TO Out, In) AS Out, …)`,
`mfb man thread start` overload 4). Every non-Nothing `Out` also works; Boolean, Money,
big::Int, json::Json, Scalar, color::Color, enum-keyed maps, generic records and Pair
lists were all measured round-tripping correctly.

## Root Cause

`src/codegen/registry/unify.rs:unify_at` refuses to bind a template variable to
`Nothing` in two places that both apply to `Out`:

1. The `ParameterType::Func` arm unifies the callback's *return* with
   `NothingBinding::Refused`. That is the bug-443 rule for value-producing callbacks
   (`collections::transform`'s `FUNC(T) AS U`). Here it fires on the worker entry's
   `AS Out`.
2. The `ParameterType::ThreadHandle` arm unifies both `p_msg` and `p_out` through
   `thread_slot_unifies(…, NothingBinding::Refused, …)`. The `NothingBinding` doc
   comment justifies refusing at a thread-handle slot only for the *resource plane*
   ("a data-only handle's `Nothing` resource plane must fail a member that captures
   `res`"). That one already has its own `NothingBinding::AbsentPlane`. Refusing the
   msg and out slots looks like collateral. Under STRICT validation `Refused` rejects
   `Out = Nothing`, so `thread::start` and `thread::waitFor` both fail resolution.

The bug-443 rule does not fit this case. `thread::start` does not collect the entry's
result into a container: it stores the outcome and hands it back from `thread::waitFor`.
Guess: the fix passes `NothingBinding::Allowed` for the `out` (and `msg`) thread slots,
and lets a `Func` pattern that is a thread entry (`isolated`) bind its return to
`Nothing`. The codegen path for a `Nothing` outcome (copy/drop value functions,
`ResultOf(Nothing)` in the control block) is unexercised and needs a runtime test.

## Goal

- The reproduction builds and prints `worker 6`.
- `thread::waitFor` on a `Thread OF M TO Nothing` whose worker FAILs propagates the
  worker's code and message to the parent's TRAP, and gives the same outcome again on
  a second call.
- `collections::transform` with a `FUNC … AS Nothing` callback is still rejected
  (bug-443).

### Non-goals (must NOT change)

- bug-443's refusal of a `Nothing`-returning callback where a value is collected.
- The resource-plane `AbsentPlane` refusal (a data-only handle must not satisfy
  `thread::transfer` / `thread::accept`).

## Blast Radius

- `unify.rs:unify_at` `Func` arm and `ThreadHandle` arm — fixed by this bug.
- Members whose signature echoes `Out` as a variable (`thread::waitFor`, measured)
  share the `ThreadHandle` arm and are fixed by the same change. A member that spells
  an unechoed slot `Unknown` wildcards it and is unaffected. Which members do that
  was not measured one by one.
- Thread outcome value-functions (`src/codegen/runtime/thread/value_functions.rs`) —
  never measured with a `Nothing` success type. Needs a runtime test (see Regression
  Test).
