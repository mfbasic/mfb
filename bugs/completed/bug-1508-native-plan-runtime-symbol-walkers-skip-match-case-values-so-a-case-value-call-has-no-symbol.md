# bug-1508: the native plan's runtime-symbol and platform-import walkers never visit a MATCH `CASE` value — `fs::isBuffered(f)`, `io::readLine()` in `CASE a, <expr>` fail the build unlocated ("internal relocation target '_mfb_rt_fs_fs_isBuffered' is not defined")

> **Cause (coordinator, phase 38).** `plan/symbols.rs` (`collect_runtime_symbols_from_ops_with_constants`, `collect_platform_imports_from_ops`) and `validate/capabilities.rs` walk a Match's scrutinee, guard and body but not `case.pattern` values. Same class as 1506/1510 (and 1517, done): visit the pattern values wherever a Match is walked.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; unlocated internal error)

Status: Fixed
Regression Test: `src/target/shared/plan/tests/case_value_walk.rs` (`a_runtime_call_only_in_a_case_value_gets_its_symbol`, `..._gets_its_platform_imports`), `src/target/shared/validate/tests/capability_walk.rs:a_runtime_call_in_a_case_value_is_found`, and `tests/rt-behavior/control-flow/case-value-runtime-symbols-rt` (`fs::isBuffered` and `fs::exists` each only in a `CASE TRUE, <call>` value; golden: the values the `IF` twin prints)

Found by: bug hunt 2026-11-11 (a5)

A runtime call that appears only in a computed `CASE` value is not given its runtime
symbol by the native plan, so the back end emits a `bl` to a symbol that was never
defined and stops with `error: native code internal relocation target
'_mfb_rt_fs_fs_isBuffered' is not defined` (or, for the stdin readers,
`'_mfb_rt_io_io_readLine' is not defined` / `'_mfb_rt_stdin_subscribe' is not defined`) —
no file, no line. This is the next stage after bug-1507: when the helper family is declared
by another use in the module, the census of bug-1507 passes and this one fails.

**The single correct behavior a fix produces:** the symbols (and platform imports) a `CASE`
value needs are collected exactly as for any other expression, so the programs below build
and run as their `IF` twins.

References:

- `mfb spec language pattern-matching` — `CASE "B", "C"` value lists, compared to the
  scrutinee by `=`; the checker accepts computed values (see bug-1507 Open Decisions).
- bug-118 (completed) added the `WHEN` guard to these same walkers ("mirroring the guard
  traversal `validate_nir` performs") but not the case patterns.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64),
`/tmp/bughunt/walkers/c/s1`:

```
IMPORT io
IMPORT fs
FUNC main() AS Nothing
  RES f = fs::open("/tmp/bughunt/walkers/s1.txt", "write")
  LET b = FALSE
  MATCH b
    CASE TRUE, fs::isBuffered(f) : io::print("matched")
    CASE ELSE : io::print("else")
  END MATCH
END FUNC
```

- Observed (exit 1): `error: native code internal relocation target '_mfb_rt_fs_fs_isBuffered' is not defined`
- Expected: builds; prints `matched` (a fresh handle is unbuffered, so `isBuffered` is `FALSE`).

Contrast `/tmp/bughunt/walkers/c/s2`: the same comparison as `IF b = fs::isBuffered(f) THEN
io::print("matched")` builds and prints `matched`.

stdin readers (`io` is a builtin family declared for `io::print`, so bug-1507 does not
fire first):

| program (`LET n = 3` / `MATCH n`) | observed |
| --- | --- |
| `CASE 1, len(io::readLine()) : io::print("x")` (`/tmp/bughunt/walkers/c/p3`) | `internal relocation target '_mfb_rt_io_io_readLine' is not defined` |
| `CASE 0 + len(io::readLine()) : io::print("x")` (`/tmp/bughunt/walkers/c/p8`) | `internal relocation target '_mfb_rt_stdin_subscribe' is not defined` |

(The stdin broadcast helpers are emitted only when a stdin reader's symbol is in the runtime
symbol set — `codegen/engine/builder/module_helpers.rs:lower_core_runtime_helpers`, the
`uses_stdin` test — so the missing symbol also drops `_mfb_rt_stdin_subscribe`.)

## Root Cause

`src/target/shared/plan/symbols.rs` has two hand-written NIR walkers whose `NirOp::Match`
arms visit the scrutinee, `case.guard` and `case.body` but not `case.pattern`
(`NirMatchPattern::Value` / `OneOf`):

- `collect_runtime_symbols_from_ops_with_constants` — the `_mfb_rt_*` symbol set;
- `collect_platform_imports_from_ops` — the platform imports a runtime call needs (a missed
  one would be a link-time undefined import on targets whose `fs`/`os` helpers import libc
  symbols; not separately reproduced).

The validator twin `src/target/shared/validate/capabilities.rs:collect_runtime_calls_from_ops_with_constants`
has the same arm, so a backend-gated call that appears only in a `CASE` value also escapes
capability validation (not reproduced on macOS, where the probed calls are all supported).

## Goal

- Every program above builds at `-O0..-O3` and behaves as its `IF` twin.

### Non-goals (must NOT change)

- Symbol sets of programs without computed `CASE` values (artifact gates).

## Blast Radius

- `symbols.rs:collect_runtime_symbols_from_ops_with_constants`,
  `symbols.rs:collect_platform_imports_from_ops`,
  `capabilities.rs:collect_runtime_calls_from_ops_with_constants` — fixed by this bug.
- `symbols.rs:ops_have_thread_owner` — body-only predicate (a `Bind` of a thread owner), no
  values; unaffected.
- `runtime/usage.rs:push_op_helpers` — same omission at the IR layer: bug-1507.

## Fix Design

Visit each `NirMatchPattern::Value` / `OneOf` value with the case's pre-body `constants`,
exactly as the guard is visited. `nir::visit::walk_op` already walks patterns; porting these
walkers onto `NirVisitor` (overriding only the scope-sensitive arms) removes the class.

## Summary

Three missing arms of one shape. Fix together with bug-1507, or the fs repro moves from that
error to this one.

## Fix (bs57)

As filed. The three walkers (`symbols.rs:collect_runtime_symbols_from_ops_with_constants`, `symbols.rs:collect_platform_imports_from_ops`, `capabilities.rs:collect_runtime_calls_from_ops_with_constants`, each with a hand-written value twin) are now `NirVisitor`s (`nir::visit`, the seam bug-328 made) that override only what is specific to each: the symbol/import/call test at a `RuntimeCall`/`CallResult` value, a `Bind`'s resource close and an `ExitProgram`'s exit imports, and the constant-tracking scope policy (`visit_ops` gives every nested block its own constants; capabilities' loops start from none, as `loop_body_constants` always said). `walk_op` supplies the Match arm, pattern values included, so no hand-listed position remains in these three. Order of collected symbols, imports and calls is unchanged (the visitors keep pre-order and the Bind/ExitProgram sequencing).

Measured, not just argued: `-ncode` of 150 `tests/rt-behavior/{control-flow,fs,io,os,thread,collections}` fixtures built with the fixed compiler and with `/tmp/main-dbg-target/release/mfb` (main) hash identically except the two fixtures this round adds (main cannot build them).

Not fixed here (other open bugs, same chain): the doc's stdin rows (`CASE 1, len(io::readLine())`, p3/p8) now pass the plan, then stop at `error: native code data relocation target '_mfb_rt_stdin_log' is not a data object or defined symbol`, because `codegen/engine/analysis/module_analysis/mod.rs:ops_use_call` (via `module_uses_any_call(STDIN_READER_CALLS)`) skips guards and `NirMatchPattern::OneOf` — bug-1965 lists exactly that walker and arm. The regression fixture therefore uses `fs` calls only; the stdin rows are covered at plan level by the unit tests above.

Spec: `architecture native` (capability collection), `linker import-selection` (platform imports). Existing goldens expected to move: none (measured above for the plan; the full gate is the coordinator's).
