# bug-1623: `os::getEnv`, `os::getEnvOr` and `os::environ` copy host bytes into a String without UTF-8 validation, building ill-formed Strings

> **Cause (coordinator, phase 36).** Rule: every `String` is valid UTF-8 by construction, so a host-boundary copy validates (`crate::codegen::string::validate::emit_call_validate_utf8`, as `os::args`/`os::prog`/`fs::readText` do) and raises `ErrEncoding` for ill-formed bytes. Bug-1605 is the same rule at the file-name boundary: ONE fix, one shared validate step.
> Place: the copy sites named in each doc's Root Cause: `os/gen_env.rs:lower_get_env`, `func_get_env_or.rs`, `func_environ.rs` (value AND name); `fs/gen_directory/list.rs:lower_fs_list_directory_helper`, `fs/gen_canonical.rs`, `fs/gen_directory/mod.rs` (`getcwd`, `TMPDIR`), `os/func_executable_path.rs`.
> Fix: one validate call after each host copy, `ErrEncoding` raised; `os::environ`/`listDirectory` raise for the whole result (as `os::args` fails the whole list; the docs' recommended default, not a skip). Add `ErrEncoding` to the man error tables and the spec. Linux-only for 1605 (box 2226, glibc); macOS cannot create a bad name, so 1623's env case carries the macOS test.
> Deletes: nothing.

Last updated: 2026-11-16
Effort: small (<1h)
Severity: MED
Class: Correctness (String invariant broken at a host boundary)

Status: Fixed (phase 36, agent B)
Regression Test: (proposed) tests/runtime/rt_os_env_invalid_utf8.rs (spawns the probe with `BAD=$'a\xffb'` in its environment)
Found by: bug hunt 2026-11-11 (G)

Every `String` is valid UTF-8 by construction (`mfb spec unicode` tables-and-algorithms:
"even though every `String` is valid UTF-8 by construction"), and the host-boundary
builtins that read untrusted bytes uphold it: `os::args` and `os::prog`
validate and raise `ErrEncoding`. The environment readers do not. An
environment variable whose value (or name) is not UTF-8 comes back from `os::getEnv`,
`os::getEnvOr` and `os::environ` as a String holding the raw bytes — here `a 0xFF b` — and
from then on every String algorithm that relies on the invariant (scalar iteration,
grapheme segmentation, case mapping, comparisons, JSON encoding, `io::print`) is handed
ill-formed input. The environment is attacker-influenced input in many deployments
(CGI-style servers, CI runners), so this is the path most likely to carry bad bytes.

**Correct behavior:** the three readers validate what they copy; a malformed value raises
`ErrEncoding` (`getEnv`/`getEnvOr`), and `os::environ` raises `ErrEncoding` (or, if the
owner prefers, skips the entry — an Open Decision) rather than constructing an invalid
String. The man error tables gain `ErrEncoding`.

References:

- `mfb spec stdlib os` "Type and marshalling model": "environment names and values are
  UTF-8 `String`s"; the `os::args` and `os::prog` paragraphs: "a malformed host byte
  sequence raises `ErrEncoding` and no invalid `String` is constructed."
- `mfb man os getEnv` / `environ` — error tables list only `ErrNotFound` /
  `ErrOutOfMemory`.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb`), macOS aarch64:

```
IMPORT io
IMPORT os
IMPORT collections
IMPORT strings

FUNC main() AS Nothing
  LET g AS String = os::getEnv("BAD")
  io::print("getEnv BAD bytes " & toString(collections::get(strings::toBytes(g), 1)) & " byteLen " & toString(strings::byteLen(g)))
  LET m = os::environ()
  io::print("environ BAD byteLen " & toString(strings::byteLen(collections::get(m, "BAD"))))
  io::print("getEnvOr BAD byteLen " & toString(strings::byteLen(os::getEnvOr("BAD", ""))))
  LET a = os::args()
  io::print("args ok " & toString(len(a)))
END FUNC
```

`env BAD=$'a\xffb' ./build/os3.out $'a\xffb'`:

- Observed:
  ```
  getEnv BAD bytes 255 byteLen 3
  environ BAD byteLen 3
  getEnvOr BAD byteLen 3
  Thread:   0x00000000
  Error:    7-702-0004
  Message:  Text encoding or decoding failed.
  Location: src/main.mfb:12:11
  ```
  The three env readers return a String whose second byte is 0xFF; only `os::args` (line
  12) rejects the same bytes.
- Expected: line 7 (`os::getEnv`) raises `ErrEncoding` (7-702-0004).

An invalid **name** is also passed through: with `$'BA\xfeK=1'` in the environment,
`collections::keys(os::environ())` yields a 4-byte key containing 0xFE (measured).

## Root Cause

`src/codegen/builtins/os/gen_env.rs:lower_get_env` (and the `getEnvOr` / environ walk in
`func_get_env_or.rs` / `func_environ.rs`) copy the host `getenv` / `environ` bytes into a
fresh arena String by length. They never call
`crate::codegen::string::validate::emit_call_validate_utf8`, which `func_args.rs` and
`func_prog.rs` use for the same boundary.

## Blast Radius

- `os::getEnv`, `os::getEnvOr`, `os::environ` — fixed by this bug.
- `os::hostName`, `os::userName`, `os::version`, `os::userHomePath`,
  `os::userDocumentsPath`, `os::appDataPath`, `os::appCachePath` — also copy host strings
  without the validator (grep `emit_call_validate_utf8` in `src/codegen/builtins/os/`:
  only `func_args.rs` and `func_prog.rs` call it; `os::executablePath` has no `ErrEncoding` path either); latent, not measured (macOS APFS
  refuses non-UTF-8 names, so the paths cannot be made ill-formed here). Audit in the
  same fix.
- Windows reads the environment as UTF-16 and converts; an unpaired surrogate there is
  the analogous input (not measured).

## Open Decisions

- `os::environ` with one bad entry: raise `ErrEncoding` for the whole snapshot vs. skip the
  entry. Recommend raising, matching `os::args` (which fails the whole list).

## Validation Plan

- Regression test: the probe above under `BAD=$'a\xffb'`, expecting 7-702-0004 at line 7;
  a valid-UTF-8 control value still round-trips.
- Doc sync: `mfb man os getEnv/getEnvOr/environ` errors tables and `mfb spec stdlib os`
  marshalling section.

## Fix (phase 36, agent B) — one fix with bug-1605

Status: Fixed. Regression test: `tests/runtime/rt_host_string_utf8.rs` (four cases: an ill-formed
env value raises `ErrEncoding` from `os::getEnv`/`getEnvOr`/`environ`; an ill-formed env NAME fails the
whole `os::environ` snapshot while the per-name readers are unaffected; a well-formed NFC+NFD value
round-trips byte-exact; and, Linux only, a directory tree whose names hold 0xFF makes
`fs::listDirectory`/`canonicalPath`/`currentDirectory`/`tempDirectory` and `os::executablePath` raise
`ErrEncoding` while a well-formed `é` name lists as 2 bytes and `canonicalPath("/")` still works).

- The rule lives in the shared os result builders: `os/gen_shared.rs:build_string_from_cstr` and
  `build_string_from_len` now take an `encoding_fail` label and call
  `emit_call_validate_utf8` on the host bytes before allocating, so every member built on them
  validates (`getEnv`, `getEnvOr`, `hostName`, `userName`, `version`, `executablePath` (all three
  arms), `prog` — whose own explicit validate call is now the builder's; its code is byte-identical).
- `os/func_environ.rs:lower_environ` validates each whole `NAME=VALUE` entry in the counting pass
  (before the map is allocated; `=` is ASCII, so the entry is well-formed iff name and value are):
  one bad entry fails the snapshot (the docs' recommended default).
- `fs/gen_directory/list.rs:lower_fs_list_directory_helper` validates each name at its copy in the
  second scan (so a name added between the scans is checked too); a bad name closes the directory,
  hands the pass-1 List to the `done` release (`emit_abandon_list`, shared with the bug-696
  second-open path) and raises `ErrEncoding` for the whole listing.
- `fs/gen_canonical.rs:lower_fs_canonical_path_helper`, `fs/gen_directory/mod.rs`
  `lower_fs_current_directory_helper` / `lower_fs_temp_directory_helper`: one validate after the
  host length is known, before the result allocation.
- `engine/builder/module_helpers.rs`: the validator helper is emitted when any lowered function
  references it (the enumerated runtime-symbol list it replaces would have needed every new caller
  added by name); link thunks, lowered later, keep their own predicate.
- Errors tables + prose: `ErrEncoding` on `os::getEnv`/`getEnvOr`/`environ`/`hostName`/`userName`/
  `version`/`executablePath`, `fs::listDirectory`/`canonicalPath`/`currentDirectory`/`tempDirectory`.
  **Owner question (not settled by this doc):** nine canvas members whose runtime reads its
  `MFB_CANVAS_*` knobs through `os::getEnvOr` now declare `ErrEncoding` too, because the
  `mfb_body_declared_errors` sweep requires it (`canvas::present`, `presentLayers`, `waitFrame`,
  `loadFont` (both), `loadSystemFont`, `measureText` (both mfb arms), `caretStops` (both),
  `setBytes` (mfb arm), `pollMouse` (rewrite)). The alternative is to TRAP those knob reads and
  treat a malformed value as unset, which leaves the canvas tables unchanged.
  `fs::createTempFile()` raises it through its inserted `fs::tempDirectory` call, like that call's
  `ErrReadFailed`, so its table is unchanged (`fs_declared_errors` sweep).
- Spec: `mfb spec stdlib os` (Type and marshalling model, Snapshot, Error model) and
  `mfb spec stdlib fs-host-errors` (new "Host bytes as a String").
- Not covered, filed: bug-2250 (`os::userHomePath`/`userDocumentsPath`/`appDataPath`/
  `appCachePath`/`appResourcePath` join an unvalidated host base; measured).

Goldens expected to move (not regenerated): measured with `-ncode` against a HEAD build
(`/tmp/bs55-b-head-target/release/mfb`), the `os` byte-identity fixture changes exactly
`_mfb_rt_os_os_{environ,executablePath,getEnv,getEnvOr,hostName,userName}` and the `fs` fixture exactly
`_mfb_rt_fs_fs_{canonicalPath,currentDirectory,listDirectory,tempDirectory}` (every other function
identical, same function count). By the same cause every native golden (ncode/ncodesum/nplan/nobj)
of a program that calls one of those members moves, and a program that calls one but no earlier
validator user gains the `_mfb_rt_validate_utf8` helper; that includes every canvas-mode program,
whose runtime calls `os::getEnvOr` (guess from the code path; not swept).
