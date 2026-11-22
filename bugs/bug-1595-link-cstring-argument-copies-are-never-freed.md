# bug-1595: every `LINK` call leaks the NUL-terminated copy it makes of each `CString` argument and each `CString` `BIND IN` struct field — 200,000 calls with a 4,000-byte string grow the process to 810 MB

> **Cause (coordinator, phase 43).** The LINK thunk (`src/codegen/link/thunk/link_thunk/value_marshal.rs:emit_copy_string_to_cstring`, called from `lower_thunk.rs` and the `BIND IN` marshaller in `struct_marshal.rs`) allocates a NUL-terminated copy of each `CString` and never frees it; no `arena_free` exists under `link_thunk/`. Fix: free every copy after the native call on the success path, the failed-gate path and every marshalling error path after the copy.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (unbounded memory leak proportional to call count × string length)

Status: Open
Regression Test: (proposed) tests/runtime/rt_scope_drop_leaks.rs — `a_link_cstring_argument_is_not_leaked_per_call`: 200,000 calls of a `CString`-taking LINK wrapper (and one with a `CString` `BIND IN` field) with a 4,000-byte String run at constant RSS
Found by: bug hunt 2026-11-11 (d5)

A `CString` ABI slot "is a null-terminated UTF-8 pointer produced from a MFBASIC String
**for the duration of the call**". The thunk produces it by arena-allocating
`len + 1` bytes and copying the String in, but never frees the block after the native
call returns, on any path. The same holds for a `CString` field of an `IN`/`INOUT`
`CSTRUCT` filled by `BIND IN`. Memory grows by exactly the string size per call, whether
the call is in `main` or in a helper function that returns between calls, until the
arena or the machine runs out.

This is the LINK instance of the defect bug-574/bug-575 fixed for the built-in `fs`, `os`,
`net`, `tcp`, `udp` and `tls` C-string marshalling sites.

**Correct behavior:** each `CString` copy (argument or struct field) is released after the
native call returns — on success, on a failed gate, and on every marshalling error after
the copy was made — so the loop below runs at constant RSS, like the pure-MFBASIC `len`
contrast.

References:

- `mfb man link` — ABI types: `CString` "… for the duration of the call".
- `mfb spec language native-libraries` §17 — `CString` row; "`CString` struct fields …
  Going **in**, a `String` field becomes a NUL-terminated C buffer that lives for the
  duration of the call".
- bugs/completed/bug-575-tls-marshalled-host-and-path-arguments-leak.md (same class,
  built-in helpers).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64). Project
`/tmp/bughunt/link/r1595/` (vendored `libn.dylib`):

```c
typedef struct { const char* s; } CS;
int64_t slen(const char* s){ return strlen(s); }
int64_t cslen(CS* c){ return strlen(c->s); }
```
```
TYPE R
  s AS String
END TYPE
LINK "n" AS n
  CSTRUCT CS AS R
    s CString
  END CSTRUCT
  FUNC slen(s AS String) AS Integer
    SYMBOL "slen"
    ABI (s CString) AS r CInt64
    RETURN r
  END FUNC
  FUNC cslen(s AS String) AS Integer
    SYMBOL "cslen"
    ABI (c IN CS) AS r CInt64
    BIND IN c
      s = s
    END BIND
    RETURN r
  END FUNC
END LINK
FUNC main AS Integer
  LET s = strings::repeat("x", 4000)
  MUT tot = 0
  FOR i = 1 TO 200000
    tot = tot + n::slen(s)
  NEXT
  io::print(toString(tot))
  RETURN 0
END FUNC
```

`/usr/bin/time -l ./build/r1595.out` (maximum resident set size):

| loop body | 1,000 | 20,000 | 200,000 |
| --- | --- | --- | --- |
| `n::slen(s)` | 5,275,648 | 82,165,760 | 810,696,704 |
| `n::cslen(s)` | 5,259,264 | 82,165,760 | 810,680,320 |
| `len(s)` (contrast) | 1,228,800 | 1,228,800 | 1,261,568 |

- Observed: RSS grows ~4,000 bytes per call (≈ the string length).
- Expected: constant RSS (~1.2 MB) for all three rows.

Moving the call into a helper (`FUNC helper(s AS String) AS Integer RETURN n::slen(s)`)
does not help: 20,000 calls → 82,165,760.

## Root Cause

`src/codegen/link/thunk/link_thunk/value_marshal.rs:emit_copy_string_to_cstring`
allocates with `emit_alloc` and stores the pointer in the C-slot word; it is called from
`src/codegen/link/thunk/link_thunk/lower_thunk.rs:lower_link_thunk` (main slot loop,
`slot.ctype.is_c_abi(CAbiType::Str)`) and from the struct `BIND IN` marshaller
(`struct_marshal.rs`, CString field). No `arena_free` exists anywhere under
`src/codegen/link/thunk/link_thunk/` (grep `arena_free` there: only comments), so the
copies are never released.

## Goal

- The table's first two rows stay at ~1.2 MB for 200,000 calls.
- A failed `SUCCESS_ON` gate and an `ErrOverflow` on a later `CInt32` slot also free the
  copies already made.

### Non-goals (must NOT change)

- The callee may not retain the pointer — the contract is "for the duration of the call";
  do not extend the lifetime.

## Blast Radius

- `lower_thunk.rs` slot loop — fixed here.
- `struct_marshal.rs` CString field (IN/INOUT) — fixed here.
- The CBuffer staging allocation is the returned list itself (owned by the result), not a
  leak — unaffected.
