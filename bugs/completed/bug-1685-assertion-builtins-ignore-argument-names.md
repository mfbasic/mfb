# bug-1685: the assertion builtins ignore argument names — `expectString(expected := "want", actual := "got")` reports `expected got, got want`, and unknown or duplicate names (`zzz :=`, `actual :=` twice) are accepted

> **Cause (coordinator, phase 42).** The assertion builtins are lowered by the compiler (`builtins_testing`), which takes arguments in source order and discards their names, so `expectString(expected := ..., actual := ...)` swaps and unknown/duplicate names are accepted. Fix: bind the assertion's arguments through the same named-argument binder ordinary builtin calls use (unknown name -> `TYPE_UNKNOWN_ARGUMENT_NAME`, duplicate -> `TYPE_DUPLICATE_ARGUMENT_NAME`), not a second hand-written one.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (named arguments bind positionally; an invalid call is accepted)

Status: Fixed (bug-staging-61, agent B)
Regression Test: `tests/rt-behavior/testing/expect-named-arguments-rt` (`.testrun`: `expected want, got got`; named `expectTrap(code := 1234, expression := boom(1))` passes) and `tests/syntax/testing/expect-named-arguments-invalid` (`.testrun`: `TYPE_UNKNOWN_ARGUMENT_NAME` x3, `TYPE_DUPLICATE_ARGUMENT_NAME`, and the omitted-parameter `TYPE_CALL_ARITY_MISMATCH`, each once, no assertion cascade)
Found by: bug hunt 2026-11-11 (g5)

`mfb man testing expectEqual` (and every sibling page) declares named parameters —
`testing::expectEqual(actual AS T, expected AS T)`, `testing::expectTrap(expression AS T,
[code AS Integer])` — and `mfb spec language functions` says "Named arguments bind by
parameter name, may be mixed with positional arguments". The assertion builtins do not
do that. Every argument is taken in **source order** and its name is thrown away, both
when the call is checked and when it is expanded. Three consequences:

1. **Names are silently swapped.** `expectString(expected := "want", actual := "got")`
   compares correctly (equality is symmetric) but the failure prints the operands the
   wrong way round: `expected got, got want`. The report names the code under test's
   value as the expected one. For `expectTrap(code := 1234, expression := boom(1))` the
   first argument (`1234`) is taken as the expression, so a well-formed call is
   rejected with `TESTING_EXPECT_TRAP_REQUIRES_FALLIBLE`.
2. **Unknown names are accepted.** `expectInteger(zzz := 1, qqq := 1)` builds and
   passes. Any other builtin rejects a name it does not have: `strings::padLeft(zzz :=
   "ab", qqq := 5)` is `TYPE_UNKNOWN_ARGUMENT_NAME` twice.
3. **Duplicate names are accepted.** `expectInteger(actual := 1, actual := 2)` builds
   and runs.

**Correct behavior:** a named argument to an assertion builtin binds to the parameter it
names, as for every other call. `expectString(expected := "want", actual := "got")`
reports `expected want, got got`. `expectTrap(code := 1234, expression := boom(1))`
passes. An unknown name is `TYPE_UNKNOWN_ARGUMENT_NAME` and a repeated name is `TYPE_DUPLICATE_ARGUMENT_NAME`,
both located at the call, exactly as for `strings::padLeft`.

References:

- `mfb man testing expectEqual` / `expectString` / `expectInteger` / `expectTrap`
  Declaration and Parameters tables (`actual`, `expected`, `expression`, `code`).
- `mfb spec language functions` "Named args at call site".
- `mfb spec language test-framework` "Running": "expected …, got …" — the order the
  detail prints in.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```
mfb init n1      # src/main.mfb below
cd n1 && mfb test .; echo "exit=$?"
```

```basic
IMPORT io

FUNC main() AS Nothing
  io::print("main")
END FUNC

TESTING
  TGROUP "names"
    TCASE "swapped by name"
      expectString(expected := "want", actual := "got")
    END TCASE
    TCASE "unknown names"
      expectInteger(zzz := 1, qqq := 1)
    END TCASE
    TCASE "duplicate name"
      expectInteger(actual := 1, actual := 2)
    END TCASE
  END TGROUP
END TESTING
```

Observed (verbatim):

```
* names
  * [F] swapped by name
    X expected got, got want  (src/main.mfb:10)
  * [P] unknown names
  * [F] duplicate name
    X expected 2, got 1  (src/main.mfb:16)

Tests: 3  Pass: 1  Fail: 2
exit=1
```

Expected: the build fails with `TYPE_UNKNOWN_ARGUMENT_NAME` at line 13 (twice) and a
`TYPE_DUPLICATE_ARGUMENT_NAME` at line 16. With those two cases removed, the first case
reports `X expected want, got got  (src/main.mfb:10)`.

Also observed: `expectTrap(code := 1234, expression := boom(1))` (where `boom(1)` fails
with code 1234) is rejected with `error[2-208-0006 TESTING_EXPECT_TRAP_REQUIRES_FALLIBLE]:
expectTrap/expectNTrap require a call (not a package constant) to trap-guard`.

Contrast: `strings::padLeft(zzz := "ab", qqq := 5)` in a normal FUNC is
`TYPE_UNKNOWN_ARGUMENT_NAME` twice plus `TYPE_CALL_ARITY_MISMATCH`, so the ordinary
builtin path does check names. The positional forms of every assertion are correct.

## Root Cause

Both halves drop the name:

- `src/ir/shape/calls.rs:check_call_shape` sends any `is_testing_call` callee to
  `src/ir/shape/expressions.rs:check_expect_call` and returns before the named-argument
  checks the other builtins get. `check_expect_call` reads its operands through
  `src/ir/shape/mod.rs:source_order`, which maps `HirCallArg::Named { value, .. }` to
  its value and discards the name.
- `src/ir/lower/statement.rs` (the `HirStatement::Expression` arm) calls
  `src/testing/desugar/expect.rs:expand_expect`, whose `argument(index)` closure reads
  `arguments.get(index)` through `hir_call_arg_value`, which also ignores the name. So
  argument 0 is `actual` (or `expression`) whatever it is called.

## Goal

- The three repro cases behave as stated under Expected.
- Positional calls and their reports are unchanged.

### Non-goals (must NOT change)

- The positional argument order and the failure-detail wording.
- Do not "fix" this by rejecting named arguments to assertions. The man pages declare
  named parameters, so binding them is the contract.

## Blast Radius

- `src/ir/shape/expressions.rs:check_expect_call` (operand typing, arity) — fixed here.
- `src/testing/desugar/expect.rs:expand_expect` (`argument`, `hir_call_arg_value`) —
  fixed here.
- `src/ir/lower/statement.rs` operand-type vector (`operands`) is built in source order
  too — it must be reordered with the arguments, or `render` picks the wrong renderer
  for a named Float/Fixed/Money operand.

## Fix Design

Normalize the argument list once, before checking or expanding: map each
`HirCallArg::Named` onto its parameter slot using the registry's parameter names
(`actual`/`expected`, `expression`/`code`). Report an unknown or repeated name with the
same rules the ordinary builtin path uses. Then pass the normalized list to both
`check_expect_call` and `expand_expect`.

## Validation Plan

- Regression tests named above.
- `mfb test` on the repro prints `expected want, got got`.
- Doc sync: none expected. The man pages already describe named parameters.

## Fix (bug-staging-61)

One binder, not a second one. `check_call_shape` (`src/ir/shape/calls.rs`) now binds an assertion's
named arguments through `bind_named_builtin_arguments`, the method extracted from the ordinary builtin
arm (`CalleeParams::Builtin`), fed the registry's parameter names for `testing.<name>`
(`builtins_testing::registry_name`); a call with a name error stops there (no arity/type cascade) and
`check_expect_call` receives the operands in parameter order. Lowering binds through
`normalize_builtin_call_arguments` (the binder every builtin call uses) and hands `expand_expect` the
bound arguments, and the operand-type vector in the same order. Spec `language test-framework`
(Assertion builtins) updated. No existing golden moved (positional calls are unchanged).
