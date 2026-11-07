# bug-1311: a macOS executable has no header padding, so `install_name_tool -add_rpath` (or any edit that grows the load commands) refuses it

Last updated: 2026-11-07
Effort: small (<1h)
Severity: LOW
Class: Footgun

Status: Open
Regression Test: `tests/cli/cli_macho_apple_tools.rs` (proposed: add `-add_rpath` to `assert_tools_accept`)

Found while fixing bug-958 (bug-staging-34, agent A). Once `__LINKEDIT` is canonical (bug-958),
`strip`, `dyld_info` and in-place `install_name_tool` edits (`-change`, `-rpath` to a
same-length path) succeed on every mfb macOS executable. `install_name_tool -add_rpath` still
fails, for a different reason:

```
install_name_tool: changing install names or rpaths can't be redone for: x (for architecture arm64)
because larger updated load commands do not fit (the program must be relinked, and you may need
to use -headerpad or -headerpad_max_install_names)
```

`src/os/macos/link/macho.rs:code_offset` puts `__text` at the first 4-byte boundary after the
load commands, so there is no free space for a new `LC_RPATH`. ld64 leaves header padding (and
`-headerpad_max_install_names` reserves room for the longest install names), which is what makes
post-link `-add_rpath` work on its outputs. bug-958's Goal lists `-add_rpath`; that item depends on
this bug.

**Correct behavior (owner decision on the amount):** leave enough zero padding between the load
commands and `__text` for at least one added `LC_RPATH` (ld64's default headerpad, or the
`-headerpad_max_install_names` amount). This moves `__text` and every text address in every macOS
executable (self-consistent: everything derives from `code_offset`), but no `.ncode`/`.ncodesum`
golden (those are pre-link).


**Decision (coordinator, owner delegated 2026-11-07):** reserve the `-headerpad_max_install_names` amount ld64 uses, so `install_name_tool -add_rpath` and install-name edits fit after linking. `__text` moves in every macOS executable; no golden records the linked bytes. Update `linker/06_macos-aarch64.md`.

## Failing Reproduction

```
mfb init h && mfb build -q h && cp h/build/h.out x
install_name_tool -add_rpath /tmp/rp x ; echo rc=$?
```

- Observed (bs34-agent-a tree, after bug-958): the error above, `rc=1`. The same on `--debug`
  and `--app` outputs.
- Expected: `rc=0`, `otool -l x` shows the new `LC_RPATH`, and `codesign -f -s - x && ./x` runs.

## Root Cause

`src/os/macos/link/macho.rs:code_offset` = `align(32 + load_commands_size(..), 4)`: no headerpad.

## Blast Radius

- `code_offset` and every address derived from it (all macOS executables, console and `--app`).
- `src/docs/spec/linker/06_macos-aarch64.md` *`__LINKEDIT` layout* (states there is no padding).
