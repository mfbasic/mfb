> **Cause (coordinator, phase 50).** A `Body::mfb` builtin is MFBASIC compiled as `builtins/<pkg>.mfb` (`registry/mod.rs:synthetic_files`), so its `FAIL` stamps its own location and nothing re-stamps at the user's call, unlike native helpers (`emit_stamp_runtime_helper_error`). `mfb man errors` promises the call site. Rule: an error that ORIGINATES in a builtin body takes the user's call location; one raised by user code and passing through a builtin (a callback) keeps its origin. Decide by provenance the compiler owns, not by names. Covers the location shape bug-1780 left on generic helpers.

# bug-1980: a builtin written in MFBASIC stamps `Error.source` inside `builtins/<pkg>.mfb`, not at the user's call — `compress::crc32(bytes, -1)` reports `Location: builtins/compress_crc32.mfb:8:10`

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (documented `Error.source` contract broken for every `Body::mfb` builtin; the uncaught-error banner names a file the user does not have)

Status: Fixed (bug-staging-69, agent A)
Regression Test: tests/rt-behavior/errors/builtin-mfb-body-error-source-rt,
tests/rt-behavior/errors/user-source-at-an-injected-label-error-location-rt,
`optimizer::opt1::inline` `a_builtin_helper_inlined_into_program_code_takes_the_calls_location`
Found by: bug hunt 2026-11-11 (h4)

`mfb man errors` ("Description"): *"A built-in that fails records the location of the call in your
program; e.source.filename, e.source.line and e.source.char name it."* That holds for builtins
lowered natively (`strings::left`, `collections::get`, `toInteger`, `crypto::randomBytes`,
`math::sqrt`, the arithmetic operators, …) — their error's `source` is the user's call. It does
not hold for any builtin whose body is MFBASIC source (`Body::mfb`: compress, json, encoding,
datetime, color, net, csv, regex, `crypto::hkdf`/`argon2id`, …): the `FAIL error(...)` inside the
package body stamps its *own* location, and nothing re-stamps it at the boundary, so the user
sees `builtins/compress_crc32.mfb:8:10` — a path that exists nowhere on disk, with a line and
column into a file they cannot open — both in `e.source` under `TRAP` and in the four-line
uncaught-error report (`Location: builtins/compress_crc32.mfb:8:10`).

The failure is silent in the sense that matters for debugging: the program has no way to learn
*which of its own calls* failed. Two calls to `json::parse` in different functions produce the
identical `e.source`, so a central function-level `TRAP` that logs `e.source` logs nothing
useful. The native builtins and the MFBASIC-bodied ones therefore obey two different contracts
for the same field, and only one of them is the documented one.

**The single correct behavior a fix produces:** every builtin, whatever its lowering, reports the
user's call site in `Error.source` (and so in the `Location:` banner) — exactly as the native
builtins do today, and exactly as `mfb man errors` promises. (If the owner instead decides the
helper's own location is the contract, then `mfb man errors` and `mfb spec language error-model`
§8.5a must say so and name the `builtins/<pkg>.mfb` path shape; today neither does, and the two
builtin families disagree with each other.)

References:

- `mfb man errors` — "A built-in that fails records the location of the call in your program;
  e.source.filename, e.source.line and e.source.char name it."
- `mfb spec language error-model` §8.5a — "`Error.source` is stamped at the origin where the
  error is created (by `error(...)`, a trapping built-in, or a failing call) and is **not**
  rewritten as the error propagates"; §8.6 — the native-helper path *does* re-stamp at the call
  site (`emit_stamp_runtime_helper_error`, and `_mfb_rt_restamp_parked_error` for the parking
  packages), which is the mechanism the MFBASIC-bodied builtins lack.
- bug-1780 (open) — a *generic* MFBASIC helper mislocates into the user's first file; its
  "correct behavior" asks for `builtins/collections.mfb:<line>` as the shape, i.e. it takes
  today's non-generic behavior as the baseline. This bug is about that baseline itself
  contradicting `mfb man errors`; the two should be settled together.
- bug-1588 (open) — a global initializer's error names `builtins/json.mfb` under `mfb test`;
  same symptom family (a `builtins/` path reaching the user), different mechanism.
- bug-1845 (open) — package code's `source.filename` is ambiguous; related footgun.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.
Project `/tmp/bughunt/argval/p1` (`mfb build -q . && ./build/p1.out`), `src/main.mfb`:

```
IMPORT compress
IMPORT os
IMPORT io
IMPORT json
IMPORT strings

FUNC main() AS Nothing
  LET running AS Integer = 0 - len(os::args()) - 1
  LET sum AS Integer = compress::crc32(strings::toBytes("abc"), running) TRAP(e)
    io::print("crc32: " & e.source.filename & ":" & toString(e.source.line) & ":" & toString(e.source.char) & " " & e.message)
    RECOVER 0
  END TRAP
  LET doc = json::parse("{") TRAP(e)
    io::print("json: " & e.source.filename & ":" & toString(e.source.line) & ":" & toString(e.source.char) & " " & e.message)
    RECOVER json::parse("null")
  END TRAP
  LET part AS String = strings::left("abc", running) TRAP(e)
    io::print("left: " & e.source.filename & ":" & toString(e.source.line) & ":" & toString(e.source.char) & " " & e.message)
    RECOVER ""
  END TRAP
  compress::crc32(strings::toBytes("abc"), running)
END FUNC
```

- Observed (stdout then the stderr banner, exit 255):

```
crc32: builtins/compress_crc32.mfb:8:10 compress::crc32: running must be 0..4294967295
json: builtins/json.mfb:529:10 invalid JSON format
left: src/main.mfb:17:24 Argument value is not valid for the requested operation.
Thread:   0x00000000
Error:    7-705-0002
Message:  compress::crc32: running must be 0..4294967295
Location: builtins/compress_crc32.mfb:8:10
```

- Expected: `crc32: src/main.mfb:9:…`, `json: src/main.mfb:13:…` (the lines of the two calls),
  and `Location: src/main.mfb:21:…` for the uncaught one — the same shape the `strings::left`
  line already has.

Wider sweep (same binary, `/tmp/bughunt/argval/t9`, one failing call per builtin; the source is
printed as `@file:line:char`): every MFBASIC-bodied builtin tried reports its own file —
`crypto::hkdf` → `builtins/crypto.mfb:1094:10`, `crypto::argon2id` →
`builtins/crypto_argon2id.mfb:25:10`, `encoding::hexDecode` → `builtins/encoding.mfb:1053:10`,
`encoding::base64Decode` → `builtins/encoding.mfb:1122:10`, `encoding::utf8Decode` →
`builtins/encoding.mfb:216:10`, `json::get` → `builtins/json.mfb:1172:21`, `datetime::date` →
`builtins/datetime.mfb:758:10`, `color::fromHex` → `builtins/color.mfb:251:10`, `net::toUrl` →
`builtins/net.mfb:552:10`, `csv::parse` → `builtins/csv.mfb:208:10`, `regex::match` →
`builtins/regex.mfb:1633:10`, `compress::inflate` → `builtins/compress_inflate_core.mfb:374:12`.
Every natively lowered builtin tried reports the user's call: `strings::left`,
`strings::split`, `collections::get`, `math::sqrt`, `big::parse`, `big::divide`, `toInteger`,
`crypto::randomBytes`, `crypto::open`, and the `/`, `MOD`, `^`, `*`, `+`, unary `-` operators.

## Root Cause

Hypothesis (ordered; the first is near-certain from the spec text):

1. A `Body::mfb` builtin is ordinary MFBASIC compiled under the synthetic document name
   `builtins/<pkg>.mfb` (`src/codegen/registry/mod.rs:synthetic_files` — `let doc =
   format!("builtins/{}.mfb", package.import_name())`, and the same for late-pass helpers in
   `src/codegen/registry/late_pass.rs:late_pass_files`). Its validation is a plain `FAIL error(code, msg)`,
   which per §8.5a stamps the `error(...)` call's own `ErrorLoc` — the helper's line — and
   propagation never rewrites it. The native path is different by construction: a runtime
   helper "has no MFB-level origin, so the call site stamps its error"
   (`src/codegen/error/emission/builder_error_emission.rs:emit_stamp_runtime_helper_error`), and
   the parking packages re-stamp an already-built block at the call
   (`src/codegen/error/emission/fail_status.rs:lower_restamp_parked_error_helper`). No
   equivalent re-stamp exists at the boundary between user code and a `Body::mfb` function, so
   the two families diverge.
2. (Fix shape, not a cause.) The restamp helper already exists; the builtin call boundary for
   `Body::mfb` members would apply it on the error path (propagating and before an inline
   `TRAP` adopts), the way `PARKING_HELPER_PACKAGES` call sites do
   (`src/codegen/error/constants/error_constants.rs:PARKING_HELPER_PACKAGES`). A user-written
   function must keep its own origin (§8.5a) — only the builtin boundary re-stamps.

## Goal

- For every builtin in every package, a failing call under `TRAP(e)` yields `e.source.filename`
  = the caller's file and `e.source.line`/`char` = the call, and the uncaught banner's
  `Location:` names the same.
- `mfb man errors` keeps its sentence unchanged (it is already the contract).

### Non-goals (must NOT change)

- `error(...)` in user code and errors from user-written package functions keep the origin
  stamp (§8.5a); bug-1845's filename ambiguity is separate.
- The messages (`compress::crc32: running must be 0..4294967295`, …) and codes stay.
- Do not "fix" by rewriting `mfb man errors` to bless `builtins/<pkg>.mfb` unless the owner
  rules that way; if so, bug-1780's goal and this doc's title need the same ruling.

## Blast Radius

- Every `Body::mfb` builtin that can fail (measured above: compress, json, encoding, datetime,
  color, net, csv, regex, `crypto::hkdf`/`argon2id`/`pbkdf2`/`shake256`-family) — fixed by this
  bug.
- Natively lowered builtins and operators — unaffected (already call-site stamped).
- bug-1780 (generic helpers) — same boundary; whichever shape is chosen should land for both.
- No `.run` golden under `tests/rt-behavior` prints a `builtins/*.mfb` location today
  (`grep -rl "builtins/" tests/rt-behavior --include='*.run'` is empty), so the fix changes no
  existing run golden; the `.ir` goldens that mention the path name the helper files, not an
  error location, and are unaffected.

## Resolution

An error that originates in a builtin body has no place of its own, so it travels unlocated to the
first call in the program's code, which gives it one (bug-838's `_mfb_rt_locate_error`).

- **Provenance.** `IrFunction::builtin_body` / `NirFunction::builtin_body`, set at IR lowering from
  the source file's `internal` flag (lambdas, hidden defaults and re-hosted generic instantiations
  included), never from a name list or a path. `monomorph` marked a function "from an internal
  file" by comparing paths, which a project's own `builtins/json.mfb` matches; it now records which
  functions internal files declare. A decoded package carries only files and names, so there it is
  the injected label in a unit that declares a builtin-internal (`#`) name in that file
  (`ir::package::home_declarations`); no `.mfp` format change.
- **Raising.** In such a body every raise, runtime-helper stamp and `error(...)` record carries line
  and column `0` (`CodeBuilder::error_position`, `unplaced_error_loc`) and no call site stamps
  anything. `_mfb_rt_locate_error` restamps a missing origin and, on its loose path too, a line-`0`
  one (an `error(...)` value re-raised with `FAIL e`).
- **Inlining.** A builtin's leaf helper inlined into program code takes the call's location.
- A binding's initializer is not a body the program calls and keeps the binding's own location.
- An error the program raised in a callback keeps its origin; a `LAMBDA` of the program's that calls
  a builtin fails at the call inside the `LAMBDA`.

Covers bug-1780's location shape: a generic builtin helper's error now names the user's call.
`mfb man errors` already states the contract and is unchanged; `mfb spec language error-model`
§8.5a says how it is met.

### Checks

- RED (main): the fixture printed `builtins/compress_crc32.mfb:8:10`, `builtins/json.mfb:529:10`,
  `builtins/encoding.mfb:1063:12`, `builtins/datetime.mfb:761:10`, `builtins/net.mfb:552:10`,
  `builtins/collections.mfb:197:8`, and the uncaught banner `builtins/compress_crc32.mfb:8:10`.
  GREEN: each names the call in `src/main.mfb`, at `-O0`, `-O1` and `-O3`.
- Through a compiled package, `encoding::hexDecode` inside the package reports the package's call
  (`src/lib.mfb:4`; main: `builtins/encoding.mfb:1063`), and a package whose own sources are under
  `builtins/` keeps its own origin.
- `scripts/test-fast.sh` with `rt_error_model_recovery`, `rt_global_initializer_error_location`,
  `rt_entry_error_location`, `rt_leaf_inlining`, `rt_scope_drop_leaks` (156/156),
  `rt_error_value_copies`, `codegen_parked_error_source_free`, `codegen_trap_error_free` and the two
  new fixtures: all green; 7868 tests passed. Only the `compress` artifact gate differs (below).
- 20,000 iterations of failing builtin calls: `arena.0.live_bytes 0` at exit, as on main.

### Goldens expected to move

1. **Run goldens that printed a `builtins/` location** (the Blast Radius's empty `grep` looked only at
   `tests/rt-behavior/**/*.run`). 19 fixtures run with the fixed compiler differ in location lines
   and nothing else:
   - `build.log` of `tests/rt-error/` `astrings/attribute-bounds-rt`,
     `collections/func_collection_findLastIndex_not_found`, `compress/compress-{crc32-running,
     gzip-encode-level,inflate-max-bytes-negative,inflate-too-large,zlib-decode-bad-checksum,
     zlib-decode-preset-dictionary}-invalid`, `encoding/func_encoding_codepage{Decode_unmapped,
     Encode_unrepresentable}`, `money/money_rate_string_bad`, `vector/{angle_zero,
     clamp_length_negative,normalize_zero,normalize_zero_integer,project_zero,reject_zero,
     slerp_zero}_rt`: `Location: builtins/<file>.mfb:<l>:<c>` -> `Location: src/main.mfb:<l>:<c>`,
     the user's call.
   - `tests/rt-behavior/errors/generic-builtin-helper-error-location-rt` (`build.log`, `.run`):
     `findLastIndex builtins/collections.mfb inUserFile=FALSE` -> `src/main.mfb inUserFile=TRUE`, the
     same for `findIndex` and `chunks`. This is bug-1780's expectation, superseded: it fixed a user
     file reported with a line it did not have, and chose the helper's file; the call is the
     documented answer. The fixture's header comment still states bug-1780's shape.
2. **Native goldens** (`.ncode`, `.ncodesum`): a module with a raising builtin body loses that body's
   line numbers and locate calls, and every module carrying `_mfb_rt_locate_error` gets its new
   loose-path test. Measured: `byte-identity/compress` all five `.ncodesum`; on macOS aarch64 39 of
   150 functions differ (38 builtin bodies and `_mfb_rt_locate_error`), data unchanged.
3. `.ast`, `.ir`, `.nir`, `.nplan` and `.mfp` goldens: the flag is in none of those forms.

### Found while fixing

bug-2501: other path-keyed decisions treat a project file spelled like an injected label as the
builtin's.

