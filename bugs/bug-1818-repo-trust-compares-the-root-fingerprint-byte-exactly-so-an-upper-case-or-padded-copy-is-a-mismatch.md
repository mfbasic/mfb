# bug-1818: `mfb repo trust` compares the root fingerprint byte-exactly, so the correct fingerprint in upper case or with a stray space is reported as "registry root key does not match the pinned root fingerprint"

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (input normalization; misleading diagnosis)

Status: Open
Regression Test: (proposed) `repository/src/client/tests/` — `trust_registry_accepts_the_root_fingerprint_in_any_hex_case_and_trimmed` and `trust_registry_rejects_a_non_hex_fingerprint_as_malformed`

Found by: bug hunt 2026-11-11 (h6)

The two out-of-band pins the client accepts treat the same kind of input differently.
`MFB_REPO_SERVER_FINGERPRINT` "must match on first pin (trimmed, case-insensitive hex
comparison)". `mfb repo trust <registry-id> <root-fingerprint>` instead compares
`crypto::fingerprint(&root_key) != pinned_root_fingerprint` on the raw argument, so the
right fingerprint typed in upper case (as many tools print hex) or with a leading space
(a careless paste, a quoted argument) fails with

```
error: registry root key does not match the pinned root fingerprint
```

— the message a user should read as "this registry is not the one I meant". The argument
is also never validated as 64 hex characters, so a truncated or garbled paste gets the
same "does not match" instead of "malformed fingerprint". Combined with bug-1816, every
such failed attempt also TOFU-pins the server key.

**Correct behavior:** `repo trust` trims the argument, requires 64 hex digits (else a
"malformed root fingerprint" usage error, exit 2), compares case-insensitively, and stores
the lowercase form in `root-pin`.

References:

- `mfb spec package-manager key-store`, "The Pinned Server Key": `MFB_REPO_SERVER_FINGERPRINT`
  is compared "trimmed, case-insensitive hex".
- `mfb spec package-manager repository-protocol`, "Encoding": "Hashes and key fingerprints
  are lowercase hex" (the canonical *output* form).
- `mfb spec tooling cli-reference`: `repo trust` exit codes (2 usage).

## Failing Reproduction

mfb and mfb-repo at HEAD f9945411b3, loopback registry with root fingerprint
`42e3cc70bd9823e58106d37cab7a602c59dd1170fdba2e9504d1da88a62f928e`
(`mfb-repo init-root --registry-id local-test`), fresh stores:

```
export MFB_REPO_URL=http://127.0.0.1:47731
MFB_HOME=/tmp/bughunt/registry/home5 mfb repo trust local-test 42E3CC70BD9823E58106D37CAB7A602C59DD1170FDBA2E9504D1DA88A62F928E
MFB_HOME=/tmp/bughunt/registry/home6 mfb repo trust local-test " 42e3cc70bd9823e58106d37cab7a602c59dd1170fdba2e9504d1da88a62f928e"
```

- Observed (each, after the TOFU warning of bug-1816): `error: registry root key does not
  match the pinned root fingerprint`, exit 1.
- Expected: both succeed — `Pinned registry `local-test` root 42e3cc70…928e; metadata chain
  verified at snapshot version <n>.` — as the exact lowercase spelling does.

## Root Cause

`repository/src/client/registry_trust.rs:trust_registry` passes the CLI argument
straight to `fetch_and_verify_metadata` → `verify_registry_metadata`, which does
`if crypto::fingerprint(&root_key) != pinned_root_fingerprint`, and then to
`local::write_root_pin` unnormalized. `src/cli/repo.rs` (`"trust"` arm) does no
validation of the argument's shape.

## Goal

- Normalize and validate once in `trust_registry` (or the CLI arm); the comparison and the
  stored pin use the normalized form.

### Non-goals (must NOT change)

- A genuinely different fingerprint still fails with the mismatch error.

## Summary

Input normalization the sibling pin already has.
