# bug-1143: every Windows `fs::openFile` (and `openFileNoFollow`, `openWithin`) hands back a stale value instead of the file handle

Last updated: 2026-10-31
Effort: small (<1h)
Severity: HIGH (file reads and sizes fail on a whole target; regression from bug-696)
Class: Codegen (Windows x86-64)

Status: Open
Regression Test: (proposed) a Windows box run: `fs::openFile` then `fs::size` / `fs::readAll` on box 206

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
