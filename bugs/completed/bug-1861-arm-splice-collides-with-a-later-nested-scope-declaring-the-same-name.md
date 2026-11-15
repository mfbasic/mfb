# bug-1861: an `IF` arm spliced into its parent (a constant-condition fold, or loop unswitching at `-O3`) collides with a *later nested* block that declares the same local: "NIR local '…' is declared more than once"

> **Cause (coordinator, phase 28; ONE fix with bug-1682).** See bug-1682's Cause note: the splice guard in `branches.rs:simplify_body` and `unswitch.rs:unswitch_in_body` sees only the parent's own-level binds, so an arm's top-level bind collides with a later NESTED declaration of the same name. The one shared deep guard fixes both bugs; commit them separately (RED tests for each repro), the second commit only adds the nested-scope coverage and test.
> Place: as in bug-1682. Fix: as in bug-1682. Deletes: as in bug-1682.

Last updated: 2026-11-14
Effort: small (<1h)
Severity: HIGH
Class: Correctness (a valid program is rejected at `-O1`+; an internal error reaches the user with no location)

Status: Fixed (bug-staging-47, phase 28)
Regression Test: tests/runtime/rt_optimizer_levels_agree.rs:a_spliced_arm_does_not_collide_with_a_later_nested_declaration (repro 1, the later `FOR k` contrast, repro 2's `u1` and its `WHILE` twin `w1`; built at `-O0`..`-O3`, output and exit status exact)
Found by: bug hunt 2026-11-11 (S)

Two Opt1 rows take the statements of one `IF` arm and splice them into the enclosing
body: branch simplification (Level 1, when the condition is a literal `TRUE`/`FALSE`)
and loop unswitching (Level 3, when the condition is loop-invariant). Both check that
the arm's top-level `LET`s do not clash with the parent's **own top-level** `LET`s
(`plans::loops::scope_bind_names`). Neither checks the blocks nested *later* in the
parent. Once the splice moves the arm's `LET a` up to the parent level, `a` is still
live when a later `IF`/`WHILE` block in the parent declares its own `LET a`. NIR
validation sees that as a nested redeclaration and fails the build with the bare,
unlocated `error: NIR local 'a' is declared more than once`.

The source is valid. The two `a`s live in sibling blocks, and `mfb spec language
bindings-and-scope` makes a name a duplicate only while the earlier binding is live.
The same program builds at `-O0`, and also when the second block comes *before* the
spliced arm (repro 1's mirror, `u2` below).

This is **not** bug-1682. bug-1682 is two spliced arms at the same level, caused by a
stale `body_scope` in `branches::simplify_body`. Fixing that staleness does not fix
this bug: here only one arm is spliced, and the other declaration sits one scope
deeper, where `scope_bind_names` never looks.

**Correct behavior:** the program builds at every level and prints the `-O0` output.
Either the splice declines when an arm's top-level name is declared anywhere later in
the parent (at any depth), or it renames the spliced names.

References:

- `mfb spec tooling cli-reference` (`src/docs/spec/tooling/07_cli-reference.md`, the `-O` row): "Every level is behavior-preserving, so the level changes only the emitted code, never a program's observable results".
- `mfb spec language bindings-and-scope` ("No shadowing of an in-scope local": a name
  is a duplicate only while the earlier one is live).
- `src/optimizer/opt1/branches.rs` module doc and `src/optimizer/opt1/unswitch.rs`
  (the comment at the `scope_bind_names` guard: "their own-level declarations must not
  collide, or the specialized copy declares a name twice").
- `src/target/shared/validate/body.rs:validate_ops` gives each `If` arm a
  `locals.clone()`, so a name already in the parent's map cannot be re-bound inside a
  nested arm.
- Related: bug-1682 (same symptom, a different missing check in the same guard).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q -O<N> .`, macOS aarch64).

Repro 1, branch simplification (fails at the default level):

```
IMPORT io
LET verbose AS Boolean = TRUE
FUNC main() AS Nothing
  MUT n AS Integer = 2
  IF verbose THEN
    LET msg AS String = "starting"
    io::print(msg)
  END IF
  IF n > 1 THEN
    LET msg AS String = "done"
    io::print(msg)
  END IF
END FUNC
```

- Observed `-O0`: prints `starting`, `done`.
- Observed `-O1`, `-O2`, `-O3`: `error: NIR local 'msg' is declared more than once`, no
  executable.

Repro 2, loop unswitching (`-O3` only):

```
IMPORT io

FUNC u1(n AS Integer, flag AS Boolean) AS String
  MUT acc AS String = ""
  FOR i = 1 TO n
    IF flag THEN
      LET a AS String = "T" & toString(i)
      acc = acc & a
    END IF
    IF i > 1 THEN
      LET a AS String = "x"
      acc = acc & a
    END IF
  NEXT
  RETURN acc
END FUNC

FUNC main() AS Nothing
  io::print(u1(3, TRUE) & " " & u1(3, FALSE))
END FUNC
```

- Observed `-O0`/`-O1`/`-O2`: `T1T2xT3x xx`.
- Observed `-O3`: `error: NIR local 'a' is declared more than once`.
- Expected: `T1T2xT3x xx` at every level.

Contrast cases (measured, same binary):

- A later `FOR k = 1 TO 2` loop variable collides the same way with a spliced
  `IF verbose THEN LET k AS String = … END IF`. Its `-O1`/`-O2`/`-O3` build fails with
  `error: NIR local 'k' is declared more than once`, and `-O0` prints `starting`, `1`,
  `2`. A later `FOR EACH k` fails too.
- A later inline `TRAP(e)` handler does **not** collide with a spliced `LET e`: that
  builds and runs at every level.

- The second block is a `WHILE acc = "zz" … LET a …` instead of an `IF`: also fails at
  `-O3`.
- The nested `IF i > 1 … LET a` comes *before* the invariant `IF flag`: builds and runs
  at `-O3`. At that point the spliced `a` is not yet declared, so there is nothing to
  collide with.

## Root Cause

`src/optimizer/opt1/branches.rs:simplify_body` (the `scope_bind_names(arm).is_disjoint(&body_scope)`
guard) and `src/optimizer/opt1/unswitch.rs:unswitch_in_body` (the same guard inside its
`find_map`) both compare the arm's top-level binds against
`plans::loops::scope_bind_names(parent)`. That set holds only the parent's own-level
`Bind`s. A `Bind` of the same name inside a later nested body of the parent (an `If`
arm, a loop body, a `MATCH` case) is invisible to it. After the splice, the parent
declares the name at its own level, and `validate_ops` rejects the later nested
declaration, which now shadows a live local.

## Goal

- Both repros (and the `WHILE` contrast) build and print the `-O0` output at `-O0`..`-O3`.

### Non-goals (must NOT change)

- Folding and unswitching that do not collide keep firing (the
  `optimizer-loop-shapes-rt` fixture's `unswitchable` and `-v` fire counts).
- Making NIR validation accept shadowing. The scoped validation is what caught this bug.

## Blast Radius

- `opt1::branches::simplify_body`: fixed by this bug.
- `opt1::unswitch::unswitch_in_body`: fixed by this bug.
- `opt1::peel`, `opt1::fission`, and the unswitch else-copy: they duplicate through
  `freshened_clone`, which renames every declared name, so they are unaffected
  (inspected; peel measured clean on the probes above).
- `opt1::rotate`: wraps the loop in a new `If` without flattening, so it is unaffected.

## Fix

Landed with bug-1682 (its commit holds the code): the one guard
`plans::loops::arm_splice_collides`, asked by `branches::simplify_body` and
`unswitch::unswitch_in_body`, checks the arm's own-level `Bind`s against every name the
statements after the arm declare at any depth (`plans::loops::declared_names`), so a later
nested `LET`, `FOR`/`FOR EACH` variable or `TRAP` binding of the name declines the splice.
bug-1682's own repro needed this half (see its Fix), so this commit adds only the coverage.

Measured: the regression program fails at HEAD's main compiler
(`/tmp/main-dbg-target/release/mfb`, via `MFB_TEST_EXE`): `-O1`/`-O2` `NIR local 'msg' is
declared more than once`, `-O3` `NIR local 'a' ...`; with the fix every level prints
`starting`, `done`, `loop`, `1`, `2`, `T1T2xT3x xx`, `W1W2 `. Unswitching that does not collide
keeps firing: `u1` with the nested local renamed `b` reports `Loop unswitching: 1` at `-O3 -v`
and prints `T1T2xT3x xx`; `optimizer-loop-shapes-rt` still reports `Loop unswitching: 1`.

Spec: no topic changes (the `-O` row's contract is restored, not altered).

Goldens expected to move: none expected (as bug-1682).
