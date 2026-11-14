# bug-1634: `mfb man http respondPath` says a request for `//etc/hosts` is rejected 403 by the lexical check — measured, it is 404: the `*` capture drops the leading empty segment so the "still absolute" case never reaches the check

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (man drift; no escape — the file is never served)

Status: Open
Regression Test: (proposed) tests/rt-behavior/http/respondpath-double-slash (GET `//etc/passwd` through a `*` route and through a `/files/*` route; assert the documented status once the owner picks one)
Found by: bug hunt 2026-11-11 (f5)

`mfb man http respondPath` step 1 states: "A path that is still absolute after its one
leading / is stripped (a request for //etc/hosts) is rejected by the same check, also with
403." Measured against a catch-all `http::route("*", …)` and a `/files/*` route, a request
target of `//etc/passwd` or `///etc/passwd` is answered **404 Not Found**, never 403, and
`/wild//a` shows why: the wildcard capture rejoins the remaining segments *without* the
leading empty one (`params["*"] = "a"`, not `"/a"`), so the relative path handed to
respondPath is `etc/passwd`, which is simply missing under root. With a plain `/` route the
target `//etc/passwd` matches no route at all (404 from the router). So the documented 403
branch is unreachable from the wire, and the timing/status oracle argument the man makes
("a request cannot distinguish 'escaped and found' from 'escaped and not found'") does not
describe this input: here the status *does* depend on whether `root/etc/passwd` exists —
harmlessly, since that file is inside root.

No file outside root was served in any probe (see the matrix below), so this is drift, not
a confinement hole. **Correct behavior (recommended):** the man describes what the code does
— a leading empty segment is dropped by the matcher, so `//etc/hosts` is looked up as
`etc/hosts` under root — or, if the 403 wording is the intended contract, the `*` capture
must keep the leading empty segment so the lexical check sees `/etc/hosts`.

References:

- `mfb man http respondPath` § Description step 1 (quoted above).
- `mfb man http route` — "* captures all remaining segments, rejoined with /, into
  params["*"]" (says nothing about dropping an empty first segment).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64, loopback only.
Server (`/tmp/bughunt/io2/srv`): routes `http::route("*", wildRoot)` first, where
`wildRoot` returns `http::respondPath(req, "/tmp/bughunt/io2/www/")`, and a second server
with `http::route("/files/*", files)` and `http::route("/wild/*", echo)`; root holds
`index.html`, `a.txt`, `sub/b.json`, a symlink `link.txt` → outside root and `dirlink` → an
outside directory. Raw requests sent with a 10-line Python socket client
(`GET <target> HTTP/1.1\r\nHost: x\r\n\r\n`):

```
[//etc/passwd]        (route "*")        404 Not Found      # man: 403
[///etc/passwd]       (route "*")        404 Not Found      # man: 403
[/files//etc/passwd]  (route /files/*)   404 Not Found
[/wild//a]            (echo)             path=[/wild//a] p.*=[a]      # leading empty segment dropped
[/wild/a//b/]         (echo)             path=[/wild/a//b/] p.*=[a//b] # inner empty segment kept
[//etc/passwd]        (only route "/")   404 Not Found      # no route matches
```

- Observed: 404 for every double-slash absolute target.
- Expected (per man): 403 from the lexical check.

Contrast (works as documented): `/../outside/secret.txt`, `/..%2Foutside%2Fsecret.txt`,
`/%2e%2e/outside/secret.txt`, `/sub/../../outside/secret.txt`, `/files/link.txt` (symlink
out), `/files/dirlink/secret.txt` → 403; `/files/sub/../a.txt`, `/files/inlink.txt`
(symlink in) → 200; `/files/sub` (directory) → 404; `/files/%00` → 500 (fileExists
raises on the NUL; the man lists only 404/403 for a bad path — minor, same doc).

## Root Cause

Hypothesis (not stepped through): the route matcher's segmentation drops the leading `/`
and, for `*`, joins the *remaining segments* — the leading empty segment produced by `//`
is consumed as the "leading /" of the path or skipped before capture
(`src/codegen/builtins/http` server matcher; grep `params` / `"*"`). respondPath's
"still absolute after stripping one leading /" check therefore only fires for a
`req.path` beginning with `//` on a non-wildcard route, which no route pattern can match
(a `/` pattern matches zero segments only).

## Goal

- Man text and behaviour agree for `//…` targets; whichever is chosen, no file outside root
  is ever served (already true).

### Non-goals (must NOT change)

- The `..` lexical check, the fileExists-before-isWithin ordering, the symlink defence.

## Blast Radius

- `mfb man http respondPath` step 1 — fixed by this bug (text or code).
- `mfb man http route` — if the matcher is kept, document that a leading empty segment is
  not captured.

## Fix Design

Owner ruling: document the matcher (recommended — the current result is safe and simpler)
or make `*` keep a leading empty segment and let the existing check return 403.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the fixture asserting the current 404 (or 403 after the ruling).

Acceptance: fixture encodes the ruled contract.
Commit: —

### Phase 2 — the fix

- [ ] Update `src/codegen/builtins/http/func_respond_path.rs` DESC (and route's) or the matcher.

Acceptance: `mfb man http respondPath` renders the corrected step 1; fixture passes.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Man-page goldens if any cover this text.

Acceptance: gates green.
Commit: —

## Validation Plan

- Regression test(s): the fixture above.
- Runtime proof: the raw-request matrix.
- Doc sync: the respondPath man page is the deliverable.
- Landing gate: http rt-behavior fixtures.
- Full tier: not needed.

## Open Decisions

- Document vs implement the 403 — recommend document.

## Summary

Doc drift on an unreachable branch; the confinement itself held in every probe.
