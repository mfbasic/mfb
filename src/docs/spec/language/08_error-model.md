# 8. Error Model — Implicit Failure, One `TRAP` per Function

## 8.1 The core rule

Every function call either **produces its value** or **fails with an `Error`**. On success the value is delivered directly (auto-unwrapped). On failure, control immediately transfers to the enclosing `TRAP`; if there is no `TRAP`, the function fails with that same `Error` to *its* caller.

```basic
LET x = toFloat(input)    ' on success: x = v
                            ' on failure: jump to TRAP, or fail to the caller carrying e
```

There is **no `TRY` keyword and no `GOTO`**. Propagation is the default behavior of calling a function; a call auto-propagates **unless** a postfix inline `TRAP` is attached to its expression (§8.4), which overrides the default for that one expression.

After named arguments and defaults are bound, function arguments are evaluated in parameter declaration order (§6). If any argument expression fails, later arguments are not evaluated and the error routes to the enclosing `TRAP` or propagates to the caller.

When an error path leaves a scope, any live resource bindings in that scope are closed by lexical drop (§14.7, §15) before the final error reaches the enclosing `TRAP` or caller.

## 8.2 Entering the error path

Use `FAIL` to fail explicitly with an `Error`:

```basic
IF n < 0 THEN FAIL error(77050002, "negative")
```

`FAIL e` routes to the enclosing `TRAP`; with no trap, the function fails to its caller carrying `e`.

## 8.3 The `TRAP` block — one keyword, two scopes

`TRAP(e)` traps errors in two scopes. A **function-level** `TRAP(e)` at the bottom of a `FUNC` traps every error from the body; an **inline** `TRAP(e)` attached postfix to a single expression traps just that expression (§8.4). Both bind an `Error` named by the parenthesized identifier, so no type annotation is needed.

```basic
FUNC readAge(input AS String) AS Integer
  LET n = toInteger(input)             ' auto-propagates on failure
  IF n < 0 THEN FAIL error(77050002, "negative")
  RETURN n

  TRAP(err)
    io::print("Bad age: " & err.message)
    RETURN 0                           ' function succeeds with default
  END TRAP
END FUNC
```

Each `FUNC` may declare **at most one** function-level `TRAP`, at the bottom, after normal flow.

The `(err)` binding is **optional**. When the handler does not reference the caught error, write a bare `TRAP` (no parentheses); it behaves identically to a `TRAP(err)` whose `err` is unused. The error is still caught and remains internally bound, so `PROPAGATE` in a bare handler re-propagates the same `Error` — with its `code`, `message`, and `source` unchanged — exactly as a named handler does; the code below is equivalent to the `TRAP(err) / PROPAGATE` form:

```basic
FUNC relay() AS Integer
  RETURN mightFail()

  TRAP
    PROPAGATE                            ' re-raise the caught error, unnamed
  END TRAP
END FUNC
```

Trap outcomes:

| Statement | Meaning | Produces | Scope |
|-----------|---------|----------|-------|
| `RECOVER v` | bind `v` and continue after the trap | binding gets `v` | inline only |
| `RETURN v` | function succeeds | success value `v` (a bare `RETURN` in an `AS Nothing` function: `NOTHING`) | both |
| `PROPAGATE` | re-propagate the current `err` | failure carrying `err` | both |
| `FAIL e2` | replace/wrap the error | failure carrying `e2` | both |

The function-level `TRAP` is **diverging-only**: it has no `RECOVER`, because at function scope there is no failing statement to resume into. It may convert the error into the function's final success value with `RETURN` (a bare `RETURN` in a function declared `AS Nothing`), rethrow the same error with `PROPAGATE`, or replace it with `FAIL`. Once control enters a function-level `TRAP`, the failed expression is abandoned.

```basic
TRAP(err)
  PROPAGATE                            ' bubble the same error
END TRAP
```

```basic
TRAP(err)
  FAIL error(77060001, "load failed: " & err.message)   ' wrap with context
END TRAP
```

## 8.4 Local error handling (inline `TRAP`)

To handle an error at the call site instead of auto-propagating, attach a **postfix inline `TRAP`** to the expression. The happy value auto-unwraps into the binding exactly as a normal call; on error the handler block runs with `e : Error` and must either **`RECOVER` a value** (bound into the binding, then continue at the statement after `END TRAP`) or **diverge** (`RETURN`, `FAIL`, `PROPAGATE`, or an `EXIT` form).

```basic
RES f = fs::openFile(path) TRAP(e)
  io::print("could not open: " & e.message)
  RECOVER fs::openFile(fallbackPath)   ' supply a File and continue
END TRAP
LET line = fs::readLine(f)
```

An inline `TRAP` is legal only as the value of a `LET`/`MUT`/`RES` binding, an assignment, or a bare expression statement. It scopes to exactly **one** expression, and covers **every** fallible call inside that expression, not only its outermost one: in `LET b = outer(inner(x)) TRAP(e)` a failure of `inner` runs the handler, and a `RECOVER` there skips the rest of the expression, so `outer` is never called. It equally covers **every raising operator** in that expression — a division by zero, an arithmetic overflow, a `Float` that overflows to infinity, a comparison whose `Integer` or `Float` operand is out of range for the `Fixed` it is converted to, a `Map` literal whose non-constant keys turn out equal (`ErrInvalidArgument`, `./mfb spec language collections`): in `LET d = two(1 / z, 2) TRAP(e)` the division's failure runs the handler and `two` is never called. Which node raised makes no difference. A **short-circuited** operand — the right side of `AND`/`OR` — keeps its conditional evaluation: it runs only when the left side does not already decide the result (for `AND` when it is true, for `OR` when it is false), and only then can it raise; a fallible call, raising operator or raising comparison in it that does fail runs the same handler and skips the rest of the expression. In `LET n = count(ready AND load(path)) TRAP(e)`, `load` is called only when `ready`, its failure runs the handler, and `count` is then never called; with `ready` false, `load` never runs and `count(FALSE)` is the value. To wrap several *statements*, use the function-level `TRAP`. Every path through the handler must `RECOVER` or diverge; falling through to `END TRAP` is a compile error (there must be no path that leaves the binding unset). For a value-less trapped call (a function declared `AS Nothing`, user or built-in), `RECOVER` takes no operand.

The inline `(e)` binding is likewise **optional**: when the handler ignores the error, write a bare `TRAP` (e.g. `LET n = toInteger(s) TRAP / RECOVER -1 / END TRAP`). As with the function-level form, the error stays internally bound, so a bare inline handler may still `PROPAGATE` it unchanged. A bare handler nested inside other bare handlers (inline or function-level) is bound to a name distinct from every enclosing bare handler's (`#err` outermost, `#err` plus the number of enclosing bare handlers inside; a named handler never collides and does not count), so its `PROPAGATE` re-raises the innermost handler's error. [[src/ast/parser.rs:synthetic_trap_binding]] The handler's error is bound whenever any expression of the handler reads it, including a `MATCH` `CASE` value (`CASE 0 + e.code`). [[src/ir/lower/inline_trap.rs:ops_read_local]]

Use the same construct for ordinary absence — `RECOVER` the recoverable case, bail on the rest:

```basic
IMPORT errorCode

LET user = getUser(id) TRAP(e)
  IF e.code = errorCode::ErrNotFound THEN RECOVER defaultUser   ' use default, continue
  FAIL e                                                        ' any other error: bail
END TRAP
```

`MATCH` does not intercept call errors. A call used as a `MATCH` scrutinee auto-unwraps like every other call site; `MATCH` matches successful values, including literals, enums, and unions (§9).

## 8.5 `RETURN` semantics

`RETURN v` **always** means function success with the value `v`, whether it appears in the body or in the `TRAP`. It does not resume at the failed expression. In a function declared `AS Nothing`, a bare `RETURN` is the value-less early success exit, and falling through to `END FUNC` also succeeds (rules 8–9). `RETURN` never produces an error. `FAIL` and `PROPAGATE` produce errors.

An `Error` is ordinary data to `RETURN`. In a function declared `AS Error`, `RETURN error(90000001, "x")` succeeds: the caller receives the `Error` as its value and no handler runs, whether the value is built there, is an inline handler's caught `e`, or is the function-level handler's. `FAIL error(90000001, "x")` is the failure. `RETURN` checks its operand against the declared success type like a binding does, so returning an `Error` from a function whose success type is not `Error` (`Integer`, `Nothing`, …) is `TYPE_RETURN_MISMATCH`, never an implicit failure. [[src/ir/verify/compat.rs:check_return_type]] A `RETURN` whose operand fails does not complete: the operand's error is a new failure at that point and routes as rule 3 describes, so `RETURN toString(again(1))` in an inline handler sends `again`'s error to the function-level handler or the caller and returns nothing.

## 8.5a `Error` and `ErrorLoc` record shapes

The trap payload is always the built-in read-only record `Error`:

| Type | Field | Field type |
|------|-------|------------|
| `Error` | `code` | `Integer` |
| `Error` | `message` | `String` |
| `Error` | `source` | `ErrorLoc` |
| `ErrorLoc` | `filename` | `String` |
| `ErrorLoc` | `line` | `Integer` |
| `ErrorLoc` | `char` | `Integer` |

Both are read-only: an `Error`/`ErrorLoc` cannot be user-constructed (`TYPE_READ_ONLY_RECORD_CONSTRUCTOR`) or `WITH`-updated (`TYPE_READ_ONLY_RECORD_UPDATE`), and accessing any other field is a compile error (`TYPE_UNKNOWN_FIELD`). `Error.source` is stamped at the origin where the error is created (by `error(...)`, a trapping built-in, or a failing call) and is **not** rewritten as the error propagates, so it always points at the original failure site. A collection or `String` self-update the compiler lowers in place (`xs = collections::removeAt(xs, 0)`, `s = strings::mid(s, 5, 1)`, at a local, a module global, a record field through `WITH`, or in a `FOR EACH` body) stamps the same origin the copying form of that call does: the line and column of the right-hand call.[[src/codegen/collection/assign/self_update/mod.rs:try_inplace_self_update]] `error(code AS Integer, message AS String) AS Error` is the only way to build an `Error` in source.

Every raise site carries its own location, which becomes `Error.source`. A call, a runtime-helper call and an arithmetic operator carry the call's or the operator's line and column. A `Map` literal whose keys collide at run time (`ErrInvalidArgument`, `./mfb spec language collections`) carries the line of the statement that holds it, with `char` 1: the IR and NIR `MapLiteral` node takes the lowering's current statement location, because statements carry no column. That location also stamps an allocation failure inside the literal's build. [[src/ir/lower/expression.rs:lower_expression_with_expected]] [[src/target/shared/nir/mod.rs:source_loc]] [[src/codegen/engine/value/builder_values/mod.rs:value_loc]] A located literal is written to a package as its own append-only value tag (25), so a payload written before the field still decodes, with no location, and `BINARY_REPR_VERSION` is unchanged. [[src/ir/binary/value_codec.rs:encode_value]]

A native runtime helper has no MFB-level origin, so the call site stamps its error: `emit_stamp_runtime_helper_error` [[src/codegen/error/emission/builder_error_emission.rs:emit_stamp_runtime_helper_error]] builds the call's `ErrorLoc` and parks the error as one owned `Error` block (result tag `RESULT_ERR_BLOCK_TAG`), which the catcher adopts. A helper normally returns a loose error with a fixed registered message. A helper that reports an OS status (the `audio` package, `mfb spec stdlib audio`) instead returns an already-parked block with a runtime-built message and no source, through `_mfb_rt_fail_status` [[src/codegen/error/emission/fail_status.rs:lower_fail_status_helper]]. Its call sites re-stamp that block with their own `ErrorLoc` through `_mfb_rt_restamp_parked_error` [[src/codegen/error/emission/fail_status.rs:lower_restamp_parked_error_helper]], on the propagating path and before an inline `TRAP` adopts it, so `e.source` is the call site either way. Only the packages in `PARKING_HELPER_PACKAGES` [[src/codegen/error/constants/error_constants.rs:PARKING_HELPER_PACKAGES]] carry that branch at their call sites, and the build rejects a helper outside the list that calls `_mfb_rt_fail_status`.

A builtin written in MFBASIC has no place in the program either, so an error its body raises takes the location of the program's call, as a native builtin's does. In such a body — the builtin's injected source, its helpers and lambdas included — a raise, an `error(...)` record and a runtime-helper stamp carry line `0` [[src/codegen/error/emission/builder_error_emission.rs:error_position]] [[src/codegen/engine/value/builder_values/lower_inner.rs:unplaced_error_loc]] and its call sites stamp nothing, so the error travels unlocated to the first call in the program's code, which fills it in through `_mfb_rt_locate_error` [[src/codegen/error/emission/builder_error_emission/locate.rs:emit_locate_error_body]], on the propagating path and before an inline `TRAP` adopts it. An error the program's own code raised — in a callback the builtin calls — arrives located and keeps its origin. A builtin's leaf helper inlined into the program's code takes the call's location [[src/optimizer/opt1/inline.rs:inline_call]]. Which functions are a builtin's is decided where the source is injected, not by a file path a project could also spell [[src/ir/lower/decls.rs:lower_function]]; a compiled package's copies are recognised by the injected file they carry, where the package declares a builtin-internal name in it [[src/ir/package.rs:home_declarations]] [[src/internal_name.rs:is_builtin_internal]]. A binding's initializer is no body the program calls, so an error in it keeps the binding's own location.

`code` is an ordinary `Integer` and is not validated: any value is accepted. Use a runtime registry code where one genuinely carries the right meaning (`errorCode::ErrInvalidArgument` for a bad argument, `errorCode::ErrPathNotFound` for a missing file). For a failure the registry does not model — a binding surfacing a C library's own error enum, say — use the generator `9` range (`90000000`–`99999999`) reserved for user-defined codes, rather than offsetting onto the `7-705-*` range where the value would collide with an unrelated standard name. See `./mfb spec diagnostics error-codes` for the convention and its caveats.

## 8.5b Internal result type names

The runtime's private representation of a fallible outcome (§8.8) is the internal type `#Result OF T`, whose success member is `#Ok`. Both are spelled with the internal sigil `#`, which the lexer rejects in a user identifier, so no source spelling reaches either: `Result` and `Ok` are ordinary identifiers. A user may declare `TYPE Result`, `TYPE Ok`, a union member of either name, or a template `TYPE Result OF T`, and construct, match, export and import them like any other type; `typeName` reports the user's name. A source `Result OF T` with no such declaration is an unknown type (`SYMBOL_UNKNOWN_TYPE`) like any undeclared name. The resolver treats the internal placeholder `Unknown` — and any currently active template parameter — as always resolved, so neither produces an unknown-type diagnostic. [[src/types.rs:RESULT_TYPE]] [[src/types.rs:RESULT_SUCCESS_MEMBER]] [[src/internal_name.rs:INTERNAL_SIGIL]] [[src/resolver/resolution/types.rs:resolve_type]]

`Err` is an ordinary identifier too: a user union member `TYPE Err` binds in `CASE Err(e)` like any other member, and an undeclared `Err[…]` is `SYMBOL_UNKNOWN_TYPE`. Constructor resolution special-cases only `Error`, the built-in record: when a constructor's type name is `Error`, the type-name resolution step is skipped (only the arguments are resolved). [[src/resolver/resolution/body.rs:resolve_expression]]

## 8.6 Rules

1. At most one function-level `TRAP` per function, at the bottom, after normal flow.
2. The trap payload is always `Error`; written `TRAP(err)` with no type. The same spelling is used for the inline and function-level forms. The `(err)` binding is optional in both forms: a bare `TRAP` handler runs without naming the error but still catches it (so `PROPAGATE` re-raises it unchanged).
3. The function-level trap block is entered by a failure from the normal body, including a checked operator, a call, `FAIL`, or propagation out of an inline handler. `FAIL` or `PROPAGATE` inside the function-level handler fails to the caller; it does not re-enter that handler, and neither does any other failure in its body (a failing call or `RETURN` operand). An inline `TRAP` protects its expression, not its handler: a failure inside an inline handler — a failing call, a failing `RECOVER` operand (no recovery happens), a failing `RETURN` operand (no return happens) — is a new error that replaces the caught one and leaves the handler, reaching the function-level handler when the inline `TRAP` is in the normal body, otherwise the caller. A handler may hold a nested inline `TRAP` over a new expression; that handler catches only its own expression's failures. It is never reached by fall-through. Every route into it first closes the function's own resources (a resource parameter or a `FOR EACH` element is not the function's to close), so the handler may not use one: a read of such a binding in the handler is `TYPE_USE_AFTER_MOVE`, exactly as a read after `fs::close(h)` is. The function's other locals that have completed initialization stay live for the handler (see §8.6a for the current checking limitation); a `Thread` is one of the function's resources, so it is dropped on the way like any other. [[src/ir/verify/resources/mod.rs:check_resource_moves]] [[src/codegen/engine/control/builder_exits.rs:trap_route_cleanups]]
4. `PROPAGATE` is valid inside a function-level `TRAP` or an inline `TRAP` handler (it refers to the current `err`). The current error is that of the **innermost lexically enclosing** handler, named or bare: in a nested inline handler it is the nested error, and once the nested `TRAP` statement has completed by `RECOVER` it is the outer handler's error again, unchanged. `PROPAGATE` re-raises that error with its `code`, `message` and `source` intact. [[src/ir/lower/statement.rs:lower_statement]] A nested handler must name its error differently from an enclosing one (`SYMBOL_DUPLICATE_LOCAL`). Elsewhere it is a compile error (`TYPE_PROPAGATE_REQUIRES_TRAP`); use `FAIL e` instead. `FAIL`'s operand must be `Error`-typed (`TYPE_FAIL_REQUIRES_ERROR`). [[src/rules/table/type_check.rs:TYPE_PROPAGATE_REQUIRES_TRAP]] [[src/rules/table/type_check.rs:TYPE_FAIL_REQUIRES_ERROR]]
5. With no enclosing `TRAP`, any failure (from `FAIL` or an auto-propagated call) becomes the function's failure to its caller.
6. The completion checker must establish that a function-level `TRAP` has no reachable normal fall-through path: it must return, propagate/fail, or terminate the program. The conservative completion check below also accepts a plain `os::exit(...)` statement.
7. For a value-producing `FUNC`, the completion checker must establish that no reachable normal fall-through path remains. `RETURN value`, failure, and a plain `os::exit(...)` statement end the path; function fall-through is a compile error. See the conservative completion check below.
8. A function declared `AS Nothing` with no `TRAP` may fall through to `END FUNC`, which succeeds with `NOTHING`; a bare `RETURN` (or `RETURN NOTHING`) ends it early the same way. [[src/ir/verify/mod.rs:collect_diagnostics_with]]
9. A function declared `AS Nothing` with a function-level `TRAP` must end every normal path before the `TRAP` with `RETURN`, `FAIL error`, or a plain `os::exit(...)` statement. Falling through from the normal body into the `TRAP` is a compile error (`TYPE_TRAP_FALLTHROUGH`).
10. An executable entry point's uncaught failure terminates the process as an unhandled runtime error: the process exits with code `255`, and stderr receives the failed-thread report specified in §8.7. [[src/codegen/error/report.rs:lower_error_report]] Give the entry point a `TRAP` for graceful handling.
11. An inline `TRAP` is legal only as the value of a `LET`/`MUT`/`RES` binding, an assignment, or a bare expression statement, and traps exactly one expression — every fallible call **and every raising operator** in it, however deeply nested. A `TRAP` is legal on **any well-typed expression** in those positions (owner decision 2026-10-05, review 3.1 Option 1) — a call, an operator-only expression, a comparison, a plain read, a package constant — so whether a program compiles never depends on how precisely fallibility is inferred. The protected expression is the **complete** value with the language's precedence: in `LET v = a / b / c / d TRAP(e)` a zero divisor in any position runs the handler at once, the remaining divisions are skipped, and `RECOVER` supplies the value of the whole right-hand side, not of the last division. An expression that cannot fail draws the advisory `TYPE_INLINE_TRAP_DEAD_HANDLER` and runs with its value. [[src/ir/lower/inline_trap.rs:lower_inline_trap]] [[src/ir/verify/resources/flow.rs:check_inline_trap_scrutinee]] A short-circuited `AND`/`OR` operand is covered too, and evaluated only when selected (§8.4): `LET b = f(t AND fx < big) TRAP(e)` with `fx` a `Fixed` and `big` an out-of-range `Integer` runs the handler with `ErrOverflow` when `t` is true and calls `f(FALSE)` when it is false. (`TYPE_INLINE_TRAP_SHORT_CIRCUIT_CALL`, which used to reject these, is retired; plan-165-C.) [[src/ir/lower/inline_trap.rs:wrap_trap_hoists]] `LET d = 1 / z TRAP(e)` catches the division exactly as `LET d = f(1 / z) TRAP(e)` does, and `LET c = inner(x) + 1 TRAP(e)` catches both `inner`'s failure and the `+`'s overflow. A comparison that converts an `Integer` or `Float` into `Fixed` raises at the comparison (`LET b = fx < big TRAP(e)`). Trapping changes where a failure goes, never whether or when it happens: an Integer failure is immediate, and a `Float` expression keeps exactly the observation boundaries it has untrapped (`./mfb spec language types`) — the bound or assigned value is observed as it is untrapped, and a discarded `Float` expression, which has no boundary untrapped, is not observed trapped either. A transient non-finite intermediate may still recover (`f(1.0 / (1e200 * 1e200)) TRAP(e)` passes `0.0` and runs no handler), a comparison operand is still not observed, and `a * b ± c` still contracts. A non-finite value that reaches a boundary inside the trapped expression — an argument, or the bound value — and a `Float` `MOD`/`^` domain error at its operator both run the handler, in source order. [[src/ir/lower/trap_hoist.rs:trap_hoist_kind]] Trapping a provably-**infallible** inline-lowered built-in — `len`, `typeName`, every total `bits::*` op (all except the variable shifts `sl`/`sr`/`sra`, which trap `ErrInvalidArgument` on an out-of-range count), and the non-allocating pure-query / default-returning members `collections::contains`/`hasKey`/`getOr` — is **allowed** but the handler is dead code, flagged by the advisory warning `TYPE_INLINE_TRAP_DEAD_HANDLER` (the program still compiles and runs, returning the call's value; the handler never fires, exactly as a `TRAP` on an infallible user `FUNC` would behave). The inline-lowered `general` predicates (`isEven`, `isOdd`, `isPositive`, `isNegative`, `isZero`, `isEmpty`, `isNotEmpty`, `isNumeric`) never fail: trapped, they lower as they do untrapped, the result is an always-`Ok` value and the handler never runs (the census does not yet flag it with `TYPE_INLINE_TRAP_DEAD_HANDLER`). [[src/codegen/engine/value/builder_values/lower_call.rs:try_inline_general_predicate]] A `vector::*` record constructor is too, and its value is delivered as the record. [[src/codegen/engine/value/builder_values/inline_calls.rs:deliver_ok_value]] A call through a function value is an ordinary fallible call whatever the binding that holds the function — a local, a parameter or a module-level `LET`/`MUT` — so the handler is live. [[src/codegen/engine/value/builder_values/lower_call.rs:lower_function_value_call_result]] `toString` is fallible on every overload: each builds a new `String` and can raise `ErrOutOfMemory`, `toString(<List OF Byte>)` also raises `ErrEncoding` on an ill-formed UTF-8 sequence, and a run-time precision outside 0..32 raises `ErrInvalidArgument`, so a handler on it is live and it is never flagged `TYPE_INLINE_TRAP_DEAD_HANDLER`. The allocating `collections` members (`keys`, `values`, `append`, `prepend`, `removeKey`, `replace`, and the Set `add`/`remove`/`toList`) build a new collection and declare `ErrOutOfMemory`, so a handler on them is live, not dead. **Exception: the string-concatenation operator `&`.** `&` allocates a new `String` exactly like `toString` does, and a failed allocation inside it raises `ErrOutOfMemory` at runtime same as any other allocation — but, unlike `toString`, `&` is **not** treated as fallible by this census, by the inline-`TRAP`-liveness/dead-handler check above, by function fallibility (the "can fail" census below in this section)[[src/ir/verify/trap_init.rs:total_functions]], or by the declared-errors guards: `LET s = a & b TRAP(e)` compiles with `TYPE_INLINE_TRAP_DEAD_HANDLER` — `&` does not count as a raise site, so the handler can never run (likewise `LET s = name() & b TRAP(e)` when `name` is proven infallible) — and `&` alone does not make an enclosing function fallible. This is a deliberate exception (owner decision 2026-10-04, bug-814's open question), not an oversight parallel to the one `toString` used to have (bug-807): treating every concatenation as fallible would force an error path through nearly all text-building code, where `toString`'s far rarer call sites could absorb that cost. No other MFBASIC operator allocates — there is no infix operator on `List`/`Map`/`Set`, only `collections::*` calls — so `&` is this exception's entire scope, not an example of a larger class. `mfb audit`'s own fallibility census has the identical blind spot for the same reason (`src/audit/collect/source.rs`'s `Expression::Binary` walk only follows nested calls, never the operator itself). **A built-in is infallible here only with positive proof** (owner decision 2026-10-04: missing or unknown information counts as "can fail"): it has an inline lowering, **every** one of its overloads declares no error, and a raise-checking guard covers it — a declared-errors sweep that lowers the member on every backend and compares the error codes its code loads with the declaration, or, for `len`/`typeName`, a per-overload row that compiles a real call. An empty error list with no such guard is a claim, not a proof, and the handler stays live; so does a call whose argument types are unknown, and a call to a function imported from a package, whose `.mfp` carries no fallibility metadata. The guarded set is data the census and the guards share, and a test fails when the census grants a member no guard covers. [[src/codegen/builtins/totality_proof.rs:member_is_proven_total]] A guard that finds an undeclared raise makes the member declare it, and it becomes fallible: `strings::left`/`right`/`padLeft`/`padRight` raise and declare `ErrInvalidArgument`, and `astrings::fromString` declares `ErrOutOfMemory`, so a handler on any of them is live. `collections::sum` is fallible and retains its handler. [[src/codegen/builtins/mod.rs:inline_builtin_is_infallible]] A built-in whose `Float` result can leave binary64 raises at the call, with or without a `TRAP` and wherever the call sits in an expression: `collections::sum` checks its `Float` total and raises `ErrFloatOverflow`, so `LET t = collections::sum(xs)`, `LET c = 1.0 / collections::sum(xs)` and either one under an inline `TRAP` all fail the same way. [[src/codegen/builtins/collections/func_sum.rs:lower_sum]] The same holds for an inline built-in's `Float` argument, which is an observation boundary like any call argument: `math::abs(x * x)` raises when `x * x` overflows. [[src/codegen/engine/value/builder_values/inline_calls.rs:lower_abi_inline_args]]
12. Every path through an inline `TRAP` handler must end in `RECOVER` or a diverging statement (`RETURN`, `FAIL`, `PROPAGATE`, or an `EXIT` form). Falling through to `END TRAP` is a compile error. A `RECOVER` ends the handler wherever it sits in it, inside a `FOR`, `FOR EACH`, `WHILE` or `DO` loop of the handler included: it leaves every handler loop it is in, nothing after it in the handler runs, and execution continues after `END TRAP` with its value. A loop never ends a handler path by itself (the check does not count its iterations, so a `DO` loop is no exception), so a handler whose only `RECOVER` is inside a loop still needs a `RECOVER` or diverging statement after it. [[src/ir/lower/inline_trap.rs:normalize_handler]] [[src/ir/shape/statements.rs:walk_handler]]
13. `RECOVER` is valid only inside an inline `TRAP` handler; it is a compile error in a function-level `TRAP` or anywhere else (`TYPE_RECOVER_OUTSIDE_INLINE_TRAP`). `RECOVER`'s value must be assignable to the trapped expression's success type; it carries a value iff that type is not `Nothing`. Supplying the wrong type, omitting a value when one is required, or supplying a value for a value-less trapped expression is `TYPE_RECOVER_TYPE_MISMATCH`. The handler binding is scoped to the handler block only. A call to a function declared `AS Nothing` — user or built-in, such as `fs::writeAll` — participates in auto-propagation and inline `TRAP` like any other call, and its handler ends in a bare `RECOVER`:

    ```basic
    fs::writeAll(f, "done") TRAP(e)
      io::print(e.message)
      RECOVER            ' the trapped call's success type is Nothing
    END TRAP
    ```
14. An inline `TRAP` on a fallible inline-lowered member traps the real runtime
    error, with the happy value auto-unwrapping and the handler running on failure.
    This covers the index/range members `collections::get`/`set`/`insert`/`removeAt`
    and `strings::mid`/`find` (index-out-of-range, range, not-found) **and** the
    callback members `collections::forEach`/`transform`/`filter`/`reduce` (a failing
    user callback routes its `Error` to the handler; the member frees its own
    loop-scoped intermediates first, so a partially-built result leaks nothing).
    Conversion built-ins like `toInteger` and `toString(<List OF Byte>)` (whose UTF-8
    decode raises `ErrEncoding`), helper-backed built-ins like `fs::*`, and user
    `FUNC` calls all support inline `TRAP` the same way. (Infallible inline
    built-ins are also legal — see rule 11 — but their handler is dead code.)

### Completion and divergence

**Normal fall-through** reaches the end of a block without returning, raising an
error, or terminating the program. **Divergence**, relative to that continuation,
means execution does not reach it; this includes nontermination, but a call that
merely *may* fail or never return is not proof of divergence on every path.

The current completion checker is conservative: it recognizes `RETURN`, `FAIL`
and a plain `os::exit(...)` statement, an `IF` whose two arms both terminate, and an exhaustive
`MATCH` whose arms all terminate. `PROPAGATE` lowers to failure. Loops do not
establish completion, even `WHILE TRUE`; calls do not establish completion even
when their implementation never returns. A trailing function-level `TRAP` does
not terminate the normal body: the body and handler are checked separately.
These are the accepted proof forms, not a general termination analysis.
[[src/ir/verify/resources/flow.rs:block_always_returns]]
[[src/ir/verify/ops.rs:check_ops]]

### 8.6a Handler-local visibility and initialization

Name visibility is not definite initialization. The body's top-level locals are
visible in a function-level handler, but the handler may **read** one only if it
is initialized on every failure edge that reaches the handler. A failure inside a
declaration's own initializer, or in any statement before it, enters the handler
before that local exists. So a local declared at or after the first statement
that can fail may not be read there (`TYPE_TRAP_LOCAL_UNINITIALIZED`). Parameters
are always readable. A local declared before anything can fail is readable even
if it is later reassigned, because a failed replacement leaves the earlier value
in place (§14.2).
[[src/ir/verify/trap_init.rs:locals_unbound_on_some_failure]]

"Can fail" is the same census the compiler uses for function fallibility: `FAIL`,
an arithmetic operator that can raise (a negative literal cannot), a comparison
that converts an `Integer` or `Float` operand to `Fixed` (an operand of unproven
type counts; see `./mfb spec language types`), a `Map` literal whose keys can
collide at run time (two or more keys, not all constants), a counted `FOR` (its
increment is checked), and a call, unless the callee is a built-in proven total or a
project function proven unable to let an error out.
[[src/ir/fallible.rs:comparison_can_raise]] The census covers every expression
the function evaluates, a `MATCH` scrutinee, each `CASE` value and each `WHEN`
guard included. [[src/ir/fallible.rs:statement_escapes]] An imported callee is assumed to fail. A call or operator
under an inline `TRAP` is captured by that handler and is not an edge into this
one. The census is applied to the IR, so a decoded package is held to the same
rule as source. [[src/ir/verify/trap_init.rs:total_functions]]

For example, when `mightFail()` precedes `LET value = 42`, a handler's
`RETURN value` is rejected; declaring `value` first makes it valid. The function's
own resources are governed by the trap-cleanup rule instead (rule 3): every
handler read of one is already a use after close.

## 8.7 Program entry point

An executable program starts at the root-package function named by `project.json` `entry`, defaulting to `main`. The entry point may be any one of these source shapes; empty parentheses are optional for zero-argument entries:

```basic
FUNC main AS Nothing
END FUNC

FUNC main(args AS List OF String) AS Nothing
END FUNC

FUNC main AS Integer
END FUNC

FUNC main(args AS List OF String) AS Integer
END FUNC
```

The actual name is the manifest entry value, so `main` above is illustrative. The accepted entry signatures are closed: the entry must have success type `Integer` or `Nothing`, and the only allowed parameter is one `List OF String` argument. Multiple matching entry declarations, a missing entry declaration in an executable, any other parameter list, or any `FUNC` entry return type other than `Integer` or `Nothing` are compile-time errors. [[src/manifest/entry.rs:validate_entry_point]]

When an entry declares `args AS List OF String`, the runtime passes the command-line argument vector as an owned immutable list. `collections::get(args, 0)` is the program name as invoked by the host. Subsequent elements are user arguments in order.

Process result mapping:

| Entry outcome | Process behavior |
|---------------|------------------|
| `FUNC ... AS Nothing` entry succeeds | Exit code `0`. |
| `FUNC ... AS Integer` succeeds with `n` | Exit code `n` for `0..=255`; an out-of-range result fails with `ErrOverflow`. [[src/codegen/engine/function/entry/mod.rs:lower_program_entry]] |
| `os::exit(n)` executes | Run stack-wide lexical cleanup, then exit with code `n`. |
| Entry fails with an uncaught error carrying `err` | Write the failed-thread report below to stderr and exit with code `255`. |

Process environment access is provided by `os::getEnv`, `os::getEnvOr`, `os::hasEnv`, `os::setEnv`, `os::unsetEnv`, and `os::environ`; see `./mfb spec stdlib os`. [[src/codegen/builtins/os/mod.rs:register]]

An error escaping a thread's entry function writes this report to stderr, followed
by a blank line:

```text
Thread:   0x00000000
Error:    7-705-0009
Message:  Operation was interrupted before completion.
Location: src/main.mfb:564:13
```

`Thread` is the MFB runtime identity: zero for the main MFB thread, otherwise the
worker's control-block address, printed in lowercase hexadecimal with at least
eight digits. It is not an OS thread ID and may be reused after a worker's control
block is freed. `Error` formats the numeric code as `g-sss-nnnn` (for example,
`77050010` becomes `7-705-0010`); short custom codes remain unpadded. `Message`
contains the error message verbatim. `Location` is the original source file,
line and column; propagation preserves that origin. A null origin (for example,
a native startup failure) omits the Location line.
[[src/codegen/error/report.rs:lower_error_report]]

Every failed worker reports before publishing its result and freeing its arena,
even when its parent later handles that result. Its failure does not itself exit
the process. The one exception is a worker that finishes after the process began
exiting: the main thread's entry leaving by any path (returning, failing, or
`os::exit` anywhere) marks the process exiting before its cleanups drop a `Thread`
handle, and a worker that reaches its report after the mark — the drop's own
cancellation, typically `ErrInterrupted` from a blocked `thread::receive` — ends
without one. A worker that failed before the mark has already reported. The mark is
set before the drop takes the worker's control-block lock and read under that lock,
so a worker cancelled by an exit's drop never reports, at any load.
[[src/codegen/engine/control/builder_exits.rs:emit_thread_exit_mark]] The main thread reports separately if its own entry fails. Reports
are emitted at failure time, not collected at process shutdown. Errors handled
within a thread and successful thread exits produce no report. Complete reports
are serialized by the thread-table lock in programs that start workers; their
fields cannot interleave with another failed-thread report. Other stderr writers
are not serialized by this lock.
[[src/codegen/runtime/thread/runtime_helpers_thread/handle.rs:lower_thread_finish]]
[[src/codegen/error/report.rs:report_lock]]

## 8.8 Desugaring

This sketch is **compiler-internal**: it describes how source desugars into
**structured IR** (the same IR that is serialized as the package's Binary Representation).
`#Result`, `#Ok`, and `Err` below are the runtime's private representation of a
fallible outcome (§4.4, §8.5b), not types a user writes; the concrete native
register-level result form (success/error/exit tags) is specified by
`./mfb spec memory fallible-call-abi`. The control flow is
structured: a function-level `TRAP` is a nested region with an explicit end, not
a label, and "propagate to the enclosing trap" is the structured `PROPAGATE` op,
not a jump to a program counter.

```text
FUNC f(a AS A) AS T            =>   FUNC f(a AS A) AS #Result OF T

  call g(x)        =>  MATCH g(x)
                         CASE #Ok(v)   : v
                         CASE Error(e) : PROPAGATE to enclosing TRAP region
                                       (no trap => RETURN error result carrying e)
                       END MATCH

  FAIL e           =>  PROPAGATE e to enclosing TRAP region
                       (no trap => RETURN error result carrying e)

  RETURN v         =>  RETURN #Ok(v)         (body or trap)

  LET x = g(y) TRAP(e)  =>  MATCH g(y)        ' inline TRAP
    <handler>                CASE #Ok(v)   : bind x = v ; continue after END TRAP
  END TRAP                   CASE Error(e) : <handler>
                           END MATCH
                           ' RECOVER w  =>  bind x = w ; continue after END TRAP
                           ' PROPAGATE  =>  PROPAGATE to enclosing TRAP (else RETURN error carrying e)
                           ' RETURN/FAIL diverge as above

  LET x = f(g(y)) TRAP(e)  =>  MATCH g(y)     ' a NESTED call is covered too:
    <handler>                    CASE #Ok(v1)  : MATCH f(v1)
  END TRAP                                        CASE #Ok(v)   : bind x = v
                                                  CASE Error(e) : <handler>
                                                END MATCH
                                 CASE Error(e) : <handler>
                               END MATCH
                           ' the checks nest in evaluation order, so a handler
                           ' that RECOVERs skips the rest of the expression
                           ' (`f` is never called when `g` fails)

  LET x = f(a / b) TRAP(e) =>  MATCH CHECKED(a / b)   ' a raising OPERATOR too:
    <handler>                    CASE #Ok(v1)  : MATCH f(v1)
  END TRAP                                              CASE #Ok(v)   : bind x = v
                                                        CASE Error(e) : <handler>
                                                      END MATCH
                                   CASE Error(e) : <handler>
                                 END MATCH
                             ' CHECKED(expr) evaluates expr with its domain-error
                             ' exits captured instead of propagating, so an
                             ' overflow or a divide-by-zero yields Error(e) here
                             ' exactly as a failing call does. It is the same
                             ' lift, in the same evaluation order.

  LET x = f(t AND g(y)) TRAP(e)  =>  cond = t          ' a SHORT-CIRCUITED operand
    <handler>                        IF cond THEN       ' stays conditional (OR: IF NOT cond):
  END TRAP                             MATCH g(y)
                                         CASE #Ok(v1)  : cond = v1
                                         CASE Error(e) : <handler>
                                       END MATCH
                                     END IF
                                     ' only if g did not fail:
                                     MATCH f(cond)
                                       CASE #Ok(v)   : bind x = v
                                       CASE Error(e) : <handler>
                                     END MATCH
                                 ' g runs only when t is TRUE; its failure skips
                                 ' f exactly as a nested call's does (§8.4)

  TRAP region (function-level bottom trap):
    PROPAGATE      =>  RETURN error result carrying the bound error
    FAIL e2        =>  RETURN error result carrying e2
    RETURN v       =>  RETURN #Ok(v)
```

A call used as a `MATCH` scrutinee **is** rewritten like any other call (it auto-unwraps). No real exceptions, no stack unwinding, no jumps — pure structured value flow that serializes directly into the package's Binary Representation.

## See Also

* ./mfb spec memory fallible-call-abi — native result register ABI
* ./mfb man errors — error-code reference
