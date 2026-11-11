# bug-903: a user `FUNC __mfb_init_globals_<project>` collides with the compiler's global initializer — unlocated internal error

## Cause (coordinator, bug-staging-42)

**Rule:** a compiler-generated function's name is one user code cannot write (the internal sigil).
**Where:** `global_initializer_name` (`src/target/shared/nir/symbols.rs`) returns `__mfb_init_globals_<frag>` with no
sigil, so `function_symbol` puts it in the user `_mfb_fn_` namespace. Every caller goes through this one function.
**Fix changes:** prefix with `crate::internal_name::INTERNAL_SIGIL`; `function_symbol` then gives `_mfb_ifn_...` on its own.
Check `src/debugger/names.rs` and the specs (architecture/13_native-ir, linker/04) for the old spelling.
**Deletes:** nothing. Expected goldens: the `.nplan`/`.ncode` files that name the initializer symbol.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed (bug-staging-42, agent A)
Regression Test: tests/rt-behavior/functions/reserved-global-initializer-name-rt; unit test `symbols::symbol_fragment_tests::the_global_initializer_is_an_internal_name`

The compiler names a project's module-level initializer `__mfb_init_globals_<fragment>`
(`src/target/shared/nir/symbols.rs:global_initializer_name`) and puts it in the
ordinary user function namespace (`_mfb_fn___5F_5Fmfb_5Finit…`). That name is a
valid identifier, `[A-Za-z_][A-Za-z0-9_]*`. A project with globals that also
declares a function with exactly that name fails to build with an internal error
that gives no file or line.

**Correct behavior:** compiler-internal functions take names user code cannot type,
for example the reserved `#` sigil or the `$` sigil used for other internal
functions. The user function then compiles like any other.

References:

- `src/docs/spec/language/02_lexical-structure.md`: `#` "is rejected in user
  identifiers ... precisely so the compiler can use it as the untypeable internal
  sigil".
- `src/docs/spec/threading/05_worker-and-package-functions.md`: "Compiler-internal
  sigil-prefixed functions use a reserved `_mfb_ifn_` namespace instead, which user
  and package functions can never reach". The global initializer is
  compiler-internal but has no sigil, so this protection does not apply to it.
- Found during spec hardening batch B09 (program startup: disassembly of the entry
  showed `bl _mfb_fn__5F_5Fmfb_5Finit_5Fglobals_5Ffr`).

## Failing Reproduction

```
mfb init gx
# gx/src/main.mfb
IMPORT io
LET X AS Integer = 5
FUNC __mfb_init_globals_gx AS Integer
  RETURN 1
END FUNC
FUNC main AS Integer
  io::print(toString(X))
  RETURN 0
END FUNC

mfb build gx -q
```

- Observed: `error: NIR function '__mfb_init_globals_gx' is declared more than once`
  (no location), and no executable.
- Expected: the build succeeds and running prints `5`.

Contrast: `FUNC mfb_init_globals_gx` (one character different) builds and prints `5`.

## Root Cause

`global_initializer_name` builds an identifier-shaped name, so the NIR uniqueness
check in `src/target/shared/validate/mod.rs:validate_nir` (`unique_function_names`)
is the first place that sees the clash.

## Goal

- The internal initializer name cannot be spelled in source (use a sigil, or the
  `_mfb_ifn_` namespace). The repro builds.

### Non-goals (must NOT change)

- The order or semantics of global initialization.

## Blast Radius

- `global_initializer_name`: fixed here.
- Any other identifier-shaped compiler-generated NIR function names: grep `format!("__mfb_`
  in `src/target` and `src/codegen`.

## Resolution (bug-staging-42, agent A)

**Rule restored.** `global_initializer_name` (`src/target/shared/nir/symbols.rs`) now returns
`#mfb_init_globals_<fragment>`: it starts with `crate::internal_name::INTERNAL_SIGIL`, so no user identifier can
spell it, and `function_symbol` maps it to `_mfb_ifn_mfb_5Finit_5Fglobals_5F<fragment>` with no other change. Every
caller (NIR lowering, module layout, the opt1 global/callgraph passes and their tests) goes through the one function.
`display_name` renders it as `__mfb_init_globals_<fragment>` in any message. Specs updated: `architecture/13_native-ir`
(the initializer paragraph and the naming table) and `linker/04_symbols-and-relocations`. The debugger's
`runtime_code_has_no_written_name` test now uses the new symbol (still `Runtime`, no written name).

**RED -> GREEN.** At HEAD the fixture (a project with a global and a user `FUNC
__mfb_init_globals_reserved_5Fglobal_5Finitializer_5Fname_5Frt`) failed: `error: NIR function
'__mfb_init_globals_reserved_5F...' is declared more than once`. With the fix it builds and prints `5` then `1`.
Measured with `target/release/mfb build <fixture> -q && <fixture>/build/*.out`. The debugger (`list func *init*`) shows
the user function as `MU _mfb_fn__5F_5Fmfb_5Finit_5Fglobals_5Fgx  __mfb_init_globals_gx` and the initializer as
`MR _mfb_ifn_mfb_5Finit_5Fglobals_5Fgx  -`.

**Same class, not fixed here:** the `TESTING` desugar's typeable names (`__mfb_test_case_<n>` …) — filed as bug-1481.

**Expected golden moves (not regenerated).** Every native golden of a program with a global names the initializer's
symbol, which changes from `_mfb_fn__5F_5Fmfb_5Finit_5Fglobals_5F<p>` to `_mfb_ifn_mfb_5Finit_5Fglobals_5F<p>`:
the `.nir`/`.nplan` goldens that spell it (`grep -rl init_5Fglobals tests`: `callgraph-dce-rt` `.macos-aarch64.nir`,
`app-mouse-surface` `.app.nir`/`.app.nplan`, `macos-app-mode-term` `.app.nir`/`.app.nplan`), and the `.ncode`/`.ncodesum`
goldens of fixtures with globals (symbol text, and layout order where symbols sort by name). `.ir`/`.ast` goldens do not
move (the initializer is created in NIR lowering). `bash scripts/test-fast.sh --accept reserved-global-initializer-name-rt`:
every step green except the six bug-1308 `.ir` replays already recorded there; the new unit test and the debugger
test pass.
