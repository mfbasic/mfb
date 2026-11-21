# bug-1591: duplicate declarations inside a `LINK` block are never diagnosed — a second `RETURN`/`SUCCESS_ON`/`SYMBOL`/`ABI` clause silently replaces the first, a repeated ABI slot name is accepted, and two native `FUNC`s with one name die with the unlocated internal error "NIR import 'n.f' is declared more than once"

> **Cause (coordinator, phase 41).** The native-FUNC clause parser (`src/ast/link_items.rs`) keeps one `Option` per clause and overwrites it; `BIND STATE`/`BUFFER` already reject a duplicate, the other clauses do not, and LINK-level duplicate function names are first seen by NIR validation. Fix: one duplicate-clause check shared by every clause (the existing BIND STATE/BUFFER wording), a repeated ABI slot name check, and a duplicate native FUNC check at the LINK alias where names are collected. Spec says one `RETURN` (rule `NATIVE_ABI_RESULT_MARKER`).

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Diagnostics (invalid program accepted / internal error instead of a diagnostic)

Status: Open
Regression Test: (proposed) tests/syntax/native/native-link-duplicate-clause-invalid and tests/syntax/native/native-link-duplicate-function-invalid
Found by: bug hunt 2026-11-11 (d5)

Within a native `FUNC`, the parser keeps one `Option` per clause and overwrites it each
time the clause appears, so a native function may carry two `RETURN`s, two `SUCCESS_ON`s
(or a `SUCCESS_ON` and an `ERROR_ON`), two `SYMBOL`s or two `ABI`s; the **last** one is
used and the others vanish without a word. `ABI (a CInt32, a CInt32)` is accepted too.
At the block level, two native `FUNC`s with the same name in one alias (same or different
parameter lists) pass every checker and reach NIR validation, which stops the build with an
internal error carrying no code, file, or line.

The spec says a value-returning wrapper has "exactly one such clause" (`RETURN`), and
`NATIVE_ABI_RESULT_MARKER` exists for "a RETURN clause is malformed or ambiguous"; `BIND
STATE` and `BUFFER` already reject duplicates, so the other clauses are the outliers. A
silently dropped `SUCCESS_ON` is a dropped error check.

**Correct behavior:** each duplicate is a located build error: a second `RETURN` →
`NATIVE_ABI_RESULT_MARKER`; a second `SYMBOL`/`ABI`/`SUCCESS_ON`/`ERROR_ON` (including one
of each gate) → a parse diagnostic like BIND STATE's "may declare at most one"; a repeated
ABI slot name → a diagnostic naming the slot; two native `FUNC`s with one name in one
`LINK` alias → a duplicate-declaration diagnostic at the second (unless overloading of
native functions is intended, in which case it must work).

References:

- `mfb spec language native-libraries` §17 — "There is exactly one such clause" (RETURN);
  rules list ("must name its result with exactly one `RETURN <expr>`").
- `mfb man link` — Diagnostics table: `NATIVE_ABI_RESULT_MARKER` "a RETURN clause is
  malformed or ambiguous".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64).

1. `/tmp/bughunt/link/r1591/` (vendored `libn.dylib`, `int32_t i32id(int32_t a){return a;}`):

```
LINK "n" AS n
  FUNC twoReturns(a AS Integer) AS Integer
    SYMBOL "i32id"
    ABI (a CInt32) AS r CInt32
    RETURN r
    RETURN 99
  END FUNC
  FUNC twoGates(a AS Integer) AS Integer
    SYMBOL "i32id"
    ABI (a CInt32) AS r CInt32
    SUCCESS_ON r = 2
    SUCCESS_ON r = 1
    RETURN r
  END FUNC
  FUNC twoSymbols(a AS Integer) AS Integer
    SYMBOL "no_such_symbol"
    SYMBOL "i32id"
    ABI (a CInt32) AS r CInt32
    RETURN r
  END FUNC
  FUNC dupSlot(a AS Integer) AS Integer
    SYMBOL "i32id"
    ABI (a CInt32, a CInt32) AS r CInt32
    RETURN r
  END FUNC
END LINK
FUNC main AS Integer
  io::print(toString(n::twoReturns(1)))
  io::print(toString(n::twoGates(1)))
  io::print(toString(n::twoSymbols(1)))
  io::print(toString(n::dupSlot(1)))
  RETURN 0
END FUNC
```

- Observed: builds with no error; runs and prints `99`, `1`, `1`, `1`.
- Expected: four located build errors (one per function).

A `SUCCESS_ON r = 1` followed by `ERROR_ON r = 1` also builds; the call with `r = 1` then
fails, i.e. the `ERROR_ON` replaced the `SUCCESS_ON`.

2. `/tmp/bughunt/link/r1591b/`:

```
LINK "n" AS n
  FUNC f(a AS Integer) AS Integer
    SYMBOL "i32id"
    ABI (a CInt32) AS r CInt32
    RETURN r
  END FUNC
  FUNC f(a AS Float) AS Float
    SYMBOL "dbl"
    ABI (a CDouble) AS r CDouble
    RETURN r
  END FUNC
END LINK
```

- Observed (`mfb build .`): `error: NIR import 'n.f' is declared more than once` — no
  code, file, or line. Same with two identical-arity `FUNC f`s.
- Expected: a located duplicate-declaration diagnostic at line 8.

Contrast: two `LINK "n" AS n` blocks declaring *different* functions merge correctly
(measured: both callable); a LINK function and an ordinary top-level `FUNC` of the same
name coexist (`t::add2` vs `add2`, measured).

## Root Cause

`src/ast/link_items.rs:parse_link_function` assigns `symbol = …`, `abi = …`,
`success_on = …` (both the `SUCCESS_ON` and the negated `ERROR_ON` arm), and `result = …`
unconditionally on each occurrence; only `BIND STATE` checks `is_some()`. `parse_abi_spec`
pushes slots without a name-uniqueness check, and `src/ir/verify/link.rs:
check_link_function` does not check it either. No checker compares native function names
within an alias, so the duplicate first surfaces in `src/target/shared/validate/`
(the "NIR import … declared more than once" check).

## Goal

- Repro 1 and 2 fail the build with located diagnostics; nothing reaches NIR validation.

### Non-goals (must NOT change)

- Multiple `CONST`, `BIND IN`, `BUFFER` clauses (legitimately plural) keep their current
  rules.

## Blast Radius

- `src/ast/link_items.rs:parse_link_function` / `parse_abi_spec` — fixed here.
- `src/ir/verify/link.rs` — slot-name and function-name uniqueness (so the `.mfp` path is
  covered too).
- `src/ast/link_items.rs:parse_free_block` — same unconditional `symbol = …` /
  `param = Some(…)` overwrite for `SYMBOL`/`ABI` inside `FREE` (read in source; not run).
