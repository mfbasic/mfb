# bug-866: `http` route `:name` binds an empty segment — `/t/:id` matches `/t//` with `id = ""`

Last updated: 2026-11-09
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed (bug-staging-39, agent b)
Coordinator note: repro measured by the review agent only; the coordinator did not re-run it.
Regression Test: `cargo test --release --test rt_http_handle_request_serves -- a_name_segment_never_binds_an_empty_segment`

A `:name` route segment is specified to match "one non-empty segment", but the matcher
binds any segment, including the empty one a doubled `/` produces. `/t/:id` matches
`/t//` with `params["id"] = ""`, and `/m/:a/lit/:b` matches `/m//lit/b` with `a = ""`. A
handler that trusts the route to guarantee a non-empty id (for example to look up a record)
gets `""`.

Correct behavior: an empty path segment does not satisfy `:name` (no match, so the next
route is tried, or 404). `:name?` absent-vs-empty follows the same rule.

References:

- src/docs/spec/stdlib/05_http.md §Routing table: "`:name` | one non-empty segment | `params["name"]`"

## Failing Reproduction

Server `/tmp/hardening/B04/srv` (route `http::route("/t/:id", echo)`, `echo` prints `req.params`).
Raw requests from `/tmp/hardening/B04/py/rawc.py emptyseg emptyseg3`:

```
GET /t// HTTP/1.1          -> 200, body "...params=(id=)..."
GET /m//lit/b HTTP/1.1     -> 200, body "...params=(a=)(b=b)..."
```

Minimal: any `http::server` loop with `http::route("/t/:id", h)` and
`printf 'GET /t// HTTP/1.1\r\n\r\n' | nc 127.0.0.1 <port>`.

- Observed: `HTTP/1.1 200 OK` with `params=(id=)`.
- Expected: `HTTP/1.1 404 Not Found` (no other route matches).

Contrast: `/t/42/` → `id=42` (trailing slash normalized, as specified); `/m/a/lit/` → 404;
`/o` vs `/o/:x?` → match with no `x`; `/o/v/w` → 404. All correct.

## Root Cause

`src/codegen/builtins/http/helper_match_path.rs:__http_matchPath`, in the `:name` branch:
`IF ui < un THEN params = collections::set(params, …, collections::get(uSegs, ui))` with no
`<> ""` test. `__http_segments` splits on `/`, and `__http_normalizePath` strips only one
trailing slash, so `//` produces an empty segment. Require a non-empty segment for `:name`
(and for `:name?` to bind).

## Goal

- `/t//` and `/m//lit/b` → 404 against the routes above.

### Non-goals (must NOT change)

- `*` may still capture `""` (`/static` vs `/static/*` → `params["*"] = ""`).

## Blast Radius

- `__http_matchPath` only.

## Cause (coordinator, bug-staging-39)

Rule (spec routing table: "`:name` | one non-empty segment"): a `:name` (and `:name?` when it binds) matches only
a non-empty segment; `*` may still capture "". It lives in `__http_matchPath`
(`helper_match_path.rs`), whose `:name` branch binds any segment. The fix adds the non-empty test in that branch
(and `:name?`'s), so `/t//` falls through to the next route or 404.

## Fix (bug-staging-39)

`__http_matchPath`'s `:name` and `:name?` branches bind only when the path segment is non-empty
(`collections::get(uSegs, ui) <> ""` beside `ui < un`). An empty `:name` segment fails the route; an empty
`:name?` segment binds nothing, is left over, and fails the trailing-segment test, so `/o//` is no match for
`/o/:x?`. `*` is untouched (still captures `""`). Spec `stdlib http` routing table and the `http::route` man
segment list say so.

Test: `rt_http_handle_request_serves::a_name_segment_never_binds_an_empty_segment` (RED before: `/t//` answered
200), cases `/t/42`, `/t//`, `/m//lit/b`, `/m/a/lit/b`, `/o`, `/o/v`, `/o//`, `/s`.

Expected golden movement (not regenerated): the `.ir` of the six fixtures embedding the http helpers and
`tests/byte-identity/http` (ir + ncode sums) — `grep -rl "http_matchPath" tests | grep golden`. Function:
`__http_matchPath` (the two non-empty tests and its header comment, which shifts later helper lines).

Measured (`CARGO_TARGET_DIR=/tmp/bs39-b-target bash scripts/test-fast.sh --test rt_http_handle_request_serves
--artifact http`, on top of bug-865): `rt_http_handle_request_serves` 2 passed; the only reds are the same
predicted set as bug-865 — `build_replay` shards naming the six `.ir` fixtures, and `artifact-http`'s
`http_codegen_cover_rt` ir + five ncode sums.
