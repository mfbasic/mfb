> **Cause (coordinator, phase 53).** `http/helper_parse_status_line.rs:__http_parseStatusLine` only requires an `HTTP/` prefix and digits (no length, range or version-shape check), and `__http_parseResponse` splits only on CRLF. Fix: the status line grammar of the spec (version token shape, three-digit status in range), and one rule for a bare-LF response; the documented error for a malformed response.

# bug-1667: the http client accepts any status line — status `99999`, `0`, `20`, an empty version — and turns a bare-LF response into a reason phrase holding the whole message

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed (bs72-agent-a)
Regression Test: `tests/net/rt_http_status_line_grammar.rs` `a_status_line_off_the_grammar_is_invalid_format_and_a_good_one_parses_as_before` (25 canned responses through `http::read` against a loopback peer)
Found by: bug hunt 2026-11-11 (I)

`__http_parseStatusLine` requires only that the first token start with `HTTP/` and that the
second be base-10 digits:

- `HTTP/1.1 99999 X`, `HTTP/1.1 0 Zero`, `HTTP/1.1 20 X` return `status` 99999 / 0 / 20;
  `HTTP/1.1 0200 OK` returns 200.
- `HTTP/ 200 OK` returns `httpVersion = ""` (`mfb man http types`: "The HTTP version from the
  status line, \"1.0\" or \"1.1\"").
- A response framed with bare LF (`HTTP/1.1 200 OK\nContent-Length: 5\n\nhello`, which RFC 9112
  §2.2 lets a recipient accept) has no `CRLF CRLF`, so the whole message becomes the head and
  `reason` is `"OK\nContent-Length: 5\n\nhello"`, headers empty, body empty, `ok = TRUE`.

The single correct behavior: a status that is not exactly three digits (RFC 9110 §15:
`status-code = 3DIGIT`) or a version that is not `DIGIT "." DIGIT` raises `ErrInvalidFormat`,
and a reason phrase never contains LF — either bare-LF framing is recognized (as curl does)
or it is `ErrInvalidFormat` (as node does).

References:

- RFC 9112 §4 (`status-line = HTTP-version SP status-code SP [ reason-phrase ]`), §2.2.
- `mfb spec stdlib http` §Response Parsing (status-line grammar; "Status digits are parsed in
  base 10; any non-digit fails").
- Compared on the same bytes: node 24.12 → `HPE_INVALID_STATUS` for 99999 and 20,
  `HPE_CR_EXPECTED` for bare LF; curl 8.7.1 → `200`, body `hello` for bare LF.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64, `oneshot.py` peer; probe prints
`status reason=[…] version=[…] ok=… headers=<count> body=<n> bytes`:

```
HTTP/1.1 99999 X\r\nContent-Length: 5\r\n\r\nhello → 99999 reason=[X] version=[1.1] ok=FALSE headers=1 body=5 bytes
HTTP/1.1 20 X\r\n…                               → 20 reason=[X] version=[1.1] ok=FALSE headers=1 body=5 bytes
HTTP/ 200 OK\r\n…                                → 200 reason=[OK] version=[] ok=TRUE headers=1 body=5 bytes
HTTP/1.1 200 OK\nContent-Length: 5\n\nhello      → 200 reason=[OK
Content-Length: 5

hello] version=[1.1] ok=TRUE headers=0 body=0 bytes
```

## Root Cause

`src/codegen/builtins/http/helper_parse_status_line.rs:__http_parseStatusLine` (no length or
range check on the status, no version shape check); `helper_dec_to_int.rs:__http_decToInt`
accepts any digit run; `helper_parse_response.rs:__http_parseResponse` splits only on CRLF.

## Goal

- The four rows raise `ErrInvalidFormat` (bare LF: or parse correctly — decide and document).
- `HTTP/1.0`/`HTTP/1.1` 3-digit responses unchanged.

## Fix (bug-staging-72)

The Cause note's rule, restored where it lives: one status-line grammar, `__http_statusLineStatus` (new, `helper_status_line_status.rs`), returns the status of a head's first line or `-1` and never raises. It holds `HTTP-version = "HTTP/" DIGIT "." DIGIT` (`__http_isHttpVersion`, new, shared with bug-1668's request line: the same RFC 9112 production), `status-code` to exactly three ASCII digits in `100..599`, and the reason phrase to no control byte but HTAB. `__http_parseStatusLine` raises `ErrInvalidFormat` (`77050003`) when it returns `-1`; `__http_statusOfHead`, which the frame walk (`__http_finalHeadStart`, `__http_frameComplete`) calls and which must not raise, reads the same grammar, so a malformed `1xx` head is no longer skipped as interim (`XTTP/1.1 100 Continue` before a good response used to be consumed silently) and the parse then reports it.

Re-measured first (the Cause note can be stale): the status rows reproduce on `main` (`MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo test --release --test rt_http_status_line_grammar`: `99999`, `20`, `0`, `0200`, `99`, `600`, `HTTP/ 200`, `HTTP/11`, `HTTP/1.1.1`, `HTTP/a.b`, a bare LF/CR/NUL in the status line of a head that ends, and the two malformed interim heads were all accepted). The bare-LF row is stale: a response framed with bare LF has no `CRLF CRLF`, the head never ends, and `main` already raises `ErrConnectionClosed` (`77070004`, bug-1660: "a header block with no blank line"); the fix keeps that and the test pins it. What the doc's "a reason phrase never contains LF" rule needed was the control-byte check on the reason, which the new grammar adds.

Decisions the rows left open, for the owner to confirm: the status range is `100..599` (the range the server already holds a handler's status to, `mfb spec stdlib http` §Server, not just "three digits"), so `099`/`600` are refused; HTAB stays legal in a reason phrase (RFC 9112 §4 `reason-phrase = 1*( HTAB / SP / VCHAR / obs-text )`); `HTTP/1.1 200` with no second space stays valid (the spec grammar already made the reason optional).

Spec `stdlib/05_http.md` §Response Parsing gives the grammar and the three rules; the `read`/`write`/`finish` man pages name what a malformed status line is.

Existing goldens expected to move (none regenerated): the `.ir` of every fixture that embeds the http helper bodies, reported by `build_replay` in `scripts/test-fast.sh` beyond the datetime set (bug-1782): `rt-behavior/http/func_http_response_valid`, `rt-behavior/packages/http-process-coexist-rt`, `syntax/http/http_async_stream_valid`, `syntax/resources/resource-state-qualified-import-valid`, `syntax/threads/func_thread_start_self_http_fanout` (and `rt-behavior/http/http-tcp-transport-rt`, already moved by bug-1782); `tests/byte-identity/http/golden/http_codegen_cover_rt.ir` and its five native `.ncodesum` (`artifact-gate.sh target/release/mfb http`: 6 of 7 differ). `scripts/test-accept.sh` over `http*` / `func_http*`: 5 mismatches, all `.ir`, every run output equal. The changes of bug-1668 move the same set.
