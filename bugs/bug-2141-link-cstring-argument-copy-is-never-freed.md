# bug-2141: a `LINK` call's `CString` argument copy is never freed (16 B or more per call)

> **Cause (coordinator, phase 34).** Rule: a LINK call frees every temporary it allocated for the native call after the call, on every path out of the thunk (success, `SUCCESS_ON` failure, an `OUT` marshal failure).
> Place: `src/codegen/link/thunk/link_thunk/lower_thunk.rs` (the argument slot loop calling `emit_copy_string_to_cstring`, `value_marshal.rs`) allocates the CString copy into the slot's frame word and no path after the call frees it; a `CString` struct field going in (`struct_marshal.rs`, "lives for the duration of the call") is the same shape.
> Fix: free the copies at ONE epilogue every path reaches (the thunk's existing cleanup point, or add one), driven by the slot list, not a per-call-site free; check the struct-field CString too. `live_bytes 0` after 50 calls, close/return values unchanged, byte-identical output for LINK programs that pass no CString (the native fixtures' goldens must not move unless they pass a CString: record which).
> Deletes: nothing.

Last updated: 2026-11-15
Effort: small (<1h)
Severity: MED
Class: Memory-safety (leak; unbounded in a loop)

Status: Open
Regression Test: (proposed) `tests/runtime/rt_link_call_args.rs` or a sibling: a `CString`-argument `LINK` call in a loop under `--debug`, asserting `alloc_calls = free_calls` and `arena.0.live_bytes 0`
Found by: bs50 agent A while measuring bug-2100 (2026-11-15)

`mfb spec language native-libraries` (§17, the ctype table): `CString` "means *build a
NUL-terminated copy of this `String` for the duration of the call*". The thunk builds the copy
(`emit_copy_string_to_cstring`, an arena block of `len + 1` bytes) but nothing frees it after
the call, so every call leaks it.

## Failing Reproduction

bs50-agent-a (after bug-2100) and main (`/tmp/main-dbg-target/release/mfb`) alike, macOS
aarch64, `mfb build -q --debug -O0 .`, the `libraries` block of
`tests/rt-behavior/native/native-resource-scope-drop-rt/project.json`:

```
IMPORT io
LINK "sqlite3" AS sql
  FUNC complete(text AS String) AS Integer
    SYMBOL "sqlite3_complete"
    ABI (text CString) AS r CInt32
    RETURN r
  END FUNC
END LINK
FUNC main() AS Nothing
  MUT t = 0
  FOR i = 1 TO 50
    t = t + sql::complete("select 1;")
  NEXT
  io::print(toString(t))
END FUNC
```

- Observed: prints `50`; `arena.0.alloc_calls 51 free_calls 1 live_bytes 800` (16 B per call).
- Expected: `alloc_calls = free_calls`, `live_bytes 0`.

The same block shows in bug-2100's sqlite program (`sql::open(":memory:")`: 16 B per call is
what is left after bug-2100 frees the record), and in the signed debugger as the first
`_mfb_arena_alloc` of `_mfb_linker_sql_open` (+0x24), never freed.

## Root Cause

`src/codegen/link/thunk/link_thunk/lower_thunk.rs` (the argument slot loop calling
`emit_copy_string_to_cstring`, `value_marshal.rs`) allocates the copy into the slot's frame word;
no path after the native call (success, `SUCCESS_ON` failure, an `OUT` marshal failure) frees it.
A `CString` struct field going in (`struct_marshal.rs`, "lives for the duration of the call") is
the same shape; check it too.
