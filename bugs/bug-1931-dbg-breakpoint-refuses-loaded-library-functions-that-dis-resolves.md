# bug-1931: `mfb dbg` `bp nanosleep` (or `_usleep`, `_malloc`) is refused with "no function is named", though `dis nanosleep` finds the same function in the loaded libSystem; a `LINK` program cannot stop in the C function it calls

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (breakpoint name lookup narrower than documented)

Status: Open
Regression Test: (proposed) tests/cli/cli_dbg: in a running program, `bp nanosleep` sets a breakpoint at the address `dis nanosleep 1` shows, and a `LINK` `nanosleep` call stops there

Found by: bug hunt 2026-11-11 (e4)

`breakpoint` looks a name up only among the executable's own symbols, its imports, and
the SD functions `list func` lists. A system library function the program does not import
by name (it reaches it through `dlsym`, as every `LINK` wrapper does, or not at all) cannot
get a breakpoint, even once its library is loaded. `dis` finds it at once. In the same
session `dis nanosleep 1` prints `libsystem_c.dylib`nanosleep: … pacibsp`, while
`bp nanosleep` and `bp _nanosleep` both say `no function is named`.

The contract says the two commands read names the same way:

- `mfb man debug breakpoints`: `<where>` may be "exit, write and the other system
  functions by their C names".
- `mfb man debug stepping`: "dis isPrime or dis exit shows a function you name, the same
  way breakpoint reads a name".
- `mfb spec tooling debugger` § `disassemble`: "dis <function>: resolved as a breakpoint
  name is — symbols spelled <function> (the executable's, its imports' bound addresses,
  and the libraries' via library_functions) …".

The spec's own § Breakpoints "By name" lists only the symbols `list func` shows, so the
two spec paragraphs disagree. The man page and the `dis` paragraph describe the useful
behavior: `bp` should resolve every name `dis` resolves.

Correct behavior: after the libraries are loaded, `bp nanosleep` sets a breakpoint at
libsystem_c's `nanosleep` (the address `dis nanosleep` shows). Before they are loaded, it
is pending, as `bp _exit` is today. A name in several libraries (`_malloc` resolves in
libsystem_malloc and libsystem_kernel) gets one breakpoint per function, or is refused as
ambiguous. Either way `bp` and `dis` agree.

References:

- As quoted above.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, copied and signed with
`scripts/sign-debugger.sh`), macOS aarch64. `tests/rt-behavior/native/native-link-error-source-rt`
copied to `p13` (a `LINK "c" AS libc` block whose `sleepNanos` wraps `SYMBOL "nanosleep"`):

```
$ mfb build --debug -O0 -q .
$ printf 'bp _mfb_linker_libc_sleepNanos\nrun\nbp nanosleep\nbp _nanosleep\ndis nanosleep 1\nbp _usleep\ndis _usleep 1\nbp _malloc\ndis _malloc 1\nq\n' | mfb dbg build/native_link_error_source_rt.out
DBG> run
--[BP] T: 0 P: 0x0000000102474828 F: _mfb_linker_libc_sleepNanos
DBG> bp nanosleep
error: no function is named 'nanosleep'; type 'list func' for the functions
DBG> bp _nanosleep
error: no function is named '_nanosleep'; type 'list func' for the functions
DBG> dis nanosleep 1
libsystem_c.dylib`nanosleep:
    0x0000000192179618 <+0>: pacibsp
DBG> bp _usleep
error: no function is named '_usleep'; type 'list func' for the functions
DBG> dis _usleep 1
libsystem_c.dylib`usleep:
    0x00000001921795c8 <+0>: pacibsp
DBG> bp _malloc
error: no function is named '_malloc'; type 'list func' for the functions
DBG> dis _malloc 1
libsystem_malloc.dylib`malloc:
    0x00000001920daca8 <+0>: mov    x1, x0

libsystem_kernel.dylib`malloc:
    0x00000001922a05e8 <+0>: adrp   x8, 450584
```

`list func *nanosleep*` → `no function matches`, and `list func SD` → `no function matches 'SD'`.
The executable imports only `_exit … _dlopen _dlsym` (`nm -u`), so `nanosleep` is neither SL
nor SD.

- Observed: `bp` refuses every name above. `dis` resolves each of them.
- Expected: `bp nanosleep` → `Set a breakpoint at 0x0000000192179618 in nanosleep.`, and
  the next `run` stops there inside the `LINK` call.

Contrast: `bp _write` (an import) works, pending until the libraries load (`Placed the
pending breakpoint on _write at 0x000000019229d6ec`).

## Root Cause

`Inferior::library_functions` (`src/debugger/mod.rs`, implemented in
`src/debugger/macos/inferior.rs` and `src/debugger/linux/inferior.rs`) is called only from
`src/debugger/disassemble.rs` (the `dis <function>` resolution). The breakpoint name
lookup in `src/debugger/breakpoints/mod.rs` (by-name targets) uses the `list func` set
alone, so a library function the executable does not import is invisible to it.

## Goal

- `bp nanosleep` / `bp _nanosleep` in the repro sets a breakpoint, and `run` stops in it.
- `bp` and `dis <function>` resolve the same set of names. A test asserts this for one
  imported and one non-imported libSystem function.

### Non-goals (must NOT change)

- Pending breakpoints for imports before the libraries load.
- The ambiguity refusal for MFBASIC written names.

## Blast Radius

- `src/docs/spec/tooling/10_debugger.md` § Breakpoints "By name": add the libraries'
  functions, matching § `disassemble`.
- `bpi … at <function>` and `bp r <function>` share the lookup, so they get the same fix.
