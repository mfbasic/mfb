# bug-1032: a generic `FUNC gen OF T(x AS T STATE Cur)` called with a `fs::File STATE Cur` argument is rejected; the instantiation carries the clause twice

Last updated: 2026-10-10
Effort: medium (1h–2h)
Severity: LOW-MEDIUM
Class: Correctness (valid program rejected, if the form is legal)

Status: Open
Regression Test: (proposed) a compile-fail test: the repro gets one STATE-on-non-resource diagnostic at line 7; a `LET`/`MUT` with a STATE clause is rejected

## Cause (coordinator, bug-staging-41)

The rule (owner decision, 2026-11-09, below): a STATE clause is legal only on a resource. It is never on a `LET` or
`MUT`, and never on a generic parameter not declared a resource. One placement check enforces it, with one named
diagnostic that states the rule. Find where STATE clauses are checked today (`TYPE_STATE_INVALID` /
`TYPE_STATE_MISMATCH`), and make that the single place. The parser's generic `MFB_PARSE_UNEXPECTED_TOKEN` for
`LET ... STATE` becomes that diagnostic (parse the clause, reject it in the check), with no cascade. The doubled
`STATE Cur STATE Cur` in template instantiation must not be reachable afterwards. If a legal form can still reach
it, fix the substitution to apply the clause once.

**Owner decision (2026-11-09): "STATE may only be used on Resources. A STATE may never be used on a LET or MUT."**
So `T STATE S` on a generic type parameter that is not declared a resource is NOT legal. The declaration
`x AS T STATE Cur` gets one diagnostic at line 7 (the STATE clause is on a non-resource), and none of the three errors
below. A STATE clause on a `LET` or `MUT` binding is rejected everywhere, whatever its type. The rule belongs in the
one place that checks where a STATE clause may appear, not in template instantiation. The doubled `STATE Cur STATE Cur`
must not appear after the fix. Check whether a generic parameter can be declared a resource at all, and whether such a
form exists; if it does and `T STATE S` there still doubles the clause, that is this bug too.

Measured 2026-11-09 with main's compiler (a3bb4b742c, `~/.cache/mfb-full-suite/target/release/mfb build`): `LET a AS
Integer STATE Cur = 1` and `LET g AS fs::File STATE Cur = f` (and the same with `MUT`) are already rejected, but only by
the parser's generic `MFB_PARSE_UNEXPECTED_TOKEN` ("Expected end of statement after binding."), plus a cascade error on
the same line at `Cur`. The fix gives every misplaced STATE clause one named diagnostic that states the rule ("STATE
is only allowed on a resource"), the generic parameter and LET/MUT alike, with no cascade.

When `T` is bound to `fs::File` from a `fs::File STATE Cur` argument, the instantiation `gen$fs$File$STATE$Cur` has a
parameter type `Cur STATE Cur`: the clause is applied once from the argument and once from the declaration.

## Failing Reproduction

Measured on 2026-10-10 with main's compiler (`/tmp/main-dbg-target/release/mfb`, main at 3fa35d543, macOS aarch64),
`cd /tmp/bs19-found/a5 && /tmp/main-dbg-target/release/mfb build -ast -ir`:

```
IMPORT io
IMPORT fs
TYPE Cur
  n AS Integer
END TYPE

FUNC gen OF T(x AS T STATE Cur) AS Integer
  RETURN x.state.n
END FUNC
FUNC main AS Integer
  RES f AS fs::File STATE Cur = fs::createTempFile()
  io::print(toString(gen(f)))
  RETURN 0
END FUNC
```

Three errors:

- `main.mfb:8 TYPE_UNKNOWN_VALUE`: `RETURN value does not have a known type.`
- `main.mfb:12 TYPE_STATE_MISMATCH`: `Argument 1 for gen$fs$File$STATE$Cur is declared STATE Cur STATE Cur but carries
  STATE Cur; a parameter observes a resource's state, it cannot re-type it.`
- `main.mfb:7 TYPE_STATE_INVALID`: `Parameter x STATE type Cur STATE Cur must be a copyable, defaultable data type.`

## What is known

The doubled `STATE Cur STATE Cur` in the messages shows where the clause is duplicated. The place in template
instantiation that appends it was not traced (guess: substituting `T` with a type that already carries `STATE`, then
re-applying the parameter's own clause). The bug-998 agent reported the same message for a variant of this program.

Found by the bug-998 agent while fixing bug-998 (batch 19).
