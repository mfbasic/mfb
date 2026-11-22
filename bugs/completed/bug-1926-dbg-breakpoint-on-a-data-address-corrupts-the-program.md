# bug-1926: `mfb dbg` `bp <address>` on memory that is not code writes `brk` into the program's data: a literal is corrupted even when the command reports failure, and a heap address breaks the value and makes its page read-only

> **Cause (coordinator, phase 46).** `Task::patch` (`src/debugger/macos/threads.rs`) writes `brk` into any address whose 4 bytes can be read and forces R|X on the page afterwards; nothing checks the address is in executable memory, and a failed final protect leaves the bytes written. Fix: ask the kernel for the region's protection before patching, refuse a non-executable page with an error that leaves memory untouched, and restore the original bytes and protection on any failure.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (the debugger changes the program's data; a failed command leaves a change behind)

Status: Fixed (bug-staging-65; macOS. The Linux backend has the same missing check: filed as bug-2430, not fixed here)
Regression Test: `tests/cli/cli_dbg/breakpoint_refusal.rs`: `a_breakpoint_on_a_string_literal_is_refused_and_the_literal_is_untouched` and `a_breakpoint_on_the_stack_is_refused_and_the_stack_is_untouched` (both failed before the fix: the stack `bp` was accepted, `Set a breakpoint at 0x…`; the literal's bytes became `00 00 20 d4`), and `a_breakpoint_in_a_system_library_is_still_set` (the non-goal: shared-cache code)

Found by: bug hunt 2026-11-11 (e4)

`breakpoint <address>` takes any address and writes `brk #0` (`00 00 20 d4`) there. It
does not check that the address is code. On macOS, `Task::patch` makes the page writable,
writes the 4 bytes, and then sets the page back to `VM_PROT_READ | VM_PROT_EXECUTE`. Two
things go wrong:

1. **A failed `bp` still changes memory.** On the program's read-only data page
   (`__DATA_CONST`, where string literals live), the write succeeds but the change back to
   read+execute fails with `protection failure`. `bp` prints an error, records no
   breakpoint, and never puts the bytes back. The literal stays corrupted: `"a "`
   prints as `"\0\0 \xd4"...`, so the program's `a 15` line comes out as `  15`. Nothing
   in the session can undo it (`list breakpoint` says `no breakpoints`).
2. **A heap address is accepted.** On an arena page, both protection calls succeed. The
   value there is overwritten with `0xd4200000`, and the page is left read+execute, no
   longer writable. The program prints a wrong number, then faults
   (`--[XC] … a bad memory access`) the next time it writes to that page.

Correct behavior: a breakpoint goes only on code. An address that is not in an executable
mapping is refused before anything is written, for example `error: 0x… is not code: a
breakpoint goes on an instruction`. When any step of `patch` fails, the bytes and the
protection it changed are put back before the error is reported, so a refused `bp` leaves
the program as it was.

References:

- `mfb man debug breakpoints`: "`<where>` is an address … or a function name"; "A
  breakpoint stops the program when any thread reaches it". It never says a breakpoint
  can change a program's data.
- `mfb spec tooling debugger` § Breakpoints ("By address: one breakpoint at that address")
  and the macOS backend bullet "insert_breakpoint saves the 4 bytes at the address and
  writes brk #0 … and set back to VM_PROT_READ | VM_PROT_EXECUTE".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, copied and signed with
`scripts/sign-debugger.sh`), macOS aarch64. Project `p1`, `src/main.mfb` holds
`io::print("a " & toString(apply(add, 5)))` and more lines after it. In the file,
`_mfb_fn_main` is at 0x10000192c and the `"a "` literal's text at 0x100010288, which is
`main+0xe95c` (both from `nm` and a byte search of `build/p1.out`).

Case 1, a literal:

```
$ mfb build --debug -O0 -q .
$ printf 'show mem main+0xe954 16\nbp main+0xe95c\nshow mem main+0xe954 16\nrun\nq\n' | mfb dbg build/p1.out
DBG> show mem main+0xe954 16
Memory at 0x0000000104d30280 (main+0xe954):
0x0000000104d30280 02 00 00 00 00 00 00 00 61 20 00 00 00 00 00 00 | . . . . . . . . a   . . . . . .
DBG> bp main+0xe95c
error: cannot change the instruction at 0x0000000104d30288: (os/kern) protection failure
DBG> show mem main+0xe954 16
Memory at 0x0000000104d30280 (main+0xe954):
0x0000000104d30280 02 00 00 00 00 00 00 00 00 00 20 d4 00 00 00 00 | . . . . . . . . . .   . . . . .
DBG> run
  15
b 10
…
```

- Observed: the `bp` is refused, but `61 20` ("a ") has become `00 00 20 d4`. The program
  prints `\0\0 15` (shown as `  15`) where it prints `a 15` without the debugger.
- Expected: the `bp` is refused and the bytes are still `61 20 00 00`. The program prints `a 15`.

Case 2, the heap (the lambda's closure block, from `x28` at its entry):

```
DBG> bp _mfb_fn__24lambda0
DBG> run
--[BP] T: 0 P: 0x00000001024e7150 F: (lambda) _mfb_fn__24lambda0
DBG> show mem 0x7001680000 16
0x0000007001680000 54 72 4e 02 01 00 00 00 0a 00 00 00 00 00 00 00 | T r N . . . . . . . . . . . . .
DBG> bp 0x7001680008
Set a breakpoint at 0x0000007001680008.
DBG> bp r _mfb_fn__24lambda0
DBG> run
a 3558866949
--[XC] T: 0 P: 0x00000001024f1470 F: _mfb_rt_int_to_string+0xb4 X: a bad memory access at 0x0000007001680020
```

- Observed: the captured `base` (10) is now `0xd4200000`. `add(5)` prints `3558866949`
  instead of `15`, then the program faults writing the page the breakpoint left read-only.
- Expected: `bp 0x7001680008` refused, `a 15`, and the program runs to `--[EX] Program exit (0)`.

Contrast: `bp fact+0x100000` (past `__TEXT`, into a page that cannot be made writable) is
refused with `(os/kern) protection failure` and changes nothing, because the first
`mach_vm_protect` fails before the write.

## Root Cause

- `src/debugger/macos/threads.rs:Task::patch`: protect RW|COPY → `mach_vm_write` →
  protect R|X. When the last protect fails, the written bytes are not restored, and the
  error is returned. It also forces R|X onto any page it patched, whatever the page's
  protection was before (RW for an arena page).
- `src/debugger/macos/inferior.rs:Task::insert_breakpoint` and the address path in
  `src/debugger/breakpoints/mod.rs` do no check that the address is in executable memory.
  The only checks are instruction alignment and that 4 bytes can be read.

Fix: before patching, ask `mach_vm_region` for the page's protection and refuse a page
without `VM_PROT_EXECUTE`. In `patch`, keep the original protection and restore the
bytes and that protection on any failure.

## Goal

- Both cases above: `bp` refused, `show mem` unchanged, program output unchanged.
- `bp` on a function or a code address works as today.

### Non-goals (must NOT change)

- Breakpoints in the system's shared-cache code (`bp _exit`, `bp _write`), which need
  `VM_PROT_COPY` and work today.

## Blast Radius

- `src/debugger/macos/threads.rs:Task::patch` is also used by `remove_breakpoint` and by
  the debugger's own breakpoints (finish, breakerror). Restoring on failure helps them too.
- `src/debugger/linux/images.rs` writes through `/proc/<pid>/mem`, which writes data pages
  without complaint. Same hazard on Linux. Not measured (macOS-only session).
- `show mem` at a breakpoint shows `00 00 20 d4` rather than the program's own bytes
  (`bp fact` then `show mem fact 8` prints `00 00 20 d4 fe 03 00 f9`, though `dis fact 2`
  prints the real `sub sp, sp, #0x60`). That is a separate display issue, filed as bug-1930.
