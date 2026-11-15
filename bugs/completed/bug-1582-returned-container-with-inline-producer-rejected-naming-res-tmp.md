# bug-1582: a returned record/list binding whose initializer opens a resource inline is rejected with `TYPE_RESOURCE_RETURN_ORDER` naming the internal `$res_tmp0`

> **Cause (coordinator, phase 29).** Rule: spec §15.6/§15 and bug-291's order check: `TYPE_RESOURCE_RETURN_ORDER` means "the collection has no runtime owned-list at the point the resource is produced"; a compiler temporary produced by the container's OWN initializer statement is not such a case, and no diagnostic may name a `$` temporary.
> Place: `src/ir/resource_escape.rs` (routing: it sees the hoisted `$res_tmpN` declared before the container binding and resolves `ResOwner::FloatBlocked(container)` for a returned container) and `src/ir/verify/mod.rs:collect_diagnostics_with` (reports it).
> Fix: a hoisted temporary (bug-695's `$res_tmpN`, made by `resource_hoist.rs`) is declared BY its consumer statement, so for the order check it counts as declared at that statement's position, not before it: float it into the container (`ResOwner::Float`), as the unhoisted element would. One change at the point the hoisted temporary's declaration order is recorded, no `$`-name test in the verifier. Both doc repros compile and run with one close by the caller.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; compiler-internal name and an impossible remedy in the diagnostic)

Status: Fixed
Regression Test: tests/runtime/rt_returned_container_inline_producer.rs (both forms, `fs::File` and a user `RESOURCE` over a probe library, -O0..-O3) + `src/ir/resource_escape/tests/hoisted.rs` (4 unit tests)
Found by: bug hunt 2026-11-11 (E)

A function that binds a record or list whose initializer *produces* a resource
in an element position, then `RETURN`s that binding, fails to build:

`resource `$res_tmp0` is returned inside `hd`, but `hd` is declared after it, so it
cannot take ownership; declare `hd` before `$res_tmp0``

There is no `$res_tmp0` in the source; it is the temporary bug-695's hoist
(`src/ir/resource_hoist.rs`) introduces, declared immediately *before* the
statement that uses it, so the bug-291 declaration-order check sees the container
declared after "its" resource. The remedy cannot be followed: the user cannot
name the temporary, and a record with a `RES` field cannot be declared earlier
because it is not defaultable (bug-1307). `RETURN Holder["x", fs::open(...)]`
with no intermediate binding compiles.

**Correct behavior:** both forms compile; the resource floats into the container
and is handed to the caller exactly as the direct `RETURN` form does, closed once by
the caller's scope.

References:

- `mfb spec language resource-management` §15 "The owner of a resource" rules 2–3 (a resource floats into the container; `RETURN` hands it to the caller) and §15.6.
- bugs/completed/bug-695-a-resource-placed-into-a-container-unbound-is-never-closed.md (the hoist), bugs/completed/bug-291-returned-collection-decl-order-no-float.md (the order check).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build`, macOS aarch64):

```
IMPORT io
IMPORT fs
TYPE Holder
  name AS String
  h AS RES fs::File
END TYPE
FUNC mkHolder() AS Holder
  LET hd = Holder["x", fs::open("/tmp/bughunt/errors/t9.txt", "write")]
  RETURN hd
END FUNC
FUNC main() AS Nothing
  LET hd = mkHolder()
  fs::writeAll(hd.h, "ok")
  io::print("done")
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:9 error[2-203-0131 TYPE_RESOURCE_RETURN_ORDER]: a container that carries a returned resource must be declared before that resource
                 resource `$res_tmp0` is returned inside `hd`, but `hd` is declared after it, so it cannot take ownership; declare `hd` before `$res_tmp0`
  ```
- Expected: builds; prints `done`; `t9.txt` contains `ok`.

The list form fails the same way (`resource `$res_tmp1` is returned inside `xs``):

```
FUNC mkList() AS List OF RES fs::File
  LET xs AS List OF RES fs::File = [fs::open("/tmp/bughunt/errors/t10b.txt", "write")]
  RETURN xs
END FUNC
```

Contrast (compiles): `RETURN Holder["x", fs::open(...)]` directly.

## Root Cause

`src/ir/resource_hoist.rs` rewrites the element to `RES $res_tmpN AS T = <call>`
before the statement. `src/ir/resource_escape.rs` then sees `$res_tmpN` declared
at an earlier position than the container binding and, since the container is
returned, resolves `ResOwner::FloatBlocked(container)`, which
`src/ir/verify/mod.rs:collect_diagnostics_with` reports as
`TYPE_RESOURCE_RETURN_ORDER`. The order check's premise ("the collection has no
runtime owned-list at the point the resource is produced") does not hold for a
temporary produced *by the container's own initializer statement*.

## Goal

- Both repro forms compile and run with one close of the file, by the caller.
- No diagnostic ever names a `$`-prefixed compiler temporary.

### Non-goals (must NOT change)

- A user-written `RES a = ...` declared before the container and later stored in a returned container keeps bug-291's diagnostic.

## Validation Plan

- Regression test: both forms, plus a LINK resource whose close prints, asserting a single close after the caller's use.
- Doc sync: none expected.

## Resolution (bs48 agent A, 2026-11-15)

**The Cause note's mechanism was measured wrong, and the rule it names is what was
fixed.** Declaring the hoisted temporary after its consumer statement (so Phase 1
picks `ResOwner::Float(hd)`) builds nothing: codegen binds `$res_tmp0` before `hd`,
so the float target has no owned-list yet —

```
error: resource of type 'fs.File' floats to 'hd', which has no owned-list for it while lowering bind $res_tmp0 AS fs.File
```

(experiment build of this worktree, `mfb build -q --debug` of the doc's two repros;
the same error for a user `RESOURCE`). That is exactly the hazard bug-291's gate
exists for, so `Float` is not what "the unhoisted element would" get. What the direct
`RETURN Holder["x", fs::open(...)]` gets is `Local` plus the `RETURN`'s release of
every record the returned value reaches (`emit_release_returned_value`), and that is
what the fix gives the bound form.

Fix, at the point the temporary's declaration order is recorded:

- `resource_hoist::hoist_resource_temporaries` returns the names it synthesized
  (`HoistedFunction::temporaries`); `ir::lower::decls::lower_function` passes them to
  `resource_escape::analyze_function_with`.
- The analysis declares each hoisted temporary AT its consumer statement
  (`Analyzer::place_hoisted_temporaries`): it shares the order of the binding that
  statement declares, or takes a fresh order after every earlier binding when the
  statement declares none (an `Assign`, a `RETURN`), the place it had before
  relative to every other name.
- The bug-291 gate skips a returned container whose order EQUALS the resource's: it
  is declared by the statement that produces the resource. No `$`-name test anywhere.

Only the blocked outcome can change: every other comparison of a temporary's order
is against a binding declared strictly before or after its statement, and those keep
their sign. A `pool = append(pool, fs::open(...))` into an earlier returned `pool`
still floats to `pool` (unit test
`a_hoisted_producer_stored_into_an_earlier_returned_container_floats_to_it`); a
user-written `RES f` before the container keeps bug-291's report
(`a_named_resource_declared_before_its_returned_container_stays_blocked`).

Measured (worktree release compiler):

- Doc repros (record and list, `fs::File`): build, print `ok ok2`, `--debug`
  `arena.0.live_bytes 0`, `double_free_skips 0`. Before: `TYPE_RESOURCE_RETURN_ORDER`
  naming `$res_tmp0` / `$res_tmp1` (worktree compiler at 1f2a9c1f97).
- User `RESOURCE H CLOSE BY p::close` over a probe library: the caller uses the
  handle (`use 1`), and it closes once, when the caller's scope ends (`close 1`
  before the next program line), at -O0..-O3.
- RED/GREEN: `cargo test --release --bin mfb -- resource_escape::tests::hoisted`
  (4 passed; each blocked-order test carries its own control: told nothing was
  hoisted, the same body is `FloatBlocked`), `cargo test --release --test
  rt_returned_container_inline_producer` (2 passed).

Found and filed while measuring: bug-2100 — a user LINK resource's record is never
freed at its scope drop (`live_bytes` 112 B per binding, also for a plain
`RES h = p::open(1)` and on the pre-bug-1515 compiler), so the LINK test asserts the
close count and timing, not `live_bytes`.

Spec: `mfb spec architecture escape-analysis` (the hoisted temporary's declaration
position, the same-statement exemption, the pseudo-code) and `mfb spec language
resource-management` §15.6 (a resource produced in the container's own initializer).

Goldens expected to move: none. Only programs the gate rejected change outcome; no
golden pins `TYPE_RESOURCE_RETURN_ORDER` for a hoisted temporary (`grep -rl res_tmp
tests --include=build.log` finds none), and the owner of every other temporary is
unchanged, so no `.ir`/`.nir` owner table moves.
