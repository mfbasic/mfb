# bug-1061: a generic FUNC with a concrete `STATE` parameter beside its `T` parameter cannot be called: template arguments are not inferred

Last updated: 2026-11-01
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness (templates)

Status: Fixed (2026-11-01, bug-staging-28, with bug-1060)
Regression Test: `tests/runtime/rt_state_parameter_calls.rs`

`FUNC bump OF T(x AS fs::File STATE Cur, v AS T)` called as `bump(f, 5)` with `f` a `RES fs::File STATE Cur` fails to build. The `STATE` clause is on a concrete parameter, not on `T` (that case is bug-1032 and waits for an owner decision).

**Correct behavior:** the call builds with `T = Integer`.


## Cause (coordinator, bug-staging-28)

- Rule: template inference binds only the template's variables; a CONCRETE parameter (here `fs::File STATE Cur`) is matched to its argument by the ordinary type relation, `STATE` clause and `RES` marker included, exactly as for a non-generic call (phase 6's one binder, `src/codegen/registry/unify.rs:bind_arguments`).
- Where: `src/monomorph/lower/instantiate.rs` reports "cannot infer template arguments from `fs.File STATE Cur`": the binder's template leaf matching (`Generic::Template`, declared-type identity) rejects the concrete STATE parameter against its argument.
- Fix: the concrete-parameter comparison in the shared binder uses the same STATE-aware relation the non-generic call path uses. Likely the same cause as bug-1060 (one fix). bug-1032 (`T STATE S` on a generic parameter) is NOT in scope: it waits for an owner decision.

## Failing Reproduction

Measured 2026-10-11 on macOS aarch64 with main's compiler (`/tmp/main-dbg-target/release/mfb`, main at b6bf0327b) and with the batch 22 staging compiler (8592e4505): `mfb build -q --debug`, run with `N=<n>`, reading the `arena.0.*` counters the program prints to stderr at exit (`N=<n> SRC=<dir> /tmp/bs22/bin/probe.sh <mfb> <name>`). `/tmp/g933/data.txt` is a 6-byte file ("hello\n"). The result is the same on both compilers unless a line says otherwise.

Build fails:

```
main.mfb:12 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
               Call to `bump` cannot infer template arguments from `fs.File STATE Cur`.
```

`n2_generic_state`:

```
IMPORT io
IMPORT fs
TYPE Cur
  n AS Integer
END TYPE
FUNC bump OF T(x AS fs::File STATE Cur, v AS T) AS T
  x.state.n = x.state.n + 1
  RETURN v
END FUNC
FUNC main AS Integer
  RES f AS fs::File STATE Cur = fs::createTempFile()
  io::print(toString(bump(f, 5)))
  RETURN 0
END FUNC
```

## What is known

Not traced. Near bug-1032 (a `STATE` clause on a generic parameter is instantiated twice).

Found during batch 22 (reported by bs22-agent-b, reproduced by the coordinator).

## Fix (bs28-agent-o, bug-staging-28) — one cause with bug-1060

**Cause (traced).** The front end matched a call's argument against a CONCRETE declared
parameter type by plain identity in two places that ought to use the relation a
non-generic call uses:

- `monomorph::helpers::params_match` (overload selection): `opt_type(param.type_) ==
  Some(actual)`. The declared type is the bare `fs.File` (`HirParam.type_`; the clause
  lives in `state_type`), the argument is `fs.File STATE Cur`, so no member matched,
  `resolve_overload` returned `None`, the call kept the bare name `p`, and the
  post-monomorph resolver pass (where every member is mangled) reported
  `Callable p is not a top-level function` (bug-1060).
- `registry::unify::unify_at`, `Generic::Template` leaf arm: `leaf == concrete`, the
  same bare-vs-stateful identity, so `bind_template` failed with `cannot infer template
  arguments from fs.File STATE Cur` (bug-1061).

The non-generic call's relation is the verifier's: resource bases compared
(`check_call_argument_types` strips both sides with `resource_base_type`), and the
clause's agreement judged once by `check_argument_state_agreement` (bare parameter =
any state; `STATE S` parameter = exactly `S`). The registry already names that base
relation `resource_base_eq` (bug-427; STRICT resource parameters use it).

**Fix.** `resource_base_eq` is now `pub(crate)` and is the relation in both places:
the Template leaf arm and `params_match`. Nothing enumerates a type or name; the
`STATE` agreement stays with the verifier, so a disagreeing state is
`TYPE_STATE_MISMATCH` for a plain, overloaded and template callee alike. An overload
set cannot hold two members differing by `STATE` alone (the resolver's duplicate key
is the bare type, unchanged), so the base relation never makes a call ambiguous.
bug-1032 (`T STATE S`) is untouched: its program's diagnostics are byte-identical
before and after (`diff <(main mfb build -q b1032) <(worktree mfb build -q b1032)`).

**Regression test.** `tests/runtime/rt_state_parameter_calls.rs` (4 tests): the
overloaded direct call (`7`,`1`,`2`), the template with a concrete STATE parameter
(`5`,`s`,`2` — the body's state update is visible to the caller), a bare `fs::File`
parameter accepting a stateful argument for a plain and a template FUNC (`1`,`2`;
the template half also failed on main), and a disagreeing STATE reported as
`TYPE_STATE_MISMATCH` (never an unresolved name or failed inference) for all three
callee kinds. All 4 fail with main's compiler
(`MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo test --release --test
rt_state_parameter_calls`) and pass with the fix.

**Expected golden moves: none (guess, reasoned).** Both relations only widen from
identity to identity-modulo-the-argument's-own-`STATE`, so they change only calls
whose argument carries a `STATE` clause against a concrete leaf, every one of which
failed to build before. The mangled symbol names and overload keys still use the
bare declared type (unchanged). No golden records either old failure
(`grep -rl "cannot infer template arguments from \`[^\`]*STATE" tests` is empty; the
two goldens carrying `is not a top-level function` have no `STATE` in their source).

**Left as-is, for the owner:** `FUNC p(x AS fs::File STATE A)` beside
`FUNC p(x AS fs::File STATE B)` is still `SYMBOL_DUPLICATE_TOP_LEVEL` (same on main).
Whether two members may differ by `STATE` alone is not settled by this doc.
