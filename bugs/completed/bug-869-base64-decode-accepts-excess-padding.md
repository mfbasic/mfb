# bug-869: `encoding::base64Decode` accepts excess `=` padding (`"AAAA===="`, `"AA======"`)

Last updated: 2026-11-08
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed (bug-staging-38, agent a)
Regression Test: tests/rt-error/encoding/func_encoding_base64Decode_* (add excess-padding cases)

`base64Decode` checks that the input length is a multiple of 4, that `=` appears only as
a trailing run, and that the symbol count mod 4 is not 1. It never checks that the
padding *length* matches the final group. A whole group of `====`, or six `=` after two
symbols, is accepted and silently decoded, so two different strings decode to the same
bytes and a non-canonical encoding passes validation. Python's strict decoder rejects both
("Excess padding not allowed").

Correct behavior: padding is 0, 1 or 2 `=` that complete the last 4-symbol group
(symbols mod 4 = 0 → 0 pad, 3 → 1, 2 → 2). Anything else raises `ErrInvalidFormat`
(77050003).

References:

- src/docs/spec/stdlib/08_encoding.md §Base-N: "Decoding validates the alphabet, that `=`
  appears only as a trailing run, the group length, and (Base64) that the total input
  length is a multiple of 4." and "decoders fail closed with `ErrInvalidFormat`
  (`77050003`) on malformed input"
- RFC 4648 §3.2/§4 (padding completes the final quantum)

## Failing Reproduction

`/tmp/hardening/B04/repro/small/src/main.mfb` (`b64` helper prints the decode or FAIL code):

```
  b64("AAAA====")
  b64("AA======")
  b64("AAA=====")
  b64("AAAA")
  b64("AA==")
```

- Observed:
  ```
  base64Decode(AAAA====) = [000000]
  base64Decode(AA======) = [00]
  base64Decode(AAA=====) = [0000]
  base64Decode(AAAA) = [000000]
  base64Decode(AA==) = [00]
  ```
- Expected: the first three `FAIL 77050003`; the last two as shown.

Contrast: all 20 round-trip vectors and 14 other malformed inputs match python `base64`
(`/tmp/hardening/B04/encx`, 458 encoding cases, the only base64 mismatch is this one).
`base32Decode("A=======")` etc. are rejected by its `tail = 1|3|6` check, but base32 has the
same gap for whole extra `========` groups (not separately probed).

## Root Cause

`src/codegen/builtins/encoding/func_base64_decode.rs:__encoding_base64Decode` validates
`total mod 4 = 0` and `symbols mod 4 <> 1`. `__encoding_base64Symbols` validates
trailing-run placement. Nothing compares `total - symbols` (the pad count) with
`(4 - symbols mod 4) mod 4`. Add that check. `base64UrlDecode` is deliberately
padding-tolerant per the spec and is out of scope.

## Goal

- `"AAAA===="`, `"AA======"`, `"AAA====="` → 77050003; canonical inputs unchanged.

### Non-goals (must NOT change)

- The documented non-canonical *final-bits* acceptance (`"AB=="` → one 0 byte, per `mfb man encoding`).

## Blast Radius

- `__encoding_base64Decode`: fixed. `__encoding_base32Decode`: same pad-count gap likely (whole extra pad group); fix together.

## Cause (coordinator, bug-staging-38)

Rule: a padded base64 (and base32) text carries exactly the pad count its symbol count implies
(`(4 - symbols mod 4) mod 4` for base64, the base32 equivalent for groups of 8); anything else is
`ErrInvalidFormat` (77050003). It lives in `__encoding_base64Decode` / `__encoding_base32Decode`, which check
the total and the trailing-run placement but never the pad count. The fix adds that one comparison in each
decoder. `base64UrlDecode`'s documented tolerance and the final-bits acceptance do not change.

## Fix (bug-staging-38)

- **Rule restored where it lives.** `__encoding_base64Decode` now rejects
  `total - symbols <> (4 - symbols mod 4) mod 4` and `__encoding_base32Decode`
  `total - symbols <> (8 - symbols mod 8) mod 8`, each with `ErrInvalidFormat`
  ("invalid base64/base32 padding"), after their existing length checks. One
  comparison per decoder; nothing deleted. `base64UrlDecode` and the final-bits
  acceptance (`"AB=="` -> one zero byte) are unchanged.
- The `base64Decode` man page no longer says the padding count is unchecked
  (`"===="` now raises); `base32Decode`'s and `mfb spec stdlib encoding` state the
  pad-count rule.

### Tests

- RED -> GREEN: `tests/rt-behavior/encoding/base-n-pad-count-rt` (new). Before:
  `"===="`, `"AAAA===="`, `"AA======"`, `"AAA====="`, `"========"`,
  `"AAAAAAAA========"`, `"AA=============="` decoded; after, each is
  `FAIL 77050003`, and the canonical inputs still decode to the same byte counts.

### Goldens expected to move (not regenerated here)

- `.ir` of every program that pulls in the `encoding` package (its decoder bodies
  are in the package IR), as the build-replay unit test lists: rt-behavior/compress/compress-decode-valid, rt-behavior/crypto/crypto-aead-invalid, rt-behavior/crypto/crypto-argon2id-valid, rt-behavior/crypto/crypto-curve-attribution-valid, rt-behavior/crypto/crypto-decrypt-short-box-invalid, rt-behavior/crypto/crypto-ec-valid, rt-behavior/crypto/crypto-ed25519-malleability-invalid, rt-behavior/crypto/crypto-ed448-valid, rt-behavior/crypto/crypto-hpke-x25519-valid, rt-behavior/crypto/crypto-hpke-x448-valid, rt-behavior/crypto/crypto-kat-valid, rt-behavior/crypto/crypto-kdf-invalid, rt-behavior/crypto/crypto-open-sealed-aad-rt, rt-behavior/crypto/crypto-randomint-wide-range-rt, rt-behavior/crypto/crypto-sha1-advisory-valid, rt-behavior/crypto/crypto-sha3-kat-valid, rt-behavior/crypto/crypto-x448-valid, rt-behavior/crypto/identifier-generators, rt-behavior/csv/csv-behavior, rt-behavior/csv/csv-dialect, rt-behavior/csv/func_csv_parse_file_valid, rt-behavior/csv/func_csv_readRow_valid, rt-behavior/encoding/encoding-codec-self-update-rt, rt-behavior/encoding/encoding-decode-errors-rt, rt-behavior/encoding/func_encoding_codepageDecode_rt, rt-behavior/encoding/func_encoding_codepageEncode_rt, rt-behavior/general/stdlib-error-code-contracts-rt, rt-behavior/native/native-cbuffer-read-rt, rt-behavior/regex/regex-find-absence-rt, rt-behavior/regex/regex-from-string-rt, rt-behavior/regex/regex-posix-classes-rt, rt-behavior/regex/regex-surface-parity-rt, rt-behavior/regex/replace-empty-pattern-rt, rt-behavior/strings/line-breaks-valid, rt-behavior/tcp/func_tcp_readText_valid, rt-behavior/tcp/func_tcp_stream_valid, rt-behavior/tcp/func_tcp_writeText_valid, rt-behavior/tcp/func_tcp_write_valid, rt-behavior/tcp/tcp-bounded-accept-blocking-rt, rt-behavior/tcp/tcp-poll-list-rt, rt-behavior/tcp/tcp-readtimeout-convention-rt, rt-behavior/threads/thread-transfer-tcp-listener-rt, rt-behavior/tls/tls-connect-google-rt, rt-behavior/tls/tls-poll-list-rt, rt-behavior/tls/tls-poll-rt, rt-behavior/udp/func_udp_poll_valid, rt-behavior/udp/func_udp_receive_valid, rt-behavior/udp/func_udp_send_valid, rt-error/compress/compress-inflate-max-bytes-negative-invalid, rt-error/compress/compress-inflate-too-large-invalid, rt-error/compress/compress-zlib-decode-bad-checksum-invalid, rt-error/compress/compress-zlib-decode-preset-dictionary-invalid, rt-error/crypto/crypto-ec-invalid, rt-error/encoding/func_encoding_codepageDecode_unmapped, rt-error/encoding/func_encoding_codepageEncode_unrepresentable, rt-error/encoding/func_encoding_hexDecode_valid, syntax/app/app-mouse-surface, syntax/resources/canvas-append-unconsumed-valid, syntax/resources/loop-body-resource-reference-valid, syntax/security/bug96_audit_tls_http_crypto, syntax/tls/connect_valid, syntax/tls/listen_valid; and
  byte-identity/encoding (`.ir` and the five `.ncode` sums).
- `build.log` of rt-error/encoding/func_encoding_codepageDecode_unmapped
  (`Location: builtins/encoding.mfb:1404:14` -> `:1413:14`) and
  func_encoding_codepageEncode_unrepresentable (`:1457:14` -> `:1466:14`): the
  injected package source gained 9 lines above those raises.
