# bug-1580: a `RES` binding inside an inline `TRAP` handler is rejected as `TYPE_RESOURCE_REQUIRES_RES` ("bind it with `RES`")

> **Cause (coordinator, phase 29; measured).** Already fixed by bug-1515's shared nested-block traversal (`src/hir/blocks.rs`): the repro builds on main (b55b878f29), prints `0`, `t2.txt` holds `hello`, the handler-local `RES` is closed when the handler ends.
> Work left: prove it. Add a regression fixture (the doc's two repros: fs::open and a user `RESOURCE ... CLOSE BY`) asserting one close and the flushed bytes at -O0..-O3, then move the doc to `bugs/completed/` with `Status: Fixed (by bug-1515; regression test added)`. No source change unless a measurement shows the user-`RESOURCE` form still fails: then restore the same rule in the same place and say so.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (valid program rejected; self-contradicting diagnostic)

Status: Open

> **bug-1515 note (bs45 agent A, 2026-11-14).** bug-1515 gave `resource_escape::walk_statement`
> the handler descent through the shared `src/hir/blocks.rs:nested_blocks` walk. With that
> compiler the repro below builds, prints `0`, and `t2.txt` holds `hello`; with
> `fs::setBuffered(h, TRUE)` added in the handler the bytes are on disk when the statement
> after `END TRAP` reads the file (closed at the handler's exit). Not closed here: the
> Validation Plan's LINK close-count variant, the nested-handler and `RETURN`/`FAIL`/
> `PROPAGATE`/`EXIT` exits, and the `LET`/`MUT` non-goal are not yet proven.
Regression Test: (proposed) tests/rt-behavior/errors/inline-trap-handler-res-binding-rt (handler opens a resource, uses it, RECOVERs; the resource is closed once at the handler's end)
Found by: bug hunt 2026-11-11 (E)

A `RES` binding written inside an inline `TRAP` handler block is refused with
`TYPE_RESOURCE_REQUIRES_RES` — "binding `h` holds resource `fs.File`; bind it with
`RES`, not `LET`/`MUT`" — although it *is* bound with `RES`. The same binding in a
function-level `TRAP` handler, an `IF` block, or a loop body compiles and is closed
at its scope's end. The diagnostic also points at column 1 and spells the type
`fs.File` instead of `fs::File`.

**Correct behavior:** an inline handler body is "an ordinary statement block"
whose bindings follow the ordinary rules: `RES h = fs::open(...)` in the handler
compiles, `h` is usable there, and it is closed exactly once when the handler block
exits (by `RECOVER`, `RETURN`, `FAIL`, `PROPAGATE` or `EXIT`).

References:

- `mfb spec language resource-management` §15 opening paragraph: a resource is bound with `RES`; closed by lexical drop "on every exit path ... `TRAP` routing".
- `mfb spec language error-model` §8.4 (the handler is a block that runs statements, may hold a nested inline `TRAP`).
- `mfb man errors` "Local handling with an inline TRAP".

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build`, macOS aarch64), project from `mfb init`:

```
IMPORT io
IMPORT fs
FUNC main() AS Nothing
  LET x = toInteger("zz") TRAP(e)
    RES h = fs::open("/tmp/bughunt/errors/t2.txt", "write")
    fs::writeAll(h, "hello")
    RECOVER 0
  END TRAP
  io::print(toString(x))
END FUNC
```

- Observed (build fails):
  ```
     5 |     RES h = fs::open("/tmp/bughunt/errors/t2.txt", "write")
       | ^
  ./src/main.mfb:5 error[2-203-0082 TYPE_RESOURCE_REQUIRES_RES]: resource must be bound with RES
                 binding `h` holds resource `fs.File`; bind it with `RES`, not `LET`/`MUT`.
  ```
- Expected: builds; prints `0`; `t2.txt` contains `hello`.

The same failure with a user `RESOURCE H CLOSE BY c::close` (LINK to libc) in the
handler of `LET x = mayFail(-1) TRAP(e) ... RECOVER 0 END TRAP`.

Contrast (works today): the same `RES` in a function-level `TRAP(e)` handler, or
inside an `IF TRUE THEN ... END IF` block, compiles and its close runs once.

## Root Cause

`src/ir/resource_escape.rs:walk_statement` builds the function's
`resource_owners` table by walking `If`/`Match`/loop bodies and the function-level
`trap.body`, but never descends into an inline `TRAP` handler: the handler is a
`HirExpression::Trapped { handler, .. }` inside a `Let`/`Assign`/expression
statement's value, and `walk_statement` only calls `record_routing` on the value.
So `h` is never in `function.resource_owners`. `src/ir/verify/ops.rs:check_ops` (the
`Bind` arm calling `check_res_marker`) takes `is_res_declared` from
`current_owners` (= `function.resource_owners.keys()`, set in
`src/ir/verify/mod.rs:collect_diagnostics_with`), finds `h` missing, and reports
the "bind it with RES" message.

Not traced (guess): whether native lowering registers a scope-drop cleanup for a
handler-local `RES` once the verifier accepts it; the fix must prove the close.

## Goal

- A `RES` binding in an inline handler (on `LET`/`MUT`/`RES`, assignment and bare
  expression statement forms, and in a nested handler) compiles and is closed once
  on every handler exit.

### Non-goals (must NOT change)

- A `LET`/`MUT` of a resource in a handler must still report `TYPE_RESOURCE_REQUIRES_RES`.
- Do not exempt handler bindings from the marker check; register them as owners.

## Blast Radius

- `resource_escape.rs:walk_statement` — the missing descent (fixed by this bug).
- `resource_escape.rs:scan_collection_expr` already looks at `Trapped` handlers, but only at `RECOVER` values (bug-290), not handler bindings.
- Any other HIR walker that enumerates statements but not `Trapped.handler` — audit (`grep -n 'Trapped' src/ir src/hir`).

## Fix Design

Walk each `HirExpression::Trapped` handler found in a statement's value as a block
at `depth + 1`, so its `RES` bindings are declared and owned there. Then confirm
codegen emits the close on each handler exit.

## Validation Plan

- Regression test: the repro above as an rt-behavior fixture, plus a LINK-resource
  variant whose close prints, asserting exactly one close per handler run.
- Doc sync: none expected (the spec already allows it).
