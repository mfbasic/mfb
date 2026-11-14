# bug-1827: `POST /tokens` never validates the scope's package component against the registry charset, so `alice#../evil` (and any control-byte package part) is issued, stored, and permanently written to the transparency log

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Security (registry accepts/logs a name outside the REPO-17 charset; token-scope sibling of bug-952)

Status: Open
Regression Test: (proposed) `repository/src/store/tests/` — `issue_publish_token` rejects a scope whose package component fails `validate_registry_package_name` (e.g. `alice#../evil`, `alice#a\u{0}b`) before any row or log entry is written; a `<owner>#*` wildcard and a well-formed `<owner>#<pkg>` still succeed.

Found by: bug hunt 2026-11-11 (b8)

The spec defines a publish-token scope as `<owner>#<package>` or `<owner>#*`
(`mfb spec package-manager repository-protocol`, "Publish tokens"). The issue path validates
neither half against a charset. `issue_token` only checks that the scope *owner* folds to the
issuing owner (`scope_owner_matches` / `package_owner`), and `Store::issue_publish_token`
only checks `scope.is_empty() || scope.len() > 255`. Nothing runs `validate_registry_package_name`
(or `validate_ident`) on the package component, so any bytes after the `#` are accepted,
persisted to `publish_tokens.scope`, and appended to the append-only transparency log under
the `token-issue` kind.

This is the same class the registry already treats as a bug on a sibling route: bug-952
(`/signing` signs and permanently logs attestations for idents/versions the REPO-17 charset
forbids) and bug-954/947 (owner-prefix case). The token-issue route is a distinct code path
(`repository/src/server/governance.rs:issue_token` →
`repository/src/store/governance.rs:issue_publish_token`) with no shared name validator, so it
escaped that hardening.

Consequence is bounded but real: the malformed scope is **permanent** (the transparency log
is append-only, by design), it pollutes an auditable security record with a name the protocol
says cannot exist, and an exact malformed scope is a token that can never authorize anything
(`scope_permits` requires `scope == ident`, and no `validate_ident`-passing ident can equal
`alice#../evil`) — a credential the registry minted, logged, and counts against the owner, that
is dead on arrival. (The JSON log value is escaped by `serde_json::to_string` in `json_value`,
so this is not log *injection*; it is an unvalidated name being recorded.)

**The single correct behavior a fix produces:** `issue_publish_token` validates the scope's
package component with `validate_registry_package_name` (and `*` as the sole wildcard), and the
owner component with `validate_owner_name`, before writing any row or log entry — the same
charset the publish choke point (`publish_package_version` →
`validate_ident`/`validate_version`) already enforces — rejecting `alice#../evil` with a clear
error and exit non-zero.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64). A local
`mfb-repo` server (never the real registry), owner `alice` registered and authenticated:

```
$ MFB_REPO_URL=$URL MFB_HOME=$HOME mfb token issue alice 'alice#../evil' 3600
Issued publish token 1b043c8b…6901006 for alice (scope alice#../evil, expires 1794523257)
Token PRIVATE key (deploy to CI as the auth key): jTxID-Z6…

$ sqlite3 srv.db "SELECT scope FROM publish_tokens;"
alice#*
alice#../evil

$ sqlite3 srv.db "SELECT payload FROM log_entries WHERE kind='token-issue';"
{"owner":"alice","tokenFingerprint":"d719…","scope":"alice#*"}
{"owner":"alice","tokenFingerprint":"1b04…","scope":"alice#../evil"}
```

Expected: `token issue alice 'alice#../evil' 3600` is refused ("token scope package name is
invalid" or similar), exit non-zero, with no `publish_tokens` row and no `token-issue` log
entry written. (`alice#*` and a well-formed `alice#widget` scope still succeed.)

References:

- `repository/src/store/governance.rs:issue_publish_token` — length-only scope check
  (`scope.is_empty() || scope.len() > 255`); no charset validation.
- `repository/src/server/governance.rs:issue_token` — validates only the scope *owner*
  (`scope_owner_matches` / `package_owner`), never the package component.
- `repository/src/validation.rs` re-exports `validate_registry_package_name` /
  `validate_version` / `validate_ident`; `repository/src/store/versions.rs:346` shows the
  publish path funnels through `validate_ident`/`validate_version`, the charset this route omits.
- `mfb spec package-manager repository-protocol`, "Publish tokens": a scope is
  "(`<owner>#<package>` or `<owner>#*`)".
- Sibling, same class: bug-952 (`/signing` charset), bug-954/947 (owner-prefix case).
