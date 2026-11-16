# bug-2141: a `LINK` call's `CString` argument copy is never freed (16 B or more per call)

> **Cause (coordinator, phase 34).** Rule: a LINK call frees every temporary it allocated for the native call after the call, on every path out of the thunk (success, `SUCCESS_ON` failure, an `OUT` marshal failure).
> Place: `src/codegen/link/thunk/link_thunk/lower_thunk.rs` (the argument slot loop calling `emit_copy_string_to_cstring`, `value_marshal.rs`) allocates the CString copy into the slot's frame word and no path after the call frees it; a `CString` struct field going in (`struct_marshal.rs`, "lives for the duration of the call") is the same shape.
> Fix: free the copies at ONE epilogue every path reaches (the thunk's existing cleanup point, or add one), driven by the slot list, not a per-call-site free; check the struct-field CString too. `live_bytes 0` after 50 calls, close/return values unchanged, byte-identical output for LINK programs that pass no CString (the native fixtures' goldens must not move unless they pass a CString: record which).
> Deletes: nothing.

Last updated: 2026-11-16
Effort: small (<1h)
Severity: MED
Class: Memory-safety (leak; unbounded in a loop)

Status: Fixed (bug-staging-53, phase 34)
Regression Test: tests/runtime/rt_link_cstring_copy_free.rs:every_cstring_copy_a_link_call_makes_is_freed_on_every_path (a probe library: one `CString` argument, two, a `BIND IN` struct `CString` field, a `SUCCESS_ON` rejection and a later `CInt32` range failure after the copy; `--debug` at N = 10 and 20: exact output, `alloc_calls = free_calls`, `live_bytes 0`, `double_free_skips 0`)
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

## Fix

Measured (CONFIRM): the repro at bs53-agent-a before the fix ends `alloc_calls 51 /
free_calls 1 / live_bytes 800`; a `BIND IN` struct `CString` field (`timegm` over a
`CTm` with `zone = z`) the same `51 / 1 / 800`. With the main-tree compiler the regression
test's five cases all leak 16 B per call (`MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb
cargo test --release --test rt_link_cstring_copy_free`), the failure exits included.

`src/codegen/link/thunk/link_thunk/value_marshal.rs:CStringCopies` lists, from the slot list,
every copy the marshalling makes (a non-`OUT`, non-pinned `CString` argument slot fed by a
parameter, and a `BIND IN` `CString` field bound to a parameter) and gives each a frame word
past the CBuffer words. `lower_thunk` zeroes the words right after the parameter spill (before
the first branch to `done`); `emit_copy_string_to_cstring` stores each copy in its word as well
as in its C destination (the struct buffer's field may be rewritten by the callee, so the free
never reads it); and the ONE epilogue, at the thunk's `done` label that every exit reaches,
parks the three result registers, frees each non-null word (`len + 1` re-read from the source
parameter, which the caller keeps alive), and restores them. A copy site the list does not
know is a build error ("a CString copy has no free word"), not a leak. A thunk with no copy
gets no words and no instructions, and its frame is unchanged.

Measured after: the repro `51 / 51 / 0` and the struct probe `51 / 51 / 0` at -O0..-O3; a
`SUCCESS_ON` rejection (`sqlite3_open_v2` of a missing directory) and a `CInt32` overflow after
the copy keep their codes (77030008, 77050010) and end `252 / 252 / 0` (main: `252 / 152 /
1920`).

Spec: `mfb spec language native-libraries` (the CString marshalling bullets) states the free.

## Goldens expected to move (the coordinator proves and regenerates)

Only native artifacts (`.ncode`, native sums) of a fixture whose `LINK` function passes a
`CString` argument or binds a `CString` struct field IN: each such thunk gains the zero stores,
the extra store in `emit_copy_string_to_cstring`, the `done` epilogue, and a larger frame.
From `grep -rl CString tests/*/native`: `native-link-sqlite-rt`, `native-link-free-rt`,
`native-resource-in-collection-rt`, `native-resource-scope-drop-rt`, `native-resource-state-rt`,
`native-private-resource-rt`, `native-cbuffer-read-rt`, `native-closed-guard-rt`,
`native-declared-resource-union-rt`, `native-link-and-truthy-rt`, `native-link-inline-trap-rt`,
`native-link-nested-success-rt`, `native-resource-thread-accept-rt`,
`native-resource-transfer-fail-usable-rt`, `native-stateless-record-rt`,
`libsnd-open-file-info-rt`, `libsnd-read-samples-rt`, `rt-error/native/native-cbuffer-overrun-rt`
(those that pass a `CString` IN), and any fixture or example importing `packages/sqlite3` or
`packages/libsnd`. Not expected to move: `native-struct-cstring-rt` (its `CString` is an OUT
field, no copy), `tests/byte-identity/link-const-pins` (no `CString`), and every `tests/syntax`
fixture (no native artifacts). `.ir`/`.ast` do not move.
