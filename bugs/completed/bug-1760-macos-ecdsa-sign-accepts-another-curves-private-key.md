# bug-1760: on macOS `crypto::sign` accepts a NIST private key of the wrong curve and signs with the wrong digest; a zero/out-of-range scalar reports `ErrUnknown`

> **Cause (coordinator, phase 33).** Rule: `crypto::sign` validates the private key against the requested curve on every target: the private list must be `point_len + field_len` bytes (SEC1 private = point || scalar), else `ErrInvalidArgument`; a zero/out-of-range scalar is an invalid key, not `ErrUnknown`.
> Place: `src/codegen/builtins/crypto/func_sign/macos.rs:emit_macos_sign`: it hands the list to `SecKeyCreateWithData` with no length check; its siblings `func_sign/linux.rs:emit_linux_sign` and `func_sign/windows.rs:emit_windows_sign` compare `PRIVLEN` with the curve's lengths and `branch_ne(&invalid_fail)`. Security.framework infers the curve from the data length, so a valid key of another curve imports and `curve.macos_algorithm()` then picks the digest of the REQUESTED curve.
> Fix: the same length check in the macOS emitter, sharing the check with the siblings if they duplicate it (one place that states the rule); a zero/out-of-range scalar maps to the same invalid-key error the siblings give. macOS only: one run of the doc's repro; the Linux/Windows halves are unchanged (no box needed).
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (crypto input validation; platform divergence)

Status: Fixed (bs52 agent A; macOS)
Regression Test: tests/rt-behavior/crypto/crypto-sign-wrong-curve-key-invalid — one TRAP per cross-curve pairing (all six), d = 0 on each curve and d = 2^256 - 1 on P-256, each asserting 77050002, plus each curve signing with its own key

Found by: bug hunt 2026-11-11 (N)

On macOS, `crypto::sign(crypto::Certificate.P384, k256.privateKey, msg)` does not raise.
It returns a signature: an ECDSA signature made with the **P-256** key over the
**SHA-384** digest of the message. No verifier accepts it, because P-256 verification
uses SHA-256 and P-384 verification refuses a 65-byte key. Every NIST cross-curve
pairing behaves this way (P384/P521 with a P256 key, P256 with a P384 or P521 key, and
so on). The Linux and Windows backends reject the same call with `ErrInvalidArgument`.
The program gets bytes that look like a signature, and nobody can verify them.

A second symptom comes from the same missing validation. A private key of the right
length whose scalar is 0, or ≥ the curve order (all `0xFF`), is accepted by
`SecKeyCreateWithData` and then rejected by `SecKeyCreateSignature`. That failure is
reported as `ErrUnknown` ("Unclassified standard-package failure"), but the input is
malformed and the page says that raises `ErrInvalidArgument`.

**The correct behavior a fix produces:** on every platform, a NIST `privateKey` whose
length is not 97/145/199 bytes for P256/P384/P521 raises `ErrInvalidArgument` before
the platform is called. A key the platform refuses to sign with because the key is
malformed (degenerate scalar) also raises `ErrInvalidArgument`, not `ErrUnknown`.

References:

- `mfb man crypto sign`, "Boundary and errors": "A privateKey whose length is not the
  exact SEC1 size for the chosen curve … or an otherwise malformed key the platform
  import rejects, raises ErrInvalidArgument … every distinct signing curve here has a
  distinct key size, so a cross-curve mix-up is caught". ErrUnknown is reserved for "A
  platform-library or system failure".
- bugs/completed/bug-514-keypair-carries-no-curve-tag.md (its Blast Radius rests on
  "all cross-curve mix-ups are caught by length", which is not true on macOS).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64):

```
IMPORT crypto
IMPORT io
IMPORT strings
IMPORT collections

FUNC trySign(label AS String, c AS crypto::Certificate, key AS List OF Byte) AS Nothing
  LET sig AS List OF Byte = crypto::sign(c, key, strings::toBytes("m"))
  io::print(label & ": signed, " & toString(len(sig)) & " bytes")
  RETURN
  TRAP(err)
    io::print(label & ": error " & toString(err.code) & " " & err.message)
    RETURN
  END TRAP
END FUNC

FUNC main() AS Nothing
  LET k256 AS crypto::KeyPair = crypto::generate(crypto::Certificate.P256)
  LET k384 AS crypto::KeyPair = crypto::generate(crypto::Certificate.P384)
  trySign("P384 with a 97-byte P256 key", crypto::Certificate.P384, k256.privateKey)
  trySign("P521 with a 97-byte P256 key", crypto::Certificate.P521, k256.privateKey)
  trySign("P256 with a 145-byte P384 key", crypto::Certificate.P256, k384.privateKey)
  LET s AS List OF Byte = crypto::sign(crypto::Certificate.P384, k256.privateKey, strings::toBytes("m"))
  io::print("that P384 signature verifies under P256: " & toString(crypto::verify(crypto::Certificate.P256, k256.publicKey, strings::toBytes("m"), s)))
  trySign("P256 with d = 0", crypto::Certificate.P256, collections::append(k256.publicKey, collections::repeat([], toByte(0), 32)))
END FUNC
```

- Observed:
  ```
  P384 with a 97-byte P256 key: signed, 71 bytes
  P521 with a 97-byte P256 key: signed, 72 bytes
  P256 with a 145-byte P384 key: signed, 103 bytes
  that P384 signature verifies under P256: FALSE
  P256 with d = 0: error 77050000 Unclassified standard-package failure.
  ```
  (The byte counts vary from run to run by a byte or two: DER-encoded r/s.)
- Expected: the first three lines print `error 77050002 …` (ErrInvalidArgument), and the
  next line is never reached. The last line prints `error 77050002`.

Contrast cases that already work on macOS:

- `crypto::verify` on macOS checks the public-key length against the curve.
  `verify(P384, k256.publicKey, …)` raises 77050002, because
  `src/codegen/builtins/crypto/func_verify/macos.rs` compares the length with
  `curve.point_len()`.
- A wrong-length key that fits no curve (96 bytes, or empty) raises 77050002, because
  `SecKeyCreateWithData` rejects it.
- Ed25519 and Ed448 keys of the wrong length raise 77050002.

## Root Cause

`src/codegen/builtins/crypto/func_sign/macos.rs:emit_macos_sign` reads the private-key
list and hands it to `SecKeyCreateWithData` with only
`kSecAttrKeyTypeECSECPrimeRandom` / `kSecAttrKeyClassPrivate`. Unlike its siblings, it
never compares `PRIVLEN` with `curve.point_len() + curve.field_len()`. The siblings are
`src/codegen/builtins/crypto/func_sign/linux.rs:emit_linux_sign` ("priv len must be the
SEC1 private (point ‖ scalar)", `branch_ne(&invalid_fail)`) and
`src/codegen/builtins/crypto/func_sign/windows.rs:emit_windows_sign` (the same check
against `priv_raw`). Security.framework infers the curve from the data length, so a
valid key of another curve imports fine. `curve.macos_algorithm()` then selects the
digest of the *requested* curve (`…X962SHA384` for P384), and the signature mixes the
two curves.

For the degenerate scalar, `SecKeyCreateWithData` succeeds and `SecKeyCreateSignature`
returns NULL. That branches to `sign_fail`, which `emit_fail`s `ErrUnknown`. The page
classes a malformed key as `ErrInvalidArgument`. Guess: on macOS, a NULL from
`SecKeyCreateSignature` that follows a successful import, for a key of the checked
length, can only come from the key, so it belongs on `invalid_fail`. Alternatively,
validate 0 < d < n before the call. Linux and Windows were not measured for the d = 0
case (no remote boxes in this hunt).

## Goal

- On macOS, a NIST private key of a different curve's length raises
  `ErrInvalidArgument` for every one of the six cross-curve pairings, as Linux and
  Windows already do.
- A length-correct key with d = 0 or d ≥ n raises `ErrInvalidArgument` on macOS. If the
  Linux and Windows backends turn out to differ, they are brought into agreement.

### Non-goals (must NOT change)

- Same-curve signing output (DER ECDSA, randomized), the verify path, and the Ed25519 and
  Ed448 cores.
- Do not "fix" this by documenting the macOS behavior. The page's cross-curve guarantee
  is the contract.

## Blast Radius

- `func_sign/macos.rs:emit_macos_sign` — fixed by this bug.
- `func_sign/linux.rs`, `func_sign/windows.rs` — already have the length check; whether
  they also misclassify d = 0 is unmeasured.
- `func_verify/macos.rs` — has the length check (contrast case); unaffected.
- `gen_cert`-based TLS key import on macOS (`tls::listen`) — not measured. Guess: it
  takes PKCS#8 or PEM, not this raw form, so it is unaffected.

## Fix (bs52 agent A)

1. **One length rule, shared.** `func_sign/mod.rs` gains `SignCurve::private_len`
   (`point_len + field_len`) and `emit_private_len_check(curve, len_slot, scratch,
   invalid, ins)`, the load / `cmp_imm` / `b.ne invalid` the Linux and Windows emitters
   each spelled inline. All three emitters call it; Windows' `priv_raw` is
   `curve.private_len()`. The Linux and Windows instruction streams are unchanged
   (`scripts/test-fast.sh --artifact crypto`: of `byte-identity/crypto`'s 7 goldens only
   `crypto_codegen_cover_rt.macos-aarch64.ncode` differs).
2. **macOS degenerate scalar.** Measured with a C probe against Security.framework on this
   Mac (`/tmp/bs52a-1760/probe.c`): a P-256 key whose scalar is 0, the curve order n, or
   2^256 - 1 imports through `SecKeyCreateWithData`, and `SecKeyCreateSignature` then fails
   with `NSOSStatusErrorDomain` -50 (`errSecParam`, "X962 signing failed (ccerr -1)"); a
   valid key signs, and d = 1 with a mismatched point signs. So the macOS emitter now passes
   `&sigErr` to `SecKeyCreateSignature` (resolving `CFErrorGetCode` first, so classification
   adds no failure point), and on a NULL signature reads the code, releases the error, and
   raises `ErrInvalidArgument` for `errSecParam`, `ErrUnknown` for anything else. The error
   slots live in the `SCRATCH` region `build_dict2` is done with; `LOCAL_SIZE` (shared by
   all three platforms) is unchanged. `CFErrorGetCode` joins `gen_cert::MAC_SYMBOLS`.

Runtime (macOS aarch64, `target/release/mfb build -q` + run): before the fix the fixture
printed `signed` for all six pairings and `error 77050000` for the four degenerate keys;
after, `error 77050002` for all ten and `signed` for each own-curve key, at -O0, -O1 (the
default), -O2 and -O3 (identical md5 of the output). `crypto-ec-valid`'s program output is
unchanged (diffed against its `build.log`).

Linux and Windows are not measured (brief: macOS only). Their length check is the shared
one, byte-identical to before. Whether OpenSSL / CNG refuse a d = 0 key as
`ErrInvalidArgument` is still unmeasured; the new fixture's d = 0 rows will show it on the
first Linux/Windows run of that fixture.

Doc sync: `mfb man crypto sign` ("Boundary and errors": a key the platform refuses to sign
with, as for a NIST scalar of 0 or not below the order, raises `ErrInvalidArgument`); spec
`stdlib crypto` (the shared length check and the macOS `errSecParam` mapping).

## Goldens expected to move (the coordinator proves and regenerates)

- `tests/byte-identity/crypto/golden/crypto_codegen_cover_rt.macos-aarch64.ncodesum`:
  `crypto::sign`'s macOS sequence (the length check, the `CFErrorGetCode` dlsym, the
  `&sigErr` argument and the classified refusal path) and the new `CFErrorGetCode` name
  data object (measured: the only diff of `--artifact crypto`).
- `tests/rt-behavior/crypto/crypto-ec-valid/golden/crypto-ec-valid.macos-aarch64.ncodesum`:
  the same two reasons (it calls `crypto::sign`).
- No Linux/Windows/riscv64 golden (byte-identical, measured by the artifact gate above), no
  `.ir` (the change is in native lowering).

test-fast (`--artifact crypto --accept crypto-sign-wrong-curve-key-invalid`): fmt, check,
build, skips, release-mfb, accept ok; artifact-crypto red only on the macOS golden above;
`tests` red only on `build_replay` shards naming bug-1646's 21 `.ir` goldens (no crypto
fixture among them).
