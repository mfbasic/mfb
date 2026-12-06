> **Cause (coordinator, phase 51).** `debugger/linux/inferior.rs:insert_breakpoint` writes the trap through `/proc/<pid>/mem` without asking whether the address is code: `Tracee::mappings` (`linux/images.rs`) drops the maps permission field. Rule: bug-1926's (macOS). Fix: `Mapping` records `executable` and `insert_breakpoint` refuses an address no executable mapping holds. Reproduce on a Linux box first.

# bug-2430: the Linux debugger's `bp <address>` on memory that is not code writes the trap instruction into the program's data and leaves it there (the same hazard bug-1926 fixed on macOS)

Last updated: 2026-11-22
Effort: small (<1h) once a Linux AArch64 or riscv64 box is at hand
Severity: MED
Class: Correctness (the debugger changes the program's data; no check that the address is code)

Status: Fixed (bug-staging-70; measured on Linux AArch64, box 2226, Debian 12 glibc)
Regression Test: `tests/cli/cli_dbg/breakpoint_refusal.rs`, now built on the three debugger hosts: `a_breakpoint_on_the_stack_is_refused_and_the_stack_is_untouched`, `a_breakpoint_on_a_string_literal_is_refused_and_the_literal_is_untouched` (AArch64 hosts) and `a_breakpoint_in_a_system_library_is_still_set` (the non-goal: a library's code is still code)

Found by: bug-1926 fix (bug-staging-65)

`src/debugger/linux/inferior.rs:insert_breakpoint` reads the instruction length from the 2 bytes at the address and writes the trap
(`cpu::breakpoint`) through `Tracee::write`, which writes `/proc/<pid>/mem`. Nothing checks the address lies in an executable
mapping, and `/proc/<pid>/mem` writes a private data or stack page without complaint (it forces a copy of a read-only one), so
`bp <address of a string literal>`, `bp <sp>` or `bp <heap address>` overwrites the program's data with the trap bytes and
records a breakpoint there. macOS had the same missing check (bug-1926); there the failed re-protect additionally left the bytes
written after the command reported failure.

**Correct behavior:** as bug-1926 on macOS — `bp <address>` outside an executable mapping is refused with
`error: 0x… is not code: a breakpoint goes on an instruction` before anything is written.

Fix sketch: `Mapping` (`src/debugger/linux/mod.rs`) gains `executable`, read from the permission field of `/proc/<pid>/maps`
(`Tracee::mappings`, `src/debugger/linux/images.rs`, which already splits that line and skips the field); `insert_breakpoint`
refuses an address no executable mapping holds. Reproduce first with `bp <sp value>` then `show mem <sp value> 8` on the box.

## Resolution

Measured on box 2226 before the fix: both refusal tests failed, the debugger answering
`Set a breakpoint at 0x0000fffff0ce0270.` for `bp <sp>` and `Set a breakpoint at
0x0000aaaaccc26000.` for `bp <literal>`; the library test passed. After it, all three pass.

`Mapping` records `executable` from the permission field of `/proc/<pid>/maps`
(`Tracee::mappings`), and `Tracee::insert_breakpoint` calls `Tracee::require_code` before
reading or writing anything (`src/debugger/linux/images.rs`). riscv64 shares that code; it was
not run on a riscv64 box. A riscv64 step's own breakpoints are written at decoded
successor addresses, not through `insert_breakpoint`, and are unchanged.

No golden moves (the debugger emits no program code).
