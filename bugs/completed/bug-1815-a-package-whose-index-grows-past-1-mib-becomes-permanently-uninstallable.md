# bug-1815: a package whose `/index` response grows past the client's 1 MiB JSON cap becomes permanently uninstallable — about 11,500 exported-symbol × release pairs (100 exports × ~115 releases) and every `pkg add`/`pkg update` of it fails

> **Cause (coordinator, phase 45).** `fetch_index` reads through `MAX_JSON_BYTES` (1 MiB) while `package_index` serialises every version with its stored ABI map, unbounded, and `publish_package` never checks the resulting size, so a release can make its package uninstallable. Fix (minimum the doc allows): `publish_package` refuses a release that would push the index past the client cap, with a diagnostic naming the limit, using the same size the index endpoint serialises (one computation, not a second estimate).

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (availability; no recovery path)

Status: Fixed (bug-staging-64; the owner-decision-free minimum: publish refuses the release, naming the limit)
Regression Test: `repository/src/server/tests/index_limit.rs` `publish_refuses_a_release_that_would_make_the_index_unreadable` (fails without the guard: `expected an error response`, the second release is accepted) and `the_size_the_guard_measures_is_the_size_the_index_serves`

Found by: bug hunt 2026-11-11 (h6)

`GET /index/<owner>#<package>` returns every version of the package with its full
`abiIndex` — a `symbol → 64-hex ABI hash` map, about 91 bytes per exported symbol — in one
JSON document. The client reads every JSON response through `read_json_response`, capped
at 1 MiB (`MAX_JSON_BYTES`). Nothing on the server bounds the index to that size:
`/publish` accepts release after release, `MAX_VERSIONS_PER_OWNER` is 10,000, and releases
are never deleted (yanked ones stay listed, by design). Once the sum of exports over all
releases passes roughly 11,500 symbol-versions, every `mfb pkg add`, `pkg update` and
resolution that touches the package fails with

```
error: repository response is 1369191 bytes, over the 1048576-byte limit
```

— for every version, including `@1.0.0` exact pins, and for every existing consumer's next
`pkg update`. The publisher is never told: `repo publish` keeps succeeding (it does not read
the index). There is no way back: the owner cannot remove releases, so the package is dead
for clients for good. A modest library — 100 exported functions — hits it at its
~115th release; 1,500 exports at the 8th.

**Correct behavior:** an index of any size the registry allows to be published is
fetchable — either the client's cap covers the registry's own bounds (versions × ABI map
size), or the index is paginated / the ABI maps are fetched per version (they are needed
only for candidate versions) — or, at minimum, `/publish` refuses the release that would
make the index unreadable, naming the limit.

References:

- `mfb spec package-manager repository-protocol`, "Transport and Endpoint Base":
  "Responses read by read_json_response are capped at 1 MiB"; "Package Index": the
  response shape with per-version `abiIndex`; "Release States": versions are never removed.
- `repository/src/server/limits.rs:MAX_VERSIONS_PER_OWNER` = 10,000.

## Failing Reproduction

mfb and mfb-repo at HEAD f9945411b3, loopback registry (`MFB_REPO_URL=http://127.0.0.1:47731`,
`MFB_HOME=/tmp/bughunt/registry/home`).

```
mfb init-pkg big && cd big
python3 -I -c "
with open('src/lib.mfb','w') as f:
  for i in range(1500):
    f.write(f'EXPORT FUNC function_number_{i:05d}() AS Integer\n  RETURN {i}\nEND FUNC\n\n')"
for v in 1.0.0 1.0.1 1.0.2 1.0.3 1.0.4 1.0.5 1.0.6 1.0.7 1.0.8 1.0.9; do
  sed -i '' "s/\"version\": \"[^\"]*\"/\"version\": \"$v\"/" project.json
  mfb repo publish bob . | grep Published
  curl -s 'http://127.0.0.1:47731/index/bob%23big' | wc -c
done
mfb init appBig && cd appBig
mfb pkg add 'bob#big'; mfb pkg add 'bob#big@1.0.0'
```

- Observed: every publish succeeds; the index grows 137,289 → 274,167 → … → 1,095,435
  (after `1.0.7`) → 1,369,191 bytes; then

  ```
  error: repository response is 1369191 bytes, over the 1048576-byte limit
  error: repository response is 1369191 bytes, over the 1048576-byte limit
  ```

  (both adds, exit 1).
- Expected: both adds succeed (or the `1.0.7` publish is refused with a message naming the
  index limit).

## Root Cause

- `repository/src/client/transport.rs:MAX_JSON_BYTES` (1 MiB) applies to every JSON read,
  `client::fetch_index` included.
- `repository/src/server/browse.rs:package_index` serialises all versions with their
  stored `abi_index` (`package_versions.abi_index`), unbounded in count and size.
- `repository/src/server/publish.rs:publish_package` has no check of the resulting index size.

## Goal

- The reproduction's `pkg add` succeeds, or the publish that would break it is refused;
  no published package can become unreadable to the client.

### Non-goals (must NOT change)

- The 1 MiB cap for other JSON responses (a DoS bound worth keeping).
- Listing every version including yanked ones (transparency).

## Blast Radius

- `client::fetch_index` callers: `pkg add`, `resolve`, `pkg update`, `mfb info`'s transfer
  check, `pkg verify` pin-follow — all fail identically.
- `/packages/<ident>` detail and the HTML page also embed every version (not measured).

## Open Decisions

- Per-route cap sized from the registry's bounds vs. a version-list index without ABI maps
  plus a per-version ABI endpoint (smaller, but a protocol change) vs. a publish-time
  refusal (cheapest, but caps a package's lifetime).

## Summary

A size cap on one side and no matching bound on the other. The fix is a protocol/limit
decision; the measurement shows real packages reach it.

## Fix (bug-staging-64)

The Cause note's minimum, and the doc's own "at minimum" clause: `publish_package` refuses the release that would make the index
unreadable. The wider options (a larger per-route cap, paginating the index, per-version ABI endpoints) are protocol changes left
to the Open Decisions.

- `repository/src/server/index.rs` (new) holds the one assembly of the `/index` response, `assemble_index`; `package_index`
  (`browse.rs`) is now a call to it. `ensure_index_stays_readable` assembles the same response with the release being published
  appended (state `available`, the next log index, the publisher, the package's ownership epoch, the real ABI table), serialises it
  the way axum's `Json` does (`serde_json::to_vec`) and compares its length with `MAX_JSON_RESPONSE_BYTES`
  (`server/wire.rs`; `client::transport::MAX_JSON_BYTES` is now that constant, so the two caps cannot differ). The test
  `the_size_the_guard_measures_is_the_size_the_index_serves` pins prediction == served size across two accepted publishes.
- The check runs after the blob is staged and before the row commit; a refusal aborts the staged blob, returns `400` with
  `publishing alice#toolbox@1.0.1 would make the package index N bytes, over the 1048576-byte limit clients read; ...`, and commits and
  logs nothing. A process-wide async lock (`PUBLISH_INDEX_LOCK`) spans check and commit so concurrent publishes cannot both fit
  and together cross the cap.
- Repro measured at the unit level, not with 1,500-export packages end to end: two releases of 6,000 exports each (`function_number_NNNNN`,
  about 92 bytes each in the index) built as MFPC payloads and published through the `publish_package` handler; the first leaves the
  index over 0.5 MB (asserted) and within the cap, the second is refused. The doc's original figure (1,369,191 bytes after 10 releases of 1,500 exports) is
  the same mechanism.
- Residual, filed as bug-2402: a release-state change (`available` -> `legal-tombstoned` is 7 bytes longer per release) or an ownership
  transfer can still grow an at-limit index; the check only bounds publishes. Also: the Blast Radius note that `/packages/<ident>`
  and the HTML page embed every version is unchanged (they have no client cap).
- Spec: `package-manager repository-protocol` (Package Index paragraph; `/publish` description).

Existing goldens expected to move: none (no fixture or golden asserts an index size; the publish path of every existing fixture
is a package far below the cap, and the repository lib suite passes).
