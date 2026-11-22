# bug-1596: a `String` returned by a `LINK` wrapper and used as a temporary (an argument, an operand, a discarded call) is never freed — 20,000 `len(n::bigstr())` calls on a 4,000-byte result grow RSS to 82 MB, while the same result bound with `LET` stays at 1.2 MB

> **Cause (coordinator, phase 43).** `call_returns_fresh_string` (`src/codegen/engine/value/builder_values/ownership.rs`) answers from `self.functions` only, so a LINK symbol is never promised fresh and `pending_temp_is_freeable` refuses to free its `String` temp, although `emit_copy_cstring_to_string` always returns a fresh arena block. Fix: promise LINK `AS String` wrappers fresh (or mark the call-site block as built-in producers do), not a per-shape exemption.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (unbounded memory leak)

Status: Open
Regression Test: (proposed) tests/runtime/rt_scope_drop_leaks.rs — `an_unbound_link_string_result_runs_at_constant_rss`: the four leaking loop bodies below at constant RSS
Found by: bug hunt 2026-11-11 (d5)

A `LINK` wrapper declared `AS String` over a `CPtr` return copies the C string into a
**fresh, owned** MFBASIC String ("Without a `FREE` block a `CPtr` result is copied";
with `FREE`, "the bytes are copied into the String first"). When the caller binds that
String, the binding's drop frees it. When the caller uses it as a statement temporary
instead — `len(n::f())`, `"a" & n::f()`, `IF n::f() = "q"`, or a discarded call — the
statement-scope temp free skips it, because the temp-free pass only frees a `String` temp
whose producer is known fresh, and a LINK symbol is never treated as fresh. Each such use
leaks the whole copy. The identical shape with a user function (`len(mk())`) is freed.

**Correct behavior:** a LINK wrapper's `String` result is a fresh owned block (it always
is: the thunk allocates it), so an unbound use is freed at the end of its statement, and
the loop runs at constant RSS.

References:

- `mfb spec language native-libraries` §17 — "a C function returning `char *` is declared
  `CPtr` and paired with a wrapper `AS String`, which drives the copy-out"; `FREE`: "the
  wrapper has copied the `text` slot into its owned MFBASIC result".
- `mfb spec language memory-semantics` §14 — statement temporaries are released at the end
  of the statement.
- bugs/completed/bug-536 (shape B: unbound String temps; fixed for built-in native
  producers and `.mfb` callees, not for LINK wrappers).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64). Project
`/tmp/bughunt/link/r1596/` (vendored `libn.dylib`):

```c
static char big[4001];
const char* bigstr(void){ if(!big[0]){ memset(big,'y',4000); big[4000]=0; } return big; }
char* bigdup(void){ return strdup(bigstr()); }
```
```
LINK "n" AS n
  FUNC bigstr() AS String
    SYMBOL "bigstr"
    ABI () AS r CPtr
    RETURN r
  END FUNC
  FUNC bigdup() AS String
    SYMBOL "bigdup"
    ABI () AS r CPtr
    RETURN r
    FREE r
      SYMBOL "free"
      ABI (p CPtr) AS CVoid
    END FREE
  END FUNC
END LINK
FUNC mk() AS String
  RETURN strings::repeat("y", 4000)
END FUNC
FUNC main AS Integer
  MUT tot = 0
  FOR i = 1 TO 20000
    tot = tot + len(n::bigstr())
  NEXT
  io::print(toString(tot))
  RETURN 0
END FUNC
```

`/usr/bin/time -l ./build/r1596.out`, maximum resident set size, 20,000 iterations:

| loop body | RSS |
| --- | --- |
| `tot = tot + len(n::bigstr())` | 82,165,760 ✗ |
| `tot = tot + len(n::bigdup())` (FREE wrapper) | 82,378,752 ✗ |
| `tot = tot + len("a" & n::bigstr())` | 82,182,144 ✗ |
| `n::bigstr()` (discarded) | 82,182,144 ✗ |
| `LET s = n::bigstr()` + `tot = tot + len(s)` | 1,245,184 ✓ |
| `tot = tot + len(mk())` (user function) | 1,261,568 ✓ |

- Observed: ~4,000 bytes leaked per unbound use.
- Expected: every row ~1.2 MB.

A `List OF Byte` LINK result used the same way (`len(t::fill(4000))`, a CBuffer wrapper)
does **not** leak (1,196,032, `/tmp/bughunt/link/p7`), so the gap is specific to `String`.

## Root Cause

`src/codegen/engine/value/builder_values/pending_temps.rs:pending_temp_is_freeable`
refuses a `String` temp unless `fresh_string` (a native-builtin freshness mark) or
`call_returns_fresh_string(value)` holds.
`src/codegen/engine/value/builder_values/ownership.rs:call_returns_fresh_string` answers
from `self.functions` only, and its own doc comment says "A target that is not in
`functions` at all — every native intrinsic, every `LINK` symbol — answers `false` and
keeps the plan-25 exemption, which is the fail-closed direction: an unmarked, unpromised
producer keeps leaking". The LINK thunk's String result
(`src/codegen/link/thunk/link_thunk/value_marshal.rs:emit_copy_cstring_to_string`) is
always a fresh arena block, so LINK `AS String` wrappers can be promised fresh (or the
call site can mark the block, as built-in producers do via `mark_fresh_string`).

## Goal

- All four ✗ rows run at constant RSS; the ✓ rows are unchanged.

### Non-goals (must NOT change)

- Do not free a LINK String that is bound, returned, or stored (its owner frees it).
- Built-in and `.mfb` callee freshness rules stay as they are.

## Blast Radius

- `ownership.rs:call_returns_fresh_string` / the LINK call lowering — fixed here.
- LINK wrappers returning a `CSTRUCT` record with a `CString` field — unaffected: measured,
  20,000 × `len(n::sget().s)` (a 4,000-byte field) stays at 1,261,568 (the record temp path
  is not gated on String freshness).
