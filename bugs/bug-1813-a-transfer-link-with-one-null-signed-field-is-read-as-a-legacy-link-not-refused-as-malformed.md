# bug-1813: a signed transfer link with one field nulled is read as a *legacy* link instead of being refused as malformed — the client then says the transfer "was recorded before transfers were signed", or reports the recipient's pin as `PACKAGE_IDENT_REANCHORED`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Security (wrong verdict / misleading diagnosis on tampered registry data); spec drift

Status: Open
Regression Test: (proposed) `repository/src/trust/tests/` — `a_link_with_some_but_not_all_signed_fields_null_is_malformed` (null only `offerSignature`: `verify_chain` must return `Untrusted("transfer link 0 … is malformed …")`, not end the walk)

Found by: bug hunt 2026-11-11 (h6)

The spec defines a legacy link precisely: "A link whose keys, releaseDigest **and** both
signatures are null is a legacy link: a transfer accepted before the registry recorded
signed transfers". The verifier treats a link as legacy when **any** of those five fields
is null (`SignedLink::of` returns `None` unless all five are `Some`; the module comment
says "any of its keys, digest or signatures null"). So a registry that strips one field
— here just `offerSignature` — from a real, fully signed transfer turns it into a
legacy link, and the walk ends there before the link's owners are read:

- a first-use `pkg add` refuses the recipient's release with the false explanation
  "published by `bob` after a transfer the registry recorded before transfers were signed"
  — the link it is talking about carries both keys, a release digest and an accept
  signature;
- a project whose pin already moved to the recipient (bob's current, server-bound key)
  gets `PACKAGE_IDENT_REANCHORED … is on no owner's ident chain … the ident changed with NO
  chain link from it`, the "verify out of band and re-add" verdict — although the pin is
  exactly the key the same response's `toBinding` binds to bob.

The refusal itself is right (the link cannot be authenticated). The verdict is wrong: it
should be `PACKAGE_IDENT_KEY_UNTRUSTED` with "transfer link 0 of alice#shape is malformed
(offerSignature is null but the link is signed)", which tells the user the registry served
broken transfer data rather than that the owner lost their key.

**Correct behavior:** a link is legacy only when all five signed fields are null; a link
with some but not all null is malformed and refused as `PACKAGE_IDENT_KEY_UNTRUSTED`
naming the field.

References:

- `mfb spec package-manager repository-protocol`, "Package Index": "A link whose keys,
  releaseDigest and both signatures are null is a legacy link"; "Transfer-chain
  verification … A legacy link ends the walk before anything about it is read";
  `PACKAGE_IDENT_REANCHORED` is "for a pinned key on no owner's chain".

## Failing Reproduction

mfb and mfb-repo at HEAD f9945411b3, loopback registry (`MFB_REPO_URL=http://127.0.0.1:47731`,
`MFB_HOME=/tmp/bughunt/registry/home`). `alice#shape` was transferred alice → bob
(`mfb repo transfer` / `transfer-accept`), bob published `2.0.0`, and `app1` (floating on
`alice#shape`) followed the transfer with `mfb pkg update`, so it pins bob's key
`ed25519:jurauuXC…` (fingerprint `67ec819e…`). The malicious registry: copy of the database
with the append-only trigger dropped and one field nulled:

```
sqlite3 evil/legacy.db "drop trigger transfer_history_no_update; update transfer_history set offer_signature=NULL where sequence=0;"
# restart mfb-repo on that copy; /index/alice%23shape now serves the link with
# "offerSignature": null and every other field (both keys, releaseDigest,
# acceptSignature, toBinding for bob) intact
cd app1 && mfb pkg update
mfb init appN && cd appN && mfb pkg add 'alice#shape'
```

- Observed:

  ```
  error: PACKAGE_IDENT_REANCHORED: refusing to lock `alice#shape`@2.0.0: the pinned identKey (fingerprint 67ec819e5b7184041f542046364482f4599f53485e2e81f4fdebf702beb20032) is on no owner's ident chain for alice#shape: the ident changed with NO chain link from it
  error: PACKAGE_IDENT_KEY_UNTRUSTED: refusing to add `alice#shape`@2.0.0: release 2.0.0 was published by `bob` after a transfer the registry recorded before transfers were signed; only the origin owner `alice` can be verified there
  ```

- Expected (both): `PACKAGE_IDENT_KEY_UNTRUSTED: … transfer link 0 of alice#shape is
  malformed: offerSignature is null` (or similar).

## Root Cause

`repository/src/trust.rs:SignedLink::of`:

```rust
let (Some(from), Some(to), Some(digest), Some(offer), Some(accept)) = (…) else {
    return Ok(None);   // None = legacy
};
```

`verify_chain` then `break`s on `None`, so the recipient's `OwnerSlot` is never pushed;
the Pinned branch's "belongs to `<owner>`" fallback only scans pushed owners, so bob's key
falls through to `TrustError::Reanchored`.

## Goal

- `SignedLink::of` returns `None` only when all five fields are null and an `Untrusted`
  error naming the null field(s) when some are; the reproduction prints that error for
  both commands.

### Non-goals (must NOT change)

- Genuine legacy links (all five null, replayed from the log at migration) keep ending
  the walk with the origin-owner fallback.

## Blast Radius

- `repository/src/trust.rs:SignedLink::of` and its module doc comment — fixed.
- `src/cli/info.rs` uses the same `verify_chain` for executables — inherits the fix.

## Summary

A one-pattern fix that makes tampered transfer data read as tampered, not as history.
