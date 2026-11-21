# bug-1591: duplicate declarations inside a `LINK` block are never diagnosed — a second `RETURN`/`SUCCESS_ON`/`SYMBOL`/`ABI` clause silently replaces the first, a repeated ABI slot name is accepted, and two native `FUNC`s with one name die with the unlocated internal error "NIR import 'n.f' is declared more than once"

> **Cause (coordinator, phase 41).** The native-FUNC clause parser (`src/ast/link_items.rs`) keeps one `Option` per clause and overwrites it; `BIND STATE`/`BUFFER` already reject a duplicate, the other clauses do not, and LINK-level duplicate function names are first seen by NIR validation. Fix: one duplicate-clause check shared by every clause (the existing BIND STATE/BUFFER wording), a repeated ABI slot name check, and a duplicate native FUNC check at the LINK alias where names are collected. Spec says one `RETURN` (rule `NATIVE_ABI_RESULT_MARKER`).

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Diagnostics (invalid program accepted / internal error instead of a diagnostic)

Status: Fixed (bug-staging-60, agent A)
Regression Test: tests/syntax/native/native-link-duplicate-clause-invalid, tests/syntax/native/native-link-duplicate-function-invalid, tests/syntax/native/native-link-duplicate-slot-invalid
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

## Fix (bug-staging-60, agent A)

One mechanism per layer, each at the place the name is first collected:

- Once-only clauses: `first_clause` (`src/ast/link_items.rs`) is the one duplicate-clause check
  for a native `FUNC` (`SYMBOL`, `ABI`, one `SUCCESS_ON`/`ERROR_ON` gate, `RETURN`, `BIND STATE`,
  `FREE`) and for a `FREE` block (`SYMBOL`, `ABI`), in the wording `BIND STATE` already used ("A
  native FUNC may declare at most one X."), reported at the repeating clause (BIND STATE's report
  used to sit on the `FUNC` header; it now sits on the repeat like the others) with the first
  clause kept. A second `RETURN` is `NATIVE_ABI_RESULT_MARKER` (the spec's rule for an ambiguous
  RETURN); every other repeat is `MFB_PARSE_UNEXPECTED_STATEMENT`. `CONST`, `BIND IN`, `BUFFER`
  stay plural. A repeated `FREE` is still read as a block so its body is not read as the
  function's clauses. This also replaces the ad-hoc `bind_state.is_some()` check.
- Repeated ABI slot name: `check_link_function` (`src/ir/verify/link.rs`, so the `.mfp` package
  path is covered too) reports `SYMBOL_DUPLICATE_LOCAL` at the repeating slot's line; the native
  return's name shares the namespace (`RETURN`, `SUCCESS_ON`, `BIND IN`, `CONST`, `BUFFER` all name
  slots and the return by one name), so a slot named like the return is the same error.
- Duplicate native FUNC name: `collect_top_level_symbols` (`src/resolver/mod.rs`), where LINK
  alias namespaces are collected (it keeps the first and used to overwrite with the last; the
  blocks of one alias merge), reports `SYMBOL_DUPLICATE_TOP_LEVEL` at the repeat, naming the first
  declaration's file:line. A LINK function and an ordinary top-level `FUNC` of the same name still
  coexist (the fixture keeps one), and two blocks of one alias declaring different names merge.

Measured (`target/release/mfb build -q`): the three fixtures above are RED on the unfixed compiler
(repro 1 and 2 build and run / die with `NIR import 'n.f' is declared more than once`) and now
report 8, 2 and 2 located diagnostics. `bash scripts/test-fast.sh --accept 'native-link-*' ...
'native-library-*' 'native-free-*' 'native-abi-*' 'native-bind-*' 'native-cbuffer-*' 'bug90_*'`:
51 fixtures ran.

Existing goldens that move (reported, not edited): six "valid"/library fixtures declare the same
ABI slot name twice and relied on the old acceptance. Each line reads
`ABI (value CInt32, value OUT CInt32) AS status CInt32` (an input slot bound to the wrapper's
`value` parameter and an OUT slot also named `value`, returned by `RETURN value`); the new
`SYMBOL_DUPLICATE_LOCAL` check fails their build (function: `check_link_function`'s name check):
`native-library-missing-invalid`, `native-library-uncovered-valid`, `native-library-unused-valid`,
`native-library-vendor-hash-valid`, `native-library-vendor-missing-invalid`,
`native-library-vendor-rpath-valid` (all `tests/syntax/native/`; also replay shards 11, 12, 13 and
the accept harness). They are about library location, not slot naming, so the slot name is
incidental; whether the fixtures are renamed or the rule is narrowed to same-direction repeats is
the coordinator's call. `native-abi-return-slot-invalid` moves from bug-1594 alone.
