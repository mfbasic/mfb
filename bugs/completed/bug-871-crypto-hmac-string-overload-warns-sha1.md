# bug-871: `crypto::hmac(crypto::Hash.SHA1, key, "text")` reports CRYPTO_SHA1_INSECURE — the String-data overload misses the sound-use exemption

Last updated: 2026-11-08
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed (bs38-agent-b)
Regression Test: tests/rt-behavior/crypto/crypto-sha1-hmac-text-sound-valid; `ir::tests::lower_tests::builtin_resolution_and_captures::the_sha1_advisory_fires_on_hash_and_not_on_hmac_hkdf_or_pbkdf2` (String-data row)

The spec exempts a direct `Hash.SHA1` selector of `hmac`/`hkdf`/`pbkdf2` from the
`CRYPTO_SHA1_INSECURE` warning. That holds for `hmac(SHA1, key, bytes)`, `pbkdf2` and
`hkdf`, but `hmac(SHA1, key, "a string")`, the String-data overload (RFC 6238 TOTP code
often passes text), still warns.

Correct behavior: no warning for a direct `crypto::Hash.SHA1` in the selector position of
either `hmac` overload.

References:

- src/docs/spec/stdlib/10_crypto.md §Algorithm set: "`Hash.SHA1` written directly as the
  hash selector of `hmac`, `hkdf` or `pbkdf2` reports nothing … Every other occurrence
  reports, `hash` included."

## Failing Reproduction

`/tmp/hardening/B04/sha1w/src/main.mfb`:

```
IMPORT io
IMPORT crypto
IMPORT strings

FUNC main() AS Nothing
  LET k AS List OF Byte = strings::toBytes("k")
  LET a AS List OF Byte = crypto::hmac(crypto::Hash.SHA1, k, k)
  LET b AS List OF Byte = crypto::hmac(crypto::Hash.SHA1, k, "text")
  io::print(toString(len(a) + len(b)))
END FUNC
```

```
/tmp/hardening/mfb build /tmp/hardening/B04/sha1w 2>&1 | grep warn
```

- Observed: `sha1w/src/main.mfb:8 warn[2-203-0136 CRYPTO_SHA1_INSECURE]: SHA-1 is not collision-resistant; use it only for legacy interoperability` (line 8 = the String overload; line 7 is silent).
- Expected: no warning.

Contrast (an earlier version of the same file): `pbkdf2(Hash.SHA1, …)` and
`hkdf(Hash.SHA1, …)` are silent. `crypto::hash(Hash.SHA1, …)`, `LET h AS crypto::Hash =
crypto::Hash.SHA1`, and `RETURN crypto::Hash.SHA1` all warn, as specified.

## Root Cause

`src/ir/verify/values.rs:hash_selector_use_is_sound` matches the call target's member
name against `"hmac" | "hkdf" | "pbkdf2"`. The String overload of `crypto::hmac` is a
`Body::Rewrite("__crypto_hmacText")`
(`src/codegen/builtins/crypto/func_hmac.rs:register`), so at verify time the target's
member is `hmacText` and the exemption does not apply. Add `hmacText` (or match on the
public member rather than the rewrite target).

## Goal

- Line 8 of the repro builds with no warning; `crypto::hash(Hash.SHA1, …)` still warns.

### Non-goals (must NOT change)

- Nested selectors (`hmac(pick(SHA1), …)`) still warn, per bug-517.

## Blast Radius

- Any other rewrite-target overload of the three members: `pbkdf2`/`hkdf` have single overloads (verified silent).

## Cause (coordinator, bug-staging-38)

Rule: the SHA-1 sound-use exemption (bug-517) is judged by the public member a call names (`hmac`, `hkdf`,
`pbkdf2`), whatever overload body it lowers to. It lives in `hash_selector_use_is_sound`
(`src/ir/verify/values.rs`), which matches the rewrite target's member (`hmacText` for the String overload).
The fix makes the check read the public member the call was written as (carried on the call, or mapped back
from the rewrite by the registry), not add `hmacText` to the list. Nested selectors still warn.

## Fix (bs38-agent-b, bug-staging-38)

`hash_selector_use_is_sound` (`src/ir/verify/values.rs`) now judges the public member the call names:
it maps the call target through `builtin_call_target` (`src/ir/verify/compat.rs`; for a rewritten call the
registry's `rewrite_owner`, which knows every overload's rewrite target) and matches `crypto.hmac`/`hkdf`/`pbkdf2`
on that. Deleted: the sigil-stripping match on the rewrite target's own member name, which saw `hmacText` for
`hmac`'s String-data overload. Nested selectors still warn (the selector flag is set only for argument 0's own
node, unchanged). Spec: `mfb spec stdlib crypto` "Algorithm set" says the exemption covers every overload of the
member and that nested selectors report.

Measured (`target/release/mfb build -ast -ir` on the new fixture): at HEAD (baseline binary) lines 17, 18 and 19
warn; after, line 17 (`hmac(SHA1, key, "text")`) is silent and lines 18 (`hmac(pick(SHA1), …)`) and 19
(`hash(SHA1, …)`) still warn; the program prints `20 20 20 20`. `crypto-sha1-advisory-valid` passes unchanged
(`test-accept.sh … crypto-sha1-hmac-text-sound-valid crypto-sha1-advisory-valid`: 2 ran, passed).

Expected golden moves: the `build.log` of `tests/byte-identity/crypto` (line 45, `hmac(Hash.SHA1, macKey, s)` with
`s AS String`) and of `tests/rt-behavior/crypto/crypto-kat-valid` (line 29, `hmac(Hash.SHA1, jefe, "what do ya
want…")`) each lose that line's `CRYPTO_SHA1_INSECURE` warning, in both the `-ast -ir` and the build pass (warning
count with the baseline vs new binary: 3 → 2 and 5 → 4). `artifact-gate crypto`: 7 goldens, 0 diffs. No other
`build.log` under `tests/` pins a SHA-1 warning on an `hmac` line.
