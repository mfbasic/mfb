# bug-1585: a `TESTING` string mismatch prints the two unequal operands identically (`expected é, got é`), against §22's "never print the same"

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (test-report detail cannot show the difference)

Status: Open
Regression Test: (proposed) tests/rt-behavior/testing/expect-string-render-distinct-rt — NFC vs NFD `é`, NBSP vs space, trailing space, tab vs spaces
Found by: bug hunt 2026-11-11 (E)

The `mfb test` failure detail renders each `String` operand raw (`toString`), so two
unequal strings that differ only in invisible or canonically-equivalent code points
print the same detail on both sides. The report then says the values differ while
showing two identical values.

**Correct behavior:** per §22, "A mismatch renders each operand so that two unequal
values never print the same": a `String` operand is rendered in a form that
distinguishes every code point sequence (for example a quoted, escaped form such as
`json::stringify`'s string form, the way `Float` already reuses its number form),
e.g. `expected "é", got "é"` — or the spec narrows the guarantee to non-`String` types.

References:

- `mfb spec language test-framework` "Running (`mfb test`)": "A mismatch renders each operand so that two unequal values never print the same, each by its own type ... any other type through `toString`."
- `src/testing/desugar/expect.rs:render`, `src/testing/desugar/expect.rs:expect_render_helpers`.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb test`, macOS aarch64), project from `mfb init`, `src/main.mfb`:

```
IMPORT io
FUNC main() AS Nothing
  io::print("m")
END FUNC
TESTING
  TGROUP "g"
    TCASE "nfc"
      expectString("\u{00E9}", "e\u{0301}")
    END TCASE
    TCASE "nbsp"
      expectString("a\u{00A0}b", "a b")
    END TCASE
  END TGROUP
END TESTING
```

- Observed (bytes checked with `od -c`: the left operand is `e` + U+0301, the right U+00E9; then a space vs U+00A0):
  ```
  * g
    * [F] nfc
      X expected é, got é  (src/main.mfb:8)
    * [F] nbsp
      X expected a b, got a b  (src/main.mfb:11)
  ```
- Expected: the two sides of each detail differ visibly, e.g. `expected "é", got "é"`.

Contrast: `Float`, `Fixed` and `Money` already follow the rule (`expected 0.3, got 0.30000000000000004`; `expected 1.50001, got 1.50000`).
Trailing whitespace has the same problem (`expectString("a" & "b", "ab ")` prints `expected ab , got ab`).

## Root Cause

`src/testing/desugar/expect.rs:render` dispatches `Float`/`Fixed`/`Money` to
generated exact renderers and sends every other type, `String` included, through
`toString`, which is the identity on a `String`. So the spec's distinctness promise
holds for the numeric types and not for text.

## Goal

- Two unequal `String` operands always produce different detail text, for any code point sequence.

### Non-goals (must NOT change)

- Passing cases and the numeric renderers are unchanged.

## Open Decisions

- Escape strings in the detail (recommended; it is what the guarantee needs) vs. narrow §22's sentence to non-`String` types.

## Validation Plan

- Regression test: the repro, asserting the two sides of each detail differ.
- Doc sync: §22 if the rendering changes its documented form (add the `String` form next to the `Float`/`Fixed`/`Money` ones).
