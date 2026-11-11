# bug-1058: passing an Integer to a `fs::File STATE Cur` parameter reports two diagnostics for one mistake

## Cause (coordinator, bug-staging-42)

**Rule (same as 937):** STATE agreement is judged only for an argument that is a resource of the parameter's base
type; a wrong-type or `Unknown` argument belongs to the argument-mismatch rule alone.
**Where:** `check_call_argument_types` (`src/ir/verify/calls.rs`) calls `check_argument_state_agreement` before and
regardless of the base-type check (direct and function-value paths).
**Fix changes:** gate the state check on the argument being a resource whose base type is assignable to the
parameter's (and not `Unknown`), covering the rewritten-builtin path too. Expected golden:
`tests/syntax/http/http_async_wrongarg_invalid/golden/build.log`. The mismatch text's missing STATE clause is out of scope.
**Deletes:** nothing expected.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Diagnostics quality

Status: Fixed (bug-staging-42, bs42-agent-b)
Regression Test: tests/syntax/resources/state-param-wrong-type-arg-invalid (golden build.log); unit tests `ir::verify::tests::state_agreement_scope::*` (direct, FUNC-value and rewritten-builtin paths, plus a bare resource still refused)

`wantsCur(1)`, where `wantsCur` declares `x AS fs::File STATE Cur`, reports
`TYPE_CALL_ARGUMENT_MISMATCH` (an Integer is not a `fs::File`) and then
`TYPE_STATE_MISMATCH` claiming the argument "carries no STATE". The second repeats the first
in a misleading form: an Integer is not a resource and has no STATE to carry.

**Correct behavior:** one diagnostic, `TYPE_CALL_ARGUMENT_MISMATCH`.

## Failing Reproduction

Measured 2026-10-11 with main's compiler (`/tmp/main-dbg-target/release/mfb`, main at dcf790e9a, macOS aarch64): `mfb build -q --debug`, run with `N=<n>`, reading the `arena.0.alloc_calls`, `arena.0.free_calls` and `arena.0.live_bytes` lines the program prints to stderr at exit. `/tmp/g933/data.txt` is a 6-byte file ("hello
").

`N=10 /tmp/bs21/bin/probe.sh /tmp/main-dbg-target/release/mfb wc1`: `BUILD FAIL`,

```
/tmp/bs21/p/wc1/src/main.mfb:12 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
               Argument 1 for `wantsCur` has type Integer, expected fs.File.
/tmp/bs21/p/wc1/src/main.mfb:12 error[2-203-0129 TYPE_STATE_MISMATCH]: a resource's STATE type is fixed at its owning binding and every other declaration of it must agree
               Argument 1 for `wantsCur` is declared `STATE Cur` but carries no STATE; a parameter cannot attach one — declare `STATE Cur` on the owning binding.
```

```
IMPORT io
IMPORT fs
TYPE Cur
  n AS Integer
END TYPE

FUNC wantsCur(x AS fs::File STATE Cur) AS Integer
  RETURN x.state.n
END FUNC

FUNC main AS Integer
  io::print(toString(wantsCur(1)))
  RETURN 0
END FUNC
```

## What is known

The first diagnostic also prints the expected type as `fs.File`, without the `STATE Cur`
the parameter declares. Not traced: the second diagnostic looks like the agreement check
running on an argument that already failed the type check. No existing bug document covers
it (searched `bugs/` and `bugs/completed/` for `carries no STATE`; only bug-998, completed,
about a `STATE` on a non-resource parameter).

Found during batch 21.

## Fix (bug-staging-42)

`check_call_argument_types` (`src/ir/verify/calls.rs`) asks `state_agreement_applies`
before `check_argument_state_agreement` on both paths (a FUNC value's callable type and
a named signature, which includes a builtin's rewritten source-companion body): the
argument's base type must not be `Unknown`, must be a resource (`is_resource_type`, a
resource union included) and must be assignable to the parameter's base type. A
wrong-type argument is then the argument-mismatch rule's alone (on the rewritten path,
`check_builtin_call_args`'). The missing `STATE` clause in the mismatch's expected-type
text is out of scope, as the cause note says.

A clean `Unknown` argument (`wantsCur(t.output)`, bug-1491) was never judged here either
(`infer_type` is `None` for it, so the loop `continue`d): it fails in native lowering
before and after this change (measured with this compiler and with
`/tmp/main-dbg-target/release/mfb`: `error: native code field access target 'Thread OF
Nothing TO Integer' is not a record or variant while lowering return`).

Expected golden moves (measured: `/tmp/bs42b/sweep.sh` over all 1784
syntax/rt-behavior/rt-error fixtures, compared byte-for-byte with the post-bug-936
sweep; only this one changed):

- `tests/syntax/http/http_async_wrongarg_invalid/golden/build.log`: both
  `TYPE_STATE_MISMATCH` records (lines 8 and 10, `http.pump(42)` and
  `http.ready("nope")`) go away; each line keeps its `TYPE_CALL_ARGUMENT_MISMATCH`.
  The fixture's record list is also pinned by the unit test
  `codegen::engine::tests::builtins_codegen::build_replay::replay_shard_01`, which fails
  until the golden is regenerated.
