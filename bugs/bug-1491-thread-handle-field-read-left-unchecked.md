# bug-1491: a field read on a `Thread` handle other than `result` is left unchecked: no diagnostic, `Unknown`, and an internal error in native lowering

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostic missing; internal error reaches the user)

Status: Open
Regression Test: (proposed) tests/syntax/threads/thread-handle-unknown-field-invalid, one bad read per position (binding, comparison, builtin argument)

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
