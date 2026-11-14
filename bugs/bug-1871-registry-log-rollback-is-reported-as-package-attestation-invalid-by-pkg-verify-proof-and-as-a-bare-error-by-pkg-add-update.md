# bug-1871: a registry transparency-log rollback is never reported as `REGISTRY_LOG_ROLLBACK` outside `repo publish` — `pkg verify --proof` relabels it `PACKAGE_ATTESTATION_INVALID` once per dependency, and `pkg add`/`pkg update` print a bare `error: registry log ROLLBACK: …` with no rule code

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Security (a registry-level attack signal is mis-filed as a per-package attestation defect, or printed without its rule)

Status: Open
Regression Test: (proposed) `tests/` registry harness — pin a checkpoint of size N in `MFB_HOME`, serve a checkpoint of size N-1, then run `mfb pkg verify --proof`, `mfb pkg add <ident>` and `mfb pkg update`; each must print `error[6-605-0009 REGISTRY_LOG_ROLLBACK]` exactly once and none may print `PACKAGE_ATTESTATION_INVALID`

Found by: bug hunt 2026-11-11 (c8)

The protocol spec makes a shrinking checkpoint "a **ROLLBACK** … hard error that never
re-pins", and the rule registry reserves `6-605-0009 REGISTRY_LOG_ROLLBACK` for exactly
"registry transparency log shrank or forked relative to the pinned checkpoint". The client
library detects it correctly (`registry_trust.rs:fetch_checkpoint` → `"registry log ROLLBACK:
checkpoint size 6 is smaller than the pinned size 8"`), but only `repo publish` renders that
error under the rule. `pkg verify --proof` wraps the same error in
`PACKAGE_ATTESTATION_INVALID` ("package attestation is missing, unverifiable, or pins a
different package") for *each* dependency — the attestations are fine; the registry is the
problem — and `pkg add` / `pkg update` print the raw string as `error: registry log
ROLLBACK: …`, with no rule code at all. An operator grepping for `6-605-0009` or
`REGISTRY_LOG_ROLLBACK` in CI logs never sees it from the commands most likely to encounter
it.

**The single correct behavior a fix produces:** every command that detects a rollback or fork
(`pkg verify --proof`, `pkg add`, `pkg update`, `pkg install` if it fetches a checkpoint, and
`repo publish`) reports it once as `error[6-605-0009 REGISTRY_LOG_ROLLBACK]` with the size
detail, and does not attribute it to any package's attestation.

References:

- `mfb spec package-manager repository-protocol` → *Client behaviour* (checkpoint pinning): "a
  smaller size is a **ROLLBACK** and the same size with a different root is a **FORK**, both
  hard errors that never re-pin".
- `mfb spec diagnostics rule-codes` `6-605-0009 REGISTRY_LOG_ROLLBACK` vs `6-605-0004
  PACKAGE_ATTESTATION_INVALID`.
- `mfb spec tooling cli-reference` → `pkg verify … --proof`: "verified against the signed,
  rollback-checked checkpoint"; `repo publish` "refusing to upload at all if the checkpoint
  fetch detects a rollback or fork (`REGISTRY_LOG_ROLLBACK`)".
- bug-1811 (resolver checks the checkpoint last, so a rollback surfaces as
  `PACKAGE_IDENT_REANCHORED` in a pin-moved project) — adjacent ordering bug; this one is the
  rule used once the rollback *is* detected.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64),
`MFB_HOME=/tmp/bughunt/pkgrules/home`, private registry `mfb-repo` on
`MFB_REPO_URL=http://127.0.0.1:47790` (`/tmp/bughunt/pkgrules/reg`). The store's pinned
checkpoint (`$MFB_HOME/<repo-hash>/checkpoint`) was `8 b2387ec1…`; the server was then
restarted on an earlier database copy whose `/log/checkpoint` reports `size 6`.
`/tmp/bughunt/pkgrules/capp2` declares `alice#userpkg` and `alice#tinypkg`, both installed and
`[Verified]`.

```
$ mfb pkg verify --proof
userpkg @ 0.1.0 : OK (0.1.0) [Verified] (no publish proof)
tinypkg @ 0.1.0 : OK (0.1.0) [Verified] (no publish proof)
error[6-605-0004 PACKAGE_ATTESTATION_INVALID]: package attestation is missing, unverifiable, or pins a different package
               package `userpkg` has no verifiable publish log entry: registry log ROLLBACK: checkpoint size 6 is smaller than the pinned size 8
error[6-605-0004 PACKAGE_ATTESTATION_INVALID]: package attestation is missing, unverifiable, or pins a different package
               package `tinypkg` has no verifiable publish log entry: registry log ROLLBACK: checkpoint size 6 is smaller than the pinned size 8
error: package identity verification failed
$ mfb pkg update
error: registry log ROLLBACK: checkpoint size 6 is smaller than the pinned size 8
$ cd ../rb && mfb pkg add alice#userpkg
error: registry log ROLLBACK: checkpoint size 6 is smaller than the pinned size 8
```

- Observed: two `PACKAGE_ATTESTATION_INVALID` errors for one registry condition; `pkg
  add`/`pkg update` show the condition without any rule code.
- Expected: one `error[6-605-0009 REGISTRY_LOG_ROLLBACK]: … checkpoint size 6 is smaller than
  the pinned size 8` from each command; the per-package lines carry no attestation error.

Contrast: `mfb repo publish alice` against the same rolled-back server is the only command
that names the rule (`src/cli/pkg/publish.rs:82` → `show_general_diagnostic(
"REGISTRY_LOG_ROLLBACK", err)`; not re-run here to avoid publishing — guess that it fires, by
code reading).

## Root Cause

- `src/cli/pkg/verify.rs` (~lines 225–258): the `Err(err)` arm of
  `verify_publish_inclusion` pushes `("PACKAGE_ATTESTATION_INVALID", "package `{}` has no
  verifiable publish log entry: {err}")` for every error kind, inside the per-dependency loop.
  The rollback/fork error from `repository/src/client/registry_trust.rs:fetch_checkpoint` is a
  plain `String` indistinguishable from "entry not in log", so the caller cannot and does not
  classify it; it also recurs once per dependency because the checkpoint is fetched per
  package.
- `pkg add` / `pkg update` (`src/cli/resolve/*`, through `apply_closed_manifest`) propagate the
  same string to the top-level `error: {err}` printer, bypassing `show_general_diagnostic`.
- `repository/src/client/registry_trust.rs:fetch_checkpoint` has no typed error variant for
  ROLLBACK/FORK, which is why only the one call site that *expects* it (`publish.rs`) maps it
  to the rule. `grep -rn REGISTRY_LOG_ROLLBACK src repository/src --include='*.rs'` →
  exactly one emitter, `src/cli/pkg/publish.rs:82`.

## Goal

- The checkpoint client returns a typed rollback/fork error; `pkg verify --proof`, `pkg add`,
  `pkg update` (and `publish`) each render it once as `REGISTRY_LOG_ROLLBACK`.
- `pkg verify --proof` keeps `PACKAGE_ATTESTATION_INVALID` only for a genuinely missing or
  non-verifying inclusion proof.

### Non-goals (must NOT change)

- The never-re-pin rule and the hard-error exit statuses.
- bug-1811's check ordering (fixing that is separate; both fixes compose).

## Blast Radius

- `src/cli/pkg/verify.rs` `--proof` loop — fixed by this bug.
- `src/cli/resolve/` top-level error rendering for `pkg add`/`pkg update` — fixed (see also
  bug-1872 for the same bare rendering of other 6-605 refusals).
- `src/cli/pkg/publish.rs:82` — unaffected; already correct.
- `repository/src/client/registry_trust.rs:fetch_checkpoint` — gains a typed error; all
  callers compile-checked.
