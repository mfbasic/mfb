# bug-1682: two sibling `IF` blocks on a constant-true condition that each declare the same local fail the build with the unlocated internal error "NIR local '…' is declared more than once"

> **Cause (coordinator, phase 28; ONE fix with bug-1861).** Rule: the optimizer never produces a module that declares one NIR local twice in a scope (`target/shared/validate/body.rs:validate_ops`): a spliced arm's names must not collide with ANY name the receiving body declares, at any nesting depth, including names spliced a moment earlier.
> Place: the splice guard in `src/optimizer/opt1/branches.rs:simplify_body` compares the arm's own-level binds with `body_scope`, computed once before the loop and never updated as arms are spliced into `result`; bug-1861 shows the same guard also ignores names declared in later nested bodies, and `opt1/unswitch.rs:unswitch_in_body` has a copy of it.
> Fix: ONE shared guard (a deep declared-names set of the receiving body that grows with each splice) used by both `simplify_body` and `unswitch_in_body`; a colliding splice is declined (or its locals renamed through the existing renaming helper if one exists), never emitted. Do not enumerate the repro shapes.
> Deletes: the two private copies of the own-level-only guard.

Last updated: 2026-11-14
Effort: small (<1h)
Severity: HIGH
Class: Correctness (valid program rejected at the default optimization level; internal error reaches the user)

Status: Fixed (bug-staging-47, phase 28)
Regression Test: tests/runtime/rt_optimizer_levels_agree.rs:constant_if_siblings_declaring_one_local_build_at_every_level (the repro plus an `IF TRUE` pair binding `k` at two types; built at `-O0`..`-O3`, output and exit status exact)
Found by: bug hunt 2026-11-11 (J)

A common configuration idiom — a top-level `LET verbose AS Boolean = TRUE` tested
by several `IF verbose THEN` blocks, each with its own block-local `LET` — fails to
build at the default `-O1` with no file, line or rule code:

```
error: NIR local 'msg' is declared more than once
```

The program is valid: `mfb spec language bindings-and-scope` ("Bindings die at
`END`/scope exit"; only a name *already live* is `SYMBOL_DUPLICATE_LOCAL`), and the
same program builds and runs at `-O0`, and with a non-constant condition at any level.

**Correct behavior:** the program builds at every optimization level and prints the
same output as at `-O0`.

References:

- `mfb spec language bindings-and-scope` §"No shadowing of an in-scope local" (a
  name is a duplicate only while the earlier one is live).
- `src/optimizer/opt1/branches.rs` module doc: a fold must not "declare a name twice".
- Side note (doc drift, not this bug's fix): `mfb man variable` says "Within one
  function a name is declared once, whatever block it sits in", which is stricter
  than the spec and than measured behavior (sibling `WHILE`/`IF` blocks with a
  non-constant condition accept the same name). One of the two should be aligned.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q`, macOS aarch64):

```
IMPORT io
LET verbose AS Boolean = TRUE
FUNC main() AS Nothing
  IF verbose THEN
    LET msg AS String = "starting"
    io::print(msg)
  END IF
  io::print("work")
  IF verbose THEN
    LET msg AS String = "done"
    io::print(msg)
  END IF
END FUNC
```

- Observed (`-O1`, the default, and `-O2`): `error: NIR local 'msg' is declared more
  than once`, build fails.
- Observed (`-O0`): builds; prints `starting`, `work`, `done`.
- Expected: builds at every level; prints `starting`, `work`, `done`.

Also measured failing: `IF TRUE THEN` twice, `IF 1 < 2` / `IF 2 < 3` (folded
constants), and different types for the two locals (`Integer` then `String`).

Contrast cases that build today:

- `IF TRUE THEN LET y ... END IF` followed by a plain `LET y` in the enclosing body
  (the fold's guard sees the enclosing `y` and declines).
- `IF TRUE` then `IF FALSE` (only one arm is spliced).
- The same two blocks with a run-time condition (`IF n >= 0`), or two `WHILE TRUE`
  blocks.

## Root Cause

`src/optimizer/opt1/branches.rs:simplify_body` splices the taken arm of a constant
`IF` into the enclosing body. Its guard checks that the arm's own-level names are
disjoint from `body_scope`, but `body_scope` is computed once, from the body
*before* the loop (`scope_bind_names(ops)` ahead of `ops.drain(..)`), and is never
updated as arms are spliced into `result`. The first `IF verbose` arm is spliced
(its `msg` is not in the original body), and the second arm passes the same stale
check, so `result` ends up with two `Let msg` at one level.
`src/target/shared/validate/body.rs:validate_ops` then rejects the module, and that
error string is printed bare.

## Goal

- After each splice, the spliced arm's own-level names join the set the next fold
  is checked against (or the second fold is declined / its locals renamed), so the
  module never holds a duplicate.

### Non-goals (must NOT change)

- Constant-branch folding stays enabled for arms whose names do not collide.
- Do not weaken the NIR duplicate-local validator.

## Blast Radius

- `src/optimizer/opt1/branches.rs:simplify_body` — fixed by this bug.
- Other passes that splice a nested body into its parent with a once-computed
  scope set (`super::plans::loops::scope_bind_names` callers, e.g. peel/unswitch/
  fuse) — latent, same pattern; not measured here, worth checking in the fix.

## Fix

Measured cause: the Cause note holds, with one correction to the commit split it planned.
Growing the set alone does not fix this repro: with `result`'s own-level names as the set, the
first `IF verbose` arm is spliced (nothing at the top level is called `msg` yet) and the second is
declined, which leaves `LET msg` live at the top level and a nested `LET msg` after it, the
bug-1861 shape, and the build fails with the same error (measured with that version of the
guard). So the deep half of the guard is needed by this bug's own repro and lands here; the
bug-1861 commit adds its repros and test.

- `plans::loops::arm_splice_collides(arm, before, after)` is the one guard: the arm's own-level
  `Bind`s must not meet a name `before` declares at its own level (the body as it stands, earlier
  splices included, so the set grows with each splice) nor a name `after` declares at any depth
  (`declared_names`: `Bind`s, `FOR`/`FOR EACH` variables, `TRAP` bindings). A declaration nested
  inside `before` is out of scope by the arm, so it does not decline the fold (the validator gives
  each nested body its own copy of the scope, `validate::body::validate_ops`).
- `branches::simplify_body` walks a pending list and asks the guard with `result` and the
  statements still to come; the once-computed `body_scope` is gone.
- `unswitch::unswitch_in_body` asks the same guard with the statements before and after the `IF`
  in the loop body; its private `scope_bind_names` comparison is gone.
- A colliding splice is declined (the `IF` stays). No renaming: a renamed local would change the
  name the debugger shows for it.

Measured: the repro at `-O0`..`-O3` prints `starting`, `work`, `done` (`mfb build -q -O<N>` on a
copy of the repro, fixed compiler); the main compiler `/tmp/main-dbg-target/release/mfb` fails
`-O1`..`-O3` with `NIR local 'msg' is declared more than once`. Folds that do not collide keep
firing: `optimizer-loop-shapes-rt` at `-O3 -v` reports `Loop unswitching: 1`, `Branch
simplification / folding: 0` with both compilers.

Spec: no topic changes. The contract (`mfb spec tooling cli-reference`, the `-O` row) is restored,
not altered.

Goldens expected to move: none expected. A fold that the old guard took and the new one declines
needs an arm whose own `LET` name is also a LATER loop variable, `FOR EACH` variable or `TRAP`
binding (a later nested `LET` of the name failed the build before); no fixture is known to have
that shape (guess, not measured).
