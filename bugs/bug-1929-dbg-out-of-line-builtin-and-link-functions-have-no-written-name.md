# bug-1929: `mfb dbg` gives no written name to built-in and `LINK` functions whose code is out of line but not in the runtime helper catalog: `fs::pathJoin`, `isEven` as a value, and `libc::sleepNanos` list as `-`, and `bp <name>` refuses them

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Spec drift (man page promises names the debugger does not give)

Status: Open
Regression Test: (proposed) `src/debugger/names.rs` unit tests: `_mfb_rt_fs_path_join` → `fs::pathJoin`, `_mfb_builtin_isEven_FUNC_28Integer_29_20AS_20Boolean` → `isEven`, `_mfb_linker_libc_sleepNanos` → `libc::sleepNanos`; plus a cli_dbg case `bp fs::pathJoin` stopping in `logPath`'s call

Found by: bug hunt 2026-11-11 (e4). Matches user reports in the untracked `debugger-report.md`
("`bp tls::close` fails: native builtins cannot be breakpoints" bs28-agent-n; "`list func`
shows `-` as the written name for `pollFrom`" Phase 22 agent B). Never filed.

`mfb man debug inspecting` says: "A runtime function that does the work of a built-in
package function shows that function's name, so `_mfb_rt_io_io_print` shows as `io::print`;
the rest of the runtime shows `-`." `mfb man debug breakpoints`: a breakpoint takes "a name
as you wrote it … A function from a package is `package::name`, and a built-in function the
runtime carries out for you is named the same way". Three kinds of out-of-line function
break that promise:

| What you wrote | Symbol that does the work | `list func` | `bp <written name>` |
| --- | --- | --- | --- |
| `fs::pathJoin([...])` | `_mfb_rt_fs_path_join` (MR) | `-` | `no function is named 'fs::pathJoin'` |
| `collections::filter(xs, isEven)` | `_mfb_builtin_isEven_FUNC_28Integer_29_20AS_20Boolean` (MR) | `-` | `no function is named 'isEven'` |
| `libc::sleepNanos(n)` in a `LINK "c" AS libc` block | `_mfb_linker_libc_sleepNanos` (MR) | `-` | `no function is named 'libc::sleepNanos'` |

The program does call each symbol from the user's code: `bp` by symbol stops there, and
`bt` shows the user's function as the caller. So the debugger cannot be stopped by the name
the developer wrote, and the only way in is a long internal symbol. The `LINK` wrapper is
also typed MR ("the MFBASIC runtime every program carries"). The developer wrote it, so by
the man page's MU definition ("one you wrote, in your program or a package it imports") it
is MU.

Correct behavior: each symbol shows the name the developer writes (`fs::pathJoin`,
`isEven`, `libc::sleepNanos`), and `bp`/`dis` take that name. A `LINK` wrapper is MU.

The spec agrees with today's code: in its `list func` naming table, only
`_mfb_rt_<family>_<call>` symbols of a catalog spec get a name, and "any other defined
symbol (other `_mfb_ifn_*`, other `_mfb_rt_*`, …)" is `MR` / `-`. So this is drift between the
man page and the spec plus code. I believe the man page is right, since naming what you
wrote is the point of `--debug`. The spec table should gain these three symbol families.

References:

- `mfb man debug inspecting` § Listing functions; `mfb man debug breakpoints` (the
  `<where>` forms).
- `mfb spec tooling debugger` § `list func` naming table.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, copied and signed with
`scripts/sign-debugger.sh`), macOS aarch64.

1. `examples/debug` copied to `ex`, built `mfb build --debug -O0 -q ex`:

```
$ printf 'list func\nq\n' | mfb dbg ex/build/debug.out | grep -i join
MR   | 0x0000000104c23568 | _mfb_rt_fs_path_join                                | -
$ printf 'bp fs::pathJoin\nbp _mfb_rt_fs_path_join\nrun\nbt 3\nq\n' | mfb dbg ex/build/debug.out
DBG> bp fs::pathJoin
error: no function is named 'fs::pathJoin'; type 'list func' for the functions
DBG> bp _mfb_rt_fs_path_join
Set a breakpoint at 0x000000010017f568 in _mfb_rt_fs_path_join.
DBG> run
--[BP] T: 0 P: 0x000000010017f568 F: _mfb_rt_fs_path_join
DBG> bt 3
* thread #0, task = 'MFB Main'
  * frame #0: 0x000000010017f568 debug.out`_mfb_rt_fs_path_join
    frame #1: 0x0000000100169be8 debug.out`logPath + 1360
    frame #2: 0x000000010016a6d4 debug.out`runRounds + 1568
```

`finish` then `show type string x1` gives the joined log path, so this helper does the work
of `fs::pathJoin`.

2. Project `p15`:

```basic
IMPORT collections
IMPORT io

FUNC main() AS Integer
  LET xs = [1, 2, 3, 4, 5]
  LET ev = collections::filter(xs, isEven)
  LET f AS FUNC(Integer) AS Boolean = isOdd
  io::print(toString(len(ev)) & toString(f(3)))
  RETURN 0
END FUNC
```

`list func MU MB MR` lists `MR | … | _mfb_builtin_isEven_FUNC_28Integer_29_20AS_20Boolean | -`
(and the `isOdd` one). `bp isEven` → `error: no function is named 'isEven'`. `bp` by the
symbol stops, with `main + 1288` as frame #1.

3. `tests/rt-behavior/native/native-link-error-source-rt` copied to `p13`: `list func *sleep*`
lists `MR | … | _mfb_linker_libc_sleepNanos | -`. `bp libc::sleepNanos` → `error: no function
is named 'libc::sleepNanos'`.

- Observed: `-` names, refused written names, and MR for a user-written `LINK` function.
- Expected: `fs::pathJoin`, `isEven`, `libc::sleepNanos` (MU) in the Written name column,
  and `bp` taking each.

Contrast: `_mfb_rt_fs_fs_open` shows as `fs::open`, and `bp fs::open` works, because
`fs.open` is in `supported_helper_specs()`.

## Root Cause

`src/debugger/names.rs:package_member` maps only symbols built from
`supported_helper_specs()` by `symbol_for_call`. `fs.pathJoin` is a `Body::abi_inline`
(`src/codegen/builtins/fs/func_path_join.rs`, `lower_fs_path_join_nl`) whose out-of-line
part is a standalone helper with its own symbol, not a catalog spec. The
`_mfb_builtin_<name>_<type>` function-value wrappers and the `_mfb_linker_<alias>_<name>` LINK
wrappers have no decoding rule in `names.rs`, so they fall to "any other defined symbol →
MR, -".

## Goal

- The three rows above show the written name, and `bp`/`dis` accept it.
- `_mfb_linker_*` LINK wrappers are MU.

### Non-goals (must NOT change)

- Names of catalog helpers and of `_mfb_ifn_*` package functions.
- Ambiguity rules: `isEven` used at two types gives two wrappers, which a bare `bp isEven`
  must refuse as ambiguous, as overloads are today.

## Blast Radius

- Other `abi_inline` built-ins with standalone helpers (`grep -rn "Body::abi_inline" src/codegen/builtins`):
  each has the same gap. Not enumerated one by one.
- `src/docs/spec/tooling/10_debugger.md` naming table and `src/docs/man/debug/` inspecting
  page: update with the fix.
