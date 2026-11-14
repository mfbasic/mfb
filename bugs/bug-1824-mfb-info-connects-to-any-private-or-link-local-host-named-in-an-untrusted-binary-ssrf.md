# bug-1824: `mfb info` connects to any private/link-local/metadata host named in an untrusted binary, with no SSRF address filter on the initial registry target

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Security
Status: Open
Regression Test: repository/src/client/tests/transport.rs `the_initial_registry_target_is_refused_for_a_private_or_link_local_host`
Found by: bug hunt 2026-11-11 (b7)

`mfb info <binary>` reads the registry URL out of a signed executable's
*unsigned* signing-metadata blob (the same unsigned `registry` field bug-1809
documents editing) and then makes an outbound HTTPS request to `<registry>/ident`
and the ident-chain routes to render the `trust chain` / `ident key` verdicts.
The repository client vets only the URL **scheme** before this first request
(`ensure_transport_security`): `https` is allowed to any host, and nothing
checks the target address against the private/loopback/link-local ranges. Only
*redirects* are address-filtered (`is_blocked_redirect_ip`, added for bug-585).

So a victim who runs `mfb info` on an attacker-supplied binary — the exact,
documented "inspect an untrusted executable" use — is turned into a blind SSRF
probe: the attacker picks any `https://<internal-host>` (an RFC-1918 service, a
`169.254.169.254` cloud-metadata endpoint, a LAN admin panel) by writing it into
the binary's unsigned registry field, and `mfb info` connects to it from the
victim's machine/network. `contents: intact` still reports intact because the
field is unsigned (bug-1809), so nothing warns the victim.

The single correct behavior a fix produces: the initial registry target gets the
**same** address filter the redirect path already enforces — a private,
loopback, link-local, or CGNAT host (other than an explicit loopback dev
registry) is refused before any connection is attempted, exactly as a redirect to
such a host is refused.

References:

- `src/cli/info.rs` module doc: "The trust chain and ident key are checked online
  against the registry named inside the binary; nothing on this machine is
  consulted." `mfb man info` documents the same.
- `repository/src/client/transport.rs:ensure_transport_security` (scheme-only
  check on the initial URL), `:redirect_policy` doc ("`ensure_transport_security`
  only vets the initial URL — never a redirect target"), `:is_blocked_redirect_ip`
  (the address filter applied only to redirects).
- bug-585 (fixed): redirect targets are address-filtered. This bug is the
  complementary first-hop gap.
- bug-1809 (open): the registry field is unsigned, so editing it keeps
  `contents: intact`.

## Failing Reproduction

Build and sign an executable against a loopback dev registry, then edit only the
unsigned `registry` field to point at a private LAN address (length-preserving
patch so file offsets and `contents: intact` are unchanged):

```
# compiler mfb at HEAD f9945411b3; local mfb-repo on 127.0.0.1:47741
mfb build -q --sign alice exe1            # bakes "registry":"http://127.0.0.1:47741"
python3 - <<'PY'
b=open('exe1/build/exe1.out','rb').read()
old=b'"registry":"http://127.0.0.1:47741"'
new=b'"registry":"https://192.168.68.52" '   # same length; a private LAN host
open('exe1-ssrf.out','wb').write(b.replace(old,new))
PY
mfb info exe1-ssrf.out
```

- Observed:
  ```
  registry: https://192.168.68.52
  contents: intact
  ident key: not checked
  trust chain: NOT VERIFIED (registry https://192.168.68.52 is unreachable:
      failed to connect to repository service: error sending request for url
      (https://192.168.68.52/ident))
  ```
  The error is a *connection* failure to `192.168.68.52:443` — the client
  resolved and attempted a TCP connect to the private LAN host. With a reachable
  internal service at that address the request completes; the attacker needs only
  the connection attempt (blind SSRF / port-and-host probe) for internal-service
  reconnaissance, and the response shape (unreachable vs. reset vs. answered)
  already discloses whether the host/port is live.

- Expected: the private/link-local target is refused before any socket is
  opened, with a message of the same class the redirect filter emits ("refusing
  ... a private, loopback, or link-local host is a possible SSRF"), i.e. the
  first-hop target is filtered exactly like a redirect target.

Contrast (works correctly today): a redirect *to* the same `192.168.68.52` from
a reachable registry is refused by `is_blocked_redirect_ip`/
`ensure_redirect_host_resolves_public` before connecting — the guard exists; it
is simply never run on the initial URL.

## Root Cause

`repository/src/client/transport.rs:ensure_transport_security` is the only gate
on the initial registry URL, and it checks `scheme()` alone — `https` returns
`Ok(())` for every host. `get_json`/`post_json` then build the request and
`send()` directly. The SSRF address filter (`is_blocked_redirect_ip`,
`ensure_redirect_host_resolves_public`) is wired only into `redirect_policy`, so
it never runs for the first hop. `src/cli/info.rs:verify_chain` takes the host
from `blob.registry` — attacker-controlled, unsigned binary data — and passes it
straight to `fetch_server_key`/`fetch_ident_chain` → `ensure_transport_security`.
The loopback carve-out for a dev registry is the only host-based distinction, and
it is a *permit*, not the basis of a deny-by-default on private ranges.

## Impact / Fix

Run the existing redirect address filter on the resolved initial target too
(resolve the host, refuse any answer in a blocked range, allow an explicit
loopback dev registry), fail-closed on unresolvable hosts, and re-check the
connected address against rebinding — the same discipline bug-585 applied to
redirects. `mfb info` is the highest-value trigger (it runs on untrusted
binaries by design), but every client entry point that takes `MFB_REPO_URL`
shares the gap.
