# bug-1508: the native plan's runtime-symbol and platform-import walkers never visit a MATCH `CASE` value — `fs::isBuffered(f)`, `io::readLine()` in `CASE a, <expr>` fail the build unlocated ("internal relocation target '_mfb_rt_fs_fs_isBuffered' is not defined")

> **Cause (coordinator, phase 38).** `plan/symbols.rs` (`collect_runtime_symbols_from_ops_with_constants`, `collect_platform_imports_from_ops`) and `validate/capabilities.rs` walk a Match's scrutinee, guard and body but not `case.pattern` values. Same class as 1506/1510 (and 1517, done): visit the pattern values wherever a Match is walked.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; unlocated internal error)

Status: Open
Regression Test: (proposed) tests/rt-behavior/control-flow/case-value-runtime-symbols-rt (fs, io stdin and os calls each appearing only in a CASE value, with the helper family declared by another use; golden: the IF twin)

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
