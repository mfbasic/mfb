# bug-1702: through `IMPORT pkg AS alias`, a call that omits a defaulted parameter passes nothing in its place — the callee reads garbage (`481059930128` for `= 10`, `""`/segfault for a String default) — and a named argument is not routed to its parameter (`alias::third(1, c := "q")` → `TYPE_CALL_ARGUMENT_MISMATCH` on argument 2)

> **Cause (coordinator, phase 28).** Rule: a call through `IMPORT pkg AS alias` resolves to the same canonical callee a plain import does (`canonical_import_name`) before ANY signature lookup; defaults and named arguments are normalized against that signature.
> Place: `src/ir/lower/call_args.rs:normalize_local_call_arguments` looks `context.function_params` up by the written spelling (`d.dLit`), which misses the canonical key (`defs.dLit`), while its caller `lower_local_call_arguments` already falls back through the canonical name.
> Fix: resolve the callee once, through `canonical_import_name`, and pass the resolved signature to both functions (so the two stop resolving separately). In-project and plain-import behaviour, plan-136-A default classification and the hidden-default mechanism unchanged.
> Deletes: the second, uncanonicalized lookup.

Last updated: 2026-11-14
Effort: small (<1h)
Severity: HIGH
Class: Memory-safety (silent wrong result / SIGSEGV from a valid program; the plain-import twin is correct)

Status: Fixed (bug-staging-47)
Regression Test: tests/rt-behavior/packages/alias-import-default-args-rt — a `file:packages/defs` source package with the repro's exports; `main` imports it both as `defs` and `AS d` and prints each call in both forms on one line (`exported 10 10`, …, `named 1/5/q 1/5/q`, `named all 2/5/w 2/5/w`)

Found by: bug hunt 2026-11-11 (K)

Default arguments and named arguments work for an imported package under its own name
(`IMPORT defs` / `defs::dLit()` → 5) and in-project. Under an import alias (`IMPORT defs AS
d`) the same calls compile without a diagnostic and pass the written arguments positionally
with nothing appended: `d::dLit()` prints `0` or `481059995648`, `d::dExported()` (default
`= Base`, an exported `LET Base = 10`) prints `481059930128`, a String default reaches the
callee as an invalid string and the program segfaults (exit 139), and `d::third(1, c := "q")`
puts `"q"` into parameter 2 and is refused at the merged gate as a type mismatch. Every value
is uninitialized-register garbage — the "number" differs run to run and build to build.

Both `.mfp` and source-directory dependencies behave the same; the alias is the trigger. A
call that writes every argument (`d::dLit(9)`, `d::third(1, 2, "r")`) is correct.

**The single correct behavior a fix produces:** `alias::f(...)` lowers exactly as `pkg::f(...)`
does — omitted defaulted parameters are filled with the exporting package's defaults
(plan-136-B), named arguments are routed by parameter name — and the alias and plain forms
print identical output.

References:

- `mfb spec language modules-and-packages` — "IMPORT packageName AS aliasName binds the package to aliasName in the importing file"; `mfb spec language functions` — default parameters and named arguments; "Exported parameter names are part of the named-call source contract".
- plan-136-A/B (default arguments; imported calls take the exporting package's default).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`, macOS aarch64).

Package `defs` (`mfb init-pkg defs`; `mfb build -q .` → `defs.mfp`):

```
EXPORT LET Base AS Integer = 10
LET Hidden AS Integer = 20
EXPORT LET Label AS String = "lbl"
EXPORT FUNC dExported(x AS Integer = Base) AS Integer
  RETURN x
END FUNC
EXPORT FUNC dHidden(x AS Integer = Hidden) AS Integer
  RETURN x
END FUNC
EXPORT FUNC dString(s AS String = Label) AS String
  RETURN s
END FUNC
EXPORT FUNC dCallHidden(x AS Integer = helper()) AS Integer
  RETURN x
END FUNC
EXPORT FUNC dCallExported(x AS Integer = pub()) AS Integer
  RETURN x
END FUNC
EXPORT FUNC dExpr(x AS Integer = Base * 2 + 1) AS Integer
  RETURN x
END FUNC
EXPORT FUNC dLit(x AS Integer = 5) AS Integer
  RETURN x
END FUNC
FUNC helper() AS Integer
  RETURN 77
END FUNC
EXPORT FUNC pub() AS Integer
  RETURN 88
END FUNC
EXPORT FUNC second(a AS Integer, b AS Integer = 5) AS Integer
  RETURN a * 100 + b
END FUNC
EXPORT FUNC third(a AS Integer, b AS Integer = 5, c AS String = "z") AS String
  RETURN toString(a) & "/" & toString(b) & "/" & c
END FUNC
```

Consumer (`mfb init app3`; `mfb pkg add file:///…/defs.mfp`; `mfb build -q .`; `./build/app3.out`):

```
IMPORT io
IMPORT defs AS d
FUNC main() AS Integer
  io::print("exported=" & toString(d::dExported()))
  io::print("hidden=" & toString(d::dHidden()))
  io::print("string=" & d::dString())
  io::print("callHidden=" & toString(d::dCallHidden()))
  io::print("callExported=" & toString(d::dCallExported()))
  io::print("expr=" & toString(d::dExpr()))
  io::print("lit=" & toString(d::dLit()))
  RETURN 0
END FUNC
```

- Observed:
  ```
  exported=0
  hidden=481059930128
  string=
  callHidden=481059930128
  callExported=481059995648
  expr=481059995648
  lit=481059995648
  ```
  (rc=0; the numbers vary between runs.)
- Expected (and observed with `IMPORT defs` / `defs::…`, and with the in-project twin):
  ```
  exported=10
  hidden=20
  string=lbl
  callHidden=77
  callExported=88
  expr=21
  lit=5
  ```

Second program, same consumer:

```
  io::print("second=" & toString(d::second(1)))
  io::print("third=" & d::third(1))
```

- Observed: `second=481059930212`, then `Segmentation fault` (rc=139).
- Expected: `second=105`, `third=1/5/z`.

Third program:

```
  io::print("third-named-c=" & d::third(1, c := "q"))
```

- Observed: `error: src/main.mfb:4: TYPE_CALL_ARGUMENT_MISMATCH: Argument 2 for `4b0cc9adb34ddc0e.defs.third` has type String, expected Integer.` (bare merged-gate line; internal name leaks).
- Expected: builds; prints `third-named-c=1/5/q` (plain import prints exactly that).

Both imports in one file: `defs::dLit()` → 5 and `d::dLit()` → 0 in the same program.
Source-directory dependency (`"source": "file:../defs"`) with `IMPORT defs AS d`: `lit=0`, `exported=481059930128`.

## Root Cause

`src/ir/lower/call_args.rs:normalize_local_call_arguments` looks the callee up as
`context.function_params.get(callee)` with the *written* spelling (`d.dLit`) and no
canonical fallback; the table is keyed by the canonical `defs.dLit` (seeded from
`external_signatures` in `src/ir/lower/mod.rs`), so the lookup misses and the function
returns the written arguments in order with no reordering and no `None` slots for omitted
parameters. Its caller `lower_local_call_arguments` *does* resolve the params with
`.or_else(|| context.function_params.get(&canonical_callee))` — but it only fills a default
for a `None` slot, and the normalizer produced none, so nothing is appended and a named
argument stays in its written position. The native call then reads the missing argument
registers/stack slots as whatever they hold. The plain import hits the table on the first
`get` and is immune; a builtin alias (`IMPORT strings AS s` inside the *package*) is immune
because builtin defaults are padded by a different path (`expression.rs`, the "Pad optional
trailing arguments" block).

## Goal

- `normalize_local_call_arguments` resolves the callee through `canonical_import_name` like its caller, so alias calls get the same slot normalization.

### Non-goals (must NOT change)

- Default classification against the declaring file (plan-136-A), the hidden-default-function mechanism, and in-project/plain-import behavior.

## Blast Radius

- `src/ir/lower/call_args.rs:normalize_local_call_arguments` — fixed by this bug.
- `src/ir/lower/call_args.rs:call_argument_expectations` / `lower_local_call_arguments` — already canonicalize; unaffected.
- `src/ir/lower/expression.rs` Call arm — chooses the local-call path by `contains_key(callee) || contains_key(&canonical_callee)`; unaffected.

## Fix Design

Pass the canonical callee into (or compute it inside) `normalize_local_call_arguments`. A
second defensive layer: the merged gate / verify should refuse a call whose argument count
is below the parameter count with no default rather than lowering it (today it only caught
the named-argument type clash, not the short positional list).

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the rt-behavior fixture above (alias) next to a plain-import twin; confirm the alias run output differs/segfaults at HEAD.

Commit: —

### Phase 2 — the fix

- [ ] Canonicalize in `normalize_local_call_arguments`; add a verify rule for a short argument list to an imported function.

Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/test-accept.sh`; `scripts/artifact-gate.sh <mfb> all`.

Commit: —

## Validation Plan

- Regression test: the fixture pair.
- Runtime proof: the three consumer programs above print the expected lines, rc 0.
- Doc sync: none expected.

## Open Decisions

- None.

## Summary

A one-line lookup asymmetry with memory-unsafe consequences; the fix is local to `call_args.rs`.

## Fix

Measured cause: as the Cause note says. `normalize_local_call_arguments` looked
`function_params` up by the written `d.dLit` only and, missing, returned the written
arguments in order; `lower_local_call_arguments` found the params through the canonical
`defs.dLit` but only fills a `None` slot, of which there were none.

- `src/ir/lower/call_args.rs`: new `local_call_params(callee, context)` resolves the
  callee once, through `canonical_import_name`, to its `&[CallParam]`.
  `normalize_local_call_arguments` now takes that resolved slice (its own lookup is
  deleted); `lower_local_call_arguments` and `call_argument_expectations` (the shape
  pass's expectation oracle) both hand it the one answer.
- `src/ir/lower/expression.rs` (`Call` arm): the `error(...)` check and the
  declared-call routing ask the same resolver instead of their own two-spelling
  `contains_key`, so the route and the normalization can never disagree (the
  normalizer's `expect` cannot be reached with a key the router saw and it did not).

Not done: the doc's Fix Design "second defensive layer" (a verify rule for a short
argument list). The Cause note settles the fix as the one resolution and lists no new
rule; shape's arity rule already covers source calls.

Runs:

- RED (base compiler): the fixture's build failed at the named call with the bare
  merged-gate line `TYPE_CALL_ARGUMENT_MISMATCH: Argument 2 for
  `<id>.defs.third` ...`; with the two named lines removed it ran and printed
  `exported 10 0`, `hidden 20 481059930128`, `string lbl string lbl `, `second 105 132`,
  `third 1/5/z 1/481059995680/z`.
- GREEN: every line agrees (`exported 10 10` ... `written 9 1/2/r`), rc 0; the same with
  the dependency as a compiled `.mfp` (`file:packages/defs.mfp`, probe
  `/tmp/bs47b/p1702g`).
- Every project with an `IMPORT x AS y` line (26), `mfb build -ast -ir`, before vs after:
  log, exit and IR identical for 25; only the new fixture differs.
- `bash scripts/test-fast.sh --accept alias-import-default-args-rt`: ok (accept: 1 fixture).
- Spec: `mfb spec architecture ir` (§ hidden defaults) names the one resolution; renders
  with no leaked `[[`.

Goldens expected to move: none existing (the sweep above); the new fixture's goldens are
created here.
