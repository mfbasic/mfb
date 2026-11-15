# bug-1590: a `LINK` wrapper's MFBASIC parameter and result types are never checked against the ABI ctypes they bind to — an `Integer` feeds a `CPtr` slot (forged pointer, SIGSEGV), a `CPtr` return surfaces as an `Integer`, a `CInt32` return or an input `CString` slot becomes a `String` (SIGSEGV / SIGBUS / 1.5 MB arena dump)

> **Cause (coordinator, phase 27).** Rule: a `LINK` wrapper's MFBASIC parameter and result types must be the types its ABI ctype maps to (`mfb spec language native-libraries`: CInt* <-> Integer, CFloat/CDouble <-> Float, CBool <-> Boolean, CString/CPtr <-> String/RESOURCE per the documented pairings); a mismatch is a binding bug and a build error, never converted at run time (doc non-goal).
> Place: `src/ir/verify/link.rs:check_link_function`: it checks "no raw C type in the signature", each slot ctype valid as argument/return, and binding by name, but never relates `function.params[i].1` to the bound slot's ctype nor `function.return_type` to what `RETURN` names.
> Fix: one ctype -> accepted-MFBASIC-types table (derived from the spec's pairings, the sqlite/libsndfile fixtures are the oracle) and one check in `check_link_function`, with a located diagnostic. `CPtr` return + `AS String` copy-out and `CPtr` <-> `RESOURCE` stay legal. Both the source path and the `.mfp` path go through this verifier.
> Deletes: nothing.

Last updated: 2026-11-14
Effort: medium (1h–2h)
Severity: HIGH
Class: Memory-safety (a program that builds clean reads and writes arbitrary memory)

Status: Fixed (bug-staging-46, phase 27)
Regression Test: tests/syntax/native/native-abi-type-mismatch-invalid (17 located `NATIVE_ABI_TYPE_MISMATCH`, one per mismatched parameter/result) and tests/syntax/native/native-abi-type-pairing-valid (every row of the table builds); unit tests `src/ir/verify/tests/state_bindings_and_native_links.rs` (`rejects_an_integer_parameter_bound_to_a_cptr_slot`, `rejects_a_cint32_result_returned_as_a_string`, `accepts_a_produced_resource_for_a_cptr_slot_without_a_resource_table`) on the decoded-package shape
Found by: bug hunt 2026-11-11 (d5)

The native-function checker validates each ABI ctype in isolation (is it a known name, is
it legal as an argument / return) and checks that every wrapper parameter has a slot of the
**same name** — but never that the wrapper parameter's MFBASIC type can be marshalled into
that slot's ctype, nor that the `RETURN` expression's value can become the wrapper's result
type. Every pairing therefore builds, and the thunk moves the raw 64-bit word across:

| Wrapper side | ABI side | What happens |
| --- | --- | --- |
| `p AS Integer` | `p CPtr` | any Integer is dereferenced by C: `forge(16)` → SIGSEGV |
| result `AS Integer` | `AS h CPtr` + `RETURN h` | the raw native pointer becomes an ordinary Integer (`leak=4839194944`) |
| `a AS Integer` | `a CDouble` | the Integer's bit pattern is passed as a double (`3` → `1.48e-323`) and the double result's bits come back as an Integer (`6`) |
| `a AS String` / `a AS Float` | `a CInt32` | the String pointer / Float bits are range-checked as an Integer → `ErrOverflow` at the call |
| result `AS String` | `AS r CInt32` + `RETURN r` | `5` is used as a string pointer → SIGSEGV |
| result `AS String` | `s CString` (input) + `RETURN s` | the C copy's address is read as an MFBASIC String header: the first run printed 1,572,978 bytes of arena memory then died `7-702-0002`; a rerun died with SIGBUS |

The `CPtr` rows contradict the contract outright: `CPtr` "cannot be inspected,
manipulated, stored, returned, or named by ordinary MFBASIC code except as the hidden
representation of a declared `RESOURCE`". With `leak` + `forge`, any MFBASIC code can mint
and dereference native pointers.

**Correct behavior:** the build rejects, with a located diagnostic, every wrapper
parameter whose type cannot be marshalled into its slot ctype, and every result whose
`RETURN` expression's type cannot become the wrapper's declared result: integer ctypes ↔
`Integer` (`CByte` ↔ `Byte`, `CBool` ↔ `Boolean`), `CFloat`/`CDouble` ↔ `Float`,
`CString` ← `String` (input only), `CPtr` ↔ a declared `RESOURCE` (or `CPtr` return +
`AS String`, the documented copy-out), `CSTRUCT` ↔ its mapped record, `CBuffer` →
`List OF Byte`. A comparison expression yields `Boolean`.

References:

- `mfb spec language native-libraries` §17 — the ABI type table (`CPtr` row), "Values
  crossing the boundary are checked", and `RETURN <expr>` ("`RETURN <slot>` over an `OUT`
  slot … `RETURN <abi-return-name>` passes the C return through, marshaled by its ctype").
- `mfb man link` — Native functions; "Raw C ABI types may not appear in a wrapper's
  MFBASIC-facing signature … wrap native handles in RESOURCE types instead."

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64). Project
`/tmp/bughunt/link/r1590/` (vendored `libn.dylib` from `n.c`):

```c
typedef struct { int32_t id; } H;
H* hopen(int32_t id){ H*h=malloc(sizeof(H)); h->id=id; return h; }
int32_t hget(H*h){ return h->id; }
int32_t i32id(int32_t a){ return a; }
double dbl(double a){ printf("C dbl %.17g\n",a); fflush(stdout); return a*2; }
int64_t slen(const char*s){ return strlen(s); }
```
```
LINK "n" AS n
  FUNC leak(id AS Integer) AS Integer
    SYMBOL "hopen"
    ABI (id CInt32) AS h CPtr
    RETURN h
  END FUNC
  FUNC forge(p AS Integer) AS Integer
    SYMBOL "hget"
    ABI (p CPtr) AS r CInt32
    RETURN r
  END FUNC
  FUNC i2d(a AS Integer) AS Integer
    SYMBOL "dbl"
    ABI (a CDouble) AS r CDouble
    RETURN r
  END FUNC
  FUNC asText(a AS Integer) AS String
    SYMBOL "i32id"
    ABI (a CInt32) AS r CInt32
    RETURN r
  END FUNC
  FUNC echo(s AS String) AS String
    SYMBOL "slen"
    ABI (s CString) AS r CInt64
    RETURN s
  END FUNC
END LINK
FUNC main AS Integer
  LET p = n::leak(9)
  io::print("leak=" & toString(p))
  io::print("forge(p)=" & toString(n::forge(p)))
  io::print("i2d(3)=" & toString(n::i2d(3)))
  io::print("forge(16)=" & toString(n::forge(16)))
  RETURN 0
END FUNC
```

`mfb build -q .` (only the expected `NATIVE_LIBRARY_TARGET_UNCOVERED` warnings) then
`./build/r1590.out; echo exit=$?`:

- Observed:
  ```
  leak=4839194944
  forge(p)=9
  C dbl 1.4821969375237396e-323
  i2d(3)=6
  exit=139
  ```
  Adding `io::print("[" & n::asText(5) & "]")` first: `exit=139`, nothing printed. Adding
  `io::print("[" & n::echo("abc") & "]")` first: one run wrote 1,572,978 bytes (NULs and
  arena contents) and ended `Error: 7-702-0002 Write or flush operation failed.`; a
  second run exited 138 (SIGBUS) with no output.
- Expected: the build fails with one diagnostic per mismatched wrapper (`leak`, `forge`,
  `i2d`, `asText`, `echo`); nothing runs.

Contrast: `FUNC sconst(k AS Integer) AS String` with `ABI (k CInt32) AS r CPtr` (the
documented `char *` copy-out) works and NULL → `""`; `RES` wrappers with `CPtr` slots work.

## Root Cause

`src/ir/verify/link.rs:check_link_function` checks (a) no raw C type in the MFBASIC
signature (`is_c_abi_type`), (b) each slot ctype is valid as argument/return
(`abi_ctype_valid_as_argument` / `abi_ctype_valid_as_return`), and binding by name
(`NATIVE_ABI_UNBOUND_PARAM` / `NATIVE_ABI_UNBOUND_SLOT`). There is no rule relating
`function.params[i].1` to the bound slot's `ctype`, nor `function.return_type` to the
ctype of what `RETURN` names. The thunk (`src/codegen/link/thunk/link_thunk/lower_thunk.rs:
lower_link_thunk`) then marshals by ctype only, so a mismatched MFBASIC value is
reinterpreted. The source-path checker and the `.mfp` path both go through this verifier
(per its comments), so a crafted package is equally unchecked.

## Goal

- Every wrapper in the repro is rejected at build time with a located diagnostic.
- The documented pairings (sqlite/libsndfile fixtures under `tests/rt-behavior/native/`)
  still build byte-identically.

### Non-goals (must NOT change)

- Do not "fix" by converting values at run time (e.g. Integer → double); a mismatch is a
  binding bug and must be a build error.
- `CPtr` return + `AS String` copy-out and `CPtr` ↔ `RESOURCE` stay legal.

## Blast Radius

- `src/ir/verify/link.rs:check_link_function` — the new pairing rule, fixed here.
- `.mfp` decode path (`NATIVE_MANIFEST_INVALID`) — gets the same rule through the verifier.
- `mfb man link` / spec §17 — state the pairing table and the new diagnostic code.

## Fix

Measured cause (confirms the Cause note): `check_link_function` never related a
parameter or result type to a ctype. Now:

- ONE table, `src/ir/link.rs:c_abi_pairing(ctype, side)` (`side` = argument, produced
  value, or an input slot read by `RETURN`): integer ctypes <-> `Integer`, `CByte` <->
  `Byte`, `CBool` <-> `Boolean`, `CFloat`/`CDouble` <-> `Float`, `CString` <- `String`
  (argument only), `CPtr` <- a native resource / -> `AS RES` a native resource or
  `String` (copy-out); `CBuffer`/`CVoid` are `OwnRules` (the buffer and position rules
  already pair them).
- ONE check, `src/ir/verify/link_pairing.rs:check_link_type_pairing`, called from
  `check_link_blocks` beside `check_link_function`: each parameter against the slot or
  `BIND IN` field it feeds (param line / field line), the result against what
  `RETURN` produces (FUNC line): a bare slot by its ctype and side, a comparison or
  connective `Boolean`, arithmetic or an integer literal `Integer`. New rule
  `NATIVE_ABI_TYPE_MISMATCH` (2-203-0154). Not re-reported: a type that is itself a C
  type or a CSTRUCT name (`NATIVE_CPTR_ESCAPE`/`NATIVE_CSTRUCT_ESCAPE` own it), a
  `List OF Byte` result (CBuffer rules 7/8), a struct slot (`check_struct_slots`).
- A "native resource" is a declared `RESOURCE` (`resource_closers`) OR a type a LINK
  function produces `AS RES` — measured: the first version keyed only on
  `resource_closers` and rejected `native-link-import-sqlite-rt`, `libsnd-load-sound-rt`
  and `libsnd-playback-rt` (`open` returns `RES sqlite3.Db`), because the merged
  program's verify sees the decoded package's LINK functions but no RESOURCE table
  (`ir/binary/mod.rs` decodes `native_resources: Vec::new()`). The produced set is the
  thunk's own `record_native_resources` (`link_thunk::emit_link_support`).
- Nothing is converted at run time; the thunk is unchanged. `is_c_abi_type` moved from
  a nested fn to `ir/verify/link.rs` module scope so the new check shares it.

Runs:

- RED: the pre-fix compiler (452cf07cfc) builds `native-abi-type-mismatch-invalid` with
  exit 0 and no diagnostic. GREEN: 17 diagnostics, `[exit 1]` (its new golden).
- Byte identity, sqlite/libsndfile: `/tmp/bs46b/bytecmp.sh` builds `-ncode -ir` of
  `native-link-sqlite-rt`, `native-link-import-sqlite-rt` and the four `libsnd-*-rt`
  fixtures with the base and the fixed compiler -> `diff -rq` IDENTICAL (12 files).
- Diagnostic sets: every fixture with an `ABI (` clause (79) and every fixture that
  imports a package (124), built in place with the fixed compiler and compared with
  its golden `build.log` (`/tmp/bs46b/diagprobe2.sh`) -> no diff.
- `cargo test --bin mfb -- link native` -> 555 passed;
  `cargo test --bin mfb -- verify::tests::state_bindings_and_native_links` -> 60 passed.

Two unit-test rows were corrected (`link_out_widths.rs:OUT_TYPES` and
`link_value_widths.rs:RETURNS`, the `CByte` rows' wrapper type `Integer` -> `Byte`):
(1)-(3) as recorded in bug-1589; (4) this bug's pairing table (`CByte` <-> `Byte`) makes
`CByte` + `AS Integer` the binding bug the rule rejects — the rows test the byte's
widening, not the wrapper type. `tests/runtime/rt_link_narrow_int.rs` already pairs
`CByte` with `Byte`.

Found and filed (not fixed): bug-2070, a parameter read only by `BUFFER … SIZE` has no
ctype, so this check does not see it.

Goldens expected to move: none existing (the diagnostic-set probe above); the two new
fixtures' goldens are created here.

`bash scripts/test-fast.sh --accept 'native-abi-type-*'` (`CARGO_TARGET_DIR=/tmp/bs46-b-target`)
-> fmt/check/build/skips/tests/release-mfb/accept ok: `test-fast: ok`. (A first run failed
`no_type_strings` on a `format!("RES {}")` in the diagnostic; the RES spelling now renders
through `ParameterType::Res(..).name()`.)
