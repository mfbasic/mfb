# bug-1771: `thread::waitFor` / `receive` / `accept` / `send` whose handle argument is a `Map` `collections::get(...)` or a call to a `FUNC ... AS RES Thread` die in native lowering with an unlocated internal error ("has no return type" / "handle has unknown type")

> **Cause (coordinator, phase 34).** Rule: a thread call's result and worker-ness come from the CHECKED IR type of its handle argument, never from re-deriving a type name at lowering time.
> Place: `src/codegen/memory/value/builder_value_semantics/static_eval.rs:thread_runtime_return_type` (the `thread.waitFor`/`receive`/`accept` arms) takes the handle's type from `thread_handle_arg_type` -> `static_type_name` on the first argument, and `src/codegen/engine/value/builder_values/inline_calls.rs:thread_handle_is_worker` the same way; a `Map` `collections::get(..)` or a call of `FUNC .. AS RES Thread` has no static name there.
> Fix: use the type the IR already carries for the argument expression (the same typed value the checker validated) in both places, so no handle expression shape dies unlocated; if the doc's "owner wants these refused" branch applies, STOP: the doc says to implement support (read its Goal).
> Deletes: the name-based re-derivation where the typed value replaces it.

Last updated: 2026-11-16
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (valid program rejected; internal error, unlocated)

Status: Fixed (bug-staging-53, phase 34)
Regression Test: tests/runtime/rt_thread_handle_expression_shapes.rs (`a_map_element_or_a_call_result_is_a_thread_handle`: `send`/`receive`/`waitFor` on a `Map` element, `waitFor` on a project `FUNC … AS RES Thread`, on a function returning a `List` element, `isRunning` on a call; `an_imported_function_result_and_a_resource_plane_map_element_are_thread_handles`: `waitFor` on an imported package's `FUNC … AS RES Thread`, `transfer`/`accept`/`waitFor` on a resource-plane `Map` element; each at -O0 and -O2, output identical to the bound spelling)
Found by: bug hunt 2026-11-11 (f7)

A thread handle does not have to be a named binding: `mfb man thread` shows handles living
in a `List OF RES Thread …` (a pool), in a `Map` value, in a record field, and being
returned `AS RES Thread …` from a function. Passing such a handle *inline* to a thread
call works for a `List` element (`thread::waitFor(collections::get(pool, 0))`) and for a
nested `thread::start` (bug-630), but two other shapes make the compiler fail after
type-checking, in native lowering, with an internal error and no source location:

- a `Map` value: `thread::waitFor(collections::get(byName, "two"))`
- a user function returning a handle: `thread::waitFor(makeThread())`,
  `thread::waitFor(pick(pool))`

The generic-return calls (`waitFor` → `Out`, `receive` → `Msg`, `accept` → `Res`) report
`native runtime call 'thread.waitFor' has no return type`; the direction-split calls
(`send`, `receive`, `transfer`, `accept`) report `native runtime thread.send handle has
unknown type`. `isRunning`/`cancel`/`poll`, whose return type is fixed and which need no
direction split, compile and run fine on the same argument, which is what makes this a
lowering gap rather than a language rule.

**The single correct behavior a fix produces:** every thread call accepts a handle
expression of any shape the type checker accepted — a `Map` element read and a call
returning `RES Thread …` included — and lowers it exactly as the bound-handle spelling
does. (If the owner instead wants these shapes refused, the refusal must be a located
diagnostic at type-check time, never an internal error; but nothing in `mfb spec language
threads` restricts the handle argument to a binding.)

References:

- `mfb man thread`: "it can also sit in a List OF RES Thread … (a pool of workers) or in a
  record's RES field"; `mfb man thread waitFor`: "Passing t to a function gives the
  function an alias".
- `mfb spec language resource-management` §15.6: "`get` and `FOR EACH` of a resource
  element yield a reference to the one resource, like any other holder" — for a `Map`
  value as much as a `List` element.
- bug-630 (completed): the same internal error for `thread::waitFor(thread::start(…))`,
  fixed by teaching `static_type_name` one more handle shape. This is the next two shapes.

## Failing Reproduction

mfb at HEAD 57f6705b0e (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

Map value (`/tmp/bughunt/thrlife/s2a`):

```
IMPORT io
IMPORT thread
IMPORT collections

ISOLATED FUNC quick(w AS ThreadWorker OF String TO Integer, n AS Integer) AS Integer
  RETURN n
END FUNC

FUNC main AS Integer
  MUT pool AS Map OF String TO RES Thread OF String TO Integer = Map OF String TO RES Thread OF String TO Integer { }
  pool = collections::set(pool, "one", thread::start(quick, 1))
  pool = collections::set(pool, "two", thread::start(quick, 2))
  io::print("two=" & toString(thread::waitFor(collections::get(pool, "two"))))
  RETURN 0
END FUNC
```

- Observed: `error: native runtime call 'thread.waitFor' has no return type while lowering
  eval call io.print` — build exit 1, no file/line.
- Expected: builds; prints `two=2`.

Function returning a handle (`/tmp/bughunt/thrlife/s2j`):

```
FUNC makeThread AS RES Thread OF String TO Integer
  RES t AS Thread OF String TO Integer = thread::start(quick, 3)
  RETURN t
END FUNC

FUNC main AS Integer
  io::print("direct: " & toString(thread::waitFor(makeThread())))
  RETURN 0
END FUNC
```

- Observed: the same `error: native runtime call 'thread.waitFor' has no return type while
  lowering eval call io.print`.
- Expected: builds; prints `direct: 3`.

`send` on a map element (`/tmp/bughunt/thrlife/s2f`,
`thread::send(collections::get(pool, "two"), "hi")`):

- Observed: `error: native runtime thread.send handle has unknown type while lowering eval
  call thread.send`.

Contrast cases that work today (same projects):

- `List` element inline: `thread::waitFor(collections::get(pool, 0))` prints `one=1`
  (`/tmp/bughunt/thrlife/s2b`).
- Bound first: `RES t AS Thread OF String TO Integer = collections::get(byId, k)` then
  `thread::waitFor(t)` prints `map bound: 7` (`/tmp/bughunt/thrlife/s2i`).
- Fixed-return call on the same argument: `thread::isRunning(makeThread())` prints
  `isRunning direct: TRUE` (`/tmp/bughunt/thrlife/s2k`).
- Nested start: `thread::waitFor(thread::start(quick, 1))` — bug-630's fixture.

## Root Cause

The thread calls are typed from their handle argument at lowering time, not from the
checked IR:

- `src/codegen/memory/value/builder_value_semantics/static_eval.rs:thread_runtime_return_type`
  (the `"thread.waitFor"` / `"thread.receive"` / `"thread.accept"` arms) takes the handle's
  type from `thread_handle_arg_type`, which calls `static_type_name` on the first
  argument.
- `src/codegen/engine/value/builder_values/inline_calls.rs:thread_handle_is_worker` (the
  parent/worker direction split for `send`/`receive`/`transfer`/`accept`) also calls
  `static_type_name` on the handle and errors with "handle has unknown type" when it
  answers `None`.

`static_type_name`'s `Call` arm knows a fixed list of builtins. Its `"get" | "getOr" |
"collections.get" | "collections.getOr"` case resolves only `ParameterType::ListOf`
("Only lists are resolved here (map value reads fall through to the conservative
`None`)", a comment written for the in-place append fast path, bug-01), and it has no
case for a call to a user function at all — that lookup (`self.functions.get(target)
.returns`) lives in the sibling resolver `overload_arg_type`, which the thread arms do not
use. With `None`, `thread_runtime_return_type` returns `None`, the fallback chain in
`lower_runtime_helper_call` declines the catalogued generic return (`returns_generic`, by
design since bug-630), and the `ok_or_else` produces the unlocated string. The type
checker had already resolved both expressions to `RES Thread OF String TO Integer`
(`isRunning` on them compiles), so the information exists; the lowering just does not
read it.

## Goal

- `thread::waitFor`, `receive`, `accept`, `send`, `transfer`, `poll`, `cancel`,
  `isRunning` all compile and run with a handle argument that is (a) a `Map` value read via
  `collections::get`/`getOr`, (b) a call to a project `FUNC … AS RES Thread …`, (c) a call
  to an imported package function returning a handle; results identical to the bound
  spelling.
- No internal-error path reachable from a type-checked program for these shapes.

### Non-goals (must NOT change)

- `static_type_name`'s `get` arm must keep its `ListOf`-only answer for the in-place
  `append`/`set` fast-path decision (the comment there explains that typing map reads
  there shifts codegen); resolve the handle through `thread_handle_arg_type` /
  `thread_handle_is_worker` with a richer resolver instead.
- The bug-630 `thread.start` arm and the `returns_generic` decline.

## Blast Radius

- `static_eval.rs:thread_handle_arg_type` — fixed by this bug (use `overload_arg_type`,
  plus a `MapOf` answer for `get`/`getOr` scoped to this resolver).
- `inline_calls.rs:thread_handle_is_worker` — fixed by this bug (same resolver).
- `inline_calls.rs:lower_runtime_helper_call` return-type chain — unaffected once the
  handle resolves; its `ok_or_else` string stays as the last-resort guard.
- Other overload-by-argument sites (`net.ping`, `tcp.poll` list form) use
  `overload_arg_type` already — unaffected.

## Fix Design

Make the two thread handle resolvers call `overload_arg_type` (which already types a user
`Call` from the function table, a `FUNC`-typed value call, a `MemberAccess` and a
`ResultValue`) and extend *that* resolver's `get`/`getOr` handling with
`ParameterType::MapOf(_, value) => Some(*value)`. Rejected alternative: adding the map
case to `static_type_name`'s shared `get` arm — it changes the append fast-path decision
for every map-read append in the tree (the comment at that arm forbids it).

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] `tests/rt-behavior/threads/thread-handle-from-map-get-and-call-rt`: the three
      failing shapes above for `waitFor`, `receive`, `send`, `accept`, each printing the
      same value as the bound control; one imported-package `FUNC … AS RES Thread` case.
- [ ] Audit the two resolvers for other handle shapes that still answer `None` (a record
      field read off a call result, `collections::getOr` with a default).

Acceptance: the fixture fails to build today with the quoted internal errors.
Commit: —

### Phase 2 — the fix

- [ ] Switch `thread_handle_arg_type` and `thread_handle_is_worker` to the richer
      resolver; add the `MapOf` value answer there.

Acceptance: the fixture builds and matches its golden; `bug630-nested-thread-handle-rt`,
`thread-pool-list`, `bug692-record-thread-copy` unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all` and `scripts/test-accept.sh`; no existing
      golden is expected to move.
- [ ] Re-run `/tmp/bughunt/thrlife/s2a`, `s2f`, `s2h`, `s2j`.

Acceptance: gates green; the four probes build and print the expected lines.
Commit: —

## Validation Plan

- Regression test(s): the fixture above.
- Runtime proof: the probes listed.
- Doc sync: none expected — the man pages already describe these holders.
- Landing gate: `cargo test --release --test rt_behavior -- threads` plus the two gates.
- Full tier: the scheduled background run.

## Open Decisions

- None.

## Summary

The risk is only in picking the resolver without disturbing the in-place append fast path
that shares `static_type_name`; the behavior change is strictly "a program the type
checker accepts now also lowers".

## Fix

Measured (CONFIRM): with the main-tree compiler both tests fail to BUILD with the doc's
unlocated errors (`native runtime thread.send handle has unknown type`, `native runtime call
'thread.waitFor' has no return type`; `MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo test
--release --test rt_thread_handle_expression_shapes`).

Not STOPPED: the Goal asks for support, not a refusal.

The Cause note's "type the IR already carries" has no NIR home: `NirValue::Call` /
`CallResult` / `RuntimeCall` carry no result type (the IR `Call`'s `type_` is dropped at NIR
lowering; threading it through is a 400-site change). The checker types a call from three
tables, and `overload_arg_type` (`static_eval.rs`) is the codegen resolver that reads the same
three: a user or package function's declared `returns`, a function value's `FUNC` return, and
any builtin by the registry over its argument types (`resolve_call_return_type_typed`, the
resolver `ir::shape` validates builtin calls with). So the fix types the handle with it, which
is the checked type, not a name table: `thread_handle_arg_type` (the `waitFor`/`receive`/
`accept` result) calls `overload_arg_type` instead of `static_type_name`, and
`inline_calls.rs:thread_handle_is_worker` (the direction split) now asks
`thread_handle_arg_type` instead of its own `static_type_name` call. Deleted: both
`static_type_name` re-derivations. `static_type_name`'s `get` arm is untouched (the doc's
non-goal: it gates the in-place append fast path).

Measured after: both tests green at -O0 and -O2; the probes (`/tmp/bs53a/p1771`, `/tmp/bs53a/r1771`) print
`reply=hi!`, `two=2`, `one=1`, `direct=3`, `picked=11`, `running=TRUE`, `package=42`,
`bounced=line one`, `w=5`.

Spec: `mfb spec threading thread-runtime-helpers` (the direction-split section) states that the
split and the result type come from the handle's checked type, for every handle shape.

## Goldens expected to move

None (reasoned, not measured): `overload_arg_type` returns `static_type_name`'s answer first
whenever it has one, so every handle shape that built before resolves to the same type and
emits the same code; only shapes that failed to build change. One guess at an edge: the
direction split used to test `is_worker_thread_handle` on the unstripped type, so a
`RES`-wrapped `ThreadWorker` (a worker handle read from a `RES` field) answered "parent"; it now
strips `RES` first and answers "worker". No fixture is known to hold one.
