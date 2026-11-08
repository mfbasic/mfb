# bug-1005: `strings::repeat("", n)` spends O(n) time copying zero bytes

Last updated: 2026-10-07
Effort: small (<1h)
Severity: LOW
Class: Correctness / Performance

Status: Fixed (bs37-agent-a, 2026-11-08)
Regression Test: `tests/rt-behavior/strings/repeat-empty-large-count-rt` (proposed)

`strings::repeat` documents that repeating an empty string produces the empty string for any valid nonnegative count. The current native lowering still runs its outer loop once per requested copy even when the source length is zero. Consequently, `strings::repeat("", 1000000000000)` does not return promptly, despite producing no bytes and requiring no allocation proportional to the count. `astrings::repeat` has a second loop over the requested count to duplicate attribute spans; when the attributed text is empty, that loop also does no useful work but still scales with `times`.

**Correct behavior:** for every nonnegative `times`, repeating an empty string returns `""` in time independent of `times` (after ordinary argument validation).

## Failing Reproduction

Build the following program and run it with a two-second process timeout:

```
IMPORT io
IMPORT strings

FUNC main() AS Integer
  LET x AS String = strings::repeat("", 1000000000000)
  io::print("[" & x & "]")
  RETURN 0
END FUNC
```

- Observed on macOS aarch64, compiler built from HEAD `9d2240565`: execution did not finish within two seconds.
- Expected: output `[]` and exit status 0 promptly. `strings::repeat("", 0)` and `strings::repeat("", 1)` both have the same expected value.

## Root Cause

`src/codegen/builtins/strings/func_repeat.rs`, `lower`: after measuring `total = byteLen(value) * times` and allocating the result, the copy lowering enters `strings_repeat_outer` while `times_rem != 0`. When `len == 0`, the inner loop copies nothing, but the outer loop still decrements `times_rem` one at a time. The result allocation and terminator are constant-sized; only this needless loop makes runtime proportional to `times`.

The attributed-string wrapper independently has the same shape: `src/codegen/builtins/astrings/helper_repeat.rs`, `__astrings_repeat`, loops while `k < times` and walks `spans` each pass. Empty text has zero scalars and no spans, so after the underlying string repeat is made constant-time, this wrapper would still spend O(times) doing nothing unless it also handles the empty case.

## Blast Radius

- `strings::repeat` — observed slow path; handle the zero-byte source before entering the copy loop.
- `astrings::__astrings_repeat` — both delegates text repetition and independently loops to duplicate spans; an empty attributed string with a large count incurs the delay in both places (`src/codegen/builtins/astrings/helper_repeat.rs`, `__astrings_repeat`).
- In-place string self-repeat — separate lowering in `src/codegen/collection/assign/string_self_update.rs`, `emit_string_grow_write`; audit for the same empty-prefix loop before deciding scope.

## Fix Design

Branch around the repeat-copy loop when the measured source byte length is zero, while preserving the empty owned-string result and existing negative-count and allocation error behavior. Add the large-count runtime regression and a contrast with a nonempty value at a small count.

## Validation Plan

- Regression: the program above terminates and prints `[]`; `strings::repeat("x", 3)` remains `xxx`.
- Runtime proof: execute the generated program under a bounded timeout.
- Doc sync: none expected; this restores the documented empty-input behavior.
- Full suite: acceptance and runtime suites after implementation.

## Cause (coordinator, bug-staging-37)

Rule: `strings::repeat` does work proportional to the bytes it produces (`mfb man strings repeat`: empty in,
empty out, for any count). Coordinator decision: the copy loop is bounded by the output, not by the count —
e.g. copy the source once, then double the written prefix until `total` bytes are written — so an empty source
writes nothing and loops zero times, with no special case. It lives in `func_repeat.rs` `lower`
(`src/codegen/builtins/strings/`). The same rule applies to `__astrings_repeat`
(`src/codegen/builtins/astrings/helper_repeat.rs`: the span loop is bounded by the spans it writes) and to the
in-place self-repeat (`src/codegen/collection/assign/string_self_update.rs`, `emit_string_grow_write`), if
it has the same count-bounded loop. Validation, overflow and allocation errors are unchanged.

## Fix (bs37-agent-a, 2026-11-08)

Rule restored: `strings::repeat` does work bounded by the bytes it produces.
`emit_repeat_fill` (`src/codegen/builtins/strings/func_repeat.rs`) fills a block's bytes
`[written, total)` by doubling the written prefix (`min(written, total - written)` bytes per
pass, never overlapping). The copying `strings::repeat` copies `min(len, total)` bytes of
`value` and then fills; the in-place `s = strings::repeat(s, n)` arm
(`string_self_update/grow.rs`) fills from its existing copy 1 to the measured new length.
An empty source makes `total` 0 and both loop zero times, with no special case. Deleted: the
count-bounded `strings_repeat_outer`/`inner` loops, the `inplace_str_repeat_outer` loop, the
`outer`/`inner` labels and the unused registers in `RepeatMeasure`, and `GrowWrite::Repeat`'s
`times_slot`. `__astrings_repeat` loops once per span it writes (`len(spans) * times`
passes, copy-major order kept) instead of once per count. Validation, overflow and
allocation errors are unchanged (`repeat_measure` is unchanged apart from the trimmed
struct). Spec: `mfb spec memory collections` (grow); man: `mfb man strings repeat`.

RED: the fixture built by main (`/tmp/main-dbg-target/release/mfb`) was killed by a 5 s alarm
(rc 142). GREEN: it finishes in 0.16 s and prints `[]` for the copying, in-place and
AttributedString forms, with the non-empty contrasts unchanged
(`tests/rt-behavior/strings/strings-repeat-empty-rt`).

Existing goldens expected to move (not regenerated here), measured by
`scripts/test-fast.sh --artifact strings` and its `build_replay` shards:
`tests/byte-identity/strings/strings_codegen_cover_rt` `.ncode` for linux-aarch64,
linux-riscv64, linux-x86_64, macos-aarch64 and windows-x86_64 (the repeat lowering's emitted
code), and the `.ir` of the same 19 fixtures bug-888 lists (they embed the `__astrings_repeat`
body). This commit also refreshes the `.ir` golden of bug-888's new fixture
`tomarkdown-empty-font-rt`, created on this branch, for the same reason.
