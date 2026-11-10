# bug-1032: a generic `FUNC gen OF T(x AS T STATE Cur)` called with a `fs::File STATE Cur` argument is rejected; the instantiation carries the clause twice

Last updated: 2026-10-10
Effort: medium (1h–2h)
Severity: LOW-MEDIUM
Class: Correctness (valid program rejected, if the form is legal)

Status: Fixed (bug-staging-41, agent A)
Regression Test: tests/syntax/resources/bug1032_state_only_on_resources_invalid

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

## Fix (bug-staging-41, agent A)

### The rule restored (owner decision 2026-11-09)

A STATE clause is legal only on a resource. The one placement check is `TYPE_STATE_REQUIRES_RESOURCE`; its stray-clause
half lives in `hir::resource_params` (which declaration's clause is stray, moved aside so the declaration types as
the plain value it is) and `ir::shape` (the report).

- A template parameter is never a resource (a parameter cannot be declared `RES`, spec §15 "A parameter is a
  resource because its type is one"; no generic resource type, §15). `take_stray_state` answered "not judged" for a
  type variable; it now answers "not a resource", on the generic HIR (no imports are needed for that answer), so
  `x AS T STATE Cur` is moved aside before monomorphization. The doubled `STATE Cur STATE Cur` came from the clause
  riding into instantiation on top of the `T` the argument bound; it is no longer reachable (no legal form puts a
  clause on `T`; `bump OF T(x AS fs::File STATE Cur, v AS T)` and `pass OF T(x AS T)` with a stateful argument build
  and run as before: `/tmp/bs41a/r1032e` prints `5 7 5` with this compiler and main's).
- The parser parses a `STATE` clause on every binding (`parse_simple_statement`, `parse_top_level_binding`) instead
  of only after `RES`; `take_stray_binding_state` moves a `LET`/`MUT` clause aside unless the bound type is a
  resource, and `check_stray_binding_state` (shape) reports every `LET`/`MUT` clause, local or top-level, whatever its
  type. A `LET`/`MUT` of a resource keeps its clause so only its own `TYPE_RESOURCE_REQUIRES_RES` joins (removing it
  made `TYPE_STATE_MISMATCH` tell the user to "declare `STATE Cur`").
- The report names the declaration: `HirParam::stray_host` / `HirFunction::return_stray_host` record the type the
  clause was written on (monomorphization substitutes `type_`, so the message said "to `fs.File STATE Cur`"), and a
  declaration's clause is reported once however many instantiations carry it (`reported_stray_states`, keyed by file,
  line and slot).

Deleted: the type-variable exemption in `take_stray_state`; the parser's `RES`-only STATE parse (its generic
`MFB_PARSE_UNEXPECTED_TOKEN` "Expected end of statement after binding." and the cascade at `Cur`).

### Measured

- RED: the new fixture under main's compiler (`test-accept.sh /tmp/main-dbg-target/release/mfb …
  bug1032_state_only_on_resources_invalid`): 8 `MFB_PARSE_UNEXPECTED_TOKEN` + 2 `MFB_PARSE_UNEXPECTED_STATEMENT`.
  The doc's repro under main: the three errors above.
- GREEN: the repro gets exactly one diagnostic, `main.mfb:7 TYPE_STATE_REQUIRES_RESOURCE` "Parameter `x` attaches
  `STATE Cur` to `T`, which is not a resource; remove the STATE clause." (also with two instantiations,
  `/tmp/bs41a/r1032b`). The fixture: one `TYPE_STATE_REQUIRES_RESOURCE` per LET/MUT (top-level LET, top-level
  unannotated MUT, local LET, local MUT, LET of `fs::File`) and the template parameter, plus `TYPE_RESOURCE_REQUIRES_RES`
  for the LET of `fs::File`; nothing else.
- `scripts/test-fast.sh --accept bug1032_state_only_on_resources_invalid`: fmt, check, build, skips, accept ok; tests
  FAILED only on `build_replay::replay_shard_07`, which replays the golden predicted below.
- `test-accept.sh` over the 101 fixtures whose sources mention `STATE` (the run matched 1820 fixtures): 1 mismatch,
  the golden below.

### Goldens expected to move

- `tests/syntax/resources/resource-union-state-collection-no-res-invalid/golden/build.log`: keeps its first error
  (the type parser's "A `STATE` clause requires a `RES` collection element"), loses the two parse cascades after it
  ("Expected end of statement after binding.", "… after expression."): the binding now parses the leftover `STATE
  PendingState` as its clause. The parse error still stops the build. Also replayed by
  `build_replay::replay_shard_07` (its expected rule list goes from three `MFB_PARSE_UNEXPECTED_TOKEN` to one).

Spec: `language resource-management` (STATE placement paragraph), `architecture frontend` (shape pass rule list).
Man: `variable` (one sentence).

Not changed (left for the coordinator): a template's `AS RES T` return still gets `TYPE_RES_REQUIRES_RESOURCE` once
per instantiation, naming each concrete type (bug-1460).
