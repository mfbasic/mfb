# bug-1589: a `LINK` result of type `CInt8`/`CInt16`/`CUInt8`/`CUInt16`/`CUInt32` is not extended from its width — `-1` comes back as `4294967295`, an `OUT CInt16` of `-7` as `65529`, and a `CUInt8` carries whatever garbage the callee left in the upper bits

> **Cause (coordinator, phase 27).** Rule: a C value read back into MFBASIC is extended from its declared width and signedness (the width/signedness table already exists in `link_thunk/struct_marshal.rs`); `CInt32` already is (bug-238).
> Place: three sites that each read a narrow integer as a bare 64-bit load: `src/codegen/link/thunk/link_thunk/value_marshal.rs:emit_return_passthrough` (`Int8|Int16|UInt8|UInt16|UInt32|UInt64` in one arm), `lower_thunk.rs:lower_link_thunk` (the `match result_out_ctype` OUT arms) and the "Derive the status value" step (extended only for `CInt32`).
> Fix: one helper that extends a loaded C scalar by its ctype using the existing width table, used by all three sites (the CInt32 special case folds into it); no per-ctype copies at the sites. All backends share the `abi::` helpers; check a load/extend op exists per target or compose from shifts.
> Deletes: the CInt32-only extension branch and the "already delivers low bits" arm.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: HIGH
Class: Correctness (silent wrong values across the native boundary)

Status: Open
Regression Test: (proposed) tests/rt-behavior/native/native-link-narrow-int-results-rt — a vendored dylib returning `int8_t`/`int16_t` negatives (direct return and `OUT` slot) plus an asm `uint8_t` function that leaves bits 8..63 dirty; must print `-1`, `TRUE`, `-5`, `-7`, `255`
Found by: bug hunt 2026-11-11 (d5)

A native `LINK` function whose ABI return, or whose `RETURN`-named `OUT` slot, is one of
the narrow integer ctypes surfaces the raw 64-bit register/word to MFBASIC. The C ABIs
(AAPCS64, SysV x86-64, Win64, RISC-V) only define the low *N* bits of an *N*-bit integer
result, so:

- a signed narrow result is never sign-extended: `int8_t` `-1` → `4294967295`
  (clang extended it to 32 bits, MFBASIC read 64), `int16_t` `-5` → `4294967291`;
- the same value through an `OUT CInt16`/`OUT CInt8` slot is zero-extended (the slot word
  is zeroed before the call): `-7` → `65529` / `249`;
- an unsigned narrow result is not masked, so a callee that leaves the upper bits dirty
  (legal under every ABI above) produces an arbitrary large Integer;
- the `SUCCESS_ON`/`ERROR_ON`/`RETURN` expression sees the same unextended value, so
  `ERROR_ON r = -1` on a `CInt8`/`CInt16` return can never fire and `RETURN r < 0` is
  always `FALSE`.

This is silent: no error, plausible-looking positive numbers. `CInt32` (direct and OUT),
`CByte`, `CBool`, and every narrow **struct field** are already handled correctly, which
bounds the bug to the scalar-return and scalar-OUT paths.

**Correct behavior:** every narrow integer result — direct ABI return, `OUT` slot, and the
value the gate/`RETURN` expression reads — is sign-extended (`CInt8`, `CInt16`) or
zero-extended (`CUInt8`, `CUInt16`, `CUInt32`) from its declared width, exactly as
`marshal_struct_out` does for struct fields.

References:

- `mfb man link` — ABI types table: `CInt8 … CInt64` are "Signed fixed-width integer slots",
  `CUInt*` "Unsigned fixed-width".
- `mfb spec language native-libraries` §17 — struct fields "marshal by width and
  signedness — a signed narrow field is sign-extended (so a `CInt32` of `-1` surfaces as
  `-1`, not `4294967295`)". The same section's sentence "other return types load the raw
  64-bit value" documents the bug, not a contract: it must be corrected with the fix.
- bugs/completed/bug-238 — the same defect for the `CInt32` OUT slot, fixed for `CInt32`
  only.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64). Project
`/tmp/bughunt/link/r1589/` (vendored `libn.dylib` built from `n.c` + `g.s` with clang).

```c
int8_t  i8id(int8_t a)  { return a; }
int16_t i16id(int16_t a){ return a; }
int32_t out16(int16_t *o){ *o = -7; return 0; }
```
```asm
_u8garbage:            ; declared as returning uint8_t
  mov x0, #0x1ff
  movk x0, #0xdead, lsl #32
  ret
```
```
LINK "n" AS n
  FUNC i8id(a AS Integer) AS Integer
    SYMBOL "i8id"
    ABI (a CInt8) AS r CInt8
    RETURN r
  END FUNC
  FUNC isNeg8(a AS Integer) AS Boolean
    SYMBOL "i8id"
    ABI (a CInt8) AS r CInt8
    RETURN r < 0
  END FUNC
  FUNC i16id(a AS Integer) AS Integer
    SYMBOL "i16id"
    ABI (a CInt16) AS r CInt16
    RETURN r
  END FUNC
  FUNC out16() AS Integer
    SYMBOL "out16"
    ABI (o OUT CInt16) AS st CInt32
    RETURN o
  END FUNC
  FUNC u8g() AS Integer
    SYMBOL "u8garbage"
    ABI () AS r CUInt8
    RETURN r
  END FUNC
END LINK
FUNC main AS Integer
  io::print(toString(n::i8id(-1)))
  io::print(toString(n::isNeg8(-3)))
  io::print(toString(n::i16id(-5)))
  io::print(toString(n::out16()))
  io::print(toString(n::u8g()))
  RETURN 0
END FUNC
```

`mfb build -q . && ./build/r1589.out`

- Observed:
  ```
  4294967295
  FALSE
  4294967291
  65529
  244834610708991
  ```
- Expected: `-1`, `TRUE`, `-5`, `-7`, `255`.

Contrast (same run, `/tmp/bughunt/link/p1`, `/tmp/bughunt/link/p5`): `CInt32` return of
`-2147483648` → `-2147483648` ✓; `OUT CInt32` negative ✓ (bug-238); a `CInt8` field of a
returned `CSTRUCT` of `-5` → `-5` ✓; `CByte` return masks to 255 ✓. Arguments are not
affected (`i8id(-1)` — the C side printed `-1`).

## Root Cause

`src/codegen/link/thunk/link_thunk/value_marshal.rs:emit_return_passthrough` lists
`CAbiType::Int8 | Int16 | UInt8 | UInt16 | UInt32 | UInt64` in one arm that does a bare
`load_u64` of the C return, with the comment "the C ABI already delivers them in the low
bits of the return register" — true, but nothing then discards the high bits. The `OUT`
path in `src/codegen/link/thunk/link_thunk/lower_thunk.rs:lower_link_thunk`
(`match result_out_ctype`, the bug-238 arms) handles only `Int32`, `Bool`, `Byte`,
`Double`/`Float`, `Buffer` and falls to a bare 8-byte load for the rest. The gate/`RETURN`
expression value (`STATUS_OFF`, "Derive the status value") is sign-extended only when
`abi_return_ctype` is `CInt32`. All three are shared by every backend (`abi::` helpers), so
the hazard is target-independent (only measured on macOS aarch64).

`src/codegen/link/thunk/link_thunk/struct_marshal.rs` already has the width/signedness
table (`CAbiType::Int8 => Some(8)`, …) that the scalar paths need.

## Goal

- The five repro values print `-1`, `TRUE`, `-5`, `-7`, `255`.
- Same for `OUT CInt8`/`OUT CUInt16` and for `ERROR_ON r = -1` on a `CInt16` return.

### Non-goals (must NOT change)

- Argument marshalling (narrow args stay unchecked, as documented).
- `CInt32`, `CInt64`, `CUInt64`, `CPtr`, `CBool`, `CByte`, float results.

## Blast Radius

- `value_marshal.rs:emit_return_passthrough` narrow arm — fixed here.
- `lower_thunk.rs` OUT-result match and the STATUS_OFF derivation — fixed here.
- `mfb spec language native-libraries` §17 "other return types load the raw 64-bit value"
  — update in the same change.
- Struct fields (`struct_marshal.rs:marshal_struct_out`) — unaffected, already correct.
