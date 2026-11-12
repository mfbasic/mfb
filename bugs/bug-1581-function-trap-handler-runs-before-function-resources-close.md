# bug-1581: a function-level `TRAP` handler runs while the function's own resources are still open — they close only after the handler

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (spec/runtime disagreement on cleanup order; unflushed data visible to the handler)

Status: Open
Regression Test: (proposed) tests/rt-behavior/errors/function-trap-closes-resources-first-rt
Found by: bug hunt 2026-11-11 (E)

The error-model spec says every route into a function-level `TRAP` **first closes
the function's own resources**, and the verifier enforces the consequence: reading
such a resource in the handler is `TYPE_USE_AFTER_MOVE` ("Resource `f` is closed when
an error reaches the function's TRAP, so the handler cannot use it"). At run time the
resource is still open while the handler runs and is closed only when the handler
exits. A handler that inspects what the body wrote (a buffered file, a lock, a
socket's peer) sees the not-yet-closed state.

**Correct behavior (as specified):** on a failure routed to the function-level
handler, the function's own `RES` bindings are closed (flushed) before the first
handler statement runs; the handler's exit closes nothing a second time. If the
owner instead decides bug-1077's "the function scope has not exited" model is the
contract, then §8.6 rule 3 and the verifier's message are what is wrong — but a
`List OF RES` the handler may read (bug-1077) and a direct `RES` it may not read are
then inconsistent, and the decision needs to be explicit (Open Decisions).

References:

- `mfb spec language error-model` §8.6 rule 3: "Every route into it first closes the function's own resources ..., so the handler may not use one: a read of such a binding in the handler is `TYPE_USE_AFTER_MOVE`".
- `mfb spec language error-model` §8.1 / `mfb man errors` "Result flow": live resource bindings are closed "as the scope ends, before the error reaches the enclosing TRAP".
- bugs/completed/bug-1077-function-level-trap-handler-reading-a-list-of-res-reads-freed-records.md (the fix that moved function-level cleanup to the handler's exit).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build`, macOS aarch64):

```
IMPORT io
IMPORT fs
FUNC save(path AS String) AS String
  RES f = fs::open(path, "write")
  fs::setBuffered(f, TRUE)
  fs::writeAll(f, "saved data")
  LET n = toInteger("not a number")
  RETURN "ok"
  TRAP(e)
    RETURN "handler sees: [" & fs::readText(path) & "]"
  END TRAP
END FUNC
FUNC main() AS Nothing
  io::print(save("/tmp/bughunt/errors/t3.txt"))
  io::print("after: [" & fs::readText("/tmp/bughunt/errors/t3.txt") & "]")
END FUNC
```

- Observed: `handler sees: []` then `after: [saved data]`, exit 0.
- Expected (§8.6 rule 3): `handler sees: [saved data]` — `f` was closed (flushed) before the handler.

Order, measured directly with a user `RESOURCE H CLOSE BY c::close` whose close
is libc `puts` (header: `LINK "c"` with `open` = `strdup`, `close` = `puts`,
`say` = `puts`; all output through one C stdio stream so the order is exact):

```
FUNC a3() AS Integer
  RES f = c::open("close a3.f")
  LET x = mayFail(-1)
  RETURN 0
  TRAP(e)
    c::say("in handler")
    RETURN 1
  END TRAP
END FUNC
```

- Observed: `in handler`, then `close a3.f`.
- Expected: `close a3.f`, then `in handler`.

Contrast: a resource in a nested block (`IF`/loop) the failure leaves *is* closed
before the handler (`trap_route_cleanups` drops the inner blocks). The verifier
side works as specified: `use(f)` in the handler is rejected with `TYPE_USE_AFTER_MOVE`.

## Root Cause

`src/codegen/engine/control/builder_exits.rs:trap_route_cleanups` returns only the
cleanups above `trap_cleanup_floor()` ("Rule 1: the function-level scope has not
exited when its own handler runs, so nothing it owns is closed or freed on the
route (bug-1077)"). The function-level `RES` cleanups run at the handler's exit.
bug-1077's fix was right for the owned `List OF RES` *memory* the handler reads, but
it also deferred the *close* of the function's direct resources, contradicting
§8.6 rule 3 and the verifier's `TYPE_USE_AFTER_MOVE` rule
(`src/ir/verify/resources/mod.rs:check_resource_moves`).

## Goal

- On the trap route, the function's own direct `RES` bindings (and resource unions)
  are closed before the handler; their close is not repeated at the handler's exit.
- bug-1077's regression (`rt_resource_model::bug_1077_function_trap_handler_reads_drained_list`) still passes.

### Non-goals (must NOT change)

- Resource parameters and `FOR EACH` elements are not the function's to close (rule 3).
- Do not relax the verifier to allow handler reads of closed resources.

## Open Decisions

- Which side is the contract: §8.6 rule 3 (close first; recommended — it is what the verifier enforces and what the man page promises) vs. bug-1077's "function scope is alive in the handler" (then rewrite rule 3, `mfb man errors` "Result flow", and the `TYPE_USE_AFTER_MOVE` message). A `List OF RES` the handler iterates (bug-1077) is the hard case: under "close first" its elements would be closed when the handler reads them.

## Validation Plan

- Regression test: the fs repro (buffered write visible in the handler) and the LINK close-order repro.
- Doc sync: none if the spec side wins; otherwise §8.6 rule 3, §8.1, `mfb man errors`.
