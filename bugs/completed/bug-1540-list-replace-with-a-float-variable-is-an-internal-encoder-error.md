# bug-1540: `collections::replace` on a `List OF Float` with a non-constant `old` or `new` fails the build with an internal encoder error

> **Cause (coordinator, phase 25).** Rule: a value is stored by its register class: `store_value_at` (`builder_numeric/binary_emit.rs`) stores a d-native Float with `store_double` and everything else with `store_u64` (plan-01 float-dnative; bug-1106 made the encoder enforce it).
> Place: `src/codegen/string/repr/builder_strings/replace.rs:lower_replace_out` (List branch, the `old`/`new` spills) and `src/codegen/collection/assign/builder_inplace_rewrite.rs:try_inplace_replace_assign` (same spills): they store an operand's location with `abi::store_u64` directly.
> Fix: spill through `store_value_at`, as `func_contains.rs:lower_contains` does. Then sweep every `abi::store_u64(&<operand>.location, ...)` of an element-typed operand under `src/codegen/collection/**` and `builder_strings/**` (36 hits for `store_u64\(\s*&\w+\.location` under src/codegen) and route any that can hold a Float through the same helper; GP-only ones stay.
> Deletes: nothing; the encoder check (bug-1106) stays as is.

Last updated: 2026-11-12
Effort: small (<1h)
Severity: HIGH
Class: Correctness (valid program rejected; internal error reaches the user)

Status: Fixed (bug-staging-44, phase 25)
Regression Test: tests/rt-behavior/collections/replace-float-register-rt — `replace` with a Float variable as `old`, as `new`, both, the `xs = collections::replace(xs, …)` self-update shape, and `-0.0`/`0.0` bitwise matching

Found by: bug hunt 2026-11-11 (C)

Any `collections::replace(list, old, new)` on a `List OF Float` where `old` or `new` is a
runtime Float value (a variable, a call result — anything the code generator holds in a
floating-point register) aborts the build with an internal encoder error and no source
location. Only the case where both `old` and `new` are Float literals builds. Every other
list helper given the same Float variable (`append`, `prepend`, `insert`, `set`, `getOr`,
`repeat`, `contains`, `find`, Set/Map helpers) builds and runs correctly.

Before bug-1106's encoder check landed, this emitter shape silently stored the
general-purpose register with the same number, i.e. `replace` compared against / wrote
garbage; bug-1106 turned that into this internal error ("any emitter that trips it is a
real bug to fix in that emitter").

**The single correct behavior a fix produces:** the program builds and `replace` compares
and writes the Float value by bit pattern, as `mfb man collections replace` documents.

References:

- `mfb man collections replace` — "Matching compares each element against old with the same
  equality collections::contains uses ... Float values match by bit pattern"; it raises no
  error of its own.
- bugs/completed/bug-1106-native-encoder-accepts-a-float-register-in-an-integer-store.md
  — the encoder check that now surfaces this emitter.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build`, macOS aarch64):

```
IMPORT io
IMPORT collections

FUNC fv(x AS Float) AS Float
  RETURN x * 1.0
END FUNC

FUNC main() AS Nothing
  LET z = fv(2.5)
  LET fs AS List OF Float = [1.0, 2.5]
  LET r = collections::replace(fs, z, 9.0)
  io::print(toString(collections::get(r, 1)))
END FUNC
```

- Observed (whole build output after the `Building` line, no executable written):
  `error: instruction 'str_u64' field 'src' names the floating-point register 'd0'; it takes a general-purpose register there`
- Expected: builds, prints `9.00`.

Same internal error for `collections::replace(fs, 1.0, z)` (Float variable as `new`) and for
the self-update `MUT fs ...; fs = collections::replace(fs, z, 9.0)`.

Contrast cases measured with the same Float `z` (all build and print the right value):
`collections::replace(fs, 1.0, 7.0)` (both literals), `append(fs, z)`, `prepend(fs, z)`,
`insert(fs, 1, z)`, `set(fs, 0, z)`, `getOr(fs, 5, z)`, `repeat(fs, z, 2)`,
`contains(fs, z)`, `find(fs, z)`, `reduce(fs, z, …)`, `add/remove/contains` on a
`Set OF Float`, `set/getOr/hasKey/removeKey` on a `Map OF Float TO Float`.

## Root Cause

`src/codegen/string/repr/builder_strings/replace.rs:lower_replace_out` (List branch) spills
`old` and `new` to their stack slots with `abi::store_u64(&old.location, …)` /
`abi::store_u64(&new.location, …)`. For a Float operand the location is a `d` register, so
the shared encoder (bug-1106) rejects the `str_u64`. The sibling
`src/codegen/builtins/collections/func_contains.rs` (`lower_contains`) stores its item with
`builder.store_value_at(&item, …)`, which picks `str d` for a d-native float ("bit-identical
to the `str x` the element compare reads back", plan-01 float-dnative) — that is why
`contains`/`find` are immune. Literal operands are materialized in a GP register, so the
both-literals case is immune too.

## Goal

- Every shape above builds and prints the replaced value; the result equals the
  `contains`-equality semantics (`-0.0` and `0.0` distinct).

### Non-goals (must NOT change)

- The encoder's register-class check (bug-1106) — loosening it is the forbidden fix.

## Blast Radius

- `lower_replace_out` List branch, `old` and `new` spills — fixed by this bug.
- `src/codegen/collection/assign/builder_inplace_rewrite.rs:try_inplace_replace_assign` (the self-update path) spills `old`/`new` with the same `abi::store_u64(&old.location, …)` / `(&new.location, …)` (grep `store_u64` in that file) — fixed by this bug too. The self-update shape fails the same way (measured).
- Other `abi::store_u64(&<value>.location, …)` element spills in `src/codegen/collection/**`
  — not observed to fail for the helpers listed under contrast cases; an audit grep for
  `store_u64(\s*&\w+\.location` over element operands should confirm each uses
  `store_value_at` or is GP-only.

## Fix Design

Replace the two `abi::store_u64(&old.location …)` / `(&new.location …)` spills with
`self.store_value_at(&old, abi::stack_pointer(), old_slot)` (and likewise `new`), matching
`lower_contains`. Check the self-update arm uses the same helper.

## Validation Plan

- Regression test: the proposed rt-behavior fixture (variable `old`, variable `new`,
  self-update, plus a `-0.0`/`0.0` bitwise case), golden `.run` per the acceptance harness.
- Runtime proof: the reproduction above prints `9.00`.
- Doc sync: none expected (the man page already states the intended contract).
- Landing gate: per `.ai/testing-gates.md` (artifact gate on the collections fixtures).

## Summary

One emitter spills Float operands with an integer store; the fix is a two-line switch to
the class-aware store helper. Risk is limited to confirming the self-update arm.

## Fix

The four `old`/`new` spills (`lower_replace_out`'s List branch and
`try_inplace_replace_assign`) now go through `store_value_at`, which stores a
d-native Float with `store_double` and everything else with `store_u64` as before.
RED: the base compiler (`/tmp/bs44a/mfb-base build`) failed the fixture with
`error: instruction 'str_u64' field 'src' names the floating-point register 'd0'`;
the self-update shape alone failed the same way. GREEN: the fixture prints the
replaced values, identical at -O0/-O1/-O3 (md5 of the output).

Sweep (every `abi::store_u64(&<x>.location, …)` under `src/codegen/collection/**` and
`src/codegen/string/repr/builder_strings/**`, plus the element spills of
`src/codegen/builtins/collections/` the contrast table names): every element-typed
operand is either run through `materialize_value` first (append/prepend/insert/set/
repeat in-place and copying forms, map key/value, list-literal values) or is
type-checked as a String, a collection, an Integer index or a Boolean before the
spill (GP-only). Only the four `replace` spills could hold a d-native Float.

Goldens expected to move: none. `store_value_at` emits the same `store_u64` for a
non-d-native operand, so only programs that did not build before change.
