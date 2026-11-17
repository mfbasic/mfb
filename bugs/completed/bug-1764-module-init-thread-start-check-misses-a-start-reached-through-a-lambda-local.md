# bug-1764: `TYPE_MODULE_INIT_STARTS_THREAD` misses a thread start reached through a lambda held in a local, and the program runs a chain of nested workers into `ErrThreadLimit`

> **Cause (coordinator, phase 38).** `ir/verify/module_init.rs:Reach::note` records an edge only for a call to a declared function and for a `FunctionRef`/`Closure` passed as a call argument; a lambda bound to a local and then called through that local has no edge. Fix: a stored closure or function reference that the function calls through its binding counts as reached (the doc proposes the conservative every-occurrence edge; measure which the spec's rule needs).

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (invalid program accepted; runaway thread chain at run time)

Status: Fixed
Regression Test: `src/ir/verify/tests/module_init_thread_start.rs` (`a_thread_start_reached_through_a_lambda_held_in_a_local_and_called_is_refused`, with the control `a_lambda_held_in_a_local_and_never_called_is_not_run`) and `tests/syntax/threads/thread-start-module-level-via-lambda-invalid` (`viaLambda` and `viaList` refused at their bindings; `storesOnly`, which binds the lambda and never calls it, is not)

Found by: bug hunt 2026-11-11 (N)

bug-1155 added a rule: a module-level initializer must not be able to reach
`thread::start`. Every worker re-runs the module-level initializers, so such an
initializer starts one more thread per worker. The check follows direct calls and
functions *handed to* a call. It does not follow a lambda that is bound to a local and
then called. Such an initializer compiles. At run time each worker re-runs it and starts
the next worker, a chain ten deep (the default `options.maxThreads`). The innermost
start fails with `ErrThreadLimit`, eleven failed-thread reports go to stderr, and the
program exits 255 without `main` printing anything. With a large `options.maxThreads`
the chain is bounded only by that limit.

**The correct behavior a fix produces:** the initializer is refused at its line with
`TYPE_MODULE_INIT_STARTS_THREAD` ("… (through `viaLambda`)"), as it already is for the
direct-call and HOF-callback spellings of the same program.

References:

- `mfb man thread start`: "a top-level LET, MUT or RES cannot start a thread, either
  itself or through a function it calls … The compiler refuses it at that line."
- bugs/completed/bug-1155-module-level-thread-start-reruns-in-every-worker.md (the rule
  this hole escapes).
- The doc comment on `src/ir/verify/module_init.rs`: "A function starts a thread when
  its body calls `thread::start`, calls a project function that starts one, or hands a
  project function or lambda that starts one to a call".

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64):

```
IMPORT io
IMPORT thread
IMPORT collections

ISOLATED FUNC w(t AS ThreadWorker OF Nothing TO Integer, n AS Integer) AS Integer
  io::print("worker ran " & toString(n))
  RETURN n
END FUNC

FUNC startIt(n AS Integer) AS Integer
  RES a = thread::start(w, n)
  RETURN thread::waitFor(a)
END FUNC

FUNC viaLambda(n AS Integer) AS Integer
  LET f = LAMBDA(x AS Integer) -> startIt(x)
  RETURN f(n)
END FUNC

LET G AS Integer = viaLambda(2)

FUNC main AS Integer
  io::print("G=" & toString(G))
  RETURN 0
END FUNC
```

- Observed: the build succeeds (`Wrote executable`). Running it prints nothing to
  stdout and exits 255. stderr has 11 reports (`grep -c Thread:`), each one:
  ```
  Thread:   0x14100ce00
  Error:    7-705-0029
  Message:  10 threads are already running; raise options.maxThreads in project.json to allow more
  Location: src/main.mfb:11:11
  ```
- Expected: the build fails with
  `error[2-203-0151 TYPE_MODULE_INIT_STARTS_THREAD]: … Module-level binding `G` starts a thread in its initializer (through `viaLambda`) …`

Contrast cases that the rule already refuses, measured with the same file:

- `LET G AS Integer = startIt(1)` gives `TYPE_MODULE_INIT_STARTS_THREAD … (through `startIt`)`.
- `LET G AS Integer = viaHof(3)`, where `viaHof` calls
  `collections::sum(collections::transform([n], startIt))`, gives
  `TYPE_MODULE_INIT_STARTS_THREAD … (through `viaHof`)`.

## Root Cause

`src/ir/verify/module_init.rs:Reach::note` records an edge only for (a) a `Call` whose
target is a declared project function and is not shadowed by a local, and (b) a
`FunctionRef`/`Closure` that appears as an *argument* of a call. In `viaLambda`, the
lambda's `Closure` value is the initializer of `LET f`, which is a `Bind`, not a call
argument. The later call `f(n)` targets the local `f`, which `bound_names` puts in
`shadowed`. So `viaLambda`'s reach has no edge to the lambda's lowered function, even
though that function calls `startIt`. The module doc says on purpose that "A function
value that is only stored is not run by being stored". That reasoning is sound for a
value that is never called, but here the stored value *is* called through the local.

Guess at the smallest sound fix: a function that both holds a `Closure`/`FunctionRef`
of a starter *anywhere* in its body (not only as a call argument) and makes an indirect
call through a local or parameter counts as reaching it. A simpler, more conservative
fix is to treat every `Closure`/`FunctionRef` occurrence as an edge. The cost is only
false positives, for initializers that store a starter they never run.

## Goal

- The reproduction is refused with `TYPE_MODULE_INIT_STARTS_THREAD (through
  `viaLambda`)`.
- The existing cases in `src/ir/verify/tests/module_init_thread_start.rs` keep their
  verdicts. In particular, the entry handed to `thread::start` itself is still not an
  edge.

### Non-goals (must NOT change)

- The rule's message and code.
- Functions (not initializers) that start threads through lambdas stay legal.

## Blast Radius

- `module_init.rs:Reach::note` — fixed by this bug.
- Same hole, measured: a named starter stored in a list and called through a local.
  `FUNC viaList(n) … LET fs AS List OF FUNC(Integer) AS Integer = [startIt]; LET g … =
  collections::get(fs, 0); RETURN g(n)` with `LET G AS Integer = viaList(4)` builds
  and runs the same `ErrThreadLimit` chain. A starter in a record field is
  unmeasured. Guess: it is the same.

## Fix (bs57)

The spec's own rule (`mfb spec threading isolation`) settles the semantics: a stored function value is not run by being stored, and the entry handed to `thread::start` runs on the new thread. What the hole is: a body that CALLS THROUGH one of its own locals or parameters may run any function value it holds, and `Reach` never connected the two. `Reach::note` now collects, for each body, every project function or lambda it holds as a value anywhere (`held`), the entries it hands to `thread::start` (`entries`) and whether it calls through a bound name (`indirect`); `Reach::settle` then makes each held value an edge when `indirect` (minus the `thread::start` entries, matched one for one). No new enumeration of statement shapes: `held` is every `FunctionRef`/`Closure` node the existing `for_each_value_in_ops` visit reaches, so a lambda bound to a local, a named function in a list or a record field all count. The conservative alternative the doc proposed (every occurrence is an edge) was not taken: it would refuse `storesOnly` and the existing `storing_a_function_that_starts_a_thread_is_not_starting_one`, which the spec keeps legal.

Measured: `mfb build -ast -ir` with the fixed compiler over the 139 committed projects that mention `thread::start` (`grep -rl "thread::start" tests examples packages repository --include='*.mfb'`, project root per file) reports `2-203-0151` only for the two fixtures meant to (`thread-start-module-level-invalid`, this bug's new fixture). The unit test was seen RED with `settle` not called (`expected TYPE_MODULE_INIT_STARTS_THREAD, got []`) and GREEN with it; the fixture was seen RED (`Wrote executable`, no diagnostic) before the change.

Side effect, same rule: the globals-read fixpoint of bug-1560 (`init_order`) follows the same `calls` edges, so an initializer that reads a later top-level binding through a function value its function binds to a local and calls is now refused too (read off the code in `InitializerReach::solve`, not exercised by a test). Spec: `threading isolation`, `language threads`. Existing goldens expected to move: none (the 139-project scan above).
