# bug-1962: `TYPE_THREAD_NOT_SENDABLE` and the `=` comparability diagnostic print a template instantiation's mangled name (`Box$FUNC$$$AS$Integer`, `Box$List$OF$Integer`)

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostic quality: compiler-internal names in user-facing messages)

Status: Open
Regression Test: tests/syntax/diagnostics/generic-record-type-names-in-messages (expects `Box OF FUNC() AS Integer` / `Box OF List OF Integer` in both messages, no `$`)

Found by: bug hunt 2026-11-11 (Y)

Diagnostics that name a user template record instantiation normally render it in
source spelling (`Argument 1 for `take` has type Box OF List OF Integer, expected
Integer.`; `Map key type requires a comparable type, got `Box OF List OF Integer`.`).
Two messages instead print the monomorphizer's internal symbol:

- `TYPE_THREAD_NOT_SENDABLE`: "Call to `thread.start` input requires a thread-sendable
  type, got `Box$FUNC$$$AS$Integer`."
- `TYPE_REQUIRES_COMPARABLE` for `=`/`<>`: "Operator `=` requires compatible comparable
  operands, got Box OF List OF Integer and Box$List$OF$Integer." — the same binding on
  both sides, rendered two different ways in one sentence.

**The single correct behavior a fix produces:** both messages render the type as source
spelling (`Box OF FUNC() AS Integer`, `Box OF List OF Integer`), as every sibling
diagnostic already does; no `$`-mangled name reaches a user message.

References:

- `mfb spec architecture type-name-encoding` (the `$` encoding is an internal symbol form).
- `mfb spec diagnostics` (messages name types as the user wrote them).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
IMPORT thread
TYPE Box OF T
  v AS T
END TYPE
ISOLATED FUNC work(w AS ThreadWorker OF Integer TO Integer, n AS Box OF FUNC() AS Integer) AS Integer
  LET f = n.v
  RETURN f()
END FUNC
FUNC seven() AS Integer
  RETURN 7
END FUNC
FUNC main() AS Nothing
  LET b AS Box OF FUNC() AS Integer = Box[v := seven]
  RES t = thread::start(work, b)
  io::print(toString(thread::waitFor(t)))
END FUNC
```

- Observed: `./src/main.mfb:15 error[2-203-0063 TYPE_THREAD_NOT_SENDABLE]: ... Call to `thread.start` input requires a thread-sendable type, got `Box$FUNC$$$AS$Integer`.`
- Expected: same diagnostic, `got `Box OF FUNC() AS Integer``.

```
IMPORT io
TYPE Box OF T
  v AS T
END TYPE
FUNC main() AS Nothing
  LET b AS Box OF List OF Integer = Box[v := [1]]
  io::print(toString(b = b))
END FUNC
```

- Observed: `error[2-203-0061 TYPE_REQUIRES_COMPARABLE]: ... Operator `=` requires compatible comparable operands, got Box OF List OF Integer and Box$List$OF$Integer.`
- Expected: `... got Box OF List OF Integer and Box OF List OF Integer.`

Contrast (correct today): `Set OF Box OF List OF Integer { b }`, `collections::contains(l, b)`
and `Map OF Box OF List OF Integer TO Integer {}` all say `got `Box OF List OF Integer``.

## Root Cause

Both messages format with `ParameterType::name()`:
`src/ir/verify/resources/sendability.rs:require_thread_sendable` (`type_.name()`) and
`src/ir/verify/operands.rs` (the `BinaryOp::Equal | BinaryOp::NotEqual` arm,
`let (lt, rt) = (lt.name(), rt.name())`). When the IR type is the monomorphized named
record (its name is the encoded symbol), `name()` returns the mangled form. The sibling
messages that render correctly start from the declared generic form. Why the right
operand of `b = b` reaches the verifier as the instantiated record while the left keeps
the generic form is unexplained (guess: the right operand is re-typed through
`infer_type` on the lowered value, the left through the binding's declared type).

## Goal

- Both repros print the source spelling; no message contains `$`.

### Non-goals (must NOT change)

- The rule ids, locations and wording otherwise.

## Blast Radius

- Other `format!(... .name())` sites in `src/ir/verify/**` that can receive an
  instantiated record — latent, not measured; a grep for `.name()` inside `self.emit(`
  calls lists the candidates.
