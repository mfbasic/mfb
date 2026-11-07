# bug-948: owner names of 241–255 bytes pass validation but cannot register (246+) or ever rotate their ident (241–245)

Last updated: 2026-11-07
Effort: small (<1h)
Severity: MEDIUM
Class: Correctness

Status: Fixed (bug-staging-33, owner ruling 2026-11-07: OWNER_LIMIT = 100)
Regression Test: wire/src/validation.rs `owner_names_are_limited_to_100_bytes`;
repository/src/client/tests/owner_limit.rs (100 accepted / 101 refused, a key write that fails
part-way and a refused POST both leave no key files); repository/src/store/tests/owner_limit.rs
(registration and the login challenge refuse 101)

`OWNER_LIMIT` is 255 bytes, but the key store names files `<owner>.<role>.<ext>`
inside `keys/`, and a path component is capped at 255 bytes (NAME_MAX on macOS and Linux).
The longest suffix, `.ident.next.prv`/`.ident.next.pub`, adds 15 bytes and `.ident.prv`
adds 10. So:

- 246–255 bytes: `mfb repo register` writes `<owner>.auth.*` (length+9 fits), then fails writing
  `<owner>.ident.pub` with `File name too long`. The auth files are left behind, and every retry
  is then refused with "keys already exist locally".
- 241–245 bytes: registration succeeds (server and client), but `mfb key rotate` always fails
  writing `<owner>.ident.next.pub`. Ident rotation is the documented remedy for a stolen
  machine ("revoke the machine's auth key **and** rotate the ident"), so these accounts can
  never recover except through the operator re-anchor ceremony.

The correct behavior: every owner name the grammar accepts can register, auth, link and rotate. One fix is
to lower `OWNER_LIMIT` to 240 (255 − 15). Another is to change the key-file naming (for
example, hash long owners).

References:

- src/docs/spec/package-manager/04_owner-names.md "Grammar": "`OWNER_LIMIT` is **255**", "max length | `OWNER_LIMIT` = 255 bytes".
- 02_key-store.md "Layout": `keys/<owner>.ident.next.pub` / `.prv`; "All key file names are `format!("{owner}.{role}.ext")`".
- 01_repository-protocol.md "Ident Rotation".


## Cause (coordinator, bug-staging-33)

- Rule: a name that passes validation must be usable for every operation it is validated for: an owner name's validated length leaves room for the longest key-store suffix (`.ident.next.prv`, 15 bytes) under the 255-byte path-component cap.
- Where: `OWNER_LIMIT` (255) is checked without the key store's file-name suffixes, so 246-255-byte names fail registration half-way and 241-245-byte names can never rotate.
- Fix: one limit derived from NAME_MAX minus the longest suffix the store writes (240), applied by the validation every client and the server share; a register that fails mid-way leaves no key files behind. Owner names already registered at 241-255 bytes (if any can exist) are the doc's open question: report rather than migrate.

## Failing Reproduction

Local registry, MFB_HOME under /tmp (macOS APFS; Linux ext4 has the same 255-byte NAME_MAX):

```
mfb repo register "L$(python3 -c "print('a'*254)")"   # 255 bytes
mfb repo register "L$(python3 -c "print('a'*245)")"   # 246 bytes
O="L$(python3 -c "print('a'*244)")"                   # 245 bytes
mfb repo register "$O"; mfb repo auth "$O"; mfb key rotate "$O"
```

- Observed: 255 and 246 → `error: failed to write '…/keys/Laaa…aaa.ident.pub': File name too long`
  (the 246 case leaves `<owner>.auth.pub`/`.auth.prv` behind). 245 → `Registered owner …` and
  `Authenticated owner …`, then `mfb key rotate` → `error: failed to write
  '…/keys/Laaa…aaa.ident.next.pub': File name too long`.
- Expected: all three register, and the 245-byte owner rotates.

Contrast: a 240-byte owner (`.ident.next.prv` = 255 bytes) works.

## Root Cause

`wire/src/validation.rs:OWNER_LIMIT` (255) does not account for the
`repository/src/local.rs` path scheme (`auth_public_key_path`, `ident_private_key_path`,
`pending_ident_*` paths), which appends up to 15 bytes to the owner in one path component.

## Goal

- Either `OWNER_LIMIT ≤ 240` (spec updated) or file names that stay ≤ 255 bytes for any valid owner.

### Non-goals (must NOT change)

- Existing registered owners ≤ 240 bytes and their on-disk paths.

## Blast Radius

- `local.rs` key paths (auth/ident/next) and `session/<owner>.ses` (+4, fits) — the 15-byte suffix is the binding one.
- Server side has no filename dependency; the registry accepts 255-byte owners.

## Coordinator (bug-staging-33, 2026-11-07): stopped for the owner (bs33-agent-c2)

Accounts with 241-255-byte owners can already exist: the default registry is the public `https://mfb-repo.fly.dev`;
the server validates owners against OWNER_LIMIT 255 (`wire/src/validation.rs`); the normal client registers 241-245
end to end, and a direct API client can register 246-255. Lowering the shared limit to 240 would lock those accounts
out (`store::create_challenge` validates too). Owner choice: (a) lower the limit for NEW registrations only and leave
existing accounts able to authenticate (they still cannot rotate), or (b) keep 255 and change the key-store file naming
for long owners (e.g. a hash of the owner in the file name), which fixes register AND rotate for everyone. Independent
of the choice: a registration that fails part-way leaves `.auth.*` files behind.

## Owner ruling (2026-11-07)

`OWNER_LIMIT` becomes 100 bytes, in the one validation the client and the server share (`wire/src/validation.rs`).
No backward compatibility: existing owners longer than 100 bytes are not supported (registration, challenge and every
owner-validated request refuse them with the ordinary invalid-owner error). Still part of this bug: a registration that
fails part-way leaves no `.auth.*` (or any) key files behind. Spec and man state the 100-byte limit.

## Fix

- `wire/src/validation.rs:OWNER_LIMIT` = 100, in the one `validate_owner_name` every client entry
  point and the registry (`store::register_owner`, `store::create_challenge`, …) call. A longer
  owner gets the ordinary `invalid owner name: owner name is too long` everywhere; no compatibility
  path for accounts registered under 255.
- `client::identity::register` removes every key file of the owner on ANY failure after the first
  write: a keypair write that fails part-way, as well as a refused POST (which was the only case
  cleaned up before). A registration whose keys could not be stored is never posted.
- Spec: `package-manager owner-names` (limit, why, no compatibility), `package-manager
  repository-protocol` (registration cleanup). `repository/README.md`. No `mfb man` page covers
  `mfb repo`; its user reference is `mfb repo --help` (`src/cli/help.rs:REPO_HELP`), which now
  states the grammar and the 100-byte limit.

Measured (local `mfb-repo` built from the fix, 127.0.0.1:47934; fresh `MFB_HOME` per run):

| case | main 53bf0347a client | fixed client |
| --- | --- | --- |
| 100-byte owner | registers, 4 key files | registers, auths, `mfb key rotate` succeeds, 4 key files |
| 101-byte owner | refused by the fixed server (`owner name is too long`), 0 files left | refused before any request, 0 files |
| 246-byte owner | `failed to write …ident.pub`, **2 key files left** | refused (`owner name is too long`), 0 files |
| `keys/<o>.ident.pub` made a directory (forced mid-registration failure) | `failed to write`, **2 key files left** | `failed to write`, 0 files |

Expected golden moves: none. No committed golden carries an owner over 100 bytes or the
`mfb repo --help` text (`git grep -n "Register a new repository owner identity" -- tests` is empty;
the short `USAGE` line in `audit-usage` is unchanged).
