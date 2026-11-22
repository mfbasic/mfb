# bug-1503: `encoding::htmlEscape` and `encoding::htmlUnescape` are quadratic — a 256,000-character text takes over a minute

> **Cause (coordinator, phase 46).** `__encoding_htmlUnescape`/`htmlEscape` (`src/codegen/builtins/encoding/`) read `strings::mid(text, i, 1)` per index and each `mid` walks from byte 0 (`lower_mid`), so the scan is O(n²). Fix: walk the text with a cursor that does not rescan (the scalar/byte stream the other builtins use), keeping the peak-live-bytes property the old comment protects; results identical.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (performance cliff / effective hang)
Found by: bug hunt 2026-11-11 (A)

Status: Fixed (bug-staging-65)
Regression Test: `tests/runtime/rt_encoding_html_codec_scaling.rs` `the_html_codecs_are_linear_in_the_text_length` (wall time at 1,500 and 6,000 repeats of a reference-bearing, non-ASCII text; before the fix: 210 ms then 3.31 s, x15.7 for x4 the input; after: 2.6 ms then 4.8 ms, x1.8) and `tests/rt-behavior/encoding/html-codec-edges-rt` (exact results and error codes of both codecs on 43 edge inputs, output identical before and after the fix)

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

## Fix (bug-staging-65)

The Cause note's rule, restored where it lives: both bodies walk `strings::toScalars(text)` (native, one linear decode into an
exactly-sized `List OF Scalar`) instead of calling `strings::mid(text, i, 1)` per index. `__encoding_htmlEscape` is a
`FOR EACH` over the scalars; `__encoding_htmlUnescape` indexes the list with `collections::get` (O(1)) and scans to the `;` over the same
list, so the `&...;` body scan no longer rescans from byte 0 either. The rest of the unescape body (`startsWith`, `parseHex`,
`parseDecimal`, the entity table, the surrogate/range checks) is untouched, so every result and error is the same.

- Peak live bytes (plan-146-F): the scalar list is one fixed-width element per scalar, not one heap `String` per grapheme, so the
  `exempt` bound on the `cases.tsv` rows holds: `MFB_SELF_UPDATE_FILTER='encoding::html' cargo test --release --test rt_inplace_self_update -- --ignored every_self_update_case_meets_its_allocation_bound` passes.
- The `htmlUnescape` description said it scans "grapheme by grapheme"; it always read a scalar at a time. The man text now says
  "scalar by scalar" (no behavior change).
- Spec: `stdlib encoding` ("URL and HTML escaping") states the linear walk.
- `net::percentDecode` (listed in the Blast Radius as the same idiom) is not touched here: it is another area's builtin and
  bug-1503 settles only the two `encoding` codecs.

Existing goldens expected to move: every `.ir` golden of a fixture whose build includes the `encoding` helper bodies, because
`#encoding_htmlEscape` / `#encoding_htmlUnescape` (their IR bodies) changed: `git grep -l '"name": "#encoding_htmlEscape"' -- 'tests/**/*.ir'` lists 91; the
`build_replay` run in `scripts/test-fast.sh` reproduced 84 of them as differing. Native: `tests/byte-identity/encoding`
(`encoding_codegen_cover_rt.ir` and its five `.ncode` hashes: linux-aarch64, linux-riscv64, linux-x86_64, macos-aarch64,
windows-x86_64; the `.ast` is unchanged), measured by `scripts/test-fast.sh --artifact encoding` (6 of 7 goldens differ). Prebuilt
`.mfp` fixtures embed the old IR and are not rebuilt by the gates. The new fixture's goldens were created, not regenerated.
