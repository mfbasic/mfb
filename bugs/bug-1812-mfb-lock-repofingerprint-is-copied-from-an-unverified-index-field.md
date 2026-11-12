# bug-1812: `mfb.lock`'s `repoFingerprint` is copied from the `/index` response's unverified `serverFingerprint` field, so a registry can write any value there and every later `pkg install` fails blaming "the pinned registry key"

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (lock records a server claim instead of the key the client verified)

Status: Open
Regression Test: (proposed) `src/cli/resolve/tests/` — a resolution whose fake index carries `serverFingerprint: "00…"` must write the pinned key's fingerprint (or refuse the index)

Found by: bug hunt 2026-11-11 (h6)

The lock's `repoFingerprint` is specified as the "Pinned registry-key fingerprint", and
`pkg install` refuses to install when the pinned `server.pub` does not hash to it. But
`resolve` fills it from `node.index.server_fingerprint` — a plain string in the `/index`
JSON that `fetch_index_with_key` never compares with the key it verified the name binding
under. A registry (or a proxy) that returns a wrong `serverFingerprint` gets it written
into `mfb.lock`; `pkg add`/`pkg update` then fail in their own install step, and every
later `pkg install` fails with "pinned registry key does not match the repoFingerprint in
mfb.lock", which points the user at their pin rather than at the registry's bad field.

**Correct behavior:** `repoFingerprint` is `fingerprint(read_pinned_server_key())`, the key
every signature in the resolution was checked under; an index whose `serverFingerprint`
differs from it is refused at `fetch_index` (or the field is ignored).

References:

- `mfb spec tooling lockfile`, JSON shape: "`repoFingerprint` | Pinned registry-key
  fingerprint"; install "cross-checks `repoFingerprint` against the pinned `server.pub`".
- `mfb spec package-manager repository-protocol`, "Package Index": the response's
  `serverFingerprint` field.

## Failing Reproduction

mfb and mfb-repo at HEAD f9945411b3, loopback registry on 127.0.0.1:47731, and a GET proxy
on 127.0.0.1:47741 that forwards every request and, on `/index/…` responses only, replaces
`"serverFingerprint":"<hex>"` with 64 zeros (Python `http.server` + `re.sub`).

```
export MFB_HOME=/tmp/bughunt/registry/home3 MFB_REPO_URL=http://127.0.0.1:47741
mfb init appP && cd appP
mfb pkg add 'alice#ver'; echo "exit $?"
grep repoFingerprint mfb.lock
rm -rf packages; mfb pkg install; echo "install exit $?"
```

- Observed:

  ```
  warning: trusting registry server key on first use (fingerprint c3702efb7473418709749bf4d5b50c2d5caf77daec5feec39ae6ec09cbe26aae); …
  Resolution:
    + ver 3.0.0 (available)
  error: pinned registry key does not match the repoFingerprint in mfb.lock; refusing to install
  exit 1
    "repoFingerprint": "0000000000000000000000000000000000000000000000000000000000000000",
  error: pinned registry key does not match the repoFingerprint in mfb.lock; refusing to install
  install exit 1
  ```

  The pinned key is `c3702efb…`; every name binding in the run verified under it.
- Expected: `"repoFingerprint": "c3702efb7473418709749bf4d5b50c2d5caf77daec5feec39ae6ec09cbe26aae"`
  and a successful add — or an error at `fetch_index` naming the mismatched
  `serverFingerprint` field.

## Root Cause

`src/cli/resolve/mod.rs:resolve`:

```rust
let repo_fingerprint = nodes.values().next()
    .map(|node| node.index.server_fingerprint.clone())
    .unwrap_or_default();
```

`repository/src/client/packages.rs:fetch_index_with_key` checks route, owner, identKey
fingerprint and the binding signature, not `response.server_fingerprint`.

## Goal

- The lock records the fingerprint of the pinned key; a lying `serverFingerprint` cannot
  reach `mfb.lock`.

### Non-goals (must NOT change)

- `install`'s repoFingerprint-vs-pin check itself.

## Blast Radius

- `src/cli/resolve/mod.rs:resolve` — fixed by this bug.
- `grep -rn '\.server_fingerprint' src repository/src` finds no other client reader of the
  index field; `repository/src/client/identity.rs` (the `/ident` response) already checks
  its own `serverFingerprint` against the decoded key.

## Summary

One assignment; take the value from the key that was actually verified.
