# bug-1528: an inline `TRAP` around a String call the compiler folds to a constant (`toString(7)`, `strings::upper("x")`, `strings::lower("Q")`, `caseFold`/`normalizeNfc` of a literal) leaks one arena block per evaluation at every `-O` level

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: LOW
Class: Memory-safety (leak)

Status: Open
Regression Test: (proposed) tests/rt-behavior/trap/trap-static-string-fold-no-leak — the loop below built with `--debug` at `-O0` and `-O3`; assert `arena.0.live_bytes 0` and `alloc_calls == free_calls`

Found by: bug hunt 2026-11-11 (a6)

`LET s AS String = toString(7) TRAP(e) … RECOVER … END TRAP` allocates two blocks per evaluation and frees
one. The same statement without the `TRAP` allocates one and frees one, and the same `TRAP` around a call
whose argument is not compile-time static (`toString(i)`, `strings::upper(src)`) does not leak. So the
leak needs exactly two things: a String-valued call the code generator folds to a static string
(`static_eval.rs` folds `toString` of a constant and `strings::upper`/`lower`/`caseFold`/`normalizeNfc`
of a static string), and an inline `TRAP` around the statement. It is per evaluation, so a loop grows
without bound (16 B per iteration for a short result; `--debug` counters below). Output is correct; the
only symptom is memory.

**The single correct behavior a fix produces:** the trapped statement allocates and frees exactly what
the untrapped one does — `alloc_calls == free_calls` and `live_bytes 0` at exit.

References:

- `mfb spec language memory-semantics` §14 preamble: "Each live value is owned by exactly one binding,
  container slot, temporary, closure environment, thread message, or return slot" — the extra block has no owner.
- `mfb spec language error-model` §8.4 / §8.8: the inline `TRAP` desugar is `$trap_res = callResult(..)`,
  `$trap_val = resultValue($trap_res)`, `LET s = $trap_val`; it must not change the value's ownership.
- Prior fixes in the same seam: bug-561, bug-565, bug-566 (`RawSuccessBlock` provenance in
  `src/codegen/memory/arena/builder_arena_transfer/result.rs:materialize_current_result`).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Project `/tmp/bughunt/hangs/mv/p_k1`
(`mfb init` shape), `src/main.mfb`:

```
IMPORT io

FUNC main() AS Nothing
  MUT n = 0
  FOR i = 1 TO 1000
    LET s AS String = toString(7) TRAP(e)
      RECOVER e.message
    END TRAP
    n = n + len(s)
  NEXT
  io::print(toString(n))
END FUNC
```

`mfb build -q -O<n> --debug p_k1 && ./p_k1/build/k1.out` (stdout, then the stderr `arena.0.*` lines):

| variant | stdout | alloc_calls | free_calls | live_bytes |
| --- | --- | --- | --- | --- |
| as above, `-O0`, `-O1`, `-O2`, `-O3` (all four identical) | `1000` | 2001 | 1001 | **16000** |
| same without the `TRAP … END TRAP` | `1000` | 1001 | 1001 | 0 |
| `toString(i)` instead of `toString(7)` (not foldable) | `2893` | 1001 | 1001 | 0 |

Other expressions in the same loop (`LET s AS String = <expr> TRAP / RECOVER "r" / END TRAP`, 100 iterations, `-O0`):

- leak 1600 B (16 B/iteration): `strings::upper("x")`, `strings::lower("X")`, `strings::caseFold("X")`,
  `strings::normalizeNfc("x")`, `strings::upper("x" & "y")`, `strings::upper(strings::lower("Q"))`,
  `toString(2) & "x"`, `strings::upper("x") & "a"`, `toString(2) & strings::trim("y")`,
  `toString(TRUE)`, `toString(1.5)`, and — the fold as an ARGUMENT of the trapped call —
  `strings::join(["a"], toString(3))` (401 allocs / 301 frees).
- no leak: `strings::trim(" x ")`, `strings::replace(..)`, `strings::repeat(..)`, `strings::mid(..)`,
  `strings::left/right(..)`, `strings::padLeft(..)`, `strings::join(["a", "b"], ",")`, `"a" & "b"` (folded to a NIR
  constant before codegen), `"ab" & toString(i)`, `toString(len("abc"))`, `strings::upper(src)` with a
  run-time `src`, and non-String results (`[1, 2]`, `collections::take/append/get(..)`, `strings::split`,
  a `Map` literal).

## Root Cause

Not yet pinned; the measurements localize it to the inline-`TRAP` result path for a value whose
lowering is a **static (rodata) string** produced by codegen-time folding rather than an arena block:

1. `src/codegen/memory/value/builder_value_semantics/static_eval.rs` folds `toString(<const>)` and the
   four Unicode builtins over a static argument to a rodata string; `value_needs_owning_copy` then makes
   the binding deep-copy it (the single alloc of the untrapped form).
2. Under `TRAP` the NIR node is `callResult toString(7)` (`mfb build -O0 --nir`: `$trap_res3 = callResult
   toString [const 7]`), lowered through `materialize_current_result` with
   `RawSuccessBlock::OwnedElsewhere` (`src/codegen/engine/value/builder_values/inline_calls.rs`, the
   `claim_raw_member_result_for_unboxed_trap` fallback), i.e. "copy the payload, another owner frees the
   original". Hypothesis A (most likely): one of the two copies (the `Result`/unboxed temporary's copy,
   or the `LET s` owning copy of what is still classified a static string) is never registered with an
   owner — e.g. `LET s = $trap_val4` is moved by `trap_analysis.rs:trap_delivery_moves` while the bind
   ALSO takes an owning copy because the value is still seen as rodata, so the moved-in block is orphaned.
   Hypothesis B: the static-fold arm returns before `register_raw_member_result_temp` /
   `mark_fresh_string`, so the producer's copy is `OwnedElsewhere` with no elsewhere.
   Confirm by dumping the `-O0` assembly for the loop body and counting `arena_alloc` call sites
   against their frees.

## Goal

- The reproduction reports `alloc_calls == free_calls` and `live_bytes 0` at `-O0`..`-O3`, and every
  "leak" expression listed above matches its untrapped counterpart's counters.

### Non-goals (must NOT change)

- The static folds themselves (they are load-bearing for rodata classification — see the comment above
  the fold in `static_eval.rs`); do not "fix" this by disabling the fold under `TRAP`.
- Never free a rodata pointer (`arena_free` on a static string is an arena corruption).

## Blast Radius

- `materialize_current_result` callers with `RawSuccessBlock::OwnedElsewhere` (`inline_calls.rs` checked
  path, `lower_inline_builtin_raw`, `builder_emit_helpers.rs`) — the likely seam.
- Any other codegen-time fold that yields a static String under an inline `TRAP` — not enumerated.
