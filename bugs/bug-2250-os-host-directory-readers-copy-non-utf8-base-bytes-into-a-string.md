> **Cause (coordinator, phase 50).** `os/gen_host_paths.rs:emit_join_result` and `emit_into_result` copy a host base into a `String` by length with no validation; the host-to-String rule of bug-1623/1605 (validate host bytes, raise `ErrEncoding`) was never applied to this family, and the in-place arm's only failure value is `-1` (`ErrUnsupported` in each `target/*/plan.rs`). Fix: both arms validate the base; the in-place arm gets a distinct failure value its three target callers map to `ErrEncoding`.

# bug-2250: `os::userHomePath`, `userDocumentsPath`, `appDataPath`, `appCachePath` and `appResourcePath` copy a non-UTF-8 host base into a String unvalidated

Last updated: 2026-11-16
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (String invariant broken at a host boundary)

Status: Open
Regression Test: (proposed) extend `tests/runtime/rt_host_string_utf8.rs`: `HOME=$'/tmp/h\xff'` for
`os::userHomePath()`/`appDataPath()`/`appCachePath()`/`userDocumentsPath()` (env, runs on macOS), and the
Linux file-name row for `os::appResourcePath()` (base from `/proc/self/exe`)
Found by: bug-1623/1605 fix (phase 36, agent B), auditing bug-1623's Blast Radius

Every `String` is valid UTF-8 by construction (`mfb spec unicode`). bug-1623/1605 made every other
`os`/`fs` host-to-String copy validate the host bytes and raise `ErrEncoding`
(`os::getEnv`/`getEnvOr`/`environ`/`hostName`/`userName`/`version`/`executablePath`/`prog` through
`build_string_from_cstr`/`build_string_from_len`; `fs::listDirectory`/`canonicalPath`/
`currentDirectory`/`tempDirectory` at their copies). The host-directory family does not go through
those builders: `src/codegen/builtins/os/gen_host_paths.rs:emit_join_result` copies the host base
(`HOME`, `XDG_DATA_HOME`/`XDG_CACHE_HOME`, the `user-dirs.dirs` folder, the `passwd` home, the
executable's directory) into the result by length with no validation. Measured on macOS aarch64 with
the bug-1623/1605 fix applied (`/tmp/bs55-b-target/release/mfb`): a probe printing
`strings::byteLen(os::userHomePath())` and `strings::byteLen(os::appDataPath())`, run as
`env HOME=$'/tmp/h\xff' ./build/home.out`, prints `7 40` — the 7-byte `/tmp/h\xff` came back as a
String, and `appDataPath` joined it into its result.

The in-place arm (`s = os::userHomePath(s)`, the internal `os.*Base(dst, cap)` members lowered by
`lower_host_dir` with `into = true`, `emit_into_result`) writes the same bytes into the caller's String
and reports failure only as `-1` (raised as `ErrUnsupported` by the per-target arm in
`src/target/*/plan.rs`), so it has no way to say `ErrEncoding` today.

**Correct behavior:** both arms validate the base (`emit_call_validate_utf8`) and raise `ErrEncoding`;
the in-place arm needs a second failure value its callers map to `ErrEncoding`. Man Errors tables and
`mfb spec stdlib os` (Type and marshalling model, which today names this family as unvalidated) gain it.

## Why not fixed with bug-1623

The bug-1623/1605 Cause note names the copy sites to fix; this family is not among them, and its
in-place arm needs a new failure protocol across three targets' plan arms — a contract change beyond
what those docs settled.

## Validation Plan

- RED: the env case above prints a byteLen counting 0xFF as one byte; GREEN: `ERR 77020004`.
- Both arms (copying and `s = os::userHomePath(s)`), all four POSIX members, and `appResourcePath`.
