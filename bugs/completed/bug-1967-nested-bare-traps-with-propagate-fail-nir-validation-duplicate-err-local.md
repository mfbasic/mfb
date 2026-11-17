# bug-1967: a bare inline `TRAP` whose handler uses `PROPAGATE`, nested inside another bare `TRAP` handler (inline or function-level), fails the build with the unlocated `NIR local '#err' is declared more than once`

> **Cause (coordinator, phase 37).** Every bare handler (inline in `ast/stmt.rs`, function-level in `ast/items.rs`) gets the one name `SYNTHETIC_TRAP_BINDING` (`#err`); a nested bare handler that uses PROPAGATE materializes a second `#err` local in one function. Fix: mint a unique synthetic name per bare handler and make `ir/verify/ops.rs` recognize the family (prefix), not the one string.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; unlocated internal error)

Status: Fixed (2026-11-16)
Regression Test: tests/rt-behavior/trap/nested-bare-trap-propagate-rt (inline-in-inline, inline-in-function-level, bare-named-bare, bare-expression-statement; an inner recovering handler)

Found by: bug hunt 2026-11-11 (g4)

`mfb spec language error-model` (the TRAP grammar note and §8 rule 4) makes the `(ident)` error
binding optional: "A bare `TRAP` runs the handler without naming the caught error; `PROPAGATE`
still re-raises it", and "The current error is that of the innermost lexically enclosing
handler, named or bare". The parser gives every bare handler the same synthetic binding name
`#err`. When a bare handler is nested inside another bare handler and the inner one uses
`PROPAGATE` (so its error local is actually materialized), both handlers declare the NIR local
`#err` in one function and the NIR validator rejects the module with a one-line, unlocated
internal message. The nesting rule that forbids reusing a *named* binding
(`SYMBOL_DUPLICATE_LOCAL`, rule 4) cannot apply, because the user wrote no name.

**The single correct behavior a fix produces:** the programs below build; the inner `PROPAGATE`
re-raises the inner (innermost bare handler's) error, exactly as the named twin does.

References:

- `./mfb spec language grammar` — "The `(ident)` error binding is OPTIONAL. A bare `TRAP` runs the
  handler without naming the caught error; `PROPAGATE` still re-raises it."
- `./mfb spec language error-model` §8 rule 4 — innermost lexically enclosing handler, "named or bare".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
FUNC main() AS Nothing
  LET n = toInteger("x") TRAP
    LET k = toInteger("y") TRAP
      PROPAGATE
    END TRAP
    RECOVER k
  END TRAP
  io::print(toString(n))
END FUNC
```

- Observed: `error: NIR local '#err' is declared more than once` (exit 1, no file/line).
- Expected: builds; running prints the runtime report `Error: 7-705-0003` located at
  `src/main.mfb:4:13` (the inner call), as the named twin below does.

Function-level form, same error:

```
IMPORT io
FUNC f() AS Integer
  RETURN toInteger("x")
  TRAP
    LET k = toInteger("y") TRAP
      PROPAGATE
    END TRAP
    RETURN k
  END TRAP
END FUNC
FUNC main() AS Nothing
  io::print(toString(f()))
END FUNC
```

Also fails with a named handler in between (bare → `TRAP(e2)` → bare+PROPAGATE) and for
bare-expression-statement traps (`io::print(...) TRAP … END TRAP`).

Contrast (same HEAD, all build and run correctly):

- both handlers named (`TRAP(a)` / `TRAP(b)`) — runs, reports 7-705-0003 at 4:13;
- outer named + inner bare, or outer bare + inner named — runs, same report;
- both bare but the inner handler ends in `RECOVER 1` instead of `PROPAGATE` — prints `1`;
- inner bare handler that `FAIL`s and the *outer* bare handler `PROPAGATE`s — runs.

Found by the grammar fuzzer under `/tmp/bughunt/gfuzz/` (seed 3004, also 3731); hand-minimized
programs `/tmp/bughunt/gfuzz/c/e6.mfb`, `c/e13.mfb`, `c/e4.mfb`, `c/e12.mfb`.

## Root Cause

`src/ast/stmt.rs` (inline postfix trap header) and `src/ast/items.rs` (function-level `TRAP`)
both substitute the single constant `src/ast/parser.rs:SYNTHETIC_TRAP_BINDING` (`"#err"`) when
no `(ident)` is written. Every bare handler in a function therefore names its error local
`#err`. `src/ir/lower/statement.rs:lower_statement` lowers `PROPAGATE` to
`IrOp::Fail { error: IrValue::Local(trap_name) }`, which forces the inner handler's binding to
be declared; the outer bare handler already declared `#err`, and
`src/target/shared/validate/body.rs` rejects the second declaration
("NIR local '{}' is declared more than once"). When the inner handler never reads its error
(no PROPAGATE), the unused binding is not declared, which is why the `RECOVER` contrast builds.
Hypothesis for the fix: give each bare handler a unique synthetic name (e.g. `#err<N>`), or
scope the declaration per handler, keeping `src/ir/verify/ops.rs`'s
`name == SYNTHETIC_TRAP_BINDING` label check working on the new spelling.

## Goal

- Both programs build and behave as their named twins at every `-O` level.

### Non-goals (must NOT change)

- Two *named* nested handlers with the same name stay `SYMBOL_DUPLICATE_LOCAL`.
- The trap label rendering in `src/ir/verify/ops.rs` (bare handlers print without a name).

## Blast Radius

- `src/ast/stmt.rs` inline-trap header and `src/ast/items.rs` function TRAP — the two sites that
  mint `#err`; fixed by this bug.
- `src/ir/verify/ops.rs` — compares against `SYNTHETIC_TRAP_BINDING`; must follow the rename.

## Resolution (bug-staging-56)

Both parse sites (inline header in `ast/stmt.rs`, function-level in `ast/items.rs`) now mint the
binding through `synthetic_trap_binding(enclosing)`: the outermost bare handler keeps `#err`; a bare
handler inside N handlers is `#errN`. The parser tracks `trap_handler_depth` across a handler's
statements. This is the rule the named case already follows (a nested handler's binding differs from
every enclosing one's), not a per-case rename, and sibling handlers keep sharing `#err` as before, so
no existing AST/IR golden changes. `ir/verify/ops.rs` recognizes the family through
`ast::is_synthetic_trap_binding` (prefix; `#` cannot start a user identifier).

Goldens expected to move (measured with `scripts/test-fast.sh ... --accept` over the trap, bare-trap and
vector fixtures, 41 fixtures): exactly one fixture, `tests/rt-behavior/trap/inline-trap-handler-routing-rt`
(`.ast` 1 line and `.ir` 2 lines: `nestedPropagate`'s bare inline handler sits inside the named `TRAP(e)`
handler, so its binding is now `#err1` instead of `#err`). The other fixtures that embed `#err` are
depth 0 and unchanged. `cargo test --bin mfb ... build_replay::replay_shard_11` replays the same fixture and
fails until that golden is regenerated; nothing else in the unit tests moved.
