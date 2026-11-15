# bug-1589: a `LINK` result of type `CInt8`/`CInt16`/`CUInt8`/`CUInt16`/`CUInt32` is not extended from its width — `-1` comes back as `4294967295`, an `OUT CInt16` of `-7` as `65529`, and a `CUInt8` carries whatever garbage the callee left in the upper bits

> **Cause (coordinator, phase 27).** Rule: a C value read back into MFBASIC is extended from its declared width and signedness (the width/signedness table already exists in `link_thunk/struct_marshal.rs`); `CInt32` already is (bug-238).
> Place: three sites that each read a narrow integer as a bare 64-bit load: `src/codegen/link/thunk/link_thunk/value_marshal.rs:emit_return_passthrough` (`Int8|Int16|UInt8|UInt16|UInt32|UInt64` in one arm), `lower_thunk.rs:lower_link_thunk` (the `match result_out_ctype` OUT arms) and the "Derive the status value" step (extended only for `CInt32`).
> Fix: one helper that extends a loaded C scalar by its ctype using the existing width table, used by all three sites (the CInt32 special case folds into it); no per-ctype copies at the sites. All backends share the `abi::` helpers; check a load/extend op exists per target or compose from shifts.
> Deletes: the CInt32-only extension branch and the "already delivers low bits" arm.

Last updated: 2026-11-14
Effort: small (<1h)
Severity: HIGH
Class: Correctness (silent wrong values across the native boundary)

Status: Fixed (bug-staging-46, phase 27)
Regression Test: tests/runtime/rt_link_narrow_int.rs (`narrow_link_integer_results_extend_from_their_declared_width`): a C library compiled by the test (the `rt_link_cfloat` pattern, not a vendored binary); a `uint64_t` function declared narrower on the MFBASIC side stands in for the asm callee with dirty upper bits, so it runs on every Unix host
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

## Fix

Measured cause (confirms the Cause note): the three sites read the C value as a bare
64-bit word. Now one width table and one helper in
`src/codegen/link/thunk/link_thunk/struct_marshal.rs`:

- `narrow_int_width(ctype) -> Option<(bits, signed)>` — the struct-field table
  (`Int8`/`Int16`/`Int32` signed, `UInt8`/`Byte`/`UInt16`/`UInt32` unsigned);
  `narrow_signed_bits` (the `BIND IN` range check) is now derived from it.
- `emit_extend_c_int(ctype, reg, ..)` — shift left by `64 - bits`, then arithmetic
  (signed) or logical (unsigned) shift right; nothing for every other ctype. Pure
  `abi::` shifts, so every backend lowers it.

Sites (`lower_thunk.rs:lower_link_thunk`): the "Derive the status value" step extends
the C return into `STATUS_OFF` (the CInt32-only branch is gone; for `CInt32` the
emitted `lsl 32`/`asr 32` is unchanged), and every narrow-integer `OUT` word is
extended in place, once, in the loop that maps expression names to frame slots — so
a gate, a `RETURN` expression and a bare `RETURN <slot>` all read the extended value.
The readers then just load: `emit_return_passthrough`'s integer ctypes are one arm
loading `STATUS_OFF` (the CInt32 arm, the `CByte` mask arm and the "already delivers
low bits" arm are deleted), and the OUT-result match lost its `CInt32` (`sxtw`) and
`CByte` arms to the plain-load arm. `CBool`, floats, `CPtr`-as-`String`, `CBuffer`,
struct slots and arguments are unchanged.

Runs:

- RED at HEAD (94608b1ebe, `target/release/mfb` before the edit) on the test's own
  program: `i8id 4294967295`, `isNeg8 FALSE`, `i16id 4294967291`, the `ERROR_ON r = -1`
  line missing (the gate never fired), `out16 65529`, then the `SUCCESS_ON o = -3`
  gate on an `OUT CInt8` failed (`7-703-0008`).
- GREEN: `cargo test --release --test rt_link_narrow_int --
  narrow_link_integer_results_extend_from_their_declared_width` -> 1 passed (all 15
  lines, incl. `u8g 255`, `u16g 511`, `i8g -1`, `byteg 255`, `u32g 4294967294`).
- The same program builds for `linux-x86_64`, `linux-riscv64`, `linux-aarch64` and
  `windows-x86_64` (`mfb build -q -target <t> .`, system locators); not run there
  (the helper is target-neutral `abi::` shifts).

Goldens expected to move: none. The only native-code golden with a `LINK` thunk is
`tests/byte-identity/link-const-pins` (a `CInt64` return and `OUT CBuffer`, neither
narrow), checked with `--artifact link-const-pins`. Emitted code that does move,
with no golden over it: a bare `RETURN` of a `CPtr`/`CInt64`/`CUInt64` ABI return now
loads `STATUS_OFF` instead of `CRET_OFF` (same value); an `OUT CInt32` result is
extended by `lsl`/`asr` after the call instead of `sxtw` at the read (libsnd
`getMajorCount`/`getSubtypeCount`); a `CByte` return or `OUT` uses the shift pair
instead of `and 255`.

Two unit tests pinned the deleted arms by marker and were corrected, only on the
disproved lines (`src/codegen/builtins/tests/link_value_widths.rs:RETURNS`,
`link_out_widths.rs:OUT_TYPES`):
(1) written as coverage for the thunk arms (`git log` 1a8c2bb3f6 2026-09-06, 7bf02e0dde
2026-10-21); (2) they protect "each C width converts through its own arm, and only
that arm"; (3) nothing else reads them (`grep -rln link_value_widths src tests` -> the
file and its `mod.rs`); (4) the disproved lines are the `CInt32` OUT `sxtw` marker and
the `CByte` `255` marker (the arms this Cause note deletes) and the narrow-integer
rows' "carry no return-side normalization" premise, which is this bug (RED above).
The markers are now the AArch64 combiner's fused extracts, `sbfx` for a signed narrow
width and `ubfx` for an unsigned one, asserted absent from the other signedness and
from `CInt64`/`CUInt64`; the OUT program's ABI return became `CInt64` so its own
(unextended) status is not mistaken for the OUT slot's narrowing.
`cargo test --bin mfb -- builtins_codegen::link_out_widths
builtins_codegen::link_value_widths` -> 11 passed.

`bash scripts/test-fast.sh --test rt_link_narrow_int --artifact link-const-pins`
(`CARGO_TARGET_DIR=/tmp/bs46-b-target`) -> fmt/check/build/skips/tests/release-mfb ok,
`artifact-link-const-pins` ok (0 diffs): `test-fast: ok`.
