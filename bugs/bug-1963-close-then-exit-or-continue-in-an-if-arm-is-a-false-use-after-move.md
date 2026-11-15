# bug-1963: closing a resource in an `IF` arm that then ends with `CONTINUE`/`EXIT` makes every later read of it in the loop body a false `TYPE_USE_AFTER_MOVE`

> **Cause (coordinator, phase 31).** Rule: the use-after-move check follows control flow: an arm that ends in `CONTINUE`/`EXIT` does not fall into the code after `END IF`; its moves flow to the loop's next iteration head (CONTINUE) or past the loop (EXIT), not to the join (spec §14.9 states divergence as RETURN/FAIL/os::exit only: update it with the fix).
> Place: `src/ir/verify/resources/mod.rs:check_resource_moves`, the `diverges` closure: `Return|Fail|ExitProgram || self.leaves_scanned_loop(op)`; `leaves_scanned_loop` is `false` outside a bug-852 back-edge scan, so an arm ending in `ExitLoop`/`ContinueLoop` counts as falling through and its close is unioned into what the code after `END IF` sees.
> Fix: an arm whose path ends in `ExitLoop`/`ContinueLoop` of the loop being checked is divergent for the join; the moves it made are carried to where control actually goes (the loop head's back-edge scan / the loop exit), so a close in a `CONTINUE` arm is still seen at the next iteration's read of an OUTER resource (still an error) but not at the in-iteration read after the IF. Do not special-case the repro shape.
> Deletes: the `false` answer of `leaves_scanned_loop` outside a scan, if the new rule makes it redundant.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected)

Status: Open
Regression Test: tests/rt-behavior/resources/close-then-continue-in-branch-rt (FOR/WHILE, loop-local and outer resource, CONTINUE and EXIT; prints the reads of the iterations that did not close)

Found by: bug hunt 2026-11-11 (Y)

The static move check (`mfb spec language memory-semantics` §14.9) merges the moves
of an `IF`/`MATCH` arm back into the code after the construct "only if the arm falls
through". An arm that ends with `CONTINUE FOR`/`CONTINUE WHILE`/`EXIT FOR`/`EXIT DO`
does not fall through: control goes to the loop's back edge or past the loop, never to
the statement after `END IF`. The checker nevertheless treats such an arm as falling
through, so the common "close it and skip this item" idiom is rejected:

```
FOR i = 1 TO 3
  RES f AS fs::File = fs::open(path, "read")
  IF i = 2 THEN
    fs::close(f)
    CONTINUE FOR
  END IF
  io::print(fs::readAll(f))     ' error: TYPE_USE_AFTER_MOVE
NEXT
```

The same arm ending in `RETURN` is accepted, and the loop back-edge scan (bug-852)
already knows that `EXIT`/`CONTINUE` leave the scanned path — only the ordinary branch
merge does not.

**The single correct behavior a fix produces:** an arm whose top level ends in an
`EXIT` or `CONTINUE` (of any enclosing loop) is a diverging arm for the join after its
construct, exactly like `RETURN`/`FAIL`/`os::exit`, so its moves do not reach the code
after `END IF`. (Its moves still reach wherever that `EXIT`/`CONTINUE` goes: the back
edge — handled by bug-852's scan — or the code after the loop.)

References:

- `mfb spec language memory-semantics` §14.9 — "An arm that diverges (a top-level
  RETURN/FAIL/os::exit) cannot reach the code after the branch, so its moves are dropped
  from the merge". The parenthetical omits EXIT/CONTINUE; the same paragraph's reasoning
  ("cannot reach the code after the branch") covers them, and the next paragraph treats
  EXIT/CONTINUE as leaving the path. The spec list should gain EXIT/CONTINUE in the fix.
- `mfb spec language control-flow` — EXIT/CONTINUE semantics.
- bugs/completed/bug-852-loop-carried-double-close-not-diagnosed.md (added the back-edge
  scan; its non-goal fixture `loop-body-close-resource-rt` has close + `EXIT FOR` with
  nothing after the `END IF`, so this shape was never exercised).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64);
`/tmp/bughunt/semantics/f.txt` holds `hi`.

```
IMPORT io
IMPORT fs
FUNC main() AS Nothing
  FOR i = 1 TO 3
    RES f AS fs::File = fs::open("/tmp/bughunt/semantics/f.txt", "read")
    IF i = 2 THEN
      fs::close(f)
      CONTINUE FOR
    END IF
    io::print(toString(i) & fs::readAll(f))
  NEXT
END FUNC
```

- Observed: `./src/main.mfb:10 error[2-203-0055 TYPE_USE_AFTER_MOVE]: binding is used after move`.
- Expected: builds; prints `1hi` and `3hi`.

Same rejection (measured) for:

- `EXIT FOR` in place of `CONTINUE FOR` (loop-local `f`);
- `WHILE k < 3 ... IF k = 2 THEN fs::close(f) / CONTINUE WHILE / END IF / io::print(... fs::readAll(f))`;
- an outer resource: `RES f = ...` before the loop, body `IF i = 1 THEN fs::close(f) / EXIT FOR / END IF / io::print(fs::readAll(f))`.

Contrast: the same body with `RETURN` in place of `CONTINUE FOR` builds and runs (exit 0).

## Root Cause

`src/ir/verify/resources/mod.rs:check_resource_moves` — the `diverges` closure decides
whether a branch's moves merge into the join:

```
let diverges = |ops: &[IrOp]| -> bool {
    ops.iter().any(|op| {
        matches!(op, IrOp::Return { .. } | IrOp::Fail { .. } | IrOp::ExitProgram { .. })
            || self.leaves_scanned_loop(op)
    })
};
```

`leaves_scanned_loop` answers `false` outside a bug-852 back-edge scan, so during the
real check an arm ending in `IrOp::ExitLoop`/`IrOp::ContinueLoop` counts as falling
through, and its close is unioned into the set the code after `END IF` sees.

## Goal

- The repro and the three variants build and print the reads of the non-closing iterations.
- An outer resource closed before `EXIT FOR` and read after the loop is still `TYPE_USE_AFTER_MOVE`
  (the move must flow to the loop's exit join, not vanish).

### Non-goals (must NOT change)

- bug-852's back-edge diagnostics (`loop-body-close-outer-resource-invalid`).
- Close + `CONTINUE` of an outer resource that is read on the next pass stays rejected.

## Blast Radius

- `diverges` is the single join predicate for IF/ELSE, MATCH, and TRAP arms in
  `check_resource_moves` — fixed by this bug. A fix that simply adds ExitLoop/ContinueLoop
  to `diverges` would lose the move at the loop's exit: an `EXIT` arm's moves must be
  carried to the code after the loop (latent hazard of the naive fix; name it in review).
