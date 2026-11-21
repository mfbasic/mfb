# bug-1594: one invalid native `FUNC` in a `LINK` block (missing `SYMBOL`, or any `ABI` line that fails to parse) swallows the following line — the next `FUNC` header or the `END LINK` — so every later line is reported, `FUNC main` is parsed as a native function, and the program's real error is buried

> **Cause (coordinator, phase 41).** `parse_link_function` (`src/ast/link_items.rs`) consumes `END FUNC` and its newline and THEN reports the missing clause and returns `None`; the LINK block loop reads `None` as 'the header failed here' and calls `synchronize()`, which skips the next line. Fix: an incomplete native FUNC that reached its own END returns its diagnostic without the caller resynchronizing (the caller must resume at the next line), and say 'name needed' for `AS CVoid`. Same resync contract phase 40 settled in `src/ast/block_pairing.rs` (`recover_failed_statement`): reuse it, do not add a second rule.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Diagnostics (cascade after one real error; misleading message)

Status: Fixed (bug-staging-60, agent A)
Regression Test: tests/syntax/native/native-link-bad-func-no-cascade-invalid
Found by: bug hunt 2026-11-11 (d5)

When `parse_link_function` reaches its `END FUNC` but then finds the function incomplete
(no `SYMBOL`, or `abi` is `None` because the `ABI (...)` line failed), it reports the
missing clause and returns `None` — **after** having consumed `END FUNC` and its newline.
The `LINK` block loop treats `None` as "the function header failed here" and calls
`synchronize()`, which skips the *next* line. That line is the next native `FUNC` header
(its body then floods out as "A LINK block may only contain native FUNC and CSTRUCT
declarations", one error per line) or the `END LINK` (the LINK block then absorbs the
rest of the file: `FUNC main` is parsed as a native function and reported as missing its
`SYMBOL`, its statements as illegal native clauses, and finally "LINK block reached
end-of-file before its END LINK statement").

The commonest trigger is natural: `ABI (x CInt32) AS CVoid` for a `void` function — the
`FREE` block's ABI accepts exactly `AS CVoid`, but the function ABI needs a name
(`AS r CVoid`). That line's own message, "Expected an ABI slot C type (e.g. CPtr, CString,
CInt32)", is also wrong — `CVoid` *is* the C type; the parser wanted a slot name first.

**Correct behavior:** an incomplete native `FUNC` yields exactly its own diagnostic(s);
the next `FUNC`/`END LINK` is parsed normally. For `AS CVoid` the message says the native
return needs a name (`AS <name> <ctype>`, e.g. `AS r CVoid`).

References:

- `mfb man link` — Diagnostics: `MFB_PARSE_MISSING_NATIVE_SYMBOL`,
  `MFB_PARSE_MISSING_NATIVE_ABI` — one per mistake.
- bugs/bug-1552 — the `CSTRUCT`-header instance in the same `parse_link_block` loop (a
  failed header spills its body); this bug is the native-`FUNC` instance, where the line
  *after* a completed `END FUNC` is swallowed — a separate fix.
- bugs/bug-1886 / bug-1587 — the same "one error → one per remaining line" class for
  ordinary blocks (different code site: `src/ast/items.rs:parse_function`).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64), project
`/tmp/bughunt/link/r1594/`.

1. Missing `SYMBOL`:

```
IMPORT io
LINK "n" AS n
  FUNC a(x AS Integer) AS Integer
    ABI (x CInt32) AS r CInt32
    RETURN r
  END FUNC
  FUNC b(x AS Integer) AS Integer
    SYMBOL "i32id"
    ABI (x CInt32) AS r CInt32
    RETURN r
  END FUNC
END LINK
FUNC main AS Integer
  io::print(toString(n::b(1)))
  RETURN 0
END FUNC
```

- Observed (`mfb build -q .`): 5 errors — `:3 MFB_PARSE_MISSING_NATIVE_SYMBOL`, then
  `:8`, `:9`, `:10`, `:11` `MFB_PARSE_UNEXPECTED_STATEMENT` "A LINK block may only contain
  native FUNC and CSTRUCT declarations." (the header on line 7 was skipped).
- Expected: only the line-3 error.

2. `AS CVoid` without a return name:

```
IMPORT io
LINK "n" AS n
  FUNC v(x AS Integer) AS Nothing
    SYMBOL "i32id"
    ABI (x CInt32) AS CVoid
  END FUNC
END LINK
FUNC main AS Integer
  io::print("a")
  RETURN 0
END FUNC
```

- Observed: 5 errors — `:5 MFB_PARSE_INVALID_IDENTIFIER` "Expected an ABI slot C type (e.g.
  CPtr, CString, CInt32).", `:3 MFB_PARSE_MISSING_NATIVE_ABI`, `:9
  MFB_PARSE_UNEXPECTED_STATEMENT` "A native FUNC body may only contain SYMBOL, ABI, …",
  `:8 MFB_PARSE_MISSING_NATIVE_SYMBOL` (on `FUNC main`), `:2 MFB_PARSE_UNTERMINATED_BLOCK`.
- Expected: one error at line 5 saying the native return needs a name.

Every `ABI` parse failure measured cascades the same way: `ABI (a) AS r CInt32` → 8
errors, `ABI (a CInt32) AS r` → 6, `ABI (a CInt32,, b CInt32) AS r CInt32` → 8,
`ABI (a CInt32) r CInt32` → 6. Contrast: `ABI (a CInt32 AS r CInt32` (unclosed paren) → 1
error (the lexer catches it first).

## Root Cause

`src/ast/link_items.rs:parse_link_block`: `if let Some(function) =
self.parse_link_function() { … } else { self.synchronize(); }`. `parse_link_function`
returns `None` in two different states: (a) the header failed mid-line (synchronize is
right), and (b) after the `END FUNC` loop completed, from `let Some(symbol) = symbol else
{ … return None }` / the missing-ABI arm (the cursor is already at the start of the next
line, so synchronize eats it). The `?` early-returns in `parse_abi_spec`
(`parse_abi_slot_name()?`, `parse_c_type_name()?`) are why a bad ABI line leaves
`abi = None` and lands in state (b). `parse_c_type_name` supplies the misleading "Expected
an ABI slot C type" text when the token after `AS` is the type rather than a name.

## Goal

- Repro 1 → one diagnostic; repro 2 → one diagnostic with a correct message.

### Non-goals (must NOT change)

- The diagnostics themselves for a genuinely missing SYMBOL/ABI (codes and text).

## Blast Radius

- `parse_link_block` FUNC arm — fixed here.
- `parse_link_block` CSTRUCT arm — same `else { self.synchronize() }` shape; measured with a
  bad field line (`b CInt32 junk`): two diagnostics on line 8, the following `FUNC` was not
  swallowed. Unaffected by the cascade, but the second message ("Expected an ABI slot C
  type") is a duplicate for one mistake.
- `parse_abi_spec` early returns — leave the cursor at line end so the caller's recovery
  is uniform.

## Fix (bug-staging-60, agent A)

`parse_link_block` (`src/ast/link_items.rs`) resumes after a failed native `FUNC` / `CSTRUCT`
through `recover_failed_statement(start)` (`src/ast/block_pairing.rs`), phase 40's resync
contract, instead of an unconditional `synchronize()`: a function that reached its own
`END FUNC` has consumed its line end and the block resumes at the next line; only a header
that failed mid-line discards the rest of its line. Two further sites of the same
"one mistake, several diagnostics" class in `parse_link_function`: a `SYMBOL` / `ABI` clause
that is present but malformed (`symbol_written` / `abi_written`) reports its own mistake and is
not also reported missing, and a failed clause discards the rest of its line instead of running
the statement-end check on the leftovers. `AS CVoid` (a single identifier after the return's
`AS`) reports "The ABI native return must be `AS <name> <ctype>`" at that identifier.

Measured: `tests/syntax/native/native-link-bad-func-no-cascade-invalid` (repro 1 plus five
malformed-ABI shapes in one file, `FUNC main` after them) was RED on the unfixed compiler
(21 diagnostics, `mfb build -q` with `/tmp/main-dbg-target/release/mfb`) and is green with five
(one per mistake).

Existing golden that moves: `tests/syntax/native/native-abi-return-slot-invalid/golden/build.log`
(also replayed by `build_replay::replay_shard_04`): its ABI line `return OUT CInt32` reports
`MFB_PARSE_INVALID_IDENTIFIER` ("Expected an ABI slot name") and then, in the old golden, three
cascade diagnostics (`MFB_PARSE_UNEXPECTED_TOKEN` "Expected end of statement after ABI",
`MFB_PARSE_MISSING_NATIVE_ABI`, `MFB_PARSE_UNTERMINATED_BLOCK` for the LINK block that the
swallowed `END LINK` left open); only the first line remains. Written for plan-50-H (`return`
is no longer magic); it still protects that rejection, which is still reported.
