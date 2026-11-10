# bug-870: a return-type overload (`encoding::utf8Encode`) loses its expected type under an inline TRAP — `LET x AS List OF Integer = encoding::utf8Encode(s) TRAP(e)` is TYPE_OVERLOAD_AMBIGUOUS

Last updated: 2026-10-05
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed (bug-staging-41, agent A)
Regression Test: tests/rt-behavior/encoding/utf8encode-return-overload-inline-trap-rt;
tests/syntax/encoding/func_encoding_utf8Encode_trap_ambiguous_invalid (the non-goal)

## Cause (coordinator, bug-staging-41)

The rule: an inline `TRAP` expression has the type of the expression it guards, and its `RECOVER` value must have
that type too. So an expected type flows through the TRAP wrapper unchanged. The monomorphizer's expected-type
propagation for an annotated `LET`/`MUT`/assignment (bug-197's fix) looks at the initializer node directly and
stops at the TRAP wrapper. The fix is in the one function that pushes an expected type into a subexpression: the
TRAP-wrapper node forwards it to its guarded expression (and to RECOVER). Do not special-case `utf8Encode` or
return-type overloads. Cover `LET`, `MUT` and plain assignment. An unannotated call stays `TYPE_OVERLOAD_AMBIGUOUS`.

`encoding::utf8Encode` is selected by the call's expected type (`List OF Byte` or
`List OF Integer`). An annotated `LET` supplies it. With an inline `TRAP` on the same
`LET` the expected type is not propagated, and the call is rejected as ambiguous for
**both** annotations. Inline TRAP on a total call is otherwise legal
(`LET b AS String = encoding::base64Encode(strings::toBytes("ab")) TRAP(e) … END TRAP`
builds and runs).

Correct behavior: the inline-TRAP form resolves the overload from the `LET` annotation,
exactly as the plain form does.

References:

- src/docs/spec/stdlib/08_encoding.md §Unicode transforms: "With an expected type of
  `List OF Byte` it returns the raw bytes; with `List OF Integer` it returns the identical
  `0..255` values … An unannotated call is the compile-time `TYPE_OVERLOAD_AMBIGUOUS`
  error (resolved in the monomorphizer by the call's expected type)."

## Failing Reproduction

`/tmp/hardening/B04/rto/src/main.mfb` (first version):

```
IMPORT io
IMPORT encoding

FUNC main() AS Nothing
  LET a AS List OF Integer = encoding::utf8Encode("A")
  io::print(toString(a))
  LET b AS List OF Integer = encoding::utf8Encode("B") TRAP(e)
    RECOVER []
  END TRAP
  io::print(toString(b))
END FUNC
```

```
/tmp/hardening/mfb build -q /tmp/hardening/B04/rto
```

- Observed: `rto/src/main.mfb:7 error[2-203-0101 TYPE_OVERLOAD_AMBIGUOUS]: return-type overload cannot be resolved without an expected type`. Line 5 (no TRAP) is accepted. Changing line 7's annotation to `List OF Byte` gives the same error.
- Expected: both lines compile.

## Root Cause

Hypothesis: the monomorphizer's expected-type propagation for an annotated `LET`
(bug-197's fix, "monomorph assign rhs expected type") looks at the binding's initializer
node directly. With an inline TRAP the initializer is wrapped in the TRAP expression node,
and the wrapper does not forward the expected type to its scrutinee. Confirm in the
monomorphizer's LET/assign expected-type path for the inline-TRAP node kind.

## Goal

- Both TRAP forms (`List OF Byte`, `List OF Integer`) compile and select the matching overload.

### Non-goals (must NOT change)

- An unannotated `LET x = encoding::utf8Encode(s) TRAP(e)` stays ambiguous.

## Blast Radius

- Every registry member with return-type overloads, under inline TRAP. Also check `MUT x AS T = … TRAP` and `x = … TRAP` assignment forms.

## Fix (bug-staging-41, agent A)

### The rule restored

An inline `TRAP` has the type of the expression it guards, and its `RECOVER` value must have that type too. The
monomorphizer's `lower_expression` (`src/monomorph/lower/body.rs`), the one function that pushes an expected type into
a subexpression, now forwards its `expected_type` through the `HirExpression::Trapped` arm to the guarded expression
(it passed `None`) and records it on the handler's context (`FunctionContext::recover_expected`, new), which the
`HirStatement::Recover` arm uses as its value's expected type (it passed `None`). Every position that supplies an
expected type (`LET`/`MUT … AS T`, assignment, `RETURN`, argument slot, …) therefore reaches through the wrapper; no
callee, overload kind or statement shape is named. Deleted: the two hard-coded `None`s.

### Measured

- RED: `test-accept.sh /tmp/main-dbg-target/release/mfb … utf8encode-return-overload-inline-trap-rt` — 8
  `TYPE_OVERLOAD_AMBIGUOUS` (LET, MUT, assignment, each guarded call and each RECOVER call; a user return-type
  overload `pick` too).
- GREEN: the fixture prints `65`, `B`, `CD`, `7`, `9` (the two `pick(-n)` calls fail, so `RECOVER pick(7)` /
  `RECOVER pick(9)` run and are selected as `Integer`). The unannotated `LET x = encoding::utf8Encode("hi") TRAP(e)
  RECOVER encoding::utf8Encode("")` stays `TYPE_OVERLOAD_AMBIGUOUS` on both lines (new syntax fixture).
  `scripts/test-fast.sh --accept utf8encode-return-overload-inline-trap-rt --accept
  func_encoding_utf8Encode_trap_ambiguous_invalid`: ok.

### Goldens expected to move

None (measured): `mfb build -q -ir` of every one of the 325 projects under `tests/ examples/ packages/ benchmark/`
whose sources contain `TRAP(`, with the compiler before this fix (HEAD + bug-1440) and after, compared `.ir` and the
build log: only the new rt fixture differs (it did not build before).

Spec: `architecture monomorphization` (expected-type table, new inline-TRAP row) and `language functions`
(overloading paragraph).
