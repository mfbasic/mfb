# bug-1816: `mfb repo trust` trust-on-first-use pins the registry's server key *before* it verifies the root, and keeps that pin when the root check fails — the out-of-band trust command leaves an unverified key silently trusted

Last updated: 2026-11-11
Effort: small (<1h)
Severity: HIGH
Class: Security (out-of-band anchor bypass; first-contact key substitution)

Status: Open
Regression Test: (proposed) `repository/src/client/tests/` — `a_failed_trust_registry_leaves_no_server_pin` (fresh store, root fingerprint that does not match: `trust_registry` errs and `server.pub` does not exist) and `trust_registry_pins_only_the_root_delegated_server_key`

Found by: bug hunt 2026-11-11 (h6)

`mfb repo trust <registry-id> <root-fingerprint>` is the documented way to avoid trust on
first use: the user pins an out-of-band root fingerprint and the client accepts the
registry's server key only if that root delegates it. The implementation's first step is
`ensure_server_key`, the TOFU path itself — on a fresh store it fetches `GET /ident`,
writes `server.pub`, and prints the TOFU warning (which advises running `mfb repo trust`,
the command already running). Only then does it fetch and verify `root.json`. When the root
does not verify — wrong fingerprint, wrong registry id, a registry that is not the one the
user meant — the command fails, but `server.pub` stays pinned. Every later command uses
that pin with **no** warning (TOFU warns only on the first pin), so the one time the user
tried to do the safe thing is the time an unverified key is accepted most quietly.

Concretely, an attacker answering for the registry URL (DNS, a captive network, a typo'd
`MFB_REPO_URL`) cannot forge the root, so `repo trust` fails — and the user, who believes
their machine refused the registry, has in fact pinned the attacker's server key; the next
`mfb pkg add` trusts it silently, including its name bindings and attestations
(bug-189 SUP-02's first-contact substitution, now without even the warning).

**Correct behavior:** `repo trust` fetches `/ident` without pinning, verifies the root
chain against the given fingerprint and that the root delegates exactly that server key,
and only then writes `server.pub`, `root-pin`, `root-version` and `snapshot-version`
together; on any failure nothing is written. No TOFU warning is printed by `repo trust`.

References:

- `mfb spec package-manager repository-protocol`, "Signed Metadata": "mfb repo trust
  <registry-id> <root-fingerprint> pins the registry id + root fingerprint, fetches all
  three documents, and verifies the chain: … and the fetched/pinned server key is the
  root-delegated server key"; "The stored server.pub pin must equal the root-delegated
  server key; root verification does not silently replace it."
- `mfb spec package-manager key-store`, "The Pinned Server Key": TOFU warns on first pin;
  later calls compare with the pin.
- bug-189 (skipped): SUP-02 first-contact TOFU, for which `repo trust` is the remedy.

## Failing Reproduction

mfb and mfb-repo at HEAD f9945411b3, loopback registry on 127.0.0.1:47731 whose root was
created with `mfb-repo init-root --registry-id local-test` (root fingerprint
`42e3cc70…928e`). A fresh store, and a root fingerprint that does **not** match (here the
real one in upper case; any wrong value behaves the same):

```
export MFB_REPO_URL=http://127.0.0.1:47731 MFB_HOME=/tmp/bughunt/registry/home5
mfb repo trust local-test 42E3CC70BD9823E58106D37CAB7A602C59DD1170FDBA2E9504D1DA88A62F928E; echo "exit $?"
ls /tmp/bughunt/registry/home5/*/
mfb init appR && cd appR && mfb pkg add 'bob#top'
```

- Observed:

  ```
  warning: trusting registry server key on first use (fingerprint c3702efb7473418709749bf4d5b50c2d5caf77daec5feec39ae6ec09cbe26aae); verify it out-of-band, or pin it via MFB_REPO_SERVER_FINGERPRINT or `mfb repo trust`.
  error: registry root key does not match the pinned root fingerprint
  exit 1
  server.pub
  Resolution:
    + top 0.1.0 (available)
  Installed top 0.1.0 (available)
  ```

  The failed trust left `server.pub` (and nothing else); the following `pkg add` prints no
  trust warning at all. The same happens for a wrong registry id
  (`mfb repo trust LOCAL-TEST …` → `error: root.json registryId does not match the expected
  value`, `server.pub` written).
- Expected: `error: registry root key does not match the pinned root fingerprint`, no
  warning, no `server.pub`; the following `pkg add` prints the first-use warning (or, with a
  root pinned, verifies against it).

## Root Cause

`repository/src/client/registry_trust.rs:trust_registry`:

```rust
let server_key = ensure_server_key(repo_url, paths)?;   // TOFU: writes server.pub, warns
let delegated = fetch_and_verify_metadata(…)?;           // may fail — pin already written
if delegated.server_key != server_key { return Err(…) }  // pin already written
local::write_root_pin(…)?; …
```

`ensure_server_key` (`repository/src/client/identity.rs`) pins on first contact by design;
`trust_registry` should use the non-pinning `fetch_server_key` and pin after verification.

## Goal

- After any failing `repo trust`, the store is exactly as before; after a successful one,
  `server.pub` is the root-delegated key and no TOFU warning was printed.

### Non-goals (must NOT change)

- `repo trust` against a store whose `server.pub` is already pinned keeps refusing a
  delegated key that differs from the pin.
- TOFU behavior of every other command.

## Blast Radius

- `trust_registry` — fixed by this bug.
- `verify_pinned_metadata` also calls `ensure_server_key` first, but only when a root is
  already pinned — then `server.pub` exists unless deleted; worth the same ordering.

## Summary

Reorder three calls so the out-of-band anchor is checked before anything is trusted.
