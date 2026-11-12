# bug-1930: `mfb dbg` `show mem` over a breakpoint shows the debugger's `brk #0` (`00 00 20 d4`) instead of the program's bytes, while `dis` at the same address shows the real instruction

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (inspection shows the debugger's own patch as program memory)

Status: Open
Regression Test: (proposed) tests/cli/cli_dbg: `bp fact` then `show mem fact 8` prints the same bytes as before the `bp` (`ff 83 01 d1 fe 03 00 f9`)

Found by: bug hunt 2026-11-11 (e4)

Each breakpoint keeps the 4 bytes it replaced (`Task::insert_breakpoint` stores them in
`self.breakpoints`), and `dis` shows those saved bytes: at a breakpoint on `fact`, `dis fact 1`
prints `sub sp, sp, #0x60`. `show mem` reads the live memory and prints `00 00 20 d4`, the
`brk #0` the debugger wrote. The same goes for every location read: `bpi [<code address>] …`
tests and `j x1=[…]` values. A user reading code bytes, or checking whether a
patched instruction is right, sees an instruction the program never had.

Correct behavior (lldb's `memory read` does this): every read of the program's memory
for display or for a test puts each breakpoint's saved bytes over its `brk`, so `show mem`
gives the bytes the program has without the debugger. `dis` and `show mem` then agree.

References:

- `mfb man debug inspecting` § Reading memory ("show mem prints raw bytes … show mem reads
  any memory the program has").
- `mfb spec tooling debugger` § `show mem`. It does not say breakpoint bytes show through.
  The spec's Breakpoints bullet ("insert_breakpoint saves the 4 bytes") is what makes the
  program's own bytes available.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, copied and signed with
`scripts/sign-debugger.sh`), macOS aarch64. Project `p1` (any `--debug -O0` program with a
function `fact`):

```
$ printf 'show mem fact 8\nbp fact\nshow mem fact 8\ndis fact 2\nq\n' | mfb dbg build/p1.out
DBG> show mem fact 8
Memory at 0x000000010007478c (fact):
0x000000010007478c ff 83 01 d1 fe 03 00 f9                         | . . . . . . . .
DBG> bp fact
Set a breakpoint at 0x000000010007478c in fact.
DBG> show mem fact 8
Memory at 0x000000010007478c (fact):
0x000000010007478c 00 00 20 d4 fe 03 00 f9                         | . .   . . . . .
DBG> dis fact 2
p1.out`fact:
    0x000000010007478c <+0>: sub    sp, sp, #0x60
    0x0000000100074790 <+4>: str    x30, [sp]
```

With a second `bpi x0 eq 1 at fact+4`, `show mem fact 8` prints `00 00 20 d4 00 00 20 d4`.

- Observed: `00 00 20 d4` where the program has `ff 83 01 d1`.
- Expected: `ff 83 01 d1 fe 03 00 f9`, the same as before the `bp`.

## Root Cause

- The `Inferior` trait (`src/debugger/mod.rs`) has two reads: `read` (live memory) and
  `read_code` (`src/debugger/macos/inferior.rs:<impl Inferior for Task>::read_code`, which
  puts each breakpoint's original instruction back). `dis` uses `read_code`
  (`src/debugger/disassemble.rs`: "Code is read with every breakpoint's original
  instruction in"). `show mem` and the `[…]` location reads use `read`, which has the
  `brk` words in it (guess at the exact call sites, from the measured output).

Fix: have `show mem` and the location reads that print or test values read through the
overlay that `read_code` uses. Keep the raw `read` for the patcher.

## Goal

- The repro's second `show mem` matches its first.

### Non-goals (must NOT change)

- `patch`/`insert_breakpoint`, which must keep reading the live bytes.

## Blast Radius

- `show mem`, `show arena` dumps, `bpi` `[…]` tests, `j` values read from memory, `wp`'s
  "value now" (only if a watchpoint were placed over code).
- Linux backends: same read path. Not measured.
