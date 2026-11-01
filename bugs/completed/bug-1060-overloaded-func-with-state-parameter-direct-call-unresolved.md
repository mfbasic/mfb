# bug-1060: a direct call of an overloaded FUNC whose matching overload takes a `STATE` parameter is reported as an unknown identifier

Last updated: 2026-11-01
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness (overload resolution)

Status: Fixed (2026-11-01, bug-staging-28, with bug-1061)
Regression Test: `tests/runtime/rt_state_parameter_calls.rs`

`FUNC p(x AS fs::File STATE Cur)` and `FUNC p(x AS Integer)` are one overload set. `p(f)`, with `f` a `RES fs::File STATE Cur`, fails to build; `apply(p)` with a `FUNC(Integer) AS Integer` parameter is accepted.

**Correct behavior:** the program builds; `p(f)` selects the `STATE Cur` overload and the program prints `7` then `1`.


## Cause (coordinator, bug-staging-28)

- Rule: an overload set is one name; a direct call selects among ALL its members by argument types, a `STATE`-qualified parameter type included (the same type relation a non-overloaded call uses).
- Where: `src/resolver/resolution/body.rs` reports "Callable `p` is not a top-level function" when `function_visible_in_file(file, "p")` is false, so the overload whose parameter is `fs::File STATE Cur` is not found under the set's name at the call site (while `apply(p)`, value position, works). Trace why the STATE overload is not visible under `p` (guess: its registered key carries the STATE spelling).
- Fix together with bug-1061 if the cause is shared (a `STATE` parameter type not compared structurally); restore the rule where the set is registered/looked up, no STATE-specific special case at the call site.

## Failing Reproduction

Measured 2026-10-11 on macOS aarch64 with main's compiler (`/tmp/main-dbg-target/release/mfb`, main at b6bf0327b) and with the batch 22 staging compiler (8592e4505): `mfb build -q --debug`, run with `N=<n>`, reading the `arena.0.*` counters the program prints to stderr at exit (`N=<n> SRC=<dir> /tmp/bs22/bin/probe.sh <mfb> <name>`). `/tmp/g933/data.txt` is a 6-byte file ("hello\n"). The result is the same on both compilers unless a line says otherwise.

Build fails:

```
main.mfb:20 error[2-201-0011 SYMBOL_UNKNOWN_IDENTIFIER]: identifier could not be resolved
               Callable `p` is not a top-level function.
```

`n1_overload_state`:

```
IMPORT io
IMPORT fs
TYPE Cur
  n AS Integer
END TYPE

FUNC p(x AS fs::File STATE Cur) AS Integer
  x.state.n = x.state.n + 1
  RETURN x.state.n
END FUNC
FUNC p(x AS Integer) AS Integer
  RETURN x
END FUNC
FUNC apply(fn AS FUNC(Integer) AS Integer) AS Integer
  RETURN fn(7)
END FUNC
FUNC main AS Integer
  RES f AS fs::File STATE Cur = fs::createTempFile()
  io::print(toString(apply(p)))
  io::print(toString(p(f)))
  RETURN 0
END FUNC
```

## What is known

Not traced. The message is the one bug-836 describes for a call that matches no overload; here an overload does match, so the `STATE` clause on the parameter is probably what the overload match does not accept (guess).

Found during batch 22 (reported by bs22-agent-b, reproduced by the coordinator).

## Fix (bs28-agent-o, bug-staging-28) — one cause with bug-1061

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
