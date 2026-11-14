# bug-1709: `mfb pkg verify` prints `OK … [Tampered]` and exits 0 for a package whose signature or payload hash fails — and says nothing about why

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Security (a trust gate that passes on tampered input)

Status: Open
Regression Test: (proposed) `src/cli/pkg/tests/` or `tests/cli/` — a project whose signed, pinned `packages/geo.mfp` has one payload byte flipped: `mfb pkg verify` exits 1 and prints the 6-605 refusal; the untouched package still exits 0 `[Verified]`

Found by: bug hunt 2026-11-11 (b6)

`mfb pkg verify` classifies every compiled dependency with the same plan-23 §3.5 chain as the
build (`classify_installed_package`) and appends the result as `[Verified]`, `[Unsigned]` or
`[Tampered]`. A `Tampered` result does not change the line's status (still `OK`), produces no
diagnostic explaining which link broke, and does not affect the exit status: the command
exits 0. `mfb build` on the very same project refuses with `PACKAGE_PAYLOAD_HASH_MISMATCH` /
`PACKAGE_SIGNATURE_INVALID` / `PACKAGE_ATTESTATION_INVALID`. A CI step or pre-commit hook that
runs `mfb pkg verify` to vet dependencies therefore passes a package the build itself calls
tampered. In the byte-flip sweep below every one of the flips the build refused printed
`OK (1.2.3) [Tampered]` with exit 0.

**The single correct behavior a fix produces:** a `[Tampered]` dependency makes `mfb pkg
verify` print the same 6-605 diagnostic the build prints (rule + detail) and exit 1; the
status word is not `OK` for it (e.g. `Tampered`), matching the CLI table `pkg verify … 0 ok; 2
usage; 1 failed`.

References:

- `mfb spec tooling cli-reference` — command table `pkg verify  mfb pkg verify [--proof]  0
  ok; 2 usage; 1 failed`; "`pkg verify` Output": "Compiled .mfp dependencies additionally get
  their trust state — [Verified], [Unsigned], or [Tampered] — verified against the
  dependency's pinned identKey".
- `mfb spec package verifier-rules` — "any failure classifies the package Tampered and fails
  the build".
- Related, distinct: bug-916 (open) — `pkg verify` exits 0 when the *status* is `Invalid
  Package`/`Needs Update`. Fixing that (non-OK status → exit 1) does not fix this one: here
  the status is `OK`.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64). A fully verifying
signed package was produced with `/tmp/bughunt/mfpfuzz/tools/sign.py` (own registry,
ident and one-off signing keys; registry key pinned at
`$MFB_HOME/<sha256(MFB_REPO_URL)>/server.pub`), added with `mfb pkg add file://…` so the
project pins its `identKey`:

```
$ export MFB_HOME=/tmp/bughunt/mfpfuzz/home2 MFB_REPO_URL=http://127.0.0.1:9
$ cd /tmp/bughunt/mfpfuzz/appT
$ mfb pkg verify; echo "rc=$?"
geo @ 1.2.3 : OK (1.2.3) [Verified]
rc=0
$ python3 -I -c "b=bytearray(open('packages/geo.mfp','rb').read()); b[-100]^=1; open('packages/geo.mfp','wb').write(b)"
$ mfb pkg verify; echo "rc=$?"
geo @ 1.2.3 : OK (1.2.3) [Tampered]
rc=0
$ mfb pkg verify --proof >/dev/null; echo "rc proof=$?"
rc proof=0
$ mfb build -q . ; echo "build rc=$?"
uses geo - [Tampered]
error[6-605-0006 PACKAGE_PAYLOAD_HASH_MISMATCH]: package payload does not match the signed packageBinaryHash
               package `geo` failed verification (packageBinaryHash does not match the package payload); refusing to build
build rc=1
```

Same result for header flips (one bit at offsets 12, 15, 18, 54, 63, 129, … of the file):
`OK (1.2.3) [Tampered]`, rc 0, while the build reports `PACKAGE_SIGNATURE_INVALID`,
`PACKAGE_ATTESTATION_INVALID` ("attestation owner does not match the package author",
"malformed signingKey", …).

- Observed: `OK … [Tampered]`, no diagnostic, exit 0.
- Expected: a 6-605 diagnostic naming the broken link, exit 1.

## Root Cause

`src/cli/pkg/verify.rs:verify_packages` computes `classification` per dependency and uses it
only to build the `[label]` suffix; `classification.refusal` is dropped. The function returns
`Err` only for `rotation_errors` (pin-follow / `--proof` failures) or a closure problem
(`report_dependency_closure`), so a `Tampered` state never reaches the exit status. (The
`--proof` branch is also skipped for anything but `Verified`, so `--proof` cannot catch it
either.)

## Goal

- The reproduction exits 1 with the build's diagnostic; `[Verified]`/`[Unsigned]` local
  dependencies still exit 0.

### Non-goals (must NOT change)

- The build gate (`verify_and_report_packages`), which already refuses correctly.

## Blast Radius

- `src/cli/pkg/verify.rs:verify_packages` — fixed by this bug.
- `Unsigned` from a non-local source without `--unsigned` (the build refuses with
  `PACKAGE_UNSIGNED_REMOTE`) — same shape in `verify_packages`, should be audited alongside.

## Fix Design

Push `classification.refusal` into the error list when the state is `Tampered` (and show it
with `show_general_diagnostic`), and make the status word reflect it.

## Validation Plan

- Regression test(s): the test above.
- Runtime proof: rerun the reproduction.
- Doc sync: `cli-reference` "`pkg verify` Output" — state that a `[Tampered]` dependency fails
  the command.
