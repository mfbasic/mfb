> **Cause (coordinator, phase 54).** The in-place arm (`collection/assign/string_self_update/host_path.rs:emit_app_resource_prefix`) takes the executable path from `os::executablePath`, which validates every byte, then strips it; the copying call validates only the base it keeps. Fix: the arm validates only the bytes it keeps (or shares the copying call's base), so both forms answer alike; reproduce on a Linux box (`/tmp/ok/$'a\xffb'`).

# bug-2500: `s = os::appResourcePath(s)` raises `ErrEncoding` for a non-UTF-8 executable file name that `os::appResourcePath()` accepts

Last updated: 2026-12-05
Severity: LOW
Class: Correctness (an in-place self-update disagrees with the copying call)

Status: Open

Found by: bug-2250's fix (phase 50, agent A). Read from the code, not reproduced: macOS cannot
store a non-UTF-8 file name, so a reproduction needs a Linux box.

The two forms validate different bytes:

- the copying call (`os/func_app_resource_path.rs:lower_app_resource_path`) validates the
  resource base it copies (the executable path with its last components stripped, plus the mode
  suffix), through `os/gen_host_paths.rs:emit_join_result`;
- the in-place arm (`collection/assign/string_self_update/host_path.rs:emit_app_resource_prefix`)
  asks `os::executablePath()` for the whole executable path and strips it afterwards, and
  `os::executablePath` validates every byte of that path.

So for an executable whose own file name is ill-formed UTF-8 in a well-formed directory
(`/tmp/ok/$'a\xffb'` on Linux), `LET p = os::appResourcePath()` succeeds, because the file name is
no part of the result, while `s = os::appResourcePath(s)` raises `ErrEncoding` (77020004).

Expected: both forms answer alike; the result holds none of the file name's bytes, so both
should succeed. The arm needs the executable path's bytes without `os::executablePath`'s check,
validating only the prefix it keeps (or it takes its base from the copying lowering).

A Linux reproduction is a variant of
`tests/runtime/rt_host_string_utf8.rs:a_non_utf8_file_name_raises_err_encoding_on_linux` that
copies the probe to a bad file name in a good directory.
