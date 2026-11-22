# Repository Protocol

The wire protocol between the `mfb` client and a repository (registry) service.
It backs registry commands including `mfb repo register`, `mfb repo auth`,
`mfb repo publish`,
`mfb build --sign`, and — for registry idents — `mfb pkg add`. `mfb pkg add`
accepts either a `file://…​.mfp` URL (copied into `packages/` locally, no
protocol) or an `<owner>#<package>[@version]` ident, which resolves `GET
/index`, downloads `GET /blob/<hash>`, and runs the full verification chain before
installing.[[src/cli/pkg/add.rs:add_package]][[src/manifest/url.rs:package_file_url_path]]
The client side is the `mfb_repository` crate's `client`
module; the reference server is the same crate's `server` module. This topic
owns the HTTP surface (endpoints, methods, JSON bodies), the challenge-response
authentication flow, the JWT session token, and the validate-then-publish
sequence. Key generation and signing domains are owned by *signing*; on-disk key
and session storage is owned by *key-store*.

Control requests use JSON `POST` bodies and JSON responses. Native blob uploads
use raw-body `PUT`; anonymous reads use `GET`, with `HEAD` also available for
blobs. The endpoint table below lists the routes.
[[repository/src/server/mod.rs:build_router]]

Binary fields (public keys, proofs,
nonces, signatures, package artifacts) are **base64url, no padding**. Hashes
and key fingerprints are lowercase **hex**.

## Transport and Endpoint Base

The base URL comes from the `MFB_REPO_URL` environment variable, falling back to
`DEFAULT_REPO_URL` = `https://mfb-repo.fly.dev`, the public hosted
registry.[[repository/src/client/transport.rs:repo_url_from_env]][[repository/src/lib.rs:DEFAULT_REPO_URL]]
A local dev registry is reached by setting `MFB_REPO_URL=http://127.0.0.1:7777`
explicitly.
Every request URL is `format!("{base}{path}")` with any trailing slashes
trimmed from the base, so `MFB_REPO_URL=https://repo.example/` and the path
`/publish` produce `https://repo.example/publish`.[[repository/src/client/transport.rs:post_json]]

`post_json` and `get_json` share `read_json_response`. Successful responses
are decoded as the requested JSON type. For an error response, an `{"error":
"..."}` body supplies the message; otherwise the message includes the status
and body. Server-authored error text is terminal-sanitized, not returned
verbatim. An unreadable or oversized error body is replaced with `repository
request failed` while preserving the HTTP status. Connection failures report
`failed to connect to repository service: <err>`.
[[repository/src/client/transport.rs:read_json_response]][[repository/src/client/transport.rs:sanitize_server_text]]

The client accepts HTTPS, or HTTP only for `localhost` and loopback IP literals.
Credential-bearing `POST` and `PUT` requests never follow redirects. Anonymous
JSON and blob reads follow a bounded redirect chain: each target must use HTTPS
and pass both IP-literal checks and a DNS check rejecting non-public addresses.
Resolution failure also refuses the redirect. DNS is checked before the HTTP
client resolves the name for connection; the check does not pin that connection
to the approved addresses.
[[repository/src/client/transport.rs:ensure_transport_security]][[repository/src/client/transport.rs:no_redirect_client]][[repository/src/client/transport.rs:redirect_policy]][[repository/src/client/transport.rs:ensure_redirect_host_resolves_public]]

The clients use a 10-second connection timeout and a 30-second default request
timeout; blob GET/PUT override the request timeout to 600 seconds. Responses read by `read_json_response`
are capped at 1 MiB and blob downloads at 96 MiB, independently of the
server's upload cap. The capped reader checks both the advertised length and
actual bytes read.
[[repository/src/client/transport.rs:CONNECT_TIMEOUT]][[repository/src/client/transport.rs:CONTROL_TIMEOUT]][[repository/src/client/transport.rs:BLOB_TIMEOUT]][[repository/src/client/transport.rs:read_body_capped]]

The reference server ships as the `mfb-repo` binary: `mfb-repo --dbpath
<db_path> --datapath <data_path> [--listen <addr:port>] [--s3-endpoint <url>]`.
It listens on `127.0.0.1:7777` by default, prints `MFB_REPO_LISTEN=<actual
addr>` once bound, and keeps its state as a SQLite database at `<db_path>` plus
package blobs at `<data_path>`. `<data_path>` is either a local directory or an
`s3://<bucket>/<prefix>` URL selecting the S3 blob backend (built with `cargo
build -p mfb_repository --features s3`); `--s3-endpoint` overrides the endpoint
for S3-compatible stores (MinIO/R2/Ceph) and is only valid with an `s3://` data
path. The metadata database always stays on local disk. On first run it
generates its own Ed25519 **server keypair**; its private half never appears in
an HTTP response. Root initialization additionally stores online snapshot and
timestamp private keys. Publisher private keys are not stored in plaintext. [[repository/src/main.rs:parse_args]][[repository/src/server/mod.rs:serve]][[repository/src/store/mod.rs:open_repository]][[repository/src/blobstore.rs:BlobBackend]]

On SIGINT or SIGTERM the server stops accepting connections, lets in-flight
requests finish, and exits with status 0; `serve` takes the shutdown future as
a parameter and returns the bound address once it has drained. A signal handler
that cannot be installed is reported on stderr and never fires, so it cannot
stop a healthy server at startup. [[repository/src/main.rs:shutdown_signal]][[repository/src/server/mod.rs:serve]]

### Encoding

| Field class | Encoding | Helper |
| --- | --- | --- |
| public/private keys, proofs, nonces, signatures, artifact bytes | base64url **no pad** | `crypto::encode_bytes` / `crypto::decode_bytes` (`URL_SAFE_NO_PAD`) |
| content hash, key fingerprint | lowercase hex | `crypto::fingerprint` (SHA-256) / `content_hash_hex` |
| session token | compact JWS (three base64url segments) | `jsonwebtoken` |

[[repository/src/crypto.rs:encode_bytes]][[repository/src/crypto.rs:fingerprint]]

## Endpoint Summary

| Path | Method | Auth | Request | Response | Backs |
| --- | --- | --- | --- | --- | --- |
| `/health` | GET | none | — | `{"ok": true}` | (liveness) |
| `/ident` | GET | none | — | `ServerIdentResponse` | server-key pinning |
| `/accounts/register` | POST | proof signatures | `RegisterRequest` | `RegisterResponse` | `repo register` |
| `/auth/challenge` | POST | fingerprint match | `ChallengeRequest` | `ChallengeResponse` | `repo auth` (step 1) |
| `/auth/login` | POST | challenge signature | `LoginRequest` | `LoginResponse` | `repo auth` (step 2) |
| `/signing` | POST | session token | `SigningRequest` | `SigningResponse` | `build --sign` |
| `/keys/rotate` | POST | session + old-ident signature | `RotateRequest` | `RotateResponse` | `key rotate` |
| `/log/checkpoint` | GET | none | — | `CheckpointResponse` | checkpoint pin |
| `/log/proof/<index>` | GET | none | `?size=N` | `InclusionProofResponse` | inclusion proofs |
| `/log/consistency` | GET | none | `?from=M&to=N` | `ConsistencyProofResponse` | append-only audit |
| `/log/publish` | GET | none | `?ident=&version=` | `LogEntry` | `pkg verify --proof` |
| `/index/<owner>#<package>` | GET | none | — | `IndexResponse` | `pkg add` (registry) |
| `/search` | GET | none | `?q=&limit=&offset=` | `SearchResponse` | `pkg add` (search), web UI |
| `/packages/<owner>#<package>` | GET | none | — | `PackageDetailResponse` | web UI (package page) |
| `/packages/<owner>#<package>/audit` | GET | none | — | `PackageAuditResponse` | web UI (transparency tab) |
| `/packages/<owner>#<package>/docs` | GET | none | — | `PackageDocsResponse` | web UI (documentation tab) |
| `/` | GET | none | — | `text/html` landing page | web UI |
| `/style.css` | GET | none | — | `text/css` | web UI |
| `/search.html` | GET | none | `?q=&limit=&offset=` | `text/html` results page | web UI |
| `/p/<owner>#<package>` | GET | none | — | `text/html` package page | web UI |
| `/p/<owner>#<package>/audit` | GET | none | — | `text/html` audit tab | web UI |
| `/p/<owner>#<package>/docs` | GET | none | — | `text/html` documentation tab | web UI |
| `/blob/<hash>` | GET | none | — | raw blob bytes (or `302` to a presigned URL in S3 mode) | `pkg add` (registry) |
| `/blob/<hash>` | HEAD | none | — | `200` if present, `404` otherwise (no body) | `repo publish` (dedup probe) |
| `/blob/<hash>` | PUT | `Authorization: Bearer` session token | raw bytes (`application/octet-stream`) | `201` stored, `200` already present | `repo publish` (vendor blobs) |
| `/release-state` | POST | session + ident signature | `ReleaseStateRequest` | `ReleaseStateResponse` | `repo release-state` |
| `/orgs/members` | POST | session + ident signature | `OrgMemberRequest` | `OrgMemberResponse` | `org grant`/`org remove` |
| `/tokens` | POST | session + ident signature | `TokenIssueRequest` | `TokenIssueResponse` | `token issue` |
| `/tokens/revoke` | POST | session + ident signature | `TokenRevokeRequest` | `TokenRevokeResponse` | `token revoke` |
| `/packages/transfer/offer` | POST | session + ident signature | `TransferOfferRequest` (`ident`, `fromOwner`, `toOwner`, `sequence`, `releaseDigest`, `sessionToken`, `identSignature`) | `TransferResponse` | `repo transfer` |
| `/packages/transfer/accept` | POST | session + ident signature | `TransferAcceptRequest` (`ident`, `toOwner`, `sessionToken`, `identSignature`) | `TransferResponse` | `repo transfer-accept` |
| `/root.json` | GET | none | — | `RootResponse` | `repo trust` |
| `/snapshot.json` | GET | none | — | `SignedMetadataResponse` | `repo trust` |
| `/timestamp.json` | GET | none | — | `SignedMetadataResponse` | `repo trust` |
| `/idents/<owner>` | GET | none | — | `IdentChainResponse` | pin-follow (`pkg verify`) |
| `/machines/link` | POST | session token | `LinkStartRequest` | `LinkStartResponse` | `repo link --start` |
| `/machines/link/fetch` | POST | pairing-code approval + proof | `LinkFetchRequest` | `LinkFetchResponse` | `repo link` |
| `/machines/revoke/challenge` | POST | none (challenge issuance) | `RevokeChallengeRequest` | `ChallengeResponse` | `machine revoke` (step 1) |
| `/machines/revoke` | POST | ident signature | `RevokeRequest` | `RevokeResponse` | `machine revoke` (step 2) |
| `/validate` | POST | session token | `PackageArtifactRequest` | `ValidatePackageResponse` | `repo publish` (step 1) |
| `/publish` | POST | session token | `PackageArtifactRequest` | `PublishPackageResponse` | `repo publish` (step 2) |

[[repository/src/server/mod.rs:build_router]]

### The anonymous read surface

`/search`, `/packages/<ident>`, and its `/audit` and `/docs` routes are
anonymous reads. They do not inspect session tokens, bearer credentials, or
cookies. Authentication elsewhere uses explicit JSON-body tokens, except for
blob PUT's bearer header. [[repository/src/server/mod.rs:build_router]]

`PackageDetailResponse.versions` includes every recorded release state,
including yanked releases. The audit response supplies publish inclusion proofs
against a signed checkpoint. These proofs authenticate included entries; they
do not establish that the registry disclosed every version. The index's name
binding authenticates the owner key, not the version array.
[[repository/src/server/browse.rs:package_detail]][[repository/src/server/browse.rs:package_audit]][[repository/src/client/packages.rs:fetch_index_with_key]]

**The headline "latest version"** (`latestVersion`/`latestState` on the package
detail and on every search result, and the release the Docs tab documents) is the
**highest** release whose state is `available` or `deprecated`, ordered by the
one version order of `mfb spec tooling lockfile` ("Version ordering"), not the
most recently published one. The registry and the install client call the same
comparator (`mfb_wire::validation::compare_versions`), so a backport published
after `1.10.0` (say `0.2.1`) never displaces it, and the headline is the version a
floating `mfb pkg add` installs. The selection is `null` when
every release is `yanked`, `blocked` or
`legal-tombstoned`.[[repository/src/store/versions.rs:latest_active_release]][[wire/src/validation.rs:compare_versions]]

**`description` is populated from the artifact, never from the request.** It is
read out of MFPC section 18 inside the signed payload (see
`./mfb spec package package-meta-section`), so the registry renders a string the publisher actually signed. A package
without that section reports `null`,
which is a normal state rather than a failure — `mfb-repo backfill-metadata`
leaves such a version NULL without counting it as a skip. `/search` matches
description text as well, ranked **below** ident and owner matches, and scoped to
the newest version so an old release's wording cannot keep a package findable by
a word its current release no longer contains. A search result carries the
description clamped to **200 characters** (on a character boundary — the text is
UTF-8) with an ellipsis; the package detail route returns it in full. Without
that clamp a single 50-result page could carry 50 × 4096 bytes on an anonymous
route.[[repository/src/server/browse.rs:description_preview]]

`/search` is the only route here that does real query work per request, so it
carries a per-**IP** sliding-window cap (the `REGISTER_PER_IP_MAX` /
`LOGIN_PER_IP_MAX` precedent; an anonymous route has no owner to key on).
`?limit` is **clamped server-side to 50** — an over-cap value is silently
reduced, never honoured and never rejected — because an uncapped limit on an
anonymous enumerate route is a trivial resource-exhaustion lever. An empty or
whitespace-only `?q` returns an empty result set rather than the whole table, and
the query is matched with `LIKE ... ESCAPE`, so `%` and `_` are literal text
rather than wildcards that would hand a caller the entire
registry.[[repository/src/server/browse.rs:search]]

### Documentation reads

`GET /packages/<ident>/docs` returns `{ident, version, documentation}`; the HTML
mirror is `/p/<ident>/docs`. Both resolve the same latest active release as the
package detail response. `documentation` is null when that release has no
stored documentation; `version` is null when no release is active. Malformed
or unknown package lookups retain the detail route's 400/404 errors; stored
documentation read/decode failures return 500.
[[repository/src/server/browse.rs:lookup_package_docs]][[repository/src/server/wire.rs:PackageDocsResponse]]

The registry stores decoded-valid raw MFPC section 17 at publish time. The read
surface converts it to the shared `DocPage` model and omits declarations marked
`INTERNAL`. JSON documentation contains `packageName`, `subtitle`, `intro`,
`deprecated`, and `groups`. Each group contains `title` and `declarations`;
declarations carry anchors, signatures, prose, parameters, members, returns,
errors, examples, and deprecation text. Prose blocks are `{kind, text}` with
kind `desc`, `warn`, `info`, or `sec`.
[[repository/src/server/publish.rs:publish_package]][[repository/src/server/wire.rs:DocPageResponse]][[repository/src/server/wire.rs:DocDeclResponse]][[repository/src/server/wire.rs:from_view]]

### The HTML surface

The server renders `/`, `/search.html`, `/p/<ident>`, `/p/<ident>/audit`, and
`/p/<ident>/docs`, and embeds the stylesheet served at `/style.css`. Pages use
GET forms and native HTML controls; no JavaScript or cookie authentication is
required. HTML responses include `Referrer-Policy: no-referrer`,
`X-Content-Type-Options: nosniff`, and this Content Security Policy:

```text
default-src 'none'; style-src 'self'; img-src 'self'; form-action 'self';
base-uri 'none'; frame-ancestors 'none'
```

Templates escape interpolated text. Publisher URLs become links only when
`safe_href` accepts an absolute HTTP or HTTPS scheme with an authority; its
scheme check removes whitespace/control characters before comparison. Rejected
URLs remain visible as inert text.
[[repository/src/web/mod.rs:html_response]][[repository/src/web/mod.rs:safe_href]]

Multiword JSON fields use explicit `#[serde(rename)]` wire names; the JWT
claims retain the snake_case names shown in their own table. The tables below give the wire names.

## Server Identity — `GET /ident`

Returns the registry's own public key so clients can pin it as `server.pub` on
first contact (see *key-store*). The fingerprint is the same value attestations
later name as `repoFingerprint`.[[repository/src/server/accounts.rs:server_ident]]

```json
{
  "serverKey": "<base64url server public key>",
  "serverFingerprint": "<hex sha256 of server public key>"
}
```

The client verifies that `serverFingerprint` matches the key it decodes, pins
the key on first use, and hard-fails if a later fetch disagrees with the pinned
key.[[repository/src/client/identity.rs:ensure_server_key]][[repository/src/local.rs:pin_server_key]]

## Operational Hardening

Independent of the protocol, the reference server applies several operational
safeguards:

- **SQLite WAL + busy timeout** — SQLite uses WAL and a five-second busy timeout. Within one server,
  store operations still serialize through `Arc<Mutex<Connection>>`.[[repository/src/store/mod.rs:open_repository]][[repository/src/store/mod.rs:Store]]
- **Background reaping** — a timer sweeps expired challenges, expired sessions,
  and expired pairing blobs, and prunes the rate-limiter map, so stale rows
  are periodically removed. `pairing_blobs` are machine-pairing auth ephemera, **not**
  package content: nothing automatic ever deletes a package blob. Reclaiming
  those is the operator-triggered
  [`mfb-repo gc`](#blob-garbage-collection--mfb-repo-gc-operator-action).[[repository/src/store/mod.rs:reap_expired]]
- **Rate limiting** — an in-memory sliding-window limiter caps abusive bursts
  on `register`/`challenge`/`login`/`signing` (a `429` when exceeded), keeping
  the transparency log spam-free.[[repository/src/server/limits.rs:RateLimiter]]
- **Request-size cap** — request bodies are capped at 64 MiB, including JSON
  framing and base64 overhead; raw blob PUTs use the same cap.[[repository/src/server/limits.rs:MAX_BODY_BYTES]]
- **Typosquat warning** — `POST /publish` returns warn-only `warnings` naming
  existing idents within edit distance 1 of the published one; it never blocks
  the publish.[[repository/src/store/browse.rs:typosquat_candidates]]

## Owner Registration — `/accounts/register`

Backs `mfb repo register <owner_name>`. The client validates the owner name,
generates **two** fresh Ed25519 keypairs locally — the machine's `auth` key and
the account's `ident` key — and builds one proof-of-possession per key over the
role-discriminated registration message (signing domain `mfb-repo-register-v1`;
the role string is inside the signed bytes, so an auth proof can never be
replayed as an ident proof). Both keypairs are **written to local storage
first**, then the request is posted. Existing local auth or ident private
files cause an early refusal. If any key-file write fails, or the POST does,
cleanup removes all four key files for the owner (a write that failed part-way
leaves nothing behind, so a retry is not refused as "keys already exist
locally"); removal errors are ignored. Private keys never leave the machine.[[repository/src/client/identity.rs:register]][[repository/src/crypto.rs:registration_message]]

Request `RegisterRequest`:[[repository/src/server/wire.rs:RegisterRequest]]

```json
{
  "owner": "alice",
  "authKey": "<base64url auth public key>",
  "identKey": "<base64url ident public key>",
  "proofs": {
    "auth": "<base64url signature over registration_message(auth)>",
    "ident": "<base64url signature over registration_message(ident)>"
  }
}
```

Response `RegisterResponse`:[[repository/src/server/wire.rs:RegisterResponse]]

```json
{
  "owner": "alice",
  "authFingerprint": "<hex sha256 of auth public key>",
  "identFingerprint": "<hex sha256 of ident public key>"
}
```

The server decodes both keys and proofs, verifies each proof against its own
role's registration message, and records the owner with both public keys
(roles `auth` and `ident`, both `status='current'`). A duplicate owner name
yields a `409 Conflict` (message contains `already in use`); malformed input or
an invalid/role-swapped proof yields
`400`.[[repository/src/server/accounts.rs:register]][[repository/src/server/mod.rs:conflict_or_bad_request]]
The CLI prints `Registered owner <owner> with auth fingerprint <fp> and ident
fingerprint <fp>`.[[src/cli/repo.rs:run_repo_command]]

## Challenge-Response Authentication

Backs `mfb repo auth <owner_name>`. Two round trips: obtain a nonce, then prove
possession of the private key by signing it.

### Step 1 — `/auth/challenge`

The client reads the local private key, derives the public key, optionally
cross-checks it against the stored public key (mismatch ⇒ `mismatched local key
fingerprint`), computes the SHA-256 fingerprint, and requests a
challenge.[[repository/src/client/identity.rs:auth]]

If the local private key is **missing**, the client still probes
`/auth/challenge` with an empty fingerprint: if the server replies `unknown
owner` that error is surfaced; otherwise the original local-read error is
returned. This distinguishes "you never registered" from "your key is gone".[[repository/src/client/identity.rs:auth]]

Request `ChallengeRequest`:[[repository/src/server/wire.rs:ChallengeRequest]]

```json
{ "owner": "alice", "authFingerprint": "<hex fingerprint>" }
```

Response `ChallengeResponse`:[[repository/src/server/wire.rs:ChallengeResponse]]

```json
{
  "challengeId": "<opaque id>",
  "nonce": "<base64url random bytes>",
  "expiresAt": 1700000000
}
```

The server first checks the owner exists (an unknown owner yields `400 unknown
owner`, so the client's missing-key probe still works), then challenges the
**specific machine's** auth key by fingerprint — an account holds one current
auth key per linked machine, so auth-key resolution is always
fingerprint-scoped; no current key with that fingerprint yields `400
mismatched local key fingerprint` (which is also what a **revoked** machine
sees). The nonce is 32 random bytes and the challenge expires **300 seconds**
after issue.[[repository/src/server/accounts.rs:challenge]][[repository/src/store/accounts.rs:create_auth_challenge]]

### Step 2 — `/auth/login`

The client decodes the nonce, builds the challenge message (signing domain
`mfb-repo-auth-v1`, binding `challengeId` and `nonce`), signs it with the private
key, and posts the login. On success it **writes the returned session token to
local storage** keyed by owner.[[repository/src/client/identity.rs:auth]][[repository/src/crypto.rs:challenge_message]]

Request `LoginRequest`:[[repository/src/server/wire.rs:LoginRequest]]

```json
{ "challengeId": "<from challenge>", "signature": "<base64url signature>" }
```

Response `LoginResponse`:[[repository/src/server/wire.rs:LoginResponse]]

```json
{
  "sessionToken": "<JWT>",
  "owner": "alice",
  "expiresAt": 1700003600
}
```

The server completes the challenge (verifying the signature over the challenge
message). A replayed/already-consumed challenge yields `409` (message contains
`reused challenge`); an unknown challenge id yields `400 unknown challenge` and
a lapsed one `400 expired challenge`. Completion is single-use: the challenge
row is marked used in the same transaction that accepts the
signature.[[repository/src/server/accounts.rs:login]][[repository/src/server/mod.rs:conflict_or_bad_request]][[repository/src/store/accounts.rs:complete_challenge]]
The CLI prints `Authenticated owner <owner> until <expiresAt>`.[[src/cli/repo.rs:run_repo_command]]

### Session Token (JWT)

`sessionToken` is an HS256 JWT signed with the server secret. Lifetime is **3600
seconds** (`exp = iat + 3600`). Claims:[[repository/src/server/auth.rs:SessionClaims]][[repository/src/server/accounts.rs:login]]

| Claim | Meaning |
| --- | --- |
| `sub` | owner display name |
| `owner_id` | internal owner row id |
| `auth_fingerprint` | hex fingerprint of the auth key at issue time |
| `iat` / `exp` | issued-at / expiry (unix seconds; `exp - iat == 3600`) |
| `jti` | random UUID; also recorded server-side as a session row |
| `iss` | `mfb-repo` |
| `aud` | `mfb-repo/session` |

Server verification (`verify_session_token`) validates HS256, expiry, issuer,
and audience through `jsonwebtoken::Validation`, then requires a live `jti` in
the session table. Failure of
signature or expiry returns `expired or malformed session token`; an unknown
`jti` returns `unknown session token`.[[repository/src/server/auth.rs:verify_session_token]]

## Attestation Issuance — `POST /signing`

Used by `build --sign`: an authenticated build pre-registers
its **one-off signing key** for one exact package+version and receives the
server-signed **attestation** naming it. Requires a session
token.[[repository/src/client/identity.rs:request_attestation]]

Request `SigningRequest`:[[repository/src/server/wire.rs:SigningRequest]]

```json
{
  "owner": "alice",
  "ident": "alice#toolbox",
  "version": "1.2.3",
  "signingFingerprint": "<hex sha256 of the one-off public key>",
  "sessionToken": "<JWT>"
}
```

Response `SigningResponse`:[[repository/src/server/wire.rs:SigningResponse]]

```json
{
  "owner": "alice",
  "attestation": "<the exact attestation JSON the server signed>",
  "attestationSignature": "<base64url 64-byte Ed25519 signature>"
}
```

Server checks, each a `400` refusal: the session verifies and its `sub` equals
the requested owner (an **exact, case-sensitive** string compare against the
registered display form, unlike the case-folded ident-owner check at publish
time); the session's `owner_id`/`auth_fingerprint` still match the owner's
current auth key; `ident` contains `#`, has a nonempty package part and is at
most 255 bytes. For an existing package, its stored owner must match the session;
for a new package, the ident prefix must case-fold to the session owner; `version` is 1–64 bytes; `signingFingerprint` is 64
lowercase hex characters; the owner has a current ident key. The request is
**recorded before the server signs** (`signing_requests`), so a stolen auth
session requesting attestations always leaves a trace; the transparency log
 builds on this. The attestation JSON and signature domain are
specified in *signing*. Scoped publish tokens must also be unexpired,
unrevoked, and permit the requested ident. The signature is made with the server's own keypair —
the key served by `GET /ident`.[[repository/src/server/accounts.rs:signing]][[repository/src/store/accounts.rs:record_signing_request]]

The client verifies the returned signature against its pinned `server.pub`
before using the attestation, and refuses an attestation that does not pin the
requested package or that names a different ident key than the machine
holds.[[repository/src/client/identity.rs:request_attestation]][[src/cli/build/signing.rs:load_build_signing_info]]

## Transparency Log — `/log/*`

The reference server records the operations below in an append-only, RFC 6962
Merkle-hashed log. Inclusion and consistency proofs verify against signed
checkpoints. A compromised server holding the signing key is not forced by
cryptography to record its actions; detection depends on clients comparing
checkpoints and verifying proofs. [[repository/src/log.rs:verify_inclusion]][[repository/src/client/registry_trust.rs:fetch_checkpoint]]

Entry kinds and the operations that append them (each appends **exactly
one** entry, inside the same transaction as the state change):

| kind | appended by |
| --- | --- |
| `register` | `/accounts/register` |
| `attestation` | `/signing` |
| `publish` | `/publish` |
| `link` | `/machines/link/fetch` (new auth key registered) |
| `revoke` | `/machines/revoke` |
| `rotate` | `/keys/rotate` |
| `reanchor` | `mfb-repo reanchor` (operator) |
| `org-role` | org role grant/remove |
| `token-issue` | token issue |
| `token-revoke` | token revoke |
| `transfer-offer` | package transfer offer (`{"ident","from","to"}`) |
| `transfer-accept` | package transfer accept (`{"ident","to","sequence"}`; entries written before signed transfers carry no `sequence`) |
| `release-state` | release-state change |
| `root-init` / `root-renew` / `root-reanchor` | root metadata operator ceremonies |

[[repository/src/store/transparency.rs:append_log_tx]]

Hashing is RFC 6962: leaf hash `SHA-256(0x00 || payload)`, node hash
`SHA-256(0x01 || left || right)`; the empty tree hashes to `SHA-256("")`.
Entry indexes are dense and monotonic. The `/publish` response's `logEntry`
is the real `{ "index": <n>, "leafHash": "<hex>" }` of the publish
entry.[[repository/src/log.rs:root]]

* `GET /log/checkpoint` → `{"size", "rootHash": "<hex>", "signature"}` — the
  signed tree head. The signature is by the server key over
  `"mfb-log-checkpoint-v1\0" || size (LE u64) || root`.
  [[repository/src/server/log_proofs.rs:log_checkpoint]]
* `GET /log/proof/<index>[?size=N]` → `{"index", "size", "leafHash",
  "path": ["<hex>", …]}` — the RFC 6962 audit path for the entry in the tree
  of `size` (default: current). [[repository/src/server/log_proofs.rs:log_inclusion_proof]]
* `GET /log/consistency?from=M[&to=N]` → `{"from", "to", "path"}` — the
  consistency proof between two tree sizes. [[repository/src/server/log_proofs.rs:log_consistency_proof]]
* `GET /log/publish?ident=<i>&version=<v>` → the publish entry's
  `{"index", "leafHash"}`. `ident` and `version` are matched byte-exactly, so
  releases that differ only in ASCII case (`1.0.0-RC`, `1.0.0-rc`) have distinct
  entries. [[repository/src/server/log_proofs.rs:log_publish_entry]] [[repository/src/store/transparency.rs:publish_log_entry]]

Client behaviour: the last-seen checkpoint is pinned per repository
(`~/.mfb/<repo-hash>/checkpoint`, `"<size> <root-hex>"`). Every checkpoint
fetch verifies the signature under the pinned server key and enforces
append-only growth — a smaller size is a **ROLLBACK** and the same size with
a different root is a **FORK**, both hard errors that never re-pin. A larger
checkpoint requires a valid consistency proof before the pin advances. `mfb repo publish` refuses to upload before a verified
checkpoint fetch and, after publishing, verifies its own publish entry's
inclusion proof against a fresh checkpoint. `mfb pkg verify --proof`
additionally demands a verifying inclusion proof for each Verified
dependency's publish entry.
[[repository/src/client/registry_trust.rs:fetch_checkpoint]][[repository/src/client/registry_trust.rs:verify_publish_inclusion]]

## Ident Rotation — `/keys/rotate` + `GET /idents/<owner>`

Backs `mfb key rotate <owner>` (lost/stolen machine: the thief
holds a copy of the ident key, so revoke the machine's auth key **and**
rotate the ident). The new ident is chained to the old by an **old-ident
signature** over the rotation message, so consumers can follow the succession
without trusting the server:

```text
"mfb-repo-ident-rotate-v1\0" || owner || "\0" || oldFingerprint || "\0" || newPublicKey
```

[[repository/src/crypto.rs:ident_rotation_message]]

Request `RotateRequest` (session-authenticated — a rotation needs both the
old ident key and a live session):[[repository/src/server/accounts.rs:rotate_ident]]

```json
{
  "owner": "alice",
  "newIdentKey": "<base64url new ident public key>",
  "chainSignature": "<base64url OLD-ident signature over the rotation message>",
  "possessionProof": "<base64url NEW-ident registration proof (role ident)>",
  "sessionToken": "<JWT>"
}
```

The server verifies the chain signature under the **current** ident key and
the possession proof under the new key, marks the old ident `past`, inserts
the new ident as `current`, and records the signed chain link. Response:
`{"owner", "identFingerprint"}` (the new fingerprint). Subsequent
attestations name the new ident; an attestation issued before the rotation
names a `past` ident and is refused by the publish validation below — the client
refetches and rebuilds.[[repository/src/store/accounts.rs:rotate_ident]]

The client writes `keys/<owner>.ident.next.{pub,prv}` before posting the
rotation, and promotes the staged files on success. The staged private key is
the staging marker. Whenever it exists, the client settles it against the
registry's current ident **before** doing anything else: at the start of every
`rotate_ident`, after a failed rotation request, and after every successful
`auth`.

- If the registry holds the staged key, the rotation committed. The staged pair
  is promoted, and a `rotate_ident` that found it returns that rotation's
  fingerprint without starting another.
- If the registry still holds this machine's live key, the rotation never
  committed. The staging is discarded, and `rotate_ident` goes on to a fresh
  rotation.
- In every other case the staged pair is kept untouched and the command fails
  with the staged file's path and `mfb key rotate <owner>` as the retry. Those
  cases are an unreachable registry, and a registry key that is neither the
  staged nor the live one.

A retry therefore never overwrites a staged key that may be the account
authority, and never signs a second rotation with a key the registry may already
have retired.
[[repository/src/client/identity.rs:recover_pending_ident]][[repository/src/client/identity.rs:rotate_ident]][[repository/src/client/identity.rs:auth]]

Other linked machines still hold the old (now `past`) private key and must **re-link**
(`repo link`) — the new private key is never distributed automatically,
so possession of the old private key does not grant the successor key.[[repository/src/client/identity.rs:rotate_ident]]

`GET /idents/<owner>` serves the current binding plus the chain, oldest link
first:[[repository/src/server/accounts.rs:ident_chain]]

```json
{
  "owner": "alice",
  "identKey": "<base64url current ident public key>",
  "identFingerprint": "<hex>",
  "chain": [
    { "oldKey": "<base64url>", "newKey": "<base64url>",
      "signature": "<base64url old-key signature>", "issued": <unix> }
  ]
}
```

Consumer pin-follow (`mfb pkg verify`): when an installed package names an
ident that differs from the pinned one, the client asks whether the pin
reaches it. For a release the registry's `/index` lists (matched by version
and content hash) the client runs the transfer-chain verifier described under
Install Path from the pin, so the pin follows both the owner's rotations and a
signed ownership transfer; for a release the index does not list (a locally
built package) it walks the pinned owner's rotation chain alone. Every link
signature is verified locally, and only when the pin reaches the package's key
is the `project.json` pin rewritten, with a notice (`notice: owner <o> rotated
their ident; updated the pinned identKey ...`, or `notice: ownership of
<ident> moved to <owner> through a signed transfer`). Packages published under
the old ident still verify against the old pin offline (proofs and
attestations are statements of fact at `issued`). A pin that is on **no**
owner's chain — an ident change with no chain link from it — is the re-anchor
(or impersonation) case: a hard `PACKAGE_IDENT_REANCHORED` error telling the
user to verify out-of-band; any other refusal is
`PACKAGE_IDENT_KEY_UNTRUSTED`. The pin is never updated
silently.[[src/cli/pkg/verify.rs:follow_identity_pin]][[repository/src/client/identity.rs:chain_path]][[repository/src/trust.rs:verify_chain]]

### Re-anchor ceremony (operator action)

Total ident loss (all machines + backups) is survivable but deliberately not
painless: the registry **operator** — after out-of-band verification — binds
the name to a fresh ident with **no chain link**, using the server binary
directly (`mfb-repo reanchor --dbpath <db> --datapath <data> --owner <owner>
--ident-key <base64url>`); there is intentionally no HTTP route. Consumers
holding the old pin fail hard with the re-anchor warning above until they
re-verify and re-add.[[repository/src/store/accounts.rs:reanchor_ident]][[repository/src/main.rs:parse_reanchor_args]]

## Machine Link — `/machines/link` + `/machines/link/fetch`

Backs `mfb repo link`. Linked machines are **full equals**:
linking copies the account ident private key to the new machine, encrypted
under a one-time pairing code the server never sees. The relay blob is
single-use and short-TTL, and the server cannot read it.

Old machine (`repo link --start <owner>`, session-authenticated): generates
the pairing code (25 base32 characters in five groups, ~125 bits — displayed
to the user, never transmitted), seals `identPrv || identPub` with
ChaCha20-Poly1305 under an argon2id key derived from the code, and posts
`LinkStartRequest`. First it reads the owner's current ident (`GET /idents/<owner>`) and
refuses, posting nothing, when this machine's ident is not it (a key a rotation retired):
the link must be started on a machine that holds the current key.[[repository/src/server/accounts.rs:link_start]][[repository/src/crypto.rs:seal_pairing_blob]][[repository/src/client/identity.rs:link_start]]

```json
{
  "owner": "alice",
  "lookup": "<hex sha256 of 'mfb-pairing-lookup-v1\\0' || code>",
  "blob": "<base64url: 12-byte nonce || ciphertext+tag>",
  "salt": "<base64url argon2id salt>",
  "approvalKey": "<base64url public half of the code-derived approval keypair>",
  "sessionToken": "<JWT>"
}
```

Response: `{"owner": "alice", "expiresAt": <unix>}`. The blob row lives **600
seconds**, is deleted on first fetch, and expired rows are swept on insert. A
pending pairing with the same lookup yields `400` (`already pending`; only
`already in use` and `reused challenge` are elevated to `409`). The
`lookup` is a one-way hash of the code, so the relaying server can neither
read the blob nor derive its key.[[repository/src/store/accounts.rs:store_pairing_blob]]

The row also carries the **approval key**: the public half of an Ed25519
keypair whose seed is `argon2id("mfb-pairing-approval-v1\0" || code,
salt = lookup)`. The old machine derives it from the code it just generated
and publishes only the public half, which is the verifier the fetch half is
checked against. It is domain-separated from the blob key (different password
prefix, different salt), so it can never open the blob.
[[repository/src/crypto.rs:pairing_approval_keypair]]

New machine (`repo link <owner>`, types the code): generates its **own auth
keypair**, builds the role-separated registration proof, and posts
`LinkFetchRequest`:[[repository/src/server/accounts.rs:link_fetch]]

```json
{
  "owner": "alice",
  "lookup": "<hex, derived from the typed code>",
  "authKey": "<base64url new auth public key>",
  "proof": "<base64url signature over registration_message(auth)>",
  "approval": "<base64url signature over pairing_approval_message(lookup, authKey)>"
}
```

The pairing approval is the **`approval` signature**, not the lookup. The
lookup only *names* the pending pairing: the server saw it the moment the old
machine parked the blob, and so does anyone who can read the database, so it
authorizes nothing. The approval is made with the private half of the
code-derived approval keypair over

```text
"mfb-pairing-approve-v1\0" || lookup || "\0" || authKey
```

which binds the exact pairing *and* the exact auth key being enrolled: a relay
can neither forge it without the 125-bit code nor re-point an honest machine's
approval at a key of its own.[[repository/src/crypto.rs:pairing_approval_message]]

The server verifies the proof (before consuming the blob, so a malformed
request cannot burn a pending pairing), then verifies the approval **inside
the consuming transaction** — a failed approval rolls back, so a caller
holding only the lookup can neither take the blob nor spend the honest
machine's single-use pairing (`400 pairing approval does not prove the pairing
code`). On success it consumes the blob (single use — the stored ciphertext is
destroyed as it is handed out), registers the new auth key on
the account, and returns
`{"owner", "blob", "salt", "authFingerprint"}`. The client decrypts with the
typed code (a wrong code fails the AEAD tag), cross-checks the ident keypair,
and writes all four key files — only when the received ident is the registry's current
one, which it read (`GET /idents/<owner>`) before spending the pairing. Any other ident
is refused with nothing written, so a link run the wrong way round (started on a machine
a rotation left behind) cannot overwrite a machine's current ident; the refusal names the
auth key the fetch registered, which no machine holds, for `mfb machine revoke`. A
re-link that replaces this machine's auth keypair names the previous auth key the same
way. The server cannot make either check: it never sees the blob's contents. An unknown, used, or expired lookup yields
`400 unknown, used, or expired pairing code`.[[repository/src/client/identity.rs:link_fetch]][[repository/src/store/accounts.rs:take_pairing_blob]]

After a link the new machine is an equal: it opens its own sessions and runs
the full build/sign/publish path with no involvement from the old machine.

## Auth-Key Revocation — `/machines/revoke`

Backs `mfb machine revoke <owner> <auth-fingerprint>` (lost
machine). Authority is the **ident key alone** — an auth session must not
suffice (a thief with a stolen laptop has one), and no session is required (a
lapsed session must not block a revocation). Two round trips:

1. `POST /machines/revoke/challenge` `{"owner": "alice"}` → a standard
   `ChallengeResponse` issued against the owner's **ident**
   key.[[repository/src/store/accounts.rs:create_ident_challenge]]
2. `POST /machines/revoke`:[[repository/src/server/accounts.rs:revoke_machine]]

```json
{
  "challengeId": "<from step 1>",
  "authFingerprint": "<hex fingerprint of the key being revoked>",
  "identSignature": "<base64url signature over revocation_message>"
}
```

The signed bytes bind the challenge **and** the fingerprint being revoked, so
a signature can neither be replayed nor redirected at a different machine's
key:

```text
"mfb-repo-revoke-v1\0" || challengeId || "\0" || nonce || "\0" || authFingerprint
```

[[repository/src/crypto.rs:revocation_message]]

On success the key's status flips to `revoked` and **every session opened
with it is closed** in the same transaction: the revoked machine can no longer
log in (`mismatched local key fingerprint` at challenge time), and its
existing session tokens fail with `unknown session token`. Response:
`{"owner", "authFingerprint", "revoked": true}`. A fingerprint that names no
current auth key yields `400`.[[repository/src/store/accounts.rs:revoke_auth_key]]

## Install Path — `/index` and `/blob`

The install path makes a published package retrievable. `mfb pkg
add <owner>#<package>[@version]` resolves the index, pins the ident, downloads
the blob, and runs the verification chain — nothing is installed
until every link verifies.[[src/cli/pkg/add.rs:add_package_from_registry]]

### Package Index — `GET /index/<owner>#<package>`

The `#` is percent-encoded (`%23`) in the request path. Returns the published
version list plus the owner's current ident key and a **server-signed name
binding**, so a first `add` pins the ident against a registry-authenticated
anchor rather than a bare field. An unknown owner or malformed ident yields
`400`.[[repository/src/server/browse.rs:package_index]]

The index lists **every** release with its `abiIndex` and releases are never
removed, so its size only grows, and a client reads it through the 1 MiB JSON
cap above. `/publish` therefore refuses a release that would make the package's
index larger than that cap, with `400` and a message naming the ident, version,
the resulting size and the byte limit (`... would make the package index N
bytes, over the 1048576-byte limit clients read`); nothing is committed or
logged for a refused release. The size it checks is the size of the index
response itself with the new release appended, serialised as the endpoint
serialises it, and publishes are serialised so two concurrent publishes cannot
each fit and together cross the cap. Growth that is not a publish (a release
state change, which can lengthen a `state` string, or an ownership transfer)
is not bounded by this check.[[repository/src/server/index.rs:ensure_index_stays_readable]][[repository/src/server/index.rs:assemble_index]][[repository/src/server/wire.rs:MAX_JSON_RESPONSE_BYTES]]

```json
{
  "ident": "alice#toolbox",
  "owner": "alice",
  "identKey": "ed25519:<base64url current ident public key>",
  "identFingerprint": "<hex>",
  "nameBindingSignature": "<base64url server signature>",
  "serverFingerprint": "<hex>",
  "versions": [
    { "version": "1.2.3", "hash": "<hex>", "publishedAt": 1700000000,
      "state": "available", "abiIndex": {},
      "logEntry": { "index": 7, "leafHash": "<hex>" },
      "publisher": { "owner": "alice", "identFingerprint": "<hex>|null" },
      "epoch": 0 }
  ],
  "transfers": [
    { "sequence": 0, "fromOwner": "alice", "fromIdentKey": "ed25519:<base64url>|null",
      "toOwner": "bob", "toIdentKey": "ed25519:<base64url>|null",
      "releaseDigest": "<hex>|null",
      "offerSignature": "<base64url>|null", "acceptSignature": "<base64url>|null",
      "offeredAt": 1700000000, "acceptedAt": 1700000100,
      "toBinding": { "owner": "bob", "identKey": "ed25519:<base64url>",
                     "identFingerprint": "<hex>", "nameBindingSignature": "<base64url>" } }
  ]
}
```

The top-level `owner`, `identKey`, `identFingerprint` and `nameBindingSignature`
always describe the ident-**prefix** owner, whether or not the package has since
been transferred. Ownership after a transfer is carried by `transfers`, the
package's accepted transfers oldest first: link `k` moves the package from its
`k`-th owner to the next, and the current owner is the last link's `toOwner` (or
the top-level `owner` when `transfers` is empty).
[[repository/src/server/browse.rs:package_index]][[repository/src/server/wire.rs:TransferLink]]

- `offerSignature` is the from-owner's signature under `fromIdentKey`, and
  `acceptSignature` the to-owner's under `toIdentKey`, both over the v2 transfer
  messages on `(ident, sequence, fromOwner, fingerprint(fromIdentKey), toOwner,
  releaseDigest)` described under Ownership transfer below.
- `toBinding` is the to-owner's **current** ident key under a fresh server name
  binding (the same `mfb-repo-name-binding-v1` message as the top-level binding),
  so an intermediate owner's newest key is server-authenticated without a second,
  unsigned `GET /idents/<owner>` fetch.
- A link whose keys, `releaseDigest` and both signatures are `null` is a
  **legacy link**: a transfer accepted before the registry recorded signed
  transfers, replayed from the transparency log with its real owners, position
  and timestamps. Nothing about it can be authenticated.

Each version carries `publisher` (the owner who published it; its
`identFingerprint` is `null` for a release published before the registry
recorded publisher keys) and `epoch`, the number of accepted transfers before it
was published.[[repository/src/store/versions.rs:list_package_versions]] All three fields are
additive: a response from an older registry omits them, which reads as no
transfers, publisher unknown, epoch `0` — what such a registry's data means. A
client that ignores them keeps verifying untransferred packages and pre-transfer
releases exactly as before; a transferred package's post-transfer release fails
its prefix-owner pin check, never silently passes.

The name binding is a server signature over `"mfb-repo-name-binding-v1\0" ||
owner || "\0" || identFingerprint` (signing domain
`mfb-repo-name-binding-v1`).[[repository/src/crypto.rs:name_binding_message]]
The client verifies it under the pinned `server.pub`, cross-checks that
`identFingerprint` is the fingerprint of `identKey`, and only then trusts the
key as the anchor to pin.[[repository/src/client/packages.rs:fetch_index]] `abiIndex` is
a per-symbol ABI hash map parsed from the payload and stored at publish; absent
or unreadable ABI data produces `{}`. Release states are described below.
[[repository/src/abi.rs:abi_index_json]] There are **no** key-rotation/window fields: one-off
signing keys have no status.

The client picks the requested version (any non-`blocked`/`legal-tombstoned`
state) or, for a floating add, the highest version (the order of
`mfb spec tooling lockfile`, not the latest publication) whose state is
`available` or `deprecated`.[[src/cli/pkg/add.rs:select_index_version]]

**Transfer-chain verification.** Before a client pins or locks a release's
`identKey` it verifies that key for the release's publisher, from an anchor:
the project's pinned key, or — on a first `pkg add` or for a newly declared
indirect dependency — the index's own name binding (trust on first use).
[[repository/src/trust.rs:verify_release]]

- **Links.** Link `k` must say `sequence` `k`. A legacy link ends the walk
  before anything about it is read. Otherwise its `fromOwner` is the package's
  `k`-th owner, its `toBinding` verifies under the pinned server key and names
  its `toOwner`, its `toIdentKey` reaches that bound key along the recipient's
  signed rotation chain (`GET /idents/<owner>`), both signatures verify over the
  v2 terms, and the served versions whose `epoch` is at most `k` hash to its
  `releaseDigest` — so a release cannot be withheld, added or re-dated.
- **Tenures.** Each owner's keys while holding the package run, along their
  rotation chain, from the key they accepted it with (no lower bound for the
  origin) to the key they offered it away with (for the last verified owner,
  their bound current key); the accept key must reach the offer key.
- **Anchor.** A pinned key must lie in some owner's tenure; the first such
  tenure is chosen. That owner's keys forward from the pin are trusted, every
  later owner's tenure is trusted through the signed links, and releases from
  before the pinned tenure are trusted through the release digest the link into
  it signs. On first use the origin owner's offer key must be an ancestor of
  its bound key, and its tenure is trusted.
- **Release.** `publisher.owner` must be the header `author` and the owner of
  the release's `epoch`, and the header `identKey` must be trusted for that
  owner (or covered by the digest). An `epoch` past the served links is
  refused. Past a legacy link only the origin (prefix) owner's releases are
  accepted, under the anchor alone — the prefix-owner trust every client applied
  before transfers were signed.

A refusal is `PACKAGE_IDENT_KEY_UNTRUSTED`, or `PACKAGE_IDENT_REANCHORED` for a
pinned key on no owner's chain. The pin written by `pkg add` and the key locked
by the resolver are the verified header key of the release they select; when it
differs from the project's pin, the resolver rewrites the pin and prints the
rotation or transfer notice.[[src/cli/pkg/add.rs:verify_registry_release]][[src/cli/resolve/mod.rs:resolve]]

### Blob — `GET`/`HEAD`/`PUT /blob/<hash>`

Blobs are content-addressed by SHA-256 and come in two **kinds**, which select
the stored object's name so an operator listing the datapath sees honest
filenames:

| kind | stored as | holds |
| --- | --- | --- |
| `package` | `<hash>.mfp` | a published package artifact |
| `native` | `<hash>.bin` | one vendored native library file |

The kind is recorded in `package_blobs.kind` (defaulting to `package`, so blobs
predating the column need no migration), and `GET`/`HEAD` learn it from that
primary-key lookup — which also lets an unknown hash `404` without touching the
storage backend. Both kinds are served by the *same* `GET` path with the same
shape.[[repository/src/blobstore.rs:BlobKind]]

Serves the content-addressed blob with immutable, long-cache
headers (`Cache-Control: public, max-age=31536000, immutable`). The hash must be
64 lowercase hex characters (else `400`); an absent blob is `404`. With the
local backend the server reads the bytes, recomputing the SHA-256 and refusing
to serve it if it does not match the hash (`500`, blob-store corruption
defense). With the S3 backend the server instead answers `302` with a `Location`
of a short-lived presigned URL (`Cache-Control: no-store`), so the bytes never
transit the app server and the bucket can stay private; the corruption re-check
moves to the client. Either way the client independently re-checks the
downloaded bytes against the requested
hash.[[repository/src/server/blobs.rs:package_blob]][[repository/src/client/packages.rs:fetch_blob]][[repository/src/blobstore.rs:BlobStore]]

The publish path stages the blob, commits the `package_versions` row, and then
promotes it. A failed database transaction calls the backend abort operation.
A promotion failure returns an error after the row has committed; database and
blob storage are not one atomic transaction. The local backend stages to a
temp file and promotes with an atomic rename; the S3 backend PUTs the immutable
content-addressed object (unreachable until the committed index row exposes its
hash) and deletes it on
failure.[[repository/src/server/publish.rs:publish_package]][[repository/src/blobstore.rs:BlobStore]]

#### `HEAD /blob/<hash>` — the dedup probe

`200` if a servable blob exists, `404` otherwise; no body and no auth. It
discloses only whether a content hash the caller **already possesses** is
present — exactly what `GET` already reveals — and the design already relies on
hashes being unguessable. A publisher uses it to skip re-uploading an unchanged
library on every version bump.[[repository/src/server/blobs.rs:head_blob]]

#### `PUT /blob/<hash>` — uploading a vendored native library

Stores raw native-library bytes as a `native` (`<hash>.bin`) blob.

- **Auth — the one header-borne credential.** Every other authenticated route
  carries its session JWT in a `sessionToken` **body field**, which a raw-body
  `PUT` cannot do. This route alone takes `Authorization: Bearer <token>`,
  verified with the same session check (`exp` *and* a live `jti` session row).
  This is a deliberate, documented exception to the body-field convention, not
  an oversight.
- **Body.** Raw bytes, `application/octet-stream`, subject to the shared 64 MiB
  body cap (`413` above it). Raw bytes lift the effective ceiling from ~48 MiB
  (base64) to a full 64 MiB. Streaming and presigned `PUT` are deliberately not
  offered: the upload is proxied so the server can verify the hash before the
  bytes land.
- **Verification before storage.** The server computes `sha256(body)`; if it
  does not equal the `<hash>` in the path it answers `400` and stores
  **nothing**. The store is content-addressed, so this is the invariant that
  keeps it honest.
- **Idempotent.** An already-present blob answers `200` without re-staging; a
  fresh store answers `201`. Racing uploads of identical bytes are harmless.
- **Ordering.** stage → `package_blobs` row → promote, aborting on failure —
  the same protocol publish uses, preserving the "no servable orphan"
  invariant.
- **Rate limited** per owner, alongside the `/validate` and `/publish` caps. A
  blob accepted here is not referenced by anything until a publish names it, so
  without a cap an authenticated publisher could fill the datapath faster than
  an operator could sweep it. Reclaiming what an abandoned upload leaves behind
  is [`mfb-repo gc`](#blob-garbage-collection--mfb-repo-gc-operator-action),
  which runs on demand and never automatically.[[repository/src/server/blobs.rs:put_blob]]

#### Publish refuses a dangling vendor hash

A package's section-10 `NATIVE_LIBRARY_TABLE` names each vendored library by
SHA-256. `/validate` and `/publish` parse that table and require **every**
`vendor` locator's blob to already exist; a missing one is reported as a
validation diagnostic and the publish is refused (`400`), naming the hash, the
logical library, and the source filename. Combined with the client uploading
blobs **before** the `.mfp`, this makes "a published package never references a
blob that does not exist" a guarantee rather than a convention.

The registry needs no new trust to do this: section 10 lives inside the payload
that `packageBinaryHash` welds to the package signature, so the vendor hashes
are transitively authenticated and a blob fetched by one of them needs only to
be re-hashed — the same argument the registry already makes for the ABI index.
The publish transaction also records the version→blob edges in
`package_version_blobs`; those edges are what
[`mfb-repo gc`](#blob-garbage-collection--mfb-repo-gc-operator-action) reads to
tell a vendored library that is still in use from one an abandoned upload left
behind.[[repository/src/abi.rs:parse_vendor_blobs]][[repository/src/server/publish.rs:validate_package_request]]

Section 10 is bounded before any of that work happens: a table declaring more
than **1024 entries** or more than **4096 locators in total** is rejected as
malformed, and the existence probes run over the *distinct* hashes rather than
once per locator. Both counts are raw `u32`s in an attacker-supplied payload and
each probe is a blob-store round trip (a `head_object` on the hosted backend), so
without those bounds a single `/validate` or `/publish` from any self-registered
owner could fan out to roughly a million backend operations. The limits sit far
above any real table — one entry per logical library, one locator per supported
platform triple.[[repository/src/abi.rs:read_native_vendor_locators]]

### Vendor blobs on install

A binding that vendors native libraries carries only their **hashes** in its
`.mfp`, never their bytes. After `pkg add`/`pkg install` has fetched and fully
verified the `.mfp` — and therefore trusts section 10 — it downloads every
`vendor` blob the table names via the same `GET /blob/<hash>`, which re-hashes
the bytes against the content address before returning them.

Files land at **`<project>/packages/<name>.vendor/<source>`**, one directory per
package, written with the same stage-verify-rename discipline as the `.mfp`
itself (an exclusively created `.part` file, then a rename — so a pre-planted
symlink at the destination is replaced, never written through). This is
deliberately *not* `<project>/vendor/`, which belongs to the consumer's own
`libraries` section and must never be overwritten by an imported package, and
deliberately per-package, because two packages may each vendor a same-named file
with different bytes.

`source` arrives from the `.mfp` and is untrusted: it is re-validated as a bare
filename (no separators, no `..`, no NUL) before it becomes a path. A blob the
registry does not have is `PACKAGE_VENDOR_BLOB_MISSING` (`6-605-0010`); one whose
bytes do not match the signed table is `PACKAGE_VENDOR_BLOB_HASH_MISMATCH`
(`6-605-0011`). Either is fatal. The helper installs each file separately; this is not an atomic
installation of the entire vendor directory. Every vendor source filename in the
signed table, for every target, is placed with hash-verified bytes. Each distinct
hash is fetched once. A later source name with an already-fetched hash is copied
from the first file that hash produced, so identical bytes never suppress a
required destination. A source name the table maps to two different hashes is
refused.

A `pkg add file://…` is a local copy with no registry to fetch from, so a package
that vendors native libraries is refused outright rather than installed in a
silently unusable state.[[src/cli/pkg/add.rs:install_vendor_blobs]]

### Blob garbage collection — `mfb-repo gc` (operator action)

```
mfb-repo gc --dbpath <db> --datapath <data> [--s3-endpoint <url>]
            [--grace-hours <n>] [--delete] [--json]
```

The default is a dry run; `--delete` removes candidates. The periodic auth
reaper never collects package content. Candidates are rows in `package_blobs`
older than the grace period (default 24 hours) and absent from this reachable
set, recomputed on each run:

```sql
SELECT hash FROM package_versions UNION SELECT hash FROM package_version_blobs;
```

Package artifacts and vendor blobs are both protected, including references
from yanked versions. `--grace-hours` must be positive and convertible to
seconds without overflow. The grace period is age-based, not a lock or lease
against concurrent publishers.
[[repository/src/gc.rs:run]][[repository/src/gc.rs:grace_seconds]][[repository/src/store/blobs.rs:unreachable_blobs]]

Deletion removes the database row first and the backing object second. The row
is removed in the same `BEGIN IMMEDIATE` write transaction that re-checks
reachability, so a publish that lands during the sweep either commits its
`package_version_blobs` edge first (the blob is then skipped and reported) or
finds the row gone and is refused; a referenced blob's object is never deleted.
A failure to delete the object puts the row back, so a later run collects it
again. A crash after the row commit and before the object delete leaves an
object with no row, which is outside the candidate set: a disk leak, never a
dangling reference. Files without `package_blobs` rows are outside the
candidate set.
[[repository/src/gc.rs:run]][[repository/src/store/blobs.rs:forget_unreferenced_blob]][[repository/src/blobstore.rs:BlobStore]]

The report obtains sizes from local file metadata or S3 `head_object` calls.
`--json` also measures reachable blobs. Per-blob failures are reported while
other candidates continue, and make the command exit nonzero. Both local and
S3 blob backends are supported; the metadata database remains local.
[[repository/src/gc.rs:run]][[repository/src/main.rs:parse_gc_args]]

### Metadata backfill — `mfb-repo backfill-metadata` (operator action)

```
mfb-repo backfill-metadata --dbpath <db> --datapath <data> [--s3-endpoint <url>]
```

Re-parses stored artifacts to populate `author`, `url`, `description`, native
targets, and missing documentation rows. Author and URL come from the payload
MANIFEST, description from section 18, targets from section 10, and documentation
from decodable section 17. No package bytes are rewritten.
[[repository/src/backfill.rs:run]]

Per-version metadata replacement deletes and reinserts target rows in one
transaction; rerunning produces the same values. Documentation is inserted
only where missing, with separate `docs_filled` and `docs_unparseable` counts.
An absent description or documentation section is normal. A header/MANIFEST
author or URL disagreement is counted as a mismatch and leaves that version
untouched.
[[repository/src/store/versions.rs:replace_version_metadata]][[repository/src/backfill.rs:BackfillReport]]

Missing or unparseable artifacts are counted and skipped. Malformed documentation
is reported separately. Any skips make the command exit nonzero. Backend and
database errors propagated from the sweep abort it. An S3 presigned redirect
is counted as missing rather than downloaded, so the command does not backfill
S3-hosted artifacts.
[[repository/src/backfill.rs:run]][[repository/src/backfill.rs:skipped]]

## Release States — `POST /release-state`

A maintainer moves a published version between release states.
A state is registry metadata *about* a version — the blob and its signatures are
never touched. The maintainer states are `available`, `deprecated`, and
`yanked`; `blocked` and `legal-tombstoned` are registry-operator states and are
refused here.[[repository/src/server/governance.rs:release_state]]

```json
{
  "owner": "alice",
  "ident": "alice#toolbox",
  "version": "1.2.3",
  "state": "deprecated",
  "sessionToken": "<JWT>",
  "identSignature": "<base64url ident signature>"
}
```

Authority is the **ident key**: an auth session alone can never change a
release state. The request carries both a live session (the machine is logged
in) and an ident signature over `release_state_message(ident, version, state)`
(signing domain `mfb-repo-release-state-v1`), verified under the owner's current
ident key. The change updates the version's state, records the transition with a
timestamp, and appends one `release-state` entry to the transparency log — all
in one transaction. The response echoes `{ident, version, state, logEntry}`.

`GET /index` serves the current state per version. Resolution eligibility
: `available`/`deprecated` are install-eligible, `yanked` is
selectable only by an exact pin, and `blocked`/`legal-tombstoned` are excluded
entirely.[[src/cli/resolve/mod.rs:select_node]][[src/cli/pkg/add.rs:select_index_version]]

## Accounts — Orgs, Publish Tokens, Transfers

The accounts surface obeys two invariants: **publishing always
requires the ident key** (no feature creates a credential that can publish
without it), and **every account mutation is ident-authorized and logged** — an
auth session alone may read and request attestations, never change account
state. Each endpoint below carries a live session (liveness) *and* an ident
signature (authority).

**Orgs.** An org is an account with its own ident keypair; its ident is shared
among member machines via the machine-link flow, so an org package's proof is
org-ident-signed. `POST /orgs/members` grants or removes a member role
(`owner`/`admin`/`publisher`), authorized by the grantor's ident signature over
`org_role_message(org, member, role)`. The grantor must be the org itself (the
bootstrap grant) or an existing owner/admin member; the role is
logged.[[repository/src/server/governance.rs:org_members]]

**Publish tokens.** A token is a **scoped auth key** — a CI credential that is a
linked machine whose auth key is scoped and short-lived. `POST /tokens` issues
one (owner-ident-signed), registering an auth key plus a `scope`
(`<owner>#<package>` or `<owner>#*`) and TTL. At `/signing` the token may request
attestations **only within its scope and only until it expires**. A wildcard
scope `<owner>#*` covers every package that owner governs — its stored owner,
so after a transfer the recipient's wildcard covers the transferred package and
the former owner's no longer does — and, for a not-yet-published ident, the
`owner#` prefix. An exact scope names one ident, and only that package's stored
owner (or, before its first publish, its prefix owner) may issue it.
[[repository/src/server/auth.rs:scope_permits]][[repository/src/server/auth.rs:governing_owner]]
A token can never
bypass the ident-proof requirement (the CI box still needs the org/owner ident
to sign the package proof). `POST /tokens/revoke` revokes it and closes its
sessions. Issue, use (via the log), and revoke are all
logged.[[repository/src/server/governance.rs:issue_token]][[repository/src/store/governance.rs:publish_token_for_key]]

**Ownership transfer.** Two-sided, and both halves sign the same **terms**:
`(ident, sequence, fromOwner, fromIdentFingerprint, toOwner, releaseDigest)`.

- `sequence` is the number of accepted transfers of the ident before this one
  (decimal ASCII in the signed bytes), so a recorded link cannot be replayed at
  another position in the chain.
- `fromOwner` / `toOwner` are the registered display names; `fromIdentFingerprint`
  is the offering owner's current ident key.
- `releaseDigest` is the hex SHA-256 of `version || "\0" || hash || "\n"`
  concatenated over **every** version of the ident (all states), sorted by
  `(version, hash)`.[[repository/src/crypto.rs:release_digest]]

`POST /packages/transfer/offer` is made by the package's **current** (stored)
owner, which after a transfer is no longer the ident prefix; any other session
owner is refused with `offering owner does not currently own the package; it is
owned by <owner>`. The offerer's ident signs `"mfb-repo-transfer-offer-v2\0"`
followed by the six terms separated by `"\0"`. `POST /packages/transfer/accept`
is signed by the recipient's ident over `"mfb-repo-transfer-accept-v2\0"` and
the same six terms.[[repository/src/crypto.rs:transfer_offer_message_v2]] A client
computes the terms from `/index`: `sequence` is `transfers.len()`, the digest
covers `versions[]`, and the current owner and key come from the last link's
`toBinding` (or the top-level binding).[[repository/src/client/governance.rs:transfer_offer]]

The registry recomputes the terms and verifies each signature inside the writing
transaction.[[repository/src/store/governance.rs:create_transfer_offer]][[repository/src/store/governance.rs:accept_transfer]]

- An offer or accept whose terms no longer match — another transfer or a
  release landed in between, or the offerer rotated their ident — is refused
  with `transfer terms are stale (sequence/releases changed); re-run the offer`.
- An offer pending since before signed transfers carries no terms and is refused
  at accept with `this offer predates signed transfers; the owner must re-offer`.
- A signature over the pre-v2 messages is refused as an invalid ident signature.
- An offer is only acceptable while its offerer still owns the package.

An accepted transfer appends one row to the package's transfer history,
re-binds the package to the recipient, and logs the acceptance with its
`sequence`. The history is append-only: the database aborts any `UPDATE` or
`DELETE` of it. Each published version records its publisher, the publisher's
ident key, and its epoch (the history length at publish time).
[[repository/src/store/schema.rs:migrate]][[repository/src/store/versions.rs:publish_package_version]]
Transfers accepted before signed transfers existed are replayed into the history
from the transparency log when the registry database is migrated, as unsigned
legacy links with their real positions and owners, and each release's epoch is
recovered the same way. A log that does not end at the package's stored owner
stops the migration with `transfer log for <ident> ends at <owner> but the
package is owned by <owner>`.[[repository/src/store/schema.rs:backfill_legacy_transfers]]

A transfer's recipient publishes subsequent versions under the unchanged
package ident: `/signing`, `/release-state`, `/validate` and `/publish`
authorize the package's stored owner, `mfb build --sign` signs a declared ident
whatever owner its prefix names, and clients accept the recipient's releases
only through the signed transfer chain (Install Path). Releases published before
the transfer keep verifying under their original publisher keys, and no package
bytes or signatures change.
[[repository/src/server/auth.rs:require_package_owner]][[repository/src/server/publish.rs:validate_package_request]][[repository/src/server/browse.rs:package_index]][[src/cli/build/signing.rs:signing_ident]][[repository/src/store/governance.rs:accept_transfer]]

## Signed Metadata — `/root.json`, `/snapshot.json`, `/timestamp.json`

A TUF-like signed-metadata layer sits on top of the
pinned-server-key anchor. An **offline root key** delegates three online keys —
the server (attestation) key, a snapshot key, and a timestamp key — so the
client can verify metadata freshness and delegated keys against the root.
The signed-metadata contract requires the index used for resolution to be bound
to authenticated metadata, including its version set and release states.

**Current implementation deviation:** the client does not bind a fetched
`/index` version array to the signed `indexHash`; it therefore cannot establish
index completeness or reject version withholding using this layer. Each endpoint returns the exact
signed JSON string plus a signature the client verifies over those
bytes.[[repository/src/server/metadata.rs:root_metadata]]

`root.json` (root-signed, domain `mfb-repo-root-v1`): `{type, registryId,
version, expires, serverKey, snapshotKey, timestampKey}`. The root private key
is generated by an **operator ceremony**, returned to that process, and not
persisted in the registry database:
`mfb-repo init-root --dbpath <db> --datapath <data> --registry-id <id>
[--expires-days <n>]` generates the root + online keys, signs `root.json`, and
prints the root private key for the operator to store offline. The stored `server.pub` pin must equal the root-delegated server key; root
verification does not silently replace it.[[repository/src/store/transparency.rs:init_registry_root]][[repository/src/main.rs:parse_init_root_args]]

**Root lifecycle.** `init-root` is *one-time*: it refuses to run against a
registry that already has a root of trust, because overwriting it would swap the
anchor every pinned client verifies against — from the client's side
indistinguishable from a takeover. There are two distinct successor ceremonies,
and both append a transparency-log entry (`root-init`, `root-renew`,
`root-reanchor`) so a root change is auditable:

- **Renewal** — `mfb-repo renew-root … --root-key-file <path>` re-signs
  `root.json` with a bumped `version`, a fresh `expires`, and freshly generated
  online snapshot/timestamp keys, **under the same offline root key**, which the
  operator supplies from offline storage (a file, never an argument, so it does
  not enter the process table) and which is still never persisted. Possession of
  the offline root key *is* the authentication of the transition; the anchor —
  and therefore the pinned fingerprint — does not change, so an already-pinned
  client verifies the renewed chain with no out-of-band step. A key that is not
  the configured root, or a registry id that is not the configured one, is
  refused without touching any stored
  field.[[repository/src/store/transparency.rs:renew_registry_root]] The client pins the
  highest `root.json` version it has verified (`root-version`, beside
  `snapshot-version`) and refuses a lower one, so a retired root — still signed
  by the pinned key and not yet expired — cannot be replayed to resurrect the
  online keys a renewal retired.[[repository/src/client/registry_trust.rs:verify_registry_metadata]]
- **Re-anchor** — `mfb-repo reanchor-root …` mints a new offline root key and
  replaces the anchor. It exists only for a **lost** root key and mirrors the
  ident `reanchor` ceremony: every client that pinned the old fingerprint fails
  hard until it re-pins out of band, which is why it is a separate, explicitly
  selected mode rather than something a repeated `init-root` does silently.
  Rotating to a new root key **while the old one is still available** is not
  supported — there is no old-root-signed successor document in this protocol
  version.[[repository/src/store/transparency.rs:reanchor_registry_root]]

`snapshot.json` expires seven days after generation. It is snapshot-signed, `mfb-repo-snapshot-v1`: `{type, registryId,
version, expires, indexHash, checkpoint:{size, rootHash}}`, where `indexHash` is
a canonical hash of every served `(ident, version, hash, state)` tuple and the
version is the transparency-log size (monotonic).

`timestamp.json` expires one day after generation. It is timestamp-signed, `mfb-repo-timestamp-v1`: `{type,
registryId, version, expires, snapshotVersion, indexHash}` — short-lived,
generated on demand, pinning the current snapshot version + index hash.
[[repository/src/server/metadata.rs:snapshot_metadata]][[repository/src/server/metadata.rs:timestamp_metadata]]

`mfb repo trust <registry-id> <root-fingerprint>` pins the registry id + root
fingerprint, fetches all three documents, and verifies the chain: the root key
matches the pinned fingerprint; every signature verifies under its delegated
key; the registry id matches; nothing is expired; the timestamp and snapshot
agree on version + index hash; the version has not rolled back below the pinned
one; and the fetched/pinned server key **is** the root-delegated server key. Once a
root is pinned, `mfb pkg add`/`install` re-verify the chain (and advance the
pinned snapshot version) before trusting the index — the layer is opt-in on top
of the pinned-server-key anchor. `verify_pinned_metadata` stores the verified
root and snapshot versions but does not compare the delegated `index_hash`
with an index response. [[repository/src/client/registry_trust.rs:verify_registry_metadata]][[repository/src/client/registry_trust.rs:verify_pinned_metadata]]

## Package Artifact Requests

`/validate` and `/publish` share one request body, `PackageArtifactRequest`,
built from a `PackageArtifact` plus the session token. The `artifact` is the
whole `.mfp` file base64url-encoded.[[repository/src/client/packages.rs:package_request]][[repository/src/server/wire.rs:PackageArtifactRequest]]

```json
{
  "ident": "alice#mypkg",
  "version": "1.2.3",
  "artifact": "<base64url .mfp bytes>",
  "contentHash": "<hex>",
  "identFingerprint": "<hex>",
  "signingFingerprint": "<hex>",
  "sessionToken": "<JWT>"
}
```

### `/validate`

Returns `ValidatePackageResponse`:[[repository/src/server/wire.rs:ValidatePackageResponse]]

```json
{
  "valid": true,
  "contentHash": "<hex>",
  "abiIndex": {},
  "diagnostics": []
}
```

The server verifies the session token, base64url-decodes and parses the `.mfp`
(container v1.0, hard), recomputes the content hash, and accumulates
`diagnostics`. `valid` is true iff `diagnostics` is empty. An artifact that
fails `.mfp` parsing is reported the same way — `200` with `valid: false`, an
**empty** `contentHash`, and the parse error as the sole diagnostic — not as an
HTTP error.

The checks run in the order, each with a distinct diagnostic:

0. Wire integrity — request `contentHash`/`ident`/`version` match the parsed
   package, and request `identFingerprint`/`signingFingerprint` match the
   fingerprints derived from the header keys.
1. Session/owner — the ident is `<owner>#<package>`. When the package already
   exists, the session owner must be its **stored** owner (`session owner is not
   the package's current owner`), which after a transfer is no longer the ident
   prefix; for a first publish the session owner (case-folded) must match the
   ident's `owner#` prefix (`session owner does not match package ident owner`),
   and an unregistered prefix owner stops validation (`package ident owner is
   not registered`). A package that moved through an unsigned legacy transfer
   (see Ownership transfer) accepts a release only from its origin (prefix)
   owner, because clients can verify no one else past that link (`package
   ownership moved before signed transfers, so clients cannot verify a release
   by a later owner`). The session's `owner_id`/`auth_fingerprint` still match
   one of the session owner's current auth keys; `author` matches the session
   owner's registered display name; the package is Ed25519-signed (unsigned
   packages can never be published).
2. The attestation verifies under the **server's own key** and its
   `repoFingerprint` is ours.
3. `attestation.ident`/`version` pin this exact package (an attestation cannot
   be reused for another package or version).
4. `attestation.signingFingerprint` equals the fingerprint of the header
   `signingKey` — the package is signed by the key the server was told about.
5. `attestation.identFingerprint` equals the fingerprint of the header
   `identKey`, and that fingerprint matches the server's **current**
   name↔ident binding of the publishing (session) owner (a stale attestation
   from before an ident rotation is refused; the client refetches and
   rebuilds).
6. The proof verifies under the header `identKey` and its
   `ident`/`version`/`identFingerprint`/`signingFingerprint` all match the
   header. Its `owner` — and the attestation's — must case-fold-equal the
   header `author`, the release's publisher, rather than the ident prefix, so a
   transferred package's recipient signs a verifiable release; the ident keeps
   its `<owner>#<package>` shape check.[[repository/src/package.rs:verify_proof]]
7. `packageBinaryHash` recomputes over the payload, and the package signature
   verifies under the header `signingKey` over the signed prefix.

The duplicate-version check follows signature verification, then vendor-blob
validation runs. The ABI index is parsed best-effort for the response. The
`ident@version` must not already be published.[[repository/src/server/publish.rs:validate_package_request]]

The forgery property this enforces: producing a package that
passes requires the ident private key (step 6) **and** a live authenticated
session (steps 2–5 — attestations are only issued to sessions). Either
credential alone fails a step.

### `/publish`

Returns `PublishPackageResponse`:[[repository/src/server/wire.rs:PublishPackageResponse]]

```json
{
  "ident": "alice#mypkg",
  "version": "1.2.3",
  "hash": "<hex>",
  "publishedAt": 1700000000,
  "state": "available",
  "blobStored": true,
  "logEntry": { "index": <n>, "leafHash": "<hex>" },
  "warnings": []
}
```

`state` is the constant `available` — the state recorded on the new
`package_versions` row.[[repository/src/store/versions.rs:publish_package_version]]

`/publish` re-runs the **full validation** internally first; if `valid` is false
it returns `400 package validation failed: <diagnostics joined by "; ">`. On
success it additionally enforces the per-owner version quota, refuses a release
that would push the package's `/index` past the client's 1 MiB cap (see Package
Index), and validates
header author/URL agreement with the payload MANIFEST before storing metadata.
It captures description and decodable documentation sections best-effort. It
then writes the artifact blob to `<hash>.mfp` (only if not already
present — `blobStored` reflects whether a new write occurred) and records the
package version.[[repository/src/server/publish.rs:publish_package]]

## `repo publish`: Validate-then-Publish

`mfb repo publish <owner_name> [path]` is a build-then-two-call sequence:[[src/cli/pkg/publish.rs:publish_package_project]]

1. Validate the package `project.json`; require kind `package`.
2. Build with `sign_owner` set and `CompileMode::Build` to produce the signed
   `<name>.mfp`.
3. Read and re-parse the `.mfp`; compute the content hash and assemble a
   `PackageArtifact` from the package metadata. Verify the registry checkpoint
   and its consistency with the pinned checkpoint before uploading blobs.
4. **Upload vendor blobs.** Read the `.mfp`'s section-10 table; for each
   `vendor` locator `HEAD /blob/<hash>` and, when absent, `PUT` the bytes of
   `<project root>/vendor/<source>`. The section-10 hash **is** the upload key,
   so the file is not re-hashed here — a second computation is a second chance
   to disagree. Distinct hashes are uploaded at most once, so a library shared
   across platforms or unchanged across versions transfers
   once.[[src/cli/pkg/publish.rs:upload_vendor_blobs]]
5. Call **`/validate`** (`client::validate_package`); print the report; abort
   with `package validation failed` if `valid` is false.
6. Call **`/publish`** (`client::publish_package`); print `Published
   <ident>@<version> as <hash>` and any warnings. Fetch a fresh checkpoint and
   verify inclusion of the published ident/version/content hash.

The client never publishes a package that did not validate; the server enforces
the same invariant independently by re-validating inside `/publish`.[[repository/src/client/packages.rs:validate_package]][[repository/src/client/packages.rs:publish_package]]

**Blobs go up before the `.mfp`, and come down after it.** Both directions
follow from the same fact: the `.mfp` is the only thing that names the blobs, so
it is the commit point. Publishing blobs first means a successful publish never
leaves a section-10 hash dangling (the registry enforces the converse); a
failure after the blobs but before the publish leaves unreferenced blobs —
garbage, not a broken package. On install the `.mfp` is fetched and **fully
verified** first, so section 10 is trusted before any hash in it is used;
fetching blobs first would mean acting on attacker-supplied hashes.

## See Also

* ./mfb spec package-manager signing — keypair generation, signing domains, and the package signature this protocol verifies
* ./mfb spec package-manager key-store — on-disk keypair and session-token storage (the rollback target and session source)
* ./mfb spec package-manager owner-names — owner-name grammar, validation sites, and case folding
* ./mfb spec package container-format — the `.mfp` bytes carried in `artifact` and parsed during validation
* ./mfb spec tooling cli-reference — `repo register`/`repo auth`/`repo publish` command surface and exit codes
* ./mfb spec tooling project-manifest — the `project.json` that `repo publish` reads before building
