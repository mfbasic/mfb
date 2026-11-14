# bug-1515: a resource produced straight into a container inside an inline `TRAP` handler (`pool = collections::append(pool, fs::open(...))`) is never closed — buffered writes to it are lost at exit

> **Cause (coordinator, phase 26).** Rule: spec §15.6 (`mfb spec language resource-management`): an element placed into a collection is owned by the outermost scope that touches it, and an inline `TRAP` handler is an ordinary statement block of that scope (bug-695 hoist, bug-290 handler flows into the target).
> Place: two HIR passes that each special-case If/Match/loop bodies and never reach `HirExpression::Trapped { handler, .. }` carried by a statement's value: `src/ir/resource_hoist.rs:hoist_block` (no hoist inside a handler) and `src/ir/resource_escape.rs:walk_statement` (no owner routing inside a handler; bug-1580 is the same missing descent).
> Fix: give both passes ONE shared way to reach a statement's nested blocks (If/Match/loop bodies AND the handler of every `Trapped` in its values/expression), so a handler body is walked exactly like an `IF` arm; do not add a handler-only branch in either pass. If bug-1580's repro is fixed as a result, say so in its doc (do not close it).
> Deletes: the per-pass copies of the nested-body match arms, where the shared helper replaces them.

Last updated: 2026-11-14
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (resource never closed; silent data loss)

Status: Fixed (bug-staging-45, phase 26)
Regression Test: tests/runtime/rt_resource_owner_scope.rs:an_inline_handler_producer_into_a_container_closes_at_the_container_scope

Found by: bug hunt 2026-11-11 (a5)

bug-695 made a producer call written straight into a container element
(`pool = collections::append(pool, fs::open(p, "write"))`) get a named `RES` temporary so
the container's owner closes it. That hoist is not applied to statements inside an inline
`TRAP` handler body. There the handle is placed in `pool` with no close obligation
anywhere: it is never closed, and with `fs::setBuffered(…, TRUE)` the bytes written to it are
never flushed — the file is empty after a clean exit 0. The same statement outside the
handler, or inside a function-level `TRAP` body, closes the handle and the file holds the
data.

**The single correct behavior a fix produces:** the handle is closed exactly once when
`pool`'s scope ends, so the file below contains `hello`.

References:

- `mfb spec language resource-management` §15.6: "A resource element placed into a
  collection may be any pointer to the resource — a named RES binding or a temporary
  alike"; it is owned by the outermost scope that touches it and closed by lexical drop.
- `mfb man fs setBuffered`: buffered writes are held until a flush or the close.
- bug-695 (completed) — the hoist this bug is the handler-position gap of.
  bug-1580 — `resource_escape` also skips inline handler bodies (the `RES`-binding
  rejection); the two share the missing descent.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q -O0 .`, also default
`-O1`; macOS aarch64), `/tmp/bughunt/walkers/c/h1`:

```
IMPORT io
IMPORT fs
IMPORT collections
FUNC main() AS Nothing
  MUT pool AS List OF RES fs::File = []
  LET v = toInteger("x") TRAP(e)
    pool = collections::append(pool, fs::open("/tmp/bughunt/walkers/h1.txt", "write"))
    RECOVER 0
  END TRAP
  RES f0 = collections::get(pool, 0)
  fs::setBuffered(f0, TRUE)
  fs::writeAll(f0, "hello")
  io::print(toString(len(pool)) & " " & toString(v))
END FUNC
```

- Observed: prints `1 0`, exit 0; `cat /tmp/bughunt/walkers/h1.txt` is empty.
- Expected: prints `1 0`, exit 0; the file contains `hello`.

Contrast (correct today):

- `/tmp/bughunt/walkers/c/h2`: the same `pool = collections::append(pool, fs::open(...))`
  as a plain statement in `main` — the file contains `hello`.
- `/tmp/bughunt/walkers/c/h3`: the same statements in a function-level `TRAP(e)` body —
  the file contains `hello`.

## Root Cause

`src/ir/resource_hoist.rs:hoist_block` hoists producer calls out of element positions for
`Let`/`Assign`/`Return` values and recurses into `If`/`Match`/loop bodies;
`hoist_resource_temporaries` also runs it over `function.trap`. It never descends into an
`HirExpression::Trapped { handler, .. }` carried by a statement's value, so a handler's
statements keep their unnamed producer. Downstream, `ir/resource_escape.rs:walk_statement`
also does not walk handler bodies (bug-1580), so even a named temporary there would not be
floated into the container's owned-list. Nothing else closes an unnamed element.

`hoist_block` also skips `HirStatement::Expression` and `StateAssign` values (a producer
inside `io::print(toString(len(collections::append(pool, fs::open(...)))))` is not hoisted;
not shown to lose data).

## Goal

- The repro's file contains `hello`; the handle is closed exactly once (no
  `7-703-0004` double close).

### Non-goals (must NOT change)

- Evaluation order (the hoist's "never reorders" rule) — the handler's statements hoist in
  their own block.

## Blast Radius

- `resource_hoist.rs:hoist_block` — inline handler bodies (and `Expression`/`StateAssign`
  values) — fixed by this bug.
- `resource_escape.rs:walk_statement` — handler descent, tracked by bug-1580; this fix needs
  it for the hoisted temporary to be owned by `pool`.

## Fix Design

In `hoist_block`, after hoisting a statement's value, recurse into every `Trapped` handler
in that value (`hoist_block(handler, &mut locals.clone(), …)`), mirroring the handler
descent `audit/collect/source.rs:collect_resources` gained in bug-283. Land with (or after)
bug-1580's `resource_escape` descent.

## Summary

Silent data loss from a missing traversal; the risk is coordinating with bug-1580 so the
temporary is both named and owned.

## Fix

The Cause note held as measured. `src/hir/blocks.rs` is the one shared way to reach a
statement's nested blocks: `nested_blocks` / `nested_blocks_mut` (one body, generated
twice by a macro, `&` and `&mut`) return the `IF` arms, `MATCH` case bodies, loop bodies,
and the handler of every `HirExpression::Trapped` found anywhere in the statement's
expressions, in the order they run (a `LAMBDA` body is another function's scope and is
not searched). `resource_hoist.rs:hoist_block` and `resource_escape.rs:walk_statement`
lost their per-pass If/Match/loop arms and walk every nested block through it, so an
inline handler is hoisted and analysed exactly like an `IF` arm (escape: depth + 1).
No handler-only branch exists in either pass.

RED (base binary `/tmp/bs45a/mfb-base`, `MFB_TEST_EXE=/tmp/bs45a/mfb-base cargo test
--release --test rt_resource_owner_scope -- an_inline_handler_producer`): `left:
["pool: 2", "handler: ", "nested: "]`. GREEN with the fixed compiler (same command
without `MFB_TEST_EXE`). The repro above prints `1 0` and the file holds `hello` at -O0
and -O1.

Measured on the way: on the base compiler a producer whose own argument is a call
(`fs::open(dir() & "/x", "write")`) inside the handler WAS closed at the function's
exit, while one with plain-name arguments was not; the test binds its paths first so it
exercises the shape that had no owner.

bug-1580's repro now builds, prints `0`, and the file holds `hello`; a buffered write
in the handler (`fs::setBuffered(h, TRUE)`) is flushed by the time the statement after
the `TRAP` reads the file, so the handler-local `RES` is closed at the handler's exit
(probe `/tmp/bs45a/r1580`). Its doc records this; it is not closed here.

Goldens expected to move: none. Measured: `-ir` and `-nir` output of all 281
fixtures under `tests/{rt-behavior,syntax,byte-identity,rt-error}` whose source holds an
inline `TRAP` is byte-identical between the base and fixed compilers (diagnostics
included, `/tmp/bs45a/irdiff.sh`); the eleven `syntax` fixtures whose golden carries
"bind it with `RES`" report the same error count on both.
