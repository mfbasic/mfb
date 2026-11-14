# bug-1873: `mfb pkg verify` reports a corrupt `.mfp` container as `PACKAGE_IDENT_KEY_UNTRUSTED` ("package identKey does not match the pinned trust anchor — .mfp author is not valid UTF-8") while `mfb build` on the same file correctly says `PACKAGE_INVALID`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Diagnostics (wrong rule for a corrupt container; two commands disagree on one file)

Status: Open
Regression Test: (proposed) `src/cli/pkg/tests/` — a signed, pinned `packages/<n>.mfp` with one byte of the header's author field flipped: `mfb pkg verify` must report `PACKAGE_INVALID` (and exit 1), never `PACKAGE_IDENT_KEY_UNTRUSTED`

Found by: bug hunt 2026-11-11 (c8)

`follow_identity_pin` in the verifier maps *every* error from `read_mfp_header` to
`PACKAGE_IDENT_KEY_UNTRUSTED` through its `untrusted` closure, so a container that cannot even
be parsed is announced as a trust-anchor mismatch. The build path classifies the same file as
`PACKAGE_INVALID` ("package container is malformed or incompatible"). The two headlines
describe different attacks — a key swap vs. a damaged/forged file — and only one of them is
true.

**The single correct behavior a fix produces:** an unreadable header is `PACKAGE_INVALID`
from `pkg verify` exactly as from `build`; `PACKAGE_IDENT_KEY_UNTRUSTED` is reserved for a
readable header whose key is not the pin and not reachable from it.

References:

- `mfb spec diagnostics rule-codes` `6-605-0001 PACKAGE_INVALID` "package container is
  malformed or incompatible" vs `6-605-0003 PACKAGE_IDENT_KEY_UNTRUSTED` "package identKey
  does not match the pinned trust anchor".
- `mfb spec package verifier-rules` — structural checks precede trust checks.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64),
`MFB_HOME=/tmp/bughunt/pkgrules/home`. `/tmp/bughunt/pkgrules/t1` is a copy of a project
with `alice#tinypkg@0.1.0` installed and pinned; byte 64 of `packages/tinypkg.mfp` (inside the
header, 2592-byte file) was XORed with `0xff`.

```
$ mfb build .
uses tinypkg - [Tampered]
error[6-605-0001 PACKAGE_INVALID]: package container is malformed or incompatible
               package `tinypkg` failed verification (.mfp author is not valid UTF-8); refusing to build
$ mfb pkg verify; echo "exit=$?"
tinypkg @ 0.1.0 : Invalid Package [Tampered]
error[6-605-0003 PACKAGE_IDENT_KEY_UNTRUSTED]: package identKey does not match the pinned trust anchor
               .mfp author is not valid UTF-8
error: package identity verification failed
exit=1
```

- Observed: `pkg verify` names the trust-anchor rule for a parse failure; its detail line is
  the raw reader error with no package name.
- Expected: `error[6-605-0001 PACKAGE_INVALID]: … package `tinypkg` failed verification
  (.mfp author is not valid UTF-8)` — the build's classification.

Contrast: `/tmp/bughunt/pkgrules/t3` (header intact, `project.json` `identKey` replaced) gets
`PACKAGE_IDENT_KEY_UNTRUSTED` from `build`, and `pkg verify` reports the pin as unreachable
(`PACKAGE_IDENT_REANCHORED`) — a genuine key problem is classified as one.

## Root Cause

`src/cli/pkg/verify.rs:follow_identity_pin` (~line 323): `let untrusted = |detail: String|
("PACKAGE_IDENT_KEY_UNTRUSTED", detail); let header =
read_mfp_header(package_file).map_err(&untrusted)?;` — the header *read* error and the
subsequent key-decoding errors share one rule. `classify_installed_package`
(`src/cli/build/packages.rs`) runs first and does mark the line `[Tampered]`, but the verify
loop still calls `follow_identity_pin` on the unreadable file and reports its error under the
wrong rule; because bug-1709 suppresses the `[Tampered]` diagnostic itself, this mislabelled
line is the only explanation the user gets.

## Goal

- `follow_identity_pin` maps `read_mfp_header` failures to `PACKAGE_INVALID` with the
  `package `<name>` failed verification (<reason>)` detail shape, or is skipped when
  classification already returned `Tampered` (and bug-1709's fix reports that).

### Non-goals (must NOT change)

- The `PACKAGE_IDENT_KEY_UNTRUSTED` mapping for `decode_metadata_key` failures of a readable
  header.

## Blast Radius

- `src/cli/pkg/verify.rs:follow_identity_pin` — fixed by this bug.
- `src/cli/build/packages.rs:classify_installed_package` — unaffected (already
  `PACKAGE_INVALID`).
- bug-1709 (`pkg verify` prints `OK … [Tampered]`, exit 0, no diagnostic) — adjacent; this
  file exits 1 only because the mislabelled identity error fires.
