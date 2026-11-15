# bug-1814: `mfb repo link <owner>` overwrites the machine's existing ident key with whatever the other machine sealed — linking *from* a stale machine destroys the only copy of the account's current ident key

> **Cause (coordinator, phase 29).** Rule: `mfb repo register` already refuses to replace keys that exist locally ("keys for '<owner>' already exist locally"); `repo link` must never replace or ship an ident other than the registry's CURRENT one (doc "Correct behavior").
> Place: client side only (the server cannot see the E2E blob): `repository/src/client/identity.rs:link_fetch` (writes the auth and ident keypairs unconditionally after the AEAD open) and `link_start` (seals the local ident without comparing it to `GET /idents/<owner>`).
> Fix: `link_start` refuses to ship an ident that is not the registry's current binding; `link_fetch` refuses to overwrite a local ident the registry holds as current unless the incoming one is it; a re-link that does replace keys reports (or revokes) the previous auth key. Use the register-refusal wording style and the same error kind; tests against the repository client's existing local test registry. If the doc's "Correct behavior" leaves the exact refusal wording or revoke-vs-report open, pick report and say so; STOP and report if the fix needs a server change.
> Deletes: nothing.

> **Cause (coordinator, phase 28).** Rule: `mfb repo register` already refuses to replace keys that exist locally ("keys for '<owner>' already exist locally"); `repo link` must never replace or ship an ident other than the registry's CURRENT one (doc "Correct behavior").
> Place: client side only (the server cannot see the E2E blob): `repository/src/client/identity.rs:link_fetch` (writes the auth and ident keypairs unconditionally after the AEAD open) and `link_start` (seals the local ident without comparing it to `GET /idents/<owner>`).
> Fix: `link_start` refuses to ship an ident that is not the registry's current binding; `link_fetch` refuses to overwrite a local ident that the registry holds as current unless the incoming one is it; a re-link that does replace keys reports (or revokes) the previous auth key. Use the existing register-refusal wording style and error kind; tests against the repository client's existing local test registry.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: HIGH
Class: Footgun (irreversible key loss; the account then needs the operator re-anchor ceremony)

Status: Fixed (bug-staging-48, agent B)
Regression Test: repository/src/client/tests/link_guards.rs (`link_start_refuses_to_seal_a_past_ident`, `link_fetch_refuses_to_replace_a_local_ident_the_registry_holds_as_current`, `link_fetch_refuses_a_past_ident_on_a_fresh_machine`, `link_fetch_installs_the_current_ident_over_a_past_one`); tests/cli/cli_repo_link.rs `a_link_started_on_a_machine_a_rotation_left_behind_is_refused` (two `MFB_HOME`s, real `mfb-repo`)

Found by: bug hunt 2026-11-11 (h6)

Linking is directional: the `--start` machine seals **its** ident keypair, the other
machine installs it. `link_fetch` writes the received auth and ident keypairs with
`write_auth_keypair`/`write_ident_keypair` and **no check of what is already there**, and
`link_start` seals the local ident without asking whether the registry still holds it as
current. After a rotation on machine A (A has the new current key, B still has the past
one — the state the spec tells users to fix by re-linking), running the link the wrong way
round — `repo link --start alice` on B, `repo link alice` on A — prints success and leaves
**no machine** with the current ident private key:

- A's `alice.ident.prv` (the account's current ident, `1d4f14de…`) is replaced by B's past
  key `98b8af96…`; nothing is backed up.
- From then on `mfb build --sign alice` fails ("repository attestation names a different
  ident key than this machine holds"), `mfb key rotate alice` fails (the past key cannot
  sign a chain link), every ident-authorized action (release state, transfer, token, org,
  `machine revoke`) fails, and a stale staged `alice.ident.next.prv` is left behind whose
  error text says to re-run `mfb key rotate alice` — which can never succeed.
- The only way back is `mfb-repo reanchor` by the registry operator, which every consumer
  then sees as `PACKAGE_IDENT_REANCHORED`.

The same overwrite also replaces A's auth keypair while A's old auth key stays `current`
on the registry (an orphan credential the user can no longer name for `machine revoke`).

`mfb repo register` refuses exactly this — "keys for '<owner>' already exist locally"
(bug-272) — and its message *recommends* `mfb repo link`, the command that then destroys
them.

**Correct behavior:** `repo link <owner>` on a machine that already holds an ident for the
owner refuses to replace an ident the registry holds as current (or anything at all
without an explicit `--replace`), keeps a backup of whatever it does replace, and
`repo link --start` refuses to seal an ident the registry no longer holds as current
("this machine's ident was rotated away; re-link it *from* a machine that has the current
key").

References:

- `mfb spec package-manager repository-protocol`, "Machine Link": the old machine seals
  "identPrv || identPub"; "Other linked machines still hold the old (now past) private key
  and must re-link (repo link)"; "Owner Registration": "Existing local auth or ident
  private files cause an early refusal".
- `mfb spec package-manager key-store`: re-writing keys "adds new files rather than
  replacing the first owner's" (true only across owners).
- bug-272 (completed): register's guard; bug-793 (completed): the rotation staging rule
  "never overwrites a staged key that may be the account authority" — the same principle,
  not applied to link.

## Failing Reproduction

mfb and mfb-repo at HEAD f9945411b3, loopback registry (`MFB_REPO_URL=http://127.0.0.1:47731`).
Machine A = `MFB_HOME=/tmp/bughunt/registry/home`, machine B =
`MFB_HOME=/tmp/bughunt/registry/homeB`; both linked for `alice` and holding the same
current ident `98b8af96…`.

```
# A rotates: A now holds the current ident, B the past one
mfb repo auth alice && mfb key rotate alice
#   Rotated ident for owner alice; new ident fingerprint 1d4f14defbd8c7543ab0facc70b7d8fbd231a99abb85670ade6fcf7690c48a77
# The link, the wrong way round
MFB_HOME=…/homeB mfb repo auth alice
MFB_HOME=…/homeB mfb repo link --start alice        # prints a pairing code
echo '<code>' | mfb repo link alice                  # on A
```

- Observed:

  ```
  Enter the pairing code shown on the linked machine:
  Linked machine for owner alice with auth fingerprint b15f9ba2c4b9ef4575230a889dac84f8bfc6162f563f4bb9a061062922b8eb17 and ident fingerprint 98b8af96100856ab3d438481c65a061f27e82bf62c08ea3cf6cdcf612877247e
  Run `mfb repo auth alice` to open this machine's session.
  ```

  Afterwards (`sha256` of each `alice.ident*.pub`): A `alice.ident.pub` → `98b8af961008`,
  B `alice.ident.pub` → `98b8af961008`; `GET /idents/alice` → current
  `1d4f14defbd8…`. No file anywhere holds `1d4f14de…`'s private key.

  ```
  $ mfb key rotate alice
  error: invalid ident chain signature; the registry's ident for 'alice' (1d4f14defbd8c7543ab0facc70b7d8fbd231a99abb85670ade6fcf7690c48a77) is neither the staged key nor this machine's live key; a staged ident key was left at '…/keys/alice.ident.next.prv' — re-run `mfb key rotate alice` once the registry can confirm whether it committed
  $ mfb build --sign alice .
  error: repository attestation names a different ident key than this machine holds; re-link this machine or rotate the ident
  ```

  The registry still lists A's previous auth key (`4f8f78a0…`, overwritten locally by an
  earlier re-link) as `current` (`keys` table).
- Expected: `repo link --start alice` on B refuses (B's ident `98b8af96…` is past), and
  `repo link alice` on A refuses to overwrite a current ident; A keeps `1d4f14de…`.

## Root Cause

- `repository/src/client/identity.rs:link_fetch` — after the AEAD open and the keypair
  cross-check, `local::write_auth_keypair(…)` and `local::write_ident_keypair(…)` run
  unconditionally.
- `repository/src/client/identity.rs:link_start` — seals the local ident without comparing
  it to the registry's current binding (`GET /idents/<owner>`), so a past key is shipped as
  if it were the account identity.
- The server cannot tell (the blob is end-to-end encrypted), so the guard must be in the
  client.

## Goal

- Neither direction of a mistaken link can replace or ship a key other than the
  registry's current ident; the reproduction ends with A still holding `1d4f14de…`.
- A re-link that does replace keys revokes or reports the machine's previous auth key.

### Non-goals (must NOT change)

- Linking a fresh machine, or a stale machine *from* a current one (the documented
  re-link), keeps working with no extra flags.
- The pairing crypto and the single-use relay.

## Blast Radius

- `link_fetch`, `link_start` — fixed by this bug.
- `repository/src/client/identity.rs` register path — already guarded (bug-272).
- `rotate_ident`'s "neither staged nor live" error text — after this fix it should
  suggest re-linking from a machine with the current key rather than re-running rotate.

## Summary

The client protects keys against `register` and against a failed rotation, but not
against `link`. One reversed command irreversibly costs the account its identity.

## Resolution

Client side only; no server change was needed (`GET /idents/<owner>` already returns the
current ident).

- `repository/src/client/identity.rs:link_start` reads the registry's current ident and
  refuses, before parking anything, when this machine's ident is not it: "this machine's
  ident for '<owner>' (<fp>) is not the registry's current ident (<fp>): it was rotated
  away; re-link this machine from one that holds the current key (…)".
- `link_fetch` reads the current ident BEFORE the single-use pairing is spent, and after
  opening the blob installs it only if it IS the current ident; otherwise nothing is
  written and the refusal names the auth key the fetch registered (computed locally, not
  server-authored) for `mfb machine revoke`. This covers the Cause note's case (a local
  current ident is never replaced except by itself) and also never installs a retired key
  on a fresh machine. The documented re-link (a stale machine fetching from a current one)
  needs no flag, as before.
- **Revoke vs report: report** (the Cause note's default). `src/cli/repo.rs` (`repo link
  <owner>`) prints "This machine's previous auth key <fp> for owner <owner> was replaced;
  while it stays registered, revoke it with `mfb machine revoke <owner> <fp>`." when the
  link replaced an existing auth keypair.
- Not done (outside the Cause note): no backup file of a replaced (retired) ident, and
  `rotate_ident`'s "neither staged nor live" text still says to re-run rotate.
- The existing link tests' stubs (`accounts.rs` `link_start_relays_only_a_blob_sealed_under_the_pairing_code`,
  `link_fetch_installs_the_relayed_ident_keypair`, `link_fetch_rejects_a_blob_that_is_not_an_ident_keypair`;
  `identity_faults.rs` `refused_attestation_link_and_revocation_requests_are_reported`)
  now also serve `GET /idents/alice`, the request the client makes first; no assertion
  changed.
- Spec: `package-manager repository-protocol` (Machine Link) and `package-manager
  key-store`.

### Goldens expected to move

None (prediction): no golden covers `mfb repo link`.
