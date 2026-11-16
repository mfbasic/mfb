# bug-2232: on Linux `fs::eof` raises ErrReadFailed on a `/proc` `seq_file` and answers by the 4096-byte measure on a `/sys` attribute, because it measures with `lseek(SEEK_END)`

Last updated: 2026-11-16
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Open
Regression Test: (proposed) extend `tests/rt-behavior/fs/fs-read-linux-pseudo-files-rt` with an `fs::eof` loop over `/proc/version` and `/sys/devices/system/cpu/online`
Found by: bug-1604 fix (bug-staging-54, agent B), on box 2226

bug-1604 made the whole-file reads treat the Linux `lseek(SEEK_END)` measure as a hint.
`fs::eof` (`src/codegen/builtins/fs/gen_read_write/position.rs:lower_fs_eof_helper`)
still decides end of input from that measure, so the usual loop
`WHILE NOT fs::eof(f) ... fs::readLine(f) ... END WHILE` fails on the first `fs::eof` of a
`seq_file`, and on a `sysfs` attribute it would report FALSE after the content (position
23 < measure 4096) and the next `fs::readLine` raises ErrEndOfFile. bug-1604's doc already
notes `fs::size` raising ErrReadFailed on a `seq_file` ("arguably correct (no length
exists)").

## Failing Reproduction

Measured on box 2226 (Debian 12 aarch64 glibc), a linux-aarch64 build:

```
RES f = fs::openFile("/proc/self/status")
WHILE NOT fs::eof(f)
  io::print(fs::readLine(f))
END WHILE
```

raises `7-702-0001` ErrReadFailed at the `fs::eof` line. (`fs::readLine` alone reads the
file to its end and then raises ErrEndOfFile, as documented.) The `sysfs` half is by
reading the code, not run.

## Open Decisions

- Should `fs::eof` on such a file probe with a read (fill the read-ahead buffer and report
  TRUE when it comes back empty) instead of measuring? That is what end of input means for
  a stream; it changes nothing for a stored file.
