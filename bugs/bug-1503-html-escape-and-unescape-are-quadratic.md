# bug-1503: `encoding::htmlEscape` and `encoding::htmlUnescape` are quadratic — a 256,000-character text takes over a minute

> **Cause (coordinator, phase 46).** `__encoding_htmlUnescape`/`htmlEscape` (`src/codegen/builtins/encoding/`) read `strings::mid(text, i, 1)` per index and each `mid` walks from byte 0 (`lower_mid`), so the scan is O(n²). Fix: walk the text with a cursor that does not rescan (the scalar/byte stream the other builtins use), keeping the peak-live-bytes property the old comment protects; results identical.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (performance cliff / effective hang)
Found by: bug hunt 2026-11-11 (A)

Status: Open
Regression Test: tests/rt-behavior/encoding/html-codec-large-text-rt (proposed; 500,000-scalar input with entities and non-ASCII text, must finish within the harness timeout)

Both HTML codecs walk their input one scalar at a time with `strings::mid(text, i, 1)`.
`mid` maps a scalar index to a byte offset by scanning from the start of the string on every
call ("it never caches a per-scalar offset table ... linear in the bytes scanned" —
`mfb spec unicode strings-model` §"Scalar / byte mapping"), so the whole call is O(n²) in
the input length. An HTML page body of a few hundred kilobytes — the codec's ordinary
input — takes minutes. Every sibling codec measured at the same sizes
(`percentEncode/Decode`, `formUrlEncode/Decode`, `utf16`/`utf32` round trips,
`codepageDecode/Encode`, `base32`, `punycodeEncode`) finishes in ≤ 0.1 s.

The single correct behavior: both codecs run in time linear in the input length.

References:

- `mfb man encoding htmlEscape` / `htmlUnescape` (no size caveat)
- `mfb spec unicode strings-model` §"Scalar / byte mapping" (why `mid(text, i, 1)` is O(i))

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build`, macOS aarch64; host heavily
loaded — compare ratios), project `/tmp/bughunt/strings/proj/hu`:

```
IMPORT io
IMPORT strings
IMPORT encoding
FUNC main() AS Nothing
  LET base = strings::repeat("abcé", 64000)
  io::print(toString(len(encoding::htmlUnescape(base))))
END FUNC
```

| call | input | 64,000 chars | 128,000 | 256,000 |
| --- | --- | --- | --- | --- |
| `htmlEscape` | `"abcé"` × n | 3.87 s | 9.74 s | 67.34 s |
| `htmlUnescape` | `"abcé"` × n | 2.97 s | 22.49 s | 76.95 s |
| `htmlUnescape` | `"abcd"` × n (ASCII) | 0.30 s | 1.72 s | 7.81 s |
| `htmlUnescape(htmlEscape(…))` | `"a<é&"` × n | 3.06 s (16k) | 8.77 s (32k) | 81.94 s (64k) |

Output is correct (`256000` etc.); only the time is wrong.

- Expected: linear time — well under a second for 256,000 characters, like
  `encoding::percentDecode(encoding::percentEncode(…))` (0.03 s at 32,000 chars, same run).

## Root Cause

`src/codegen/builtins/encoding/func_html_unescape.rs:__encoding_htmlUnescape` reads
`ch = strings::mid(text, i, 1)` for every `i`, and scans to the `;` with
`strings::mid(text, j, 1)`; `src/codegen/builtins/encoding/func_html_escape.rs` uses the same
per-index `mid`. Each `mid` is O(i) bytes (`src/codegen/collection/search/builder_search/mid.rs:lower_mid`
walks from byte 0), giving O(n²). The comment in `__encoding_htmlUnescape` explains why
`strings::graphemes` was avoided (peak live bytes); the replacement traded memory for a
quadratic scan. (Note also the body comment says "a grapheme at a time" but `mid(..., 1)` is a
scalar at a time.)

## Goal

- Both codecs linear in input length; results byte-identical; the plan-146-F peak-live-bytes
  bound on the `cases.tsv` row still holds.

### Non-goals (must NOT change)

- Output, error codes and the 44-name entity table.

## Blast Radius

`grep -rn -E 'strings::mid\([a-zA-Z.]+, [a-z]+, 1\)' src/codegen/builtins`:

- `encoding/func_html_unescape.rs`, `encoding/func_html_escape.rs` — fixed by this bug
- `net/helper_percent_decode_impl.rs` (`net::percentDecode`) — same O(n²), measured: 32,000
  chars 0.84 s, 64,000 chars 4.09 s; out of my area (Networking), should be fixed the same way
- `encoding/helper_base_encode.rs` — measured fine (base32 round trip 64k chars: 0.10 s; it walks
  an ASCII alphabet, not the input)
- `datetime/*`, `json/helper_round_digits.rs`, `audio/helper_mml_*`, `crypto/func_ulid.rs` —
  same idiom on short inputs (date strings, digit runs, MML notes); latent, not measured

## Fix Design

Walk the text once: `strings::toScalars(text)` (one List OF Scalar, 4 bytes/scalar — check it
against the peak-live-bytes bound) or scan by byte offsets via `strings::find(text, "&", i)`
and copy the runs between references with one `mid` each. Either removes the per-character
index mapping.

## Validation Plan

- Regression test: large-input fixture above; timing table re-run.

## Summary

Small helper-body change; risk is the memory bound plan-146-F pinned.
