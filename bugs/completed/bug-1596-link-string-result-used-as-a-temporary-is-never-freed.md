# bug-1596: a `String` returned by a `LINK` wrapper and used as a temporary (an argument, an operand, a discarded call) is never freed — 20,000 `len(n::bigstr())` calls on a 4,000-byte result grow RSS to 82 MB, while the same result bound with `LET` stays at 1.2 MB

> **Cause (coordinator, phase 43).** `call_returns_fresh_string` (`src/codegen/engine/value/builder_values/ownership.rs`) answers from `self.functions` only, so a LINK symbol is never promised fresh and `pending_temp_is_freeable` refuses to free its `String` temp, although `emit_copy_cstring_to_string` always returns a fresh arena block. Fix: promise LINK `AS String` wrappers fresh (or mark the call-site block as built-in producers do), not a per-shape exemption.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (unbounded memory leak)

Status: Fixed (bug-staging-62, agent A)
Regression Test: `tests/runtime/rt_link_string_rss.rs` (`cargo test --release --test rt_link_string_rss`): `an_unbound_link_string_argument_is_not_leaked_per_call`, `..._from_a_free_wrapper_...`, `..._operand_...`, `a_discarded_link_string_result_is_not_leaked_per_call` (the four leaking rows, peak RSS flat between 2,000 and 8,000 calls over 4,000-byte results), the pinned-positive `a_bound_link_string_and_a_user_function_string_stay_flat`, and `every_link_string_result_shape_leaves_the_arena_balanced` (`--debug`, 12 shapes: discarded, argument, operand, comparison, `FREE` wrapper, NULL result, nested call, bound, returned through a helper, stored in a list, stored in a record, passed to a user function; each ends with `alloc_calls = free_calls`, `live_bytes 0`, `double_free_skips 0`)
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

## Fix (bug-staging-62)

The promise now exists where the facts do. `IrLinkFunction::returns_fresh_string` (`src/ir/link.rs`) is the one
predicate for "this wrapper's `String` result is the thunk's own copy of the C return": `RETURN` names the ABI
return, which is a `CPtr`, and the wrapper is `AS String`. The thunk's copy-out (`emit_return_passthrough`,
`needs_encoding` in `lower_thunk.rs`) now dispatches on it, and `TypeModel::fresh_string_links`
(`validation.rs:fresh_string_links`) holds, from the same predicate, every call name that routes to such a wrapper
(`alias.name` and each import name for its thunk, the keys `package_return_types` uses, so a re-export alias or an
imported package's prefixed name is covered). `call_returns_fresh_string` (`ownership.rs`) answers `true` for those
names, after the callable-value check, beside the `.mfb` callee rule: `pending_temp_is_freeable` then frees the temp at
the end of its statement. No exemption by call shape (argument, operand, comparison, discarded): every unbound use
takes one path. A `String` a wrapper produces any other way stays unpromised (fail-closed, as before), and a bound,
returned or stored result is claimed by its owner exactly as a `.mfb` callee's fresh String is (the balanced-arena test
pins all of them, including the returned and stored shapes, which also stop copying the block and leaking the original).

RED before the change: the four RSS rows grew 23 MB between 2,000 and 8,000 calls (8 MB -> 32 MB) and 11 of the 12
shapes ended `live_bytes` 160-640 (`discarded N=10: alloc_calls 12 free_calls 2 live_bytes 160`); only the `bound`
shape was balanced. GREEN: all eight tests. Measured with this tree on the doc's own repro (`mfb build -q -O<n> .`,
`/usr/bin/time -l ./build/r1595.out`, 20,000 iterations, 4,000-byte result), peak RSS at `-O0`/`-O1`/`-O3`:
`len(n::bigstr())` 1,245,184/1,245,184/1,277,952; `len(n::bigdup())` 1,523,712/1,458,176/1,622,016;
`len("a" & n::bigstr())` 1,277,952/1,261,568/1,277,952; `len(mk())` contrast unchanged (about 1.2 MB); before:
82,165,760 to 82,427,904.

Existing goldens expected to move: none. Measured: the 91 fixtures that declare a `LINK` (`grep -rl --include='*.mfb'
'^LINK \|^  LINK \|EXPORT LINK' tests examples packages`, mapped to their project) include one with a native/NIR
golden, `tests/byte-identity/link-const-pins`, and it has no `AS String` CPtr wrapper; `bash scripts/test-fast.sh
--artifact link-const-pins` is green. The runtime fixtures that do return a LINK `String` (`native-link-free-rt`,
`native-link-nested-success-rt`, `native-link-sqlite-rt`, `libsnd-open-file-info-rt`) were re-run with
`--accept`. Spec: `language native-libraries`.
