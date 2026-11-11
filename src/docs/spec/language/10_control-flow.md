# 10. Control Flow

```basic
FOR i = 1 TO 10 STEP 2 : io::print(toString(i)) : NEXT
FOR EACH item IN lines : io::print(item) : NEXT
FOR EACH entry IN scores : io::print(entry.key & "=" & toString(entry.value)) : NEXT
WHILE x < 10 : x = x + 1 : END WHILE
DO : ... : LOOP UNTIL done
DO WHILE ready : ... : LOOP

IF x > 0 THEN io::print("pos") ELSE io::print("non-pos")

IF cond THEN
  ...
ELSEIF other THEN
  ...
ELSE
  ...
END IF
```

A counted `FOR` loop variable takes the numeric type promoted across the start, end, and `STEP` operands; the result may be `Byte`, `Integer`, `Fixed`, or `Float`. Non-numeric operands are a compile error (`TYPE_FOR_REQUIRES_NUMERIC`). Each operand is evaluated once, before the first test. The start is converted to the loop variable's type, and the bound and step tests and the increment promote the end and `STEP` exactly as the corresponding comparison or `+` would (`./mfb spec language types`), so a `Float` or `Integer` operand of a `Fixed` loop outside the `Fixed` range raises `ErrOverflow` (a non-finite `Float` raises `ErrInvalidFormat`) attributed to the `FOR` location. [[src/ir/lower/statement.rs:lower_statement_inner]] [[src/codegen/engine/control/builder_control/loops.rs:numeric_value_as]] `STEP` is optional and defaults to `1`; a constant `STEP` of zero is a compile error (`TYPE_FOR_STEP_ZERO`).

The current counted-loop sequence tests the inclusive bound, executes the body,
adds `STEP` with the loop variable's checked arithmetic, then tests again.
`CONTINUE FOR` takes the increment path; `EXIT FOR` bypasses it. An increment
failure is attributed to the `FOR` location. In particular, a loop from the
maximum Integer to that same value executes its body and then raises
`ErrOverflow` on the increment, unless the body exits explicitly.
[[src/codegen/engine/control/builder_control/loops.rs:lower_numeric_for]]

The bound test is `counter <= end` for a non-negative `STEP` and
`counter >= end` for a negative one. When `STEP` is a compile-time constant of
the loop's type (the default `1` included), its sign is decided at compile time
and only that one comparison is executed each iteration; any other `STEP` (a
run-time value, or a constant of another numeric type, which the test itself
promotes as above) has its sign tested on every iteration. A `Float` `STEP` of
`-0.0` is non-negative. [[src/codegen/engine/control/builder_control/loops.rs:constant_step_is_negative]]

There is no runtime zero-step or progress check. Zero takes the non-negative
step bound test (`counter <= end`); if entered, an otherwise unchanged counter
repeats. A finite Float increment that rounds back to the same counter also
repeats while the bound holds. Non-finite Float increments are checked at the
counter assignment boundary. These are current execution rules, not a guarantee
that counted loops terminate; changing them to reject non-progress requires a
language behavior change.
[[src/codegen/engine/control/builder_control/loops.rs:lower_numeric_for]]

`FOR EACH` accepts `List OF T`, `Set OF T`, and `Map OF K TO V` sources (any other source type is `TYPE_FOR_EACH_REQUIRES_COLLECTION`). A list or set loop binds the loop variable as `T`; a set visits each element once in insertion order. [[src/ir/lower/statement.rs:collection_iteration_type]] A map loop binds the loop variable as `MapEntry OF K TO V`; `entry.key` has type `K` and `entry.value` has type `V` (any other field access is `TYPE_UNKNOWN_FIELD`). Map loop order is implementation-defined but stable for a given unchanged map value, matching the order used by `keys` and `values`.

A `FOR EACH` visits exactly the elements its source held at loop entry. Reassigning the source in the body, directly or in a function the body calls, does not change what the loop visits; the source binding holds the new value after the loop. This applies when the source is a local, a module-level `MUT`, or a field of one. For a module-level source, native lowering iterates a copy taken at loop entry, and only when the body can reach a reassignment of that global. [[src/codegen/engine/control/builder_control/for_each.rs:lower_for_each]] [[src/codegen/engine/value/store_reach.rs:ops_reach_store]]

The accepted `DO`/`LOOP` shapes are closed to exactly two: pre-test `DO WHILE <cond> ... LOOP` and post-test `DO ... LOOP UNTIL <cond>`. There is no bare `DO ... LOOP`, no `DO UNTIL`, and no `LOOP WHILE`.

`EXIT FOR`, `EXIT DO`, and `EXIT WHILE` leave the innermost enclosing loop whose
kind matches the keyword and continue after that loop. `CONTINUE FOR`,
`CONTINUE DO`, and `CONTINUE WHILE` skip the rest of the current iteration of
the innermost enclosing matching loop. `FOR EACH` uses `EXIT FOR` and
`CONTINUE FOR`; both `DO ... LOOP UNTIL` and `DO WHILE ... LOOP` use `EXIT DO`
and `CONTINUE DO`. The named kind may target an outer matching loop through
inner loops of other kinds; it is a compile error when no matching loop encloses
the statement (`EXIT_NO_MATCHING_LOOP` for `EXIT`, `CONTINUE_NO_MATCHING_LOOP`
for `CONTINUE`).

`EXIT FOR <var>` and `CONTINUE FOR <var>` name the loop by its variable. The target
is the `FOR` or `FOR EACH` loop whose variable is `<var>`, found through any number of
inner loops of any kind, including inner `FOR` loops. A variable name is never shadowed
in scope, so it names exactly one enclosing loop. `DO` and `WHILE` take no variable.
When no enclosing `FOR` or `FOR EACH` has that variable, the statement is a compile
error `UNKNOWN_FOR_IDENTIFIER` for both `EXIT` and `CONTINUE`. The bare `EXIT FOR` and
`CONTINUE FOR` keep their meaning: the innermost `FOR`.

`EXIT` and `CONTINUE` take only `FOR`, `DO`, or `WHILE` after them. Any other
follower is a compile error: `EXIT_UNKNOWN` for `EXIT` and `CONTINUE_UNKNOWN` for
`CONTINUE`, reported at the token after the keyword. A function ends with `RETURN`
(a bare `RETURN` in a function declared `AS Nothing`), not with `EXIT`.

`os::exit(code AS Integer) AS Nothing` terminates the process with the given exit
code from any call depth. It is an ordinary builtin call, so it may stand as a
statement, as `RETURN os::exit(code)`, or inside a `TRAP`. The `code` argument is
required and must be `Integer`-typed, like any builtin argument
(`TYPE_CALL_ARGUMENT_MISMATCH`). A call that is a bare statement ends its
function's completion path, so that function needs no `RETURN` after it.
`os::exit` is not catchable by `TRAP`: at each returning frame it bypasses any
handler, so it propagates past every `TRAP` to the entry point, and a `TRAP`
written around the call itself never runs its handler. Before termination, the
runtime runs lexical cleanup for all live scopes in the current call chain up to
the entry point. In a worker thread that entry point is the worker's entry
function: the process ends there with the code (the parent's `thread::waitFor`
never returns), and the other threads' scopes are not unwound.
A constant exit code outside the host process range (the implementation fixes
this at `0..=255`) is a compile error (`OS_EXIT_CODE_OUT_OF_RANGE`); non-constant
values follow the host convention.

There is **no `GOTO`** and **no `SELECT CASE`** (use `MATCH`). `EXIT` and
`CONTINUE` are structured, lexically scoped loop/routine exits, not arbitrary
jumps.

## See Also

* ./mfb spec language collections — the `List`/`Map` sources `FOR EACH` iterates
* ./mfb spec language pattern-matching — `MATCH`, the replacement for `SELECT CASE`
* ./mfb spec language functions — effect-only (`AS Nothing`) functions and their bare `RETURN`
* ./mfb spec language error-model — `os::exit` bypassing `TRAP` and running lexical cleanup
