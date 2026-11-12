# bug-1583: a resource produced by a bare expression statement under an inline `TRAP` is never closed (also every `expectTrap`/`expectNTrap` on a producer)

> **Cause (coordinator, phase 25).** Rule: spec §15 "The owner of a resource": a statement that discards a producer's result owns it and closes it at its end, and "an inline `TRAP` over a call ... adopts them exactly as the plain call does".
> Place: `src/ir/lower/inline_trap.rs:lower_inline_trap`, `InlineTrapTarget::Discard`: its Ok arm delivers the success value to nothing (`slot = None`, `root_then` empty), so it never reaches the discarding statement's close, `statement_dispatch.rs` `NirOp::Eval` -> `emit_close_discarded_value` (bug-755/805).
> Fix: the Discard Ok arm discards the success value through that same Eval close (one discard path for plain and trapped statements; `expectTrap`/`expectNTrap` follow for free, they desugar to this shape). Only a success type that can carry resources needs the op, so no other golden moves.
> Deletes: nothing special-cased exists yet; do NOT add a trapped-statement close of its own.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (resource leak: OS handles)

Status: Open
Regression Test: (proposed) tests/runtime/rt_scope_drop_leaks.rs, a case looping `fs::open(p, "read") TRAP(e) ... END TRAP` 200 times under `ulimit -n 64`; plus a `mfb test` case `expectNTrap(<producer>)` whose LINK close prints
Found by: bug hunt 2026-11-11 (E)

A call statement that discards a resource-producing call's result closes the
resource at the end of the statement — unless an inline `TRAP` is attached. With
the `TRAP`, the success value is dropped and never closed: each execution leaks one
handle, until the process runs out of file descriptors. The `TESTING` assertions
`expectTrap(expr)` / `expectNTrap(expr)` desugar to exactly this shape
(`src/testing/desugar/expect.rs:expand_trap` builds a `trap_stmt` over the
expression), so `expectNTrap(fs::open(...))` leaks the file it opens.

**Correct behavior:** the trapped bare statement is "the same case" as the plain
call statement that discards its result: the statement owns what the call hands it
and closes it at the statement's end, on the success path; on the failure path
nothing was produced.

References:

- `mfb spec language resource-management` §15 "The owner of a resource": "A **statement** is such a scope for what a call hands it: a producer call's result that nothing binds ... A call statement that discards its result is the same case." and "An inline `TRAP` over a call that hands out resources ... adopts them ... exactly as the plain call does."
- bugs/completed/bug-842-resource-temporary-argument-never-closed.md (its `trap_call_result_locals` adoption covers `LET xs = mkList() TRAP`) and bug-695 (unbound producers).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build`, macOS aarch64), `t12.txt` an existing file:

```
IMPORT io
IMPORT fs
FUNC main() AS Nothing
  FOR i = 1 TO 200
    fs::open("/tmp/bughunt/errors/t12.txt", "read") TRAP(e)
      io::print("trap at " & toString(i) & ": " & e.message)
      EXIT FOR
    END TRAP
  NEXT
  RES f = fs::open("/tmp/bughunt/errors/t12.txt", "read")
  io::print("final open ok")
END FUNC
```

Run with `ulimit -n 64`:

- Observed:
  ```
  trap at 62: Read operation failed.
  Thread:   0x00000000
  Error:    7-702-0001
  Message:  Read operation failed.
  Location: src/main.mfb:10:11
  ```
  exit 255 — 61 opens succeeded and none was closed.
- Expected: `final open ok`, exit 0.

Contrast (works): the same loop with the plain statement `fs::open(path, "read")`
(no `TRAP`) prints `final open ok` under `ulimit -n 64`. `LET n = takes(c::open(...)) TRAP(e) ... END TRAP`
(the producer as an argument) closes its temporary.

Exact close accounting with a user `RESOURCE H CLOSE BY c::close` (LINK to libc,
`open` = `strdup`, `close` = `puts`, so each close prints its name once):

```
FUNC main() AS Nothing
  c::open("close bare stmt")
  c::open("close bare trapped") TRAP(e)
    RECOVER c::open("close recovered")
  END TRAP
  LET n = takes(c::open("close arg temp"))
  LET m = takes(c::open("close arg temp trapped")) TRAP(e)
    RECOVER 0
  END TRAP
  c::say("end main")
END FUNC
```

- Observed: `close bare stmt`, `close arg temp`, `close arg temp trapped`, `end main` — no `close bare trapped`.
- Expected: `close bare trapped` printed once as well.

`mfb test` with `TCASE "ntrap on producer"  expectNTrap(c::open("close case3.temp"))`:
the case is `[P]`, and `close case3.temp` is never printed (the sibling cases'
`RES a` bindings are each closed once).

## Root Cause

Hypothesis (not traced to the instruction): the inline-`TRAP` desugar
(`src/ir/lower/inline_trap.rs:lower_inline_trap`) binds the call's result to a
`$trap_res…` local and, for a bare expression statement, delivers the success value
to nothing. Adoption of a trapped call's resources happens only through an
assignment of that local
(`src/codegen/cleanup/owned/builder_owned_cleanup/mod.rs:trap_call_result_locals`,
`adopts_from_trapped_call`), so with no receiving binding no statement-scope close
is registered (`src/codegen/engine/value/builder_values/pending_temps.rs:register_resource_temp`
is never reached for it).

## Goal

- The trapped bare statement closes the produced resource once at the statement's end; `expectTrap`/`expectNTrap` over a producer close it too.
- The `ulimit -n 64` loop prints `final open ok`.

### Non-goals (must NOT change)

- A producer whose result is bound (`RES f = open() TRAP ...`) keeps its binding's ownership.
- A view (a call returning a resource argument) must still close nothing.

## Validation Plan

- Regression test: the fd-limit loop, and the LINK close-print program (exactly one line per producer).
- Doc sync: none expected.
