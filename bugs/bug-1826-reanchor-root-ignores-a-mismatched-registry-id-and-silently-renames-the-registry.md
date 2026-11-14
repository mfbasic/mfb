# bug-1826: `mfb-repo reanchor-root` ignores a mismatched `--registry-id` and silently renames the registry in the signed `root.json`, while `renew-root` refuses the same mismatch

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Security (operator ceremony; silent registry-identity change / self-inflicted trust outage)

Status: Open
Regression Test: (proposed) `repository/src/store/tests/registry_tables.rs` — a `reanchor_registry_root` called with a `registry_id` other than the configured one errs (mirroring `renew_registry_root_refuses_anything_but_the_configured_root_key`'s id check), leaving `registry_config.registry_id` unchanged.

Found by: bug hunt 2026-11-11 (b8)

The three root-of-trust ceremonies share one writer, `write_registry_root`
(`repository/src/store/transparency.rs:write_registry_root`), whose `match (ceremony,
&existing)` decides what each may do to an already-configured root. The `Renew` arm
checks the supplied key **and** the registry id against the stored config and refuses a
mismatch without touching any field:

```rust
(RootCeremony::Renew, Some((version, existing_id, existing_public))) => {
    if existing_public.as_slice() != root_public { return Err("the supplied key is not this registry's offline root key; …"); }
    if existing_id != registry_id { return Err(format!("registry id `{registry_id}` does not match the configured registry id `{existing_id}`")); }
    *version
}
(RootCeremony::Reanchor, Some((version, _, _))) => *version,
```

The `Reanchor` arm ignores `existing_id` entirely (`_`), then the shared tail writes
`root.json` with whatever `registry_id` was passed (`registry_config.registry_id =
excluded.registry_id` in the UPSERT). So `reanchor-root` with a typo'd `--registry-id`
silently renames the registry: the new signed `root.json` carries the new `registryId`,
`snapshot.json`/`timestamp.json` are then signed under it, and the config row's
`registry_id` is overwritten — no error, exit 0.

This is the asymmetry that matters: `renew-root` guards the id precisely because a
silent id change is bad, yet `reanchor-root` — the *more* dangerous ceremony (it replaces
the anchor and forces every pinned client to re-pin out of band, and is run under the
stress of a lost offline root key, where a typo is most plausible) — drops that guard.
A client re-pinning with the registry id it has always known runs `mfb repo trust <old-id>
<new-fingerprint>`, which verifies "the registry id matches" (`root.json.registryId`) and
**fails**, so the operator's typo strands every honest client's recovery behind a
confusing id-mismatch error. (It is recoverable only by re-running `reanchor-root` with
the correct id — which the same unguarded arm will accept.)

**The single correct behavior a fix produces:** `reanchor-root` refuses a `--registry-id`
that is not the configured one — the same id check `renew-root` already performs — so the
recovery ceremony can mint a new anchor but cannot silently change which registry it is.
(If changing the id during a re-anchor is ever intended, it must be a separate explicit
flag, not the default of a fat-fingered argument.)

## Failing Reproduction

mfb-repo at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb-repo`, macOS aarch64).

```
$ cd /tmp/bughunt/regsrv2
$ mfb-repo init-root --dbpath ./repo.db --datapath ./data --registry-id myreg --expires-days 30
Initialized registry `myreg` root of trust (expires in 30 days).
Root fingerprint (pin this out of band): dde2ad55…

$ mfb-repo reanchor-root --dbpath ./repo.db --datapath ./data --registry-id ATTACKER-REG --expires-days 30
RE-ANCHORED registry `ATTACKER-REG` root of trust (expires in 30 days).
New root fingerprint (publish it; every pinned client must re-pin out of band): 729619a6…
            # exit 0 — no mismatch error

$ sqlite3 ./repo.db "SELECT registry_id, root_version FROM registry_config;"
ATTACKER-REG|2            # the configured registry id was silently replaced
```

Contrast with `renew-root`, which refuses the same mismatch:

```
$ mfb-repo renew-root --dbpath ./repo.db --datapath ./data --registry-id WRONGID --root-key-file rootkey.txt --expires-days 30
error: registry id `WRONGID` does not match the configured registry id `myreg`   # exit 1
```

Expected: `reanchor-root` with `--registry-id ATTACKER-REG` against a registry configured
as `myreg` errs with a registry-id-mismatch message and leaves `registry_config` unchanged.

References:

- `repository/src/store/transparency.rs:write_registry_root` — the `RootCeremony::Renew`
  arm checks `existing_id != registry_id`; the `RootCeremony::Reanchor` arm does not.
- `repository/src/store/transparency.rs:reanchor_registry_root`,
  `repository/src/main.rs:parse_init_root_args` (reanchor-root reuses the init-root parser,
  default `--expires-days 365`).
- `mfb spec package-manager repository-protocol`, "Root lifecycle": `mfb repo trust
  <registry-id> <root-fingerprint>` "verifies the chain: … the registry id matches" — so a
  renamed registry breaks every pinned client's documented re-pin path.
- Sibling guard that proves the intended contract:
  `repository/src/store/tests/registry_tables.rs:renew_registry_root_refuses_anything_but_the_configured_root_key`.
