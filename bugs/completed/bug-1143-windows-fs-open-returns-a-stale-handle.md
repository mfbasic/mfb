# bug-1143: every Windows `fs::openFile` (and `openFileNoFollow`, `openWithin`) hands back a stale value instead of the file handle

Last updated: 2026-10-31
Effort: small (<1h)
Severity: HIGH (file reads and sizes fail on a whole target; regression from bug-696)
Class: Codegen (Windows x86-64)

Status: Fixed (4a204d254, bs27-agent-k; closed by bs27-agent-m)
Regression Test: `cargo test --bin mfb -- windows_open_seams_reload_the_handle_into_c_return_after_the_free` (emit inspection, `src/target/win_x86_64/code.rs` `c_result_tests`); box 206 run below

Found by bs27-agent-k while proving bug-1124; reproduced by the bug-staging-27 coordinator. A candidate fix exists on
branch `bs27-agent-k` (commit 2ec372215, unmerged: it arrived outside phase 8's fixed list).

## Failing Reproduction

```
IMPORT fs
IMPORT io
FUNC main() AS Nothing
  fs::writeText("wf_probe.txt", "hello windows")
  RES f AS fs::File = fs::openFile("wf_probe.txt")
  LET n AS Integer = fs::size(f) TRAP(e)
    io::print("size ERR " & toString(e.code))
    RECOVER -1
  END TRAP
  io::print("size=" & toString(n))
END FUNC
```

`mfb build -q -target windows-x86_64` (main's compiler, bf664e651), run on box 206:

- Observed: `size ERR 77020001`, `size=-1`.
- Expected (and with bs27-agent-k's compiler): `size=13`.

bs27-agent-k also measured `fs::readAll` failing 77020001, and `fs::openFileNoFollow` / `fs::openWithin` refusing every
path with 77030003.

## Root Cause (bs27-agent-k)

Since bug-696 (`05296eca3`), `emit_create_file_w` (`src/target/win_x86_64/code.rs`) frees a buffer after `CreateFileW`,
and the free overwrites `rax`, where the open helpers read the returned handle. The fix reloads the handle into `rax`
after the free.

## Outcome (bs27-agent-m, bug-staging-27)

Fix: `emit_create_file_w` reloads `c_return(0)` from its packed slot after the path-buffer free (commit 4a204d254),
so the open helpers' `sign_extend_word(return_register, c_return(0))` reads the `CreateFileW` handle again. It covers
both callers, `emit_open_file` and `emit_open_delete_on_close_file` (`fs::openData`).

Regression test: `windows_open_seams_reload_the_handle_into_c_return_after_the_free` asserts both seams load
`c_return(0)` after their last call. RED with the reload line removed, GREEN with it
(`cargo test --bin mfb -- windows_open_seams_reload_the_handle`).

Box 206 (Win11 10.0.26200), one probe (`/tmp/p27m/probe`) built `-target windows-x86_64` by main's compiler
(`/tmp/main-dbg-target/release/mfb`, ab69ddc0f) and by bs27-agent-m's, run side by side:

| row | main | fixed |
| --- | --- | --- |
| `fs::openFile` then `fs::size` | `size ERR 77020001` | `size=13` |
| `fs::openFile` then `fs::readAll` | `readAll ERR 77020001` | `readAll=hello windows` |
| `fs::openWithin(root, "inner/f.txt")` | `ERR 77030003` | `ok insidefile` |
| `fs::openFileNoFollow(root\inner\f.txt)` | `ERR 77030003` | `ok insidefile` |

Expected golden moves (the coordinator regenerates): every windows-x86_64 artifact of a program that opens a file
(`fs.open`/`openFile`/`openFileNoFollow`/`openWithin`/`openData`/`createTempFile`, the atomic writers, any path through
`emit_open_file`): one extra `ldr_u64 c_return(0), [sp+PACKED_SLOT]` after the free in `emit_create_file_w`
(e.g. `tests/byte-identity/fs` windows ncodesum). No other target moves.
