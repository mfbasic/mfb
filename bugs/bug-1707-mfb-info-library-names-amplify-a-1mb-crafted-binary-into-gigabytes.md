# bug-1707: `mfb info` on a crafted 1 MB ELF/PE allocates and prints gigabytes — every `DT_NEEDED` / import-descriptor name is an unbounded copy of the same NUL-less string

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Security (resource exhaustion on untrusted input)

Status: Open
Regression Test: (proposed) `src/os/tests/` unit test for `inspect` — an ELF whose `PT_DYNAMIC` has N `DT_NEEDED` entries all naming offset 0 of a `DT_STRTAB` with no NUL, and a PE whose import directory has N descriptors naming one NUL-less RVA, must return in bounded memory (e.g. total library-name bytes capped)

Found by: bug hunt 2026-11-11 (b6)

`mfb info <binary>` is documented as a tool for inspecting an executable (`mfb info --help`:
"Inspect an executable and report what the MFBASIC linker recorded in it ... the shared
libraries it loads"). Its input is untrusted by nature — you run it on a binary to find out
what it is. The ELF and PE readers collect one owned `String` per `DT_NEEDED` entry / import
descriptor, each copied from the name's offset up to the next NUL with no length cap. A
crafted file where every entry points at the same long run of non-NUL bytes makes memory and
output grow as (entries × string length) — quadratic in the file size. A 1 MB file costs
~0.85 GB RSS and 400 MB of stdout; a 1.4 MB PE reached 7.2 GB RSS within two minutes and
was still growing when killed. Larger files exhaust the host.

**The single correct behavior a fix produces:** `mfb info` memory and output are bounded
linearly by the file size (or a fixed cap): a library name longer than a sane bound
(e.g. 4096 bytes, `PATH_MAX`) or without a terminating NUL inside its table is rejected or
truncated, and the total number/bytes of reported names is capped.

References:

- `mfb info --help` (contract quoted above); `mfb spec package-manager signing` — "mfb info
  <binary> reads the blob back".
- AGENTS/brief: "huge memory use" on untrusted input.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64). Base binaries are
`mfb init exe1` built with `--target linux-x86_64` (`exe1-glibc.out`) and `--target
windows-x86_64` (`exe1.exe`). The generators (in `/tmp/bughunt/mfpfuzz/tools/`):

- `elfbomb.py src out N L` — appends L bytes of `A` + NUL, then a dynamic array
  `DT_STRTAB=<vaddr of the As>`, N × `DT_NEEDED 0`, `DT_NULL`; repoints `PT_DYNAMIC` at it and
  widens the first `PT_LOAD`'s `p_filesz` so the vaddr maps. No `DT_STRSZ`.
- `pebomb.py src out N L` — appends L `A`s + NUL and N import descriptors whose name RVA is
  the As; remaps the `.text` section header over the appended bytes and points data directory
  `[1]` at the descriptors.

Small instance shows the shape:

```
$ python3 elfbomb.py exe1-glibc.out small.elf 3 10 && mfb info small.elf
File: small.elf
Format: ELF
Architecture: x86-64
Linking: dynamic (interpreter /lib64/ld-linux-x86-64.so.2)
Libraries:
  AAAAAAAAAA
  AAAAAAAAAA
  AAAAAAAAAA
Compiler: mfb 0.1.0
Signed: no
```

Measured (`/usr/bin/time -l`):

| input | file size | max RSS | stdout |
| --- | --- | --- | --- |
| ELF, N=400, L=1 000 000 | 1 047 393 B | 840 581 120 B | 400 001 361 B |
| ELF, N=1600, L=1 000 000 | 1 066 593 B | 3 211 853 824 B | (to /dev/null) |
| PE, N=400, L=1 000 000 | 1 043 861 B | 856 506 368 B | 400 001 301 B |
| PE, N=20000, L=1 000 000 | 1 435 861 B | 7 251 568 KB RSS at 2 min (`ps -o rss`), killed | — |

- Observed: memory and output ≈ N × L.
- Expected: bounded (linear in file size, or capped) — `Libraries:` lists at most a capped
  number of bounded names, or the binary is reported malformed.

Contrast: Mach-O is immune — `src/os/inspect.rs:mach_o_command_string` reads the string from
inside its own load command, so each name is bounded by its command and the total by the file.

## Root Cause

`src/os/inspect.rs:elf_dynamic_names` — when `DT_STRSZ` is absent the table is
`bytes[offset..]` (the rest of the file), and each `DT_NEEDED`/`DT_RPATH`/`DT_RUNPATH`
value is mapped through `c_string`, which copies up to the first NUL (`c_bytes` "all of them
when there is none"). Entries are not deduplicated and not capped.
`src/os/inspect.rs:pe_import_dlls` — each import descriptor's name RVA maps to
`bytes[offset..]` and is copied with `c_string`, same pattern; the descriptor loop runs to the
end of the file. `src/cli/info.rs:render` then formats all of them into one `String` before
printing (doubling the peak).

## Goal

- The two crafted inputs above complete in well under a second with RSS bounded by a small
  multiple of the file size.

### Non-goals (must NOT change)

- The report for real mfb-built ELF/PE/Mach-O binaries (`tests/` `mfb info` goldens).

## Blast Radius

- `src/os/inspect.rs:elf_dynamic_names` — fixed by this bug.
- `src/os/inspect.rs:pe_import_dlls` — fixed by this bug.
- `src/os/inspect.rs:mach_o_command_string` — unaffected (bounded by its command).
- `src/os/inspect.rs:inspect_elf` `PT_INTERP` `c_string(path)` — bounded by the segment, one
  copy — unaffected.

## Fix Design

Cap a single name (e.g. 4096 bytes; a name with no NUL within the cap is malformed and
skipped or the binary is rejected) and cap the entry count (or dedupe by offset). Bounding the
name length alone already makes the total linear (`entries ≤ file/16`, each ≤ 4096).

## Validation Plan

- Regression test(s): the unit test above.
- Runtime proof: rerun the four rows of the table; each finishes fast with small RSS.
- Doc sync: none expected.
