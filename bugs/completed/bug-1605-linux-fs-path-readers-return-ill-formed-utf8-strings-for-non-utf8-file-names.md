# bug-1605: on Linux, `fs::listDirectory`, `fs::canonicalPath`, `fs::currentDirectory` and `os::executablePath` copy non-UTF-8 file-name bytes into a String unvalidated

> **Cause (coordinator, phase 36).** Same rule and ONE fix as bug-1623 (validate host bytes at the copy, raise `ErrEncoding`); the file-name and path copy sites are the ones listed in this doc's Root Cause. See bug-1623's note for the shared helper and the whole-listing decision.
> Deletes: nothing.

Last updated: 2026-11-16
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (String invariant broken at a host boundary)

Status: Fixed (phase 36, agent B)
Regression Test: (proposed) a Linux-only runtime test (`tests/runtime/`) that creates `a\xffb` in a temp dir and calls each reader
Found by: bug hunt 2026-11-11 (e5)

Every `String` is valid UTF-8 by construction (`mfb spec unicode`, quoted in bug-1623), and the
fs reads that take bytes from a file already uphold it (`fs::readText`, `fs::readLine`,
`fs::readAll` raise `ErrEncoding`), as do `os::args`/`os::prog`. The calls that hand back a
**file name or path** from the host do not. Linux file names are arbitrary bytes (only `/` and
NUL are excluded), so any directory a program lists can hold a name that is not UTF-8 — an
archive extracted on Linux, a file created by another program, a hostile upload. On Linux:

- `fs::listDirectory` returns the raw name bytes as a String element;
- `fs::canonicalPath`, `fs::currentDirectory` and `os::executablePath` return the raw bytes of
  any ill-formed component;
- `fs::pathBaseName` etc. then propagate it.

From there every String algorithm that relies on the invariant runs on ill-formed input:
`strings::upper` silently rewrites each `0xFF` byte to U+FFFD (3 bytes), so
`strings::byteLen(strings::upper(n))` grows by 2 per bad byte; `strings::graphemesCount` and
`strings::toScalars` count each stray byte as a "character"/scalar; and a name that later goes
through `strings::upper`/`normalizeNfc` no longer opens the file it came from. macOS never
shows this (APFS refuses non-UTF-8 names; measured: the Docker Desktop bind mount refuses to
create one), which is why no fixture sees it.

**Correct behavior:** the String these calls return is valid UTF-8. The man pages list no
`ErrEncoding` for any of them today, so the fix is a contract decision (Open Decisions); the
default proposed here is that `fs::listDirectory` raises `ErrEncoding` when an entry name is not
UTF-8 (matching `os::args`, which fails the whole list) and the path readers raise
`ErrEncoding`, each documented on its page.

References:

- `mfb spec unicode` — "every `String` is valid UTF-8 by construction".
- `mfb man os args` — "If any host argument is not valid UTF-8, os::args raises ErrEncoding
  rather than constructing an invalid String" (the sibling contract).
- `mfb man fs listDirectory` — names "sorted in ascending byte-wise order of their UTF-8 bytes";
  Errors table has no `ErrEncoding`.
- bug-1623 (open): the same defect for `os::getEnv`/`os::getEnvOr`/`os::environ` (and, through
  `HOME`/`TMPDIR`, `os::userHomePath`/`os::appDataPath`/`fs::tempDirectory`). That doc lists
  `os::executablePath` as latent and unmeasured; this one measures it and the fs readers, which
  it does not name.

## Failing Reproduction

`/tmp/bughunt/docker/p/utf2` (mfb at HEAD f9945411b3), `--target linux-aarch64`, run in an arm64
`debian:bookworm-slim` container on the container's own filesystem (linux-x86_64 musl under
Alpine prints the same bytes):

```
IMPORT os
IMPORT io
IMPORT fs
IMPORT strings
IMPORT collections

FUNC hex(label AS String, s AS String) AS Integer
  MUT h AS String = ""
  FOR EACH b IN strings::toBytes(s)
    h = h & toString(b) & ","
  NEXT
  io::print(label & " byteLen=" & toString(strings::byteLen(s)) & " graphemes=" & toString(strings::graphemesCount(s)) & " upperLen=" & toString(strings::byteLen(strings::upper(s))) & " bytes=" & h)
  RETURN 0
END FUNC

FUNC main AS Integer
  LET names AS List OF String = fs::listDirectory("target/u")
  LET n0 AS String = collections::get(names, 0)
  LET a = hex("listDirectory[0]", n0)
  LET b = hex("canonicalPath", fs::canonicalPath(fs::pathJoin(["target/u", n0])))
  LET d = hex("currentDirectory", fs::currentDirectory())
  LET e2 = hex("executablePath", os::executablePath())
  RETURN 0
END FUNC
```

```
R="/tmp/$(printf 'r\377')"; mkdir -p "$R/target/u"; cd "$R"
printf hi > "target/u/$(printf 'a\377b')"; cp /w/prog ./prog; ./prog
```

- Observed:
  ```
  listDirectory[0] byteLen=3 graphemes=3 upperLen=5 bytes=97,255,98,
  canonicalPath byteLen=20 graphemes=20 upperLen=24 bytes=47,116,109,112,47,114,255,47,116,97,114,103,101,116,47,117,47,97,255,98,
  currentDirectory byteLen=7 graphemes=7 upperLen=9 bytes=47,116,109,112,47,114,255,
  executablePath byteLen=12 graphemes=12 upperLen=14 bytes=47,116,109,112,47,114,255,47,112,114,111,103,
  ```
  (byte 255 inside a String; `upper` changes its byte length.)
- Expected: no String containing byte 255 is ever produced — each call raises `ErrEncoding`
  (or whatever the decided contract is), as `os::args` does for the same bytes in `argv`.

Contrast: `fs::readText` of a file *containing* `a\xffb` raises `ErrEncoding` (77020004) today.

## Root Cause

The helpers copy the host bytes into a fresh arena String by length and never call
`crate::codegen::string::validate::emit_call_validate_utf8` (grep: its only callers are
`os/func_args.rs`, `os/func_prog.rs`, `process/func_receive.rs`,
`fs/gen_read_write/{mod,line}.rs`, `fs/gen_atomic_write/read_path.rs`):

- `src/codegen/builtins/fs/gen_directory/list.rs:lower_fs_list_directory_helper` (`readdir`
  `d_name` → String);
- `src/codegen/builtins/fs/gen_canonical.rs:lower_fs_canonical_path_helper` (`realpath` result);
- `src/codegen/builtins/fs/gen_directory/mod.rs:lower_fs_current_directory_helper` (`getcwd`),
  `lower_fs_temp_directory_helper` (`TMPDIR`);
- `src/codegen/builtins/os/func_executable_path.rs:lower_executable_path` (`readlink
  /proc/self/exe`).

## Goal

- On Linux none of the readers above returns an ill-formed String for a non-UTF-8 name; the
  chosen behaviour is documented on each man page's Errors table.
- Valid UTF-8 names (including NFD and non-ASCII) are returned byte-for-byte as today.

### Non-goals (must NOT change)

- No normalization or lossy replacement of valid names (bug-81 settled byte-exact names).
- `fs::isWithin`/`fs::openWithin` resolution semantics.

## Blast Radius

- The five helpers above — fixed here.
- `fs::isWithin` resolves internally and returns a Boolean — unaffected (no String escapes).
- `os::userHomePath`, `os::appDataPath`, `os::appCachePath`, `fs::tempDirectory` via `HOME`/
  `XDG_*`/`TMPDIR` — covered by bug-1623's environment fix; `fs::tempDirectory` measured here
  too (`TMPDIR=/tmp/t\xff` → bytes `...,116,255,`).
- `os::userName`, `os::hostName` — bug-1623 blast radius (not re-measured).

## Open Decisions

- `fs::listDirectory` with one bad entry: raise for the whole listing, or skip the entry. Raising
  makes such a directory unlistable from MFB; skipping hides a file. Recommend raising (matches
  `os::args`), documented.

## Fix (phase 36, agent B) — one fix with bug-1623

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
