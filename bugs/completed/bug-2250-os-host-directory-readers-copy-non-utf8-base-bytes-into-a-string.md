> **Cause (coordinator, phase 50).** `os/gen_host_paths.rs:emit_join_result` and `emit_into_result` copy a host base into a `String` by length with no validation; the host-to-String rule of bug-1623/1605 (validate host bytes, raise `ErrEncoding`) was never applied to this family, and the in-place arm's only failure value is `-1` (`ErrUnsupported` in each `target/*/plan.rs`). Fix: both arms validate the base; the in-place arm gets a distinct failure value its three target callers map to `ErrEncoding`.

# bug-2250: `os::userHomePath`, `userDocumentsPath`, `appDataPath`, `appCachePath` and `appResourcePath` copy a non-UTF-8 host base into a String unvalidated

Last updated: 2026-11-16
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (String invariant broken at a host boundary)

Status: Fixed (bug-staging-69, agent A)
Regression Test: `tests/runtime/rt_host_string_utf8.rs` — `an_ill_formed_host_directory_base_raises_err_encoding`,
`a_well_formed_host_directory_base_round_trips`, and the `appResourcePath` rows of
`a_non_utf8_file_name_raises_err_encoding_on_linux`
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

## Resolution

- **One validation, both arms.** `os/gen_host_paths.rs:emit_validate_base` runs the shared UTF-8
  validator over the host base before a byte of it is copied: in `emit_join_result` (the copying
  call, `appResourcePath` included) it raises `ErrEncoding` through a fourth tail of
  `emit_path_error_tails`; in `os/gen_host_base.rs` (`emit_into_result` and the Windows known-folder
  `*Base` body) the
  helper returns a second failure value, `BASE_ILL_FORMED` (-2, beside -1), and the in-place arm
  (`string_self_update/grow.rs`) raises `ErrEncoding` for it and `ErrUnsupported` for -1, leaving
  the binding as it was. The Cause note's "three target callers" are the one arm in `grow.rs`: the
  per-target `plan.rs` rows only declare the helpers' imports.
- The five members declare `ErrEncoding` (man Errors tables and prose), the in-place arm's message
  is registered with the family's other error strings, and `mfb spec stdlib os` (Type and
  marshalling model, `appResourcePath`, the in-place self-update, the Error model) says so.

### Checks

- RED: `HOME=$'/tmp/h\xff'` returned `userHomePath 7`, `userHomePath in place 9`, … `appCachePath
  in place 43` for all eight rows. GREEN: `rt_host_string_utf8` 6/6 on macOS aarch64.
- Linux aarch64 glibc (box 2226): `a_non_utf8_file_name_raises_err_encoding_on_linux`, the
  `appResourcePath` copying and in-place rows included, passes.
- `scripts/test-fast.sh --test rt_host_string_utf8 --artifact os`: everything green but the artifact
  gate below.

### Goldens expected to move

`tests/byte-identity/os/golden/os_codegen_cover_rt.<target>.ncodesum`, all five targets. On macOS
aarch64 the `-ncode` differs from main in the five host-directory helpers; `_mfb_fn_main` differs
only in the numbering of its string symbols (the diff is empty once each is read as its value).

### Found while fixing

bug-2500: the in-place `appResourcePath` arm validates the whole executable path (through
`os::executablePath`), so it refuses a non-UTF-8 file name the copying call never copies.

