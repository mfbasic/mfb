# bug-1972: a call through a function-valued binding (`f(1)` with `f AS FUNC(Integer) AS String`) has no type in the monomorphizer — `collections::take/drop/sort/distinct([f(1)])` die unlocated in native lowering or report a false `TYPE_UNKNOWN_VALUE`

> **Cause (coordinator, phase 37).** Same cause as 1767: `expression_type`'s Call arm has no case for a callee that is a `Func`-typed local, parameter or top-level binding, so `[f(1)]` is `List OF Unknown` and a local bound from the call is untyped. One fix with 1767; the top-level LET case needs the global's declared type.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; unlocated internal error)

Status: Fixed (bs56-agent-b)
Regression Test: tests/rt-behavior/collections/source-generic-over-function-value-call-rt (every table line, the unannotated-global lines and `Bx[g(1)]`)

Found by: bug hunt 2026-11-11 (g4)

When the element type of a list literal comes from calling a **function value** — a `LET`
binding of `FUNC` type, a `FUNC`-typed parameter, or a local bound from such a call
(`LET s = f(1)`) — and that literal is the argument of a source-generic `collections` member
implemented in MFBASIC (`take`, `drop`, `sort`, `distinct`, …), the member is instantiated over
`List OF Unknown`. The build then fails with an unlocated native error, or, for an unannotated
`LET`, with `TYPE_UNKNOWN_VALUE … does not have a fully known type`, although the element type
is fully determined (`String`). The same calls with a named `FUNC` instead of the function value,
or with a second literal element (`["a", s]`), or with `LET s AS String = f(1)`, build and run.

**The single correct behavior a fix produces:** every program below builds and prints the list
length; a call through a `FUNC(…) AS R` value has type `R` wherever the monomorphizer types an
expression.

References:

- `./mfb man lambda` — "A binding of function type is called like any function".
- `./mfb spec architecture type-inference` — an unannotated binding takes the initializer's
  inferred type; `TYPE_UNKNOWN_VALUE` "does not have a fully known type" is for a type with an
  `Unknown` part such as an empty `[]` — not for `[f(1)]`.
- Neighbors: bug-1880 / bug-1881 (empty `[]` at a source-generic member, same native errors,
  different trigger — an argument with no element at all).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64). Each
program is

```
IMPORT io
IMPORT collections
FUNC main() AS Nothing
  LET f AS FUNC(Integer) AS String = LAMBDA(p AS Integer) -> "s"
  <line>
END FUNC
```

| `<line>` | observed (exit 1) |
| --- | --- |
| `io::print(toString(len(collections::take([f(1)], 1))))` | `error: native collection packed payload does not support type 'Unknown' while lowering assign result while lowering while` |
| `LET v AS List OF String = collections::take([f(1)], 1)` + print | same native error |
| `io::print(toString(len(collections::drop([f(1), f(2)], 1))))` | same native error |
| `io::print(toString(len(collections::sort([f(1), f(2)]))))` | `error: native sort: List OF Unknown has no ordered element type while lowering eval call io.print` |
| `io::print(toString(len(collections::distinct([f(1), f(2)]))))` | `TYPE_UNKNOWN_VALUE: In the body of `collections::distinct`, instantiated by this call: Initializer for binding `item` does not have a known type.` |
| `LET s = f(1)` / `LET v = collections::take([s], 1)` | `TYPE_UNKNOWN_VALUE: Initializer for binding `v` does not have a fully known type; declare the binding's type with `AS`.` |

Expected: each builds and prints `1` (or `2` for `sort`).

A user template constructor fails the same way, with a misleading rule:

```
IMPORT io
TYPE Bx OF T
  v AS T
END TYPE
FUNC main() AS Nothing
  LET f AS FUNC(Integer) AS Integer = LAMBDA(k AS Integer) -> k + 1
  LET r = Bx[f(1)]
  io::print(toString(r.v))
END FUNC
```

- Observed: `./src/main.mfb:7 error[2-201-0015 SYMBOL_UNKNOWN_TYPE]: … Type `Bx` is not a built-in or top-level project type.` (exit 1) — `Bx` is declared three lines up.
- Expected: builds, prints `2`. (`/tmp/bughunt/gfuzz/n/tg8.mfb`; the same `Some[f(s.v)]` inside a
  template function's MATCH arm is how it was found, `tg1.mfb`.)

The same `expression_type` hole exists for an **unannotated top-level `LET`**: with
`LET glob = 5` at top level, `io::print(toString(len(collections::take([glob], 1))))` (or
`LET q = glob` then `take([q], 1)`) fails with the same `packed payload does not support type
'Unknown'` native error, while `LET glob2 AS Integer = 5` works (`/tmp/bughunt/gfuzz/n/tq.mfb`
variants). A top-level FUNC-typed global (`LET gf AS FUNC(Integer) AS Integer = …`, then
`take([gf(1)], 1)`) fails the same way.

Same with `f` a parameter: `FUNC h(f AS FUNC(Integer) AS String) AS Integer` /
`LET v = collections::take([f(1)], 1)` / `RETURN len(v)` → `TYPE_UNKNOWN_VALUE` for `v`.

Contrast (build and run correctly, same HEAD): `collections::take([g(1)], 1)` with a named
`FUNC g`; `collections::take(["a", s], 1)`; `LET s AS String = f(1)` then `take([s], 1)`;
`collections::filter([s], LAMBDA(z AS String) -> TRUE)` (the lambda pins `T`);
`collections::append([], f(1))`.

Found by the grammar fuzzer under `/tmp/bughunt/gfuzz/` (seed 7338, reduced to
`/tmp/bughunt/gfuzz/n/pk6.mfb`); hand programs `/tmp/bughunt/gfuzz/n/pk13.mfb`, `pk18.mfb`,
`pk19.mfb`, `pq.mfb`.

## Root Cause

`src/monomorph/lower/types.rs:expression_type`, `HirExpression::Call` arm, types a call only
through `self.concrete_functions.get(callee)`, `imported_call_return_type(callee)` and
`builtin_call_return_type(...)`. A callee that is a local (or parameter) of
`ParameterType::Func(_, ret, _)` in `context.locals` matches none of them, so the call is
`None`; the `ListLiteral` arm then makes `List OF Unknown` from its first element, and a local
bound from the call (`LET s = f(1)`) is recorded with no type. Source-generic `Body::Mfb`
collection members are instantiated from these types (the same seam bug-1881 describes), so
`T = Unknown` reaches the instance body and native lowering. The `["a", s]` contrast works
because the list arm reads only the first element.

## Goal

- Every program in the table builds and prints its length at every `-O` level.

### Non-goals (must NOT change)

- An empty `[]` argument stays bug-1880/1881's question.

## Blast Radius

- `src/monomorph/lower/types.rs:expression_type` `Call` arm — fixed by this bug (add the
  `context.locals` FUNC-typed callee case, and globals of FUNC type).
- `Identifier` arm's `self.globals.get(value)` — an unannotated top-level `LET` has no entry
  (hypothesis: the globals table is filled from declared types only); fixed by this bug.
- `ListLiteral` arm typing from the first element only — latent: `[NOTHING-ish first, …]`
  shapes could mistype similarly; not observed.

## Fix (bs56-agent-b)

Two holes in `expression_type`, same family. (1) The `Call` arm for a `FUNC`-typed local, parameter
or top-level binding is bug-1767's fix (one change; the table rows and the user-template constructor
line of this doc are covered by it). (2) The `globals` table was filled from annotated top-level
bindings only, so `LET glob = 5` and anything read from it had no type: `infer_unannotated_global_types`
(`src/monomorph/lower/types.rs`, called first in `run`) types each unannotated top-level initializer
with `expression_type` and settles to a fixpoint, so a global naming another untyped global types and a
reference cycle terminates untyped. Test: `tests/rt-behavior/collections/source-generic-over-function-value-call-rt`
(RED at HEAD: the unlocated native `packed payload ... 'Unknown'` error and `SYMBOL_UNKNOWN_TYPE` for
`Bx`; GREEN after: every table row, the parameter, the top-level FUNC and unannotated globals, and the
`Bx[g(1)]` constructor print their length/value). Spec: the identifier row of the `expression_type`
table in `mfb spec architecture monomorphization`.

Goldens expected to move: any existing fixture that passes an unannotated top-level binding to an
overloaded/generic call or a source-generic collections member and today instantiates over `Unknown`
or leaves the argument untyped. Their change is the intended one (the argument is typed); the
coordinator proves them with `scripts/artifact-gate.sh <mfb> all` and a full `scripts/test-accept.sh`.
Not measured here (the rules forbid the full gates): a guess.
