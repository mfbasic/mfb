# bug-1906: on windows-x86_64, `os::prog()` in a program whose `main` takes no `args` fails to build: `native code external relocation target 'GetCommandLineW' is not imported`

> **Cause (coordinator, phase 47).** `os.prog` turns on argv capture (`module_layout.rs`: `capture_args` for `os.args` or `os.prog`) but the Windows import tables in `src/target/win_x86_64/plan.rs` (`entry_imports`) add the argv imports only when `entry.accepts_args`. Fix: derive the imports from the same condition that emits `emit_build_argv_utf8` (one predicate shared by both), not a second list.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected on one target; internal link error reaches the user)

Status: Fixed (bug-staging-66, agent A) — awaiting the coordinator's golden proof
Regression Test: tests/cli/cli_entry_args.rs `windows_prog_only_program_imports_the_argv_apis` (console and `-app`; RED at HEAD with `external relocation target 'GetCommandLineW' is not imported`) and `windows_argv_imports_follow_whether_the_program_reads_argv` (guard: a silent no-args `main` imports no argv API, an `os::args`-only one does); `tests/rt-behavior/os/func_os_prog_valid` now builds for windows-x86_64

Found by: bug hunt 2026-11-11 (U) — cross-target build sweep

`os::prog` is advertised by the Windows backend (`src/target/win_x86_64/mod.rs`
runtime call list) and builds on macos-aarch64, linux-x86_64, linux-aarch64 and
linux-riscv64. On windows-x86_64, using it from a program whose entry is
`FUNC main() AS …` (no `args` parameter) and that never calls `os::args` makes the
build fail at link time with an internal relocation error. `--app` builds fail the
same way. Declaring `main(args AS List OF String)` hides the bug.

**Correct behavior:** the program builds for windows-x86_64 like on every other
target, and `os::prog()` returns argv[0] (`./mfb man os prog`).

References:

- `./mfb man os prog` — "returns the program name exactly as the host supplied it
  in argv[0]"; no platform restriction.
- `.ai/arch-abi.md` "Windows codegen verification".

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64 host:

```
mfb init wp
cat > wp/src/main.mfb <<'EOF'
IMPORT os
IMPORT io

FUNC main() AS Integer
  io::print(os::prog())
  RETURN 0
END FUNC
EOF
mfb build -q --target windows-x86_64 wp
```

- Observed: `error: native code external relocation target 'GetCommandLineW' is not imported`, exit 1.
- Expected: `Wrote executable to wp/build/wp.exe`.

Measured matrix (same source):

| Build | Result |
| --- | --- |
| `--target windows-x86_64`, `-O0`/`-O1`/`-O2`/`-O3` | link error ✗ |
| `--app --target windows-x86_64` | link error ✗ |
| `--target macos-aarch64` / `linux-x86_64` | `Wrote executable …` ✓ |
| windows-x86_64, `main(args AS List OF String)` + `os::prog()` | ✓ |
| windows-x86_64, `os::executablePath()` instead | ✓ |

The existing fixture `tests/rt-behavior/os/func_os_prog_valid` (prints `os::prog()`
and `os::executablePath()` from a no-args `main`) reproduces it directly.

## Root Cause

`os.prog` turns on argv capture: `src/codegen/engine/builder/module_layout.rs` sets
`capture_args: module_uses_any_call(module, &["os.args", "os.prog"])`, and on Windows
(`defers_arg_capture` = true) the entry then calls
`src/target/win_x86_64/code.rs:emit_build_argv_utf8`, which emits
`call_external(…, "GetCommandLineW", KERNEL32, …)` and `CommandLineToArgvW`,
`LocalFree`, `WideCharToMultiByte`.

The imports for that code are declared in two places in
`src/target/win_x86_64/plan.rs`, and neither covers `os.prog`:

- `entry_imports` adds them only when `entry.accepts_args`;
- `runtime_imports` has an `"os.args" => vec![GetCommandLineW, CommandLineToArgvW, LocalFree, WideCharToMultiByte]`
  arm but no `"os.prog"` arm.

So the capture trigger (`["os.args", "os.prog"]`) and the import trigger
(`accepts_args || "os.args"`) disagree for exactly the `os.prog`-only case.

## Goal

- The reproduction builds for windows-x86_64 (console and `--app`), and
  `func_os_prog_valid` builds for every registered target.
- The import set derives from the same predicate as `capture_args`, so the two cannot
  drift again.

### Non-goals (must NOT change)

- macOS/Linux argv capture (they receive argv at entry).
- The import set of programs that use neither `os.args` nor `os.prog` and have a
  no-args entry (byte-identical output).

## Blast Radius

- `src/target/win_x86_64/plan.rs:runtime_imports` / `entry_imports` — fixed.
- `src/target/win_x86_64/app/mod.rs` — the app entry also builds argv "via
  GetCommandLineW itself (plan-66-B)"; measured failing the same way, same fix.
- Other Windows helpers whose emitted externals are not in `runtime_imports` — the
  cross-target sweep (~420 fixtures × 4 cross targets at -O1, plus a -O3 sweep) found
  no other "is not imported" error.

## Fix (agent A, bug-staging-66)

One predicate, `entry_reads_args(module)` (`src/codegen/engine/analysis/module_analysis/mod.rs`:
`entry.accepts_args || module_captures_args(module)`), now decides everything the entry does with argv:
`worker_passes_args` and `capture_args` in `module_layout.rs` (the latter via `module_captures_args`, which also
gates the `os_args` data region) and the Windows import table. `entry_imports` in `src/target/win_x86_64/plan.rs`
adds GetCommandLineW / CommandLineToArgvW / LocalFree / WideCharToMultiByte under `entry_reads_args`, which is the
condition under which `lower_program_entry` calls `emit_build_argv_utf8`
(`defers_arg_capture && (capture_args || language_entry_accepts_args)`). The `"os.args"` arm of `runtime_imports`
was the second list and is deleted (the entry import covers it; `os.args` imports are now attributed to `_start`).

Measured: before, `mfb build -q --target windows-x86_64` of the repro and `--app` both printed
`error: native code external relocation target 'GetCommandLineW' is not imported` (exit 1); after, both print
`Wrote executable to wp/build/wp.exe`; `func_os_prog_valid` builds for windows-x86_64. The Windows box
(`ssh test@192.168.1.206`) timed out on connect, so no run of the built `.exe` was done (not faked).

Goldens expected to move: none. `grep -rl GetCommandLineW tests` finds only `tests/cli/cli_entry_args.rs` and
`tests/rt-behavior/os/os-args-basic/src/main.mfb`, so no committed golden carries a Windows import table; the
only emitted difference is the `required_by` attribution of an `os.args` import in a no-args `main` (`_start`
instead of the calling function) and the newly valid `os.prog`-only link.
