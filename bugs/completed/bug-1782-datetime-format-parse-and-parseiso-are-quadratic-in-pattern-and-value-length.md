> **Cause (coordinator, phase 53).** The datetime text members walk their input with `strings::mid(text, i, 1)`, each O(i) (the bug-1503 idiom): `func_format.rs`, `helper_parse_fields.rs`, `helper_read_num.rs`, `helper_peek.rs`, `helper_expect.rs`, `helper_skip_weekday_name.rs`, `func_parse_iso.rs`. Fix: walk the scalars once (a list or a byte cursor) as bug-1503 did; results unchanged.

# bug-1782: `datetime::format`, `datetime::parse` and `datetime::parseIso` are quadratic in the pattern/value length — a 160,000-character pattern takes 2–8 s

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (performance cliff; same idiom as bug-1503)

Status: Fixed (bs72-agent-a)
Regression Test: `tests/runtime/rt_datetime_text_scaling.rs` `the_datetime_text_members_are_linear_in_the_text_length` (one program: `format` and `parse` of a quoted literal, of repeated fields and of repeated month/weekday names, and `parseIso` of a long fraction; wall time at 40,000 and 160,000; before the fix 1.93 s then 30.5 s, x15.8 for x4 the input; after 16.8 ms then 59.5 ms, x3.5)

Found by: bug hunt 2026-11-11 (O)

The three text members of `datetime` walk their inputs one scalar at a time with
`strings::mid(text, i, 1)`, and each `mid` is O(i) (it re-walks the UTF-8 from byte 0,
`src/codegen/collection/search/builder_search/mid.rs:lower_mid`), so the walk is O(n²) in the
pattern length (`format`, `parse`) and in the value length (`parse`, `parseIso`). Doubling the
input multiplies the time by 4 at every size measured. Patterns and date strings are usually
short, so this is a cliff rather than an everyday cost — but both come from the program's
data (`parse(value, pattern)` accepts any text), and the quadratic term is the same idiom
bug-1503 fixes for the HTML codecs, listed there as "latent, not measured" for `datetime/*`.

**The single correct behavior a fix produces:** the three members run in time linear in
pattern + value length; results byte-identical.

References:

- `mfb man datetime format`, `mfb man datetime parse`, `mfb man datetime parseIso` — no
  size caveat.
- bug-1503 (HTML codecs), bug-1504 (regex slicing), bug-1505 (astrings) — the same `mid`
  idiom, same fix shape.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64; host
heavily loaded — compare ratios, `user` time):

```
IMPORT io
IMPORT strings
IMPORT datetime

FUNC main(args AS List OF String) AS Nothing
  LET n = 160000
  LET t = datetime::inZone(datetime::fromMillis(1709618828000), datetime::utc())
  LET lit = strings::repeat("a", n)
  io::print(toString(len(datetime::format(t, "yyyy'" & lit & "'MM"))))
  io::print(datetime::toIso(datetime::parse("2024" & lit & "03", "yyyy'" & lit & "'MM")))
  LET pat = strings::repeat("yyyy-MM-dd ", n / 11)
  io::print(datetime::toIso(datetime::parse(strings::repeat("2024-03-05 ", n / 11), pat)))
  io::print(datetime::toIso(datetime::parseIso("2024-03-05T06:07:08." & strings::repeat("1", n) & "Z")))
END FUNC
```

Measured (`/tmp/bughunt/perf/src/dt.mfb`, one member per run, `user` seconds):

| member / input | 20,000 | 40,000 | 80,000 | 160,000 |
| --- | --- | --- | --- | --- |
| `format`, quoted literal of n chars | 0.04 | 0.14 | 0.59 | 2.17 |
| `format`, n chars of `yyyy-MM-dd ` fields | 0.02 | 0.09 | 0.38 | — |
| `parse`, quoted literal of n chars | 0.05 | 0.22 | 0.88 | 3.28 |
| `parse`, n chars of repeated fields | 0.12 | 0.51 | 2.02 | 7.52 |
| `parseIso`, n fraction digits | 0.01 | 0.07 | 0.29 | 1.09 |

Outputs are correct at every size (`160006`, `2024-03-01T00:00:00.000Z`,
`2024-03-05T00:00:00.000Z`, `2024-03-05T06:07:08.111Z`); only the time is wrong.

Contrast: `encoding::percentDecode`/`base64`/`json::parse`/`csv::parse`/`net::parseQuery` on
80,000-character inputs all finish in ≤ 0.04 s (`/tmp/bughunt/perf/src/codec.mfb`).

## Root Cause

Per-index `strings::mid(…, i, 1)` on inputs of unbounded length (`grep -n 'strings::mid('` over
the extracted bodies):

- `src/codegen/builtins/datetime/func_format.rs:__datetime_format` — `ch = strings::mid(pattern, i, 1)`
  per pattern position, plus `out = out & strings::mid(pattern, j, 1)` per quoted-literal char.
- `src/codegen/builtins/datetime/helper_parse_fields.rs:__datetime_parseFields` — `mid(pattern, pi, 1)`
  and `mid(value, vi, 1)` per position (and once more per quoted-literal char).
- `src/codegen/builtins/datetime/helper_read_num.rs:__datetime_readNum`,
  `helper_peek.rs`, `helper_expect.rs`, `helper_skip_weekday_name.rs` — `mid(value, pos, 1)` per
  digit/letter.
- `src/codegen/builtins/datetime/func_parse_iso.rs:__datetime_parseIso` — `mid(value, pos, 1)`
  per fraction digit (the `digits < 9` cap stops *accumulating* but the skip loop still walks
  every digit with `mid`).

## Goal

- Linear time: 160,000-character pattern/value in well under a second for all three.

### Non-goals (must NOT change)

- The token mini-language, error codes (`ErrInvalidFormat` for a bad token or unterminated
  quote), `parseIso`'s nine-digit fraction cap, output text.

## Blast Radius

Same idiom on inputs that are bounded (not filed): `audio/helper_mml_*` (one MML token),
`crypto/func_ulid.rs`, `crypto/func_uuid7.rs` (26/36 chars), `color/helper_hex_byte.rs`,
`json/helper_round_digits.rs`/`helper_trim_float_text_at.rs` (a number's digits),
`encoding/func_codepage_decode.rs` (a 128-char table) — measured or bounded, all fine.
`net::percentDecode` is bug-1503's. No other stdlib helper walks an unbounded input with
`mid` (`grep` over `/tmp/bughunt/perf/bodies/*.txt`).

## Fix Design

Walk `strings::toScalars(pattern)` / `toScalars(value)` once (4 bytes per scalar) and index the
list, or carry a byte cursor; same shape as bug-1503's fix.

## Phases

### Phase 1 — failing test

- [ ] Add the rt-behavior fixture with a harness-timeout bound.

Commit: —

### Phase 2 — the fix

- [ ] Convert the six bodies above to a single-pass scalar walk.

Commit: —

### Phase 3 — validation

- [ ] `scripts/test-accept.sh` datetime area; `tests/rt-behavior/datetime/*` goldens unchanged.

Commit: —

## Validation Plan

- Regression test: the fixture above.
- Runtime proof: the repro's four lines print in under a second total.
- Doc sync: none expected.

## Summary

Mechanical; risk only in keeping the error positions and the quoted-literal/escaped-quote rules
identical while switching the index unit.

## Fix (bug-staging-72)

The Cause note's rule, restored where it lives: `__datetime_format`, `__datetime_parseFields` and `__datetime_parseIso` decode their texts once with `strings::toScalars` (a flat `List OF Scalar`, 4 bytes per scalar) and index the list with `collections::get`; the readers they call (`__datetime_readNum`, `__datetime_peek`, `__datetime_expect`, `__datetime_skipWeekdayName`, `__datetime_readOffset`, `__datetime_monthFromName`) take that list, and `__datetime_isDigit` / `__datetime_isLetter` take a `Scalar`. `__datetime_peek` and `len(value)` per call were the second quadratic term (`len` of a `String` counts scalars; a repeated-field parse paid it once per token), and `monthFromName` re-lowered the whole value per month token: `parseFields` now builds `strings::toScalars(strings::lower(value))` once and passes it, so the lowered text is read exactly as before.

Results unchanged, measured: a 98-case corpus (parse with every token, quoted literals and `''`, non-ASCII literals, 12-hour clock, offsets in every style, truncated and malformed values, `parseIso` valid and invalid, `format` with every pattern shape) printed byte-identical output from the `main` compiler and this tree. The only input class where the old text-handling was wrong is not fixed here: `strings::lower` expands `İ` to two scalars, so after one the lowered text shifts every later position and `parse("2024 İ Mar", "yyyy 'İ' MMM")` raises `ErrInvalidFormat`; this fix keeps that behaviour exactly and the defect is filed as bug-2571.

Existing goldens expected to move (none regenerated; their own `.ir` embeds the datetime package source): the `.ir` of 36 existing fixtures whose build includes the datetime helper bodies, reported by `build_replay` in `scripts/test-fast.sh` (`grep -h 'differs from its golden' tests.log | sort -u`): 21 under `rt-behavior/datetime/` and 15 others (`rt-behavior/tcp/{tcp-bounded-accept-blocking-rt, func_tcp_stream_valid, func_tcp_accept_valid, bug185_accept_timeout}`, `tls/{tls-poll-idle-after-handshake-rt, tls-poll-after-half-close-rt}`, `os/{os-sleep-worker-rt, os-sleep-main-rt}`, `http/http-tcp-transport-rt`, `general/{toString_enum, toInt_enum, stdlib-error-code-contracts-rt}`, `errors/builtin-mfb-body-error-source-rt`, `arithmetic/carry-chain-levels`, `syntax/packages/audit-capabilities`), and `tests/byte-identity/datetime/golden/datetime_codegen_cover_rt.ir` plus the five native `.ncodesum`; one diff inspected (`datetime-instant-valid.ir`): only the changed helper signatures (`ch AS Scalar`, `value AS List OF Scalar`) and bodies, shifted line numbers. `scripts/test-accept.sh` over `datetime*`: 20 mismatches, all `.ir`; every `build.log` run output equal. The new `datetime-tz-setenv-runtime-rt` fixture's own `.ir` (created by bug-1607) was refreshed with this change.
