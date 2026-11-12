# bug-1597: `LINK` runtime errors carry only a fixed per-code message — a failed `ERROR_ON` is reported as "failed its `SUCCESS_ON` gate", and a startup load failure names neither the library nor the symbol

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Diagnostics (wrong / uninformative runtime error text)

Status: Open
Regression Test: (proposed) tests/rt-error/native/native-link-error-on-message-rt (golden message names `ERROR_ON` and the function) and tests/rt-error/native/native-link-missing-symbol-rt (golden message names `no_such_symbol` and the library)
Found by: bug hunt 2026-11-11 (d5)

Two LINK error sites use the error code's static registry message verbatim:

1. `ErrNativeBindingCallFailed` (77030008) always reads "Native `LINK` binding call failed
   its `SUCCESS_ON` gate." — also when the binding wrote `ERROR_ON` and has no
   `SUCCESS_ON` at all (the parser stores `ERROR_ON e` as `SUCCESS_ON NOT e`). Nor does it
   say which native function failed or what the native return was, which is the one thing
   a user needs to debug a C call.
2. `ErrNativeBindingUnavailable` (77030007) reads "Native `LINK` binding library or symbol
   could not be loaded at startup (`dlopen`/`dlsym` failed)." with no library path, no
   symbol name and no `dlerror()` text, and no source location. A program with ten
   bindings gives no clue which one failed — and a symbol of a function that is never
   called is enough to trigger it.

**Correct behavior:** the 77030008 message names the gate actually written (`SUCCESS_ON`
or `ERROR_ON`) and the wrapper (`n::check`); the 77030007 message names the library
(logical name and the path tried) and, for a symbol failure, the symbol, ideally with the
loader's own reason.

References:

- `mfb man link` — Errors table: 77030008 "a native call fails its SUCCESS_ON **or
  ERROR_ON** gate"; 77030007 "the program cannot load a required native library or
  resolve a required symbol at startup".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64).

1. `/tmp/bughunt/link/r1597/` (vendored `libn.dylib`, `int32_t i32id(int32_t a){return a;}`):

```
LINK "n" AS n
  FUNC check(a AS Integer) AS Integer
    SYMBOL "i32id"
    ABI (a CInt32) AS r CInt32
    ERROR_ON r = -1
    RETURN r
  END FUNC
END LINK
FUNC main AS Integer
  io::print(toString(n::check(-1)))
  RETURN 0
END FUNC
```

- Observed:
  ```
  Thread:   0x00000000
  Error:    7-703-0008
  Message:  Native `LINK` binding call failed its `SUCCESS_ON` gate.
  Location: src/main.mfb:11:22
  ```
- Expected: a message naming `ERROR_ON` (and `n::check`).

2. `/tmp/bughunt/link/r1597b/` — same library, plus a never-called
   `FUNC gone() … SYMBOL "no_such_symbol"`; `main` only prints `start`:

- Observed (`start` is never printed):
  ```
  Thread:   0x00000000
  Error:    7-703-0007
  Message:  Native `LINK` binding library or symbol could not be loaded at startup (`dlopen`/`dlsym` failed).
  ```
  Deleting `build/vendor/r1597b-libn.dylib` instead gives the byte-identical message.
- Expected: the message distinguishes the two and names `no_such_symbol` / the library.

## Root Cause

`src/codegen/builtins/errorcode/mod.rs` registers
`ErrNativeBindingUnavailable` → `_mfb_str_error_native_link_load` and
`ErrNativeBindingCallFailed` → `_mfb_str_error_native_link_call` as fixed strings; the
thunk (`src/codegen/link/thunk/link_thunk/lower_thunk.rs:lower_link_thunk`) and the
initializer (`src/codegen/link/thunk/link_thunk/mod.rs:lower_link_initializer`, which
raises `"ErrNativeBindingUnavailable"` for both a failed `dlopen` and a failed `dlsym`)
raise them with that static message pointer. `ERROR_ON` is folded into
`success_on` as `NOT e` in `src/ast/link_items.rs:parse_link_function`, so the gate's
spelling is lost before codegen.

## Goal

- Both repros print a message that identifies the failing gate kind / library / symbol.

### Non-goals (must NOT change)

- Error codes 77030007 / 77030008 and their TRAP behavior.

## Blast Radius

- `errorcode/mod.rs` static messages — the default when no detail is available.
- LINK thunk failure path and initializer load path — attach per-site detail here.
