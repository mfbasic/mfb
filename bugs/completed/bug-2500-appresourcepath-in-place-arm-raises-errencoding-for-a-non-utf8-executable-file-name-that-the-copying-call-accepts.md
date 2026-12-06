> **Cause (coordinator, phase 54).** The in-place arm (`collection/assign/string_self_update/host_path.rs:emit_app_resource_prefix`) takes the executable path from `os::executablePath`, which validates every byte, then strips it; the copying call validates only the base it keeps. Fix: the arm validates only the bytes it keeps (or shares the copying call's base), so both forms answer alike; reproduce on a Linux box (`/tmp/ok/$'a\xffb'`).

# bug-2500: `s = os::appResourcePath(s)` raises `ErrEncoding` for a non-UTF-8 executable file name that `os::appResourcePath()` accepts

Last updated: 2026-12-05
Severity: LOW
Class: Correctness (an in-place self-update disagrees with the copying call)

Status: Fixed (phase 54, bug-staging-73 agent A)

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

## Resolution

Reproduced on box 2226 (Debian aarch64, glibc) with the reference compiler (`/tmp/main-dbg-target/release/mfb`, main):
a probe program copied to `/tmp/bs73a_ok_dir/$'a\xffb'` and run from there printed

```
copy /tmp/bs73a_ok_dir/k
in place in place ERR 77020004 k
same FALSE
```

The cause was as the Cause note says: the in-place arm took the whole executable path from the `os.executablePath`
helper, which validates every byte, and stripped it afterwards. Fixed where the rule lives: the arm now takes its base
from the copying helper (`os.appResourcePath("")`, the bare base, validated over exactly the bytes it keeps by
`emit_join_result`) and builds `<base>/` from it. The strip scan, the suffix immediates and the arm's own
`ErrUnsupported` raise are gone — the helper does all three. The same probe with the fixed compiler on the same box
printed `copy .../k`, `in place .../k`, `same TRUE`.

Two consequences, both removed rather than kept dead: `CodeBuilder::module_name` (added for the arm's suffix, read by
nothing else) and `os::resource_base_offset`'s re-export. The empty literal the arm's helper call loads now has its data
object registered in `string_symbols` (`module_self_updates_with(module, "appResourcePath")`).

Regression test: `tests/runtime/rt_host_string_utf8.rs:a_non_utf8_executable_file_name_in_a_good_directory_does_not_matter_on_linux`
(skips off Linux like its sibling; run on a box with `MFB_TEST_REMOTE=linux-aarch64,test@127.0.0.1,2226`). Not run
through cargo on the box: the probe above is that test's program run by hand on the same box (one box run).
The ill-formed-DIRECTORY row (`a_non_utf8_file_name_raises_err_encoding_on_linux`, in place `ERR 77020004 k`) was not
re-run on a box; the arm now reaches the same `emit_join_result` validation the copying row of that test exercises.

Goldens expected to move: none measured — `scripts/artifact-gate.sh target/release/mfb os` is 0 diffs
(`byte-identity/os/os_codegen_cover_rt` holds no in-place `appResourcePath`), and `--accept 'self-update-grow-valid'
'func_os_appResourcePath_*'` passes. Any fixture holding `s = os::appResourcePath(s)` in a `.ncode`/`.ncodesum`
would move (the arm is shorter and calls `os.appResourcePath` instead of `os.executablePath`); the gates the rules
allow found none.

Existing test corrected, only its disproved lines: `lowering_targets.rs:an_app_build_joins_the_resource_suffix_onto_the_executable_directory`
(plan-146-D era, f8b5e4ee3f) pins that an app build's suffix reaches the in-place `appResourcePath`, by comparing the
length of `main` across build modes. `main` no longer holds the suffix immediates (the arm delegates to the helper, by
this bug's design), so the same property is read off `runtime.os.appResourcePath`, which does.
