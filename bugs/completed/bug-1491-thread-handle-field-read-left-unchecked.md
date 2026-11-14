# bug-1491: a field read on a `Thread` handle other than `result` is left unchecked: no diagnostic, `Unknown`, and an internal error in native lowering

## Cause (coordinator, bug-staging-43)

**Rule:** a field read is accepted only on a type that has fields (a record, `Error`/`ErrorLoc`, `MapEntry`);
every other known type is rejected at the read. Today `TypeEnv::check_member_access` (`src/ir/verify/members.rs`)
rejects types from a list and lets everything else fall through to a silent `Unknown` (`ThreadHandle` for
`Thread`/`ThreadWorker`, and by reading also `Func`, `ResultOf`, `C(..)`).
**Fix changes:** invert the check: only a field-bearing type (or an unresolved `Named`) passes; every other type gets
`TYPE_FIELD_ACCESS_REQUIRES_RECORD` (a thread keeps `TYPE_THREAD_RESULT_REMOVED` for `result`, and may hint
`thread::waitFor`). **Deletes:** the per-type rejection list the general rule replaces. The native-lowering internal
error (`field_access.rs`) becomes unreachable for these; it stays as an invariant. Expected golden:
`func_thread_result_invalid` gains the root error.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostic missing; internal error reaches the user)

Status: Fixed (bug-staging-43, bs43-agent-a)
Regression Test: tests/runtime/rt_fieldless_type_field_access.rs (`cargo test --release --test rt_fieldless_type_field_access`): one bad read per position (binding, comparison, builtin argument) on a `Thread`, a `ThreadWorker` and a `FUNC` value; `t.result` keeps its rule; record / `Error` / `MapEntry` reads still build

`ir::verify`'s member-access check (`src/ir/verify/members.rs`) reports
`TYPE_THREAD_RESULT_REMOVED` for `t.result` on a thread handle and
`TYPE_FIELD_ACCESS_REQUIRES_RECORD` for primitives, opaque built-ins and unions, but any
other member of a `Thread OF … TO …` (`t.output`) falls through to the "left unchecked"
case and types `Unknown` with no report. `.ai/codegen-invariants.md` "Left unchecked in
a type check means `Unknown`" describes exactly this hazard.

Found by bs42-agent-b while fixing bug-937: it is the clean (`no error behind it`)
`Unknown` that reaches a builtin argument on the source path, which that doc's cause
note names as its stop condition.

## Failing Reproduction

Measured with the bs42-agent-b compiler (`target/release/mfb build -q .`, macOS aarch64):

```
IMPORT io
IMPORT thread
ISOLATED FUNC work(w AS ThreadWorker OF Nothing TO Integer, n AS Integer) AS Integer
  RETURN n
END FUNC
FUNC main AS Integer
  RES t AS Thread OF Nothing TO Integer = thread::start(work, 1)
  IF t.output = 1 THEN
    io::print("eq")
  END IF
  RETURN 0
END FUNC
```

- Observed: `error: native code field access target 'Thread OF Nothing TO Integer' is not a record or variant while lowering if` (no rule code, no location).
- With `io::print(toString(t.output))` instead: only ``Call to `toString` has argument type(s) (Unknown) …`` — the
  argument mismatch is the sole report, standing in for the missing root cause.
- With `LET missing AS Integer = t.output`: only `TYPE_UNKNOWN_VALUE` (golden
  `tests/syntax/threads/func_thread_result_invalid`, line 11).

## Correct behavior

A located root diagnostic at the field read — `TYPE_FIELD_ACCESS_REQUIRES_RECORD` (a thread
handle exposes no fields; read the outcome with `thread::waitFor`), as an opaque built-in
gets — so the `Unknown` it leaves is an `Unknown` from a reported error (bug-937).

## Fix (bs43-agent-a, bug-staging-43)

`TypeEnv::check_member_access` (`src/ir/verify/members.rs`) now asks one classifier,
`fieldless_reason`, an exhaustive `match` over `ParameterType` with no `_` arm: only a
field-bearing type (a nominal record/resource/`Error`/`ErrorLoc`, a `UserOf`, a `MapEntry`)
or an unresolved one (`Unknown`, `Var`, `Arg`) passes; scalars, collections, `#Result`,
`FUNC`, C ABI types and thread handles get `TYPE_FIELD_ACCESS_REQUIRES_RECORD` (a thread names
`thread::waitFor`). The union / opaque / primitive / collection arms it replaces are gone. Two
points the inversion surfaced, both measured by `scripts/test-fast.sh` (build_replay over every
build golden):

- A top-level `STATE` clause is a field: `.state` on a `Stateful` type (a resource union with
  `STATE`, a `ThreadWorker … STATE W`) is accepted before the union/thread arms. Without it 20+
  valid fixtures (`resource_union_state_valid`, `bug693_worker_state`, the injected
  `builtins/http.mfb:591`) were rejected.
- `.state` on a stateless resource inside a state ASSIGNMENT returns without a report (the
  assign path's `TYPE_STATE_INVALID` owns it); before, it fell through to the unchecked case,
  and the general rule would have reported it twice (`threadworker-resource-rules-invalid`
  line 36, golden unchanged).

Measured: the probe from this doc now reports `TYPE_FIELD_ACCESS_REQUIRES_RECORD` at the read
for each position (`target/release/mfb build -q .` in `/tmp/bs43a/p1491`); the comparison no
longer reaches native lowering.

### Expected golden moves (coordinator regenerates)

- `tests/syntax/threads/func_thread_result_invalid/golden/build.log`: gains
  `main.mfb:11 error[2-203-0034 TYPE_FIELD_ACCESS_REQUIRES_RECORD]` for `t.output` (the root
  error; the line-11 `TYPE_UNKNOWN_VALUE` cascade stays until bug-937). The only build.log
  move in `build_replay` (`scripts/test-fast.sh --test rt_fieldless_type_field_access`).
