# bug-1599: a call to a `LINK` function (`alias::func(...)`) is never checked — a missing argument passes register garbage to C, extra arguments are dropped, a `String` is passed where an `Integer` is declared, an `Integer` literal reaches a `CDouble` as its bit pattern, and named arguments are bound positionally

> **Cause (coordinator, phase 27).** Rule: a call to a declared function is checked for arity, argument types and names, and its defaults/named arguments are normalized (`ir/shape/calls.rs:check_call_shape` over the callee's parameter list); a LINK function is a declared function.
> Place: `src/ir/shape/expressions.rs:callee_params`: builtins, `self.functions` and imported signatures only; a LINK alias is not an import and native functions are not in `self.functions`, so it returns `None` for `alias::func` and `check_call_shape` returns without checking. The call lowering's default filling/named-argument routing keys off the same table (confirm the site).
> Fix: make LINK alias functions resolvable in that one table with their declared parameter lists, so the existing arity/type/name checks and the existing default/named-argument normalization apply unchanged; no LINK-specific checks.
> Deletes: nothing.

Last updated: 2026-11-14
Effort: small (<1h)
Severity: HIGH
Class: Correctness / Memory-safety (invalid programs build and pass garbage or pointers to native code)

Status: Fixed (bug-staging-47)
Regression Test: tests/syntax/native/native-link-call-shape-invalid (too few, too many, String for Integer, unknown name `c :=`, Integer for Float: each rejected by the existing call rules) and tests/runtime/rt_link_call_args.rs (`a_link_call_binds_named_arguments_and_fills_defaults_like_a_declared_call`: `n::sub2(b := 3, a := 10)` -> 7, `n::half(3.0)` -> 1.50, `n::dflt(10)` -> 6, `n::dflt(b := 1, a := 10)` -> 9)
Found by: bug hunt 2026-11-11 (d5)

The source-path call checker (`ir::shape`) finds a callee's parameter list among declared
functions, imported-package signatures, or callable bindings. A `LINK` member call such as
`n::sub2(…)` is a dotted name that is none of these, so the checker returns early and
checks **nothing**: arity, argument types, named-argument binding and literal coercion are
all skipped. (The `ir::verify` argument checks run only on the package path.) Lowering
then hands the arguments to the thunk positionally:

- too few arguments: the thunk reads the missing parameter from an unset register
  (`b=520617996`);
- too many: the extras are silently dropped;
- wrong type: a `String`'s pointer is passed as the Integer (`a=4296442000`);
- `n::half(3)` (an `Integer` literal for a `Float` parameter): an ordinary call coerces
  the literal; here its integer bits arrive as the double `1.48e-323`;
- named arguments: `n::sub2(b := 3, a := 10)` calls `sub2(3, 10)`.

The same function called through a function value (`LET f = n::sub2` then
`f("x", 1)`) **is** checked (`TYPE_CALL_ARGUMENT_MISMATCH`), and an ordinary `FUNC`
with the same signature rejects every one of these calls.

**Correct behavior:** a direct `LINK` function call is checked exactly like a call to a
declared function with the wrapper's MFBASIC signature: arity
(`TYPE_CALL_ARITY_MISMATCH`), argument types (`TYPE_CALL_ARGUMENT_MISMATCH`), named
arguments bound by name, numeric literal coercion to the parameter type.

References:

- `mfb man link` — Native functions: "The MFBASIC-facing signature after FUNC, using
  source types such as String, Integer, Float …"; importers "call its exported wrappers …
  like any other" function.
- `mfb spec language functions` §6 — call arity, argument types and named arguments.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64). Project
`/tmp/bughunt/link/r1599/` (vendored `libn.dylib`):

```c
int64_t sub2(int64_t a, int64_t b){ printf("C sub2 a=%lld b=%lld\n",(long long)a,(long long)b); fflush(stdout); return a-b; }
double half(double a){ printf("C half %.17g\n",a); fflush(stdout); return a/2; }
```
```
IMPORT io
LINK "n" AS n
  FUNC sub2(a AS Integer, b AS Integer) AS Integer
    SYMBOL "sub2"
    ABI (a CInt64, b CInt64) AS r CInt64
    RETURN r
  END FUNC
  FUNC half(a AS Float) AS Float
    SYMBOL "half"
    ABI (a CDouble) AS r CDouble
    RETURN r
  END FUNC
END LINK
FUNC main AS Integer
  io::print(toString(n::sub2(10)))
  io::print(toString(n::sub2(10, 3, 99)))
  io::print(toString(n::sub2("ten", 3)))
  io::print(toString(n::sub2(b := 3, a := 10)))
  io::print(toString(n::half(3)))
  RETURN 0
END FUNC
```

`mfb build -q . && ./build/r1599.out`

- Observed: `Wrote executable to ./build/r1599.out`, then
  ```
  C sub2 a=10 b=520617996
  -520617986
  C sub2 a=10 b=3
  7
  C sub2 a=4296442000 b=3
  4296441997
  C sub2 a=3 b=10
  -7
  C half 1.4821969375237396e-323
  0.00
  ```
- Expected: the build fails — line 15 `TYPE_CALL_ARITY_MISMATCH` (1 of 2), line 16
  `TYPE_CALL_ARITY_MISMATCH` (3 of 2), line 17 `TYPE_CALL_ARGUMENT_MISMATCH` (String vs
  Integer). With those three lines removed it prints `C sub2 a=10 b=3`, `7`,
  `C half 3`, `1.50`.

Contrast: `/tmp/bughunt/link/r1599c/` — the same `sub2` as an ordinary `FUNC`: `sub2(10)`
→ `TYPE_CALL_ARITY_MISMATCH` "Call to `sub2` has 1 argument(s), expected 2 to 2.";
`sub2("ten", 3)` → `TYPE_CALL_ARGUMENT_MISMATCH`. Function-value call of a LINK function:
checked (measured, `/tmp/bughunt/link/p7`).

## Root Cause

`src/ir/shape/expressions.rs:callee_params` — after builtins, `self.functions` (declared
`.mfb` functions) and `imported_signatures` (only when the dotted prefix is an import
binding), the comment "A dotted name that resolved to nothing is not a call to a binding"
returns `None` for any other dotted callee. A LINK alias is not an import, and native
functions are not in `self.functions`, so `src/ir/shape/calls.rs:check_call_shape` returns
at `let Some(params) = self.callee_params(callee, locals) else { return; }`.
`src/ir/verify/calls.rs:check_call_arity` / `check_call_argument_types` do find the
signature but skip the source path by design (`if self.source_path.get() … return`).
Lowering also never reorders named arguments or coerces literals for the LINK target
(guess at the exact site: the call lowering's default-filling/normalization keys off the
same declared-function table).

## Goal

- The three invalid calls are rejected; named arguments and the literal coercion work.

### Non-goals (must NOT change)

- Calls to `.mfb` functions, builtins, imported functions, function values.

## Blast Radius

- `src/ir/shape/expressions.rs:callee_params` — add LINK functions (by alias) as
  `CalleeParams::Declared`, fixed here.
- Call lowering of LINK targets (named-argument binding, literal coercion) — fixed here.
- Binding packages: every `alias::func(…)` inside a package's own wrappers is unchecked
  today for the same reason (same source path) — guess, not run.

## Fix

Measured cause (confirms the Cause note, both halves): shape's `callee_params` found no
table entry for `n.sub2`, and lowering routed a LINK call through the builtin-argument
path with a separate `link_params` table that only padded trailing defaults (positional
only), so named arguments bound by position.

- Shape: `ir/shape/declarations.rs` (`Walker::new`) puts every LINK function into the one
  declared-function table, keyed `alias.func`, with its MFBASIC parameters and defaults;
  `check_call_shape` then applies the existing arity / argument-type / argument-name rules
  unchanged. No LINK-specific check.
- Lowering: `ir/lower/typing.rs:function_params` includes LINK functions under the same
  key, so a LINK call goes through `lower_local_call_arguments` (named binding, default
  filling, per-parameter expected types) like any declared call. The separate
  `link_params` table, its `LowerContext`/`LowerFacts` fields and the default-padding
  block in `lower/expression.rs` are deleted (their default filling is the shared path's).

(Started from the stopped bs46 agent's uncommitted diff, re-verified against the Cause
note: both halves land in the one table each pass already consults.)

Measured correction to the doc: its Goal said `n::half(3)` should print `1.50` by
"literal coercion". An ordinary `FUNC half(a AS Float)` REJECTS `half(3)` with
`TYPE_CALL_ARGUMENT_MISMATCH` ("Argument 1 for `half` has type Integer, expected Float";
`/tmp/bs47-b-base-mfb build -q /tmp/bs47b/p1599c`). Under the Cause note's rule (the
existing checks apply unchanged) `n::half(3)` is rejected the same way (in the invalid
fixture); the runtime test passes `3.0`.

Runs:

- RED (base compiler, this tree before the fix): the runtime test failed with
  `["named -7", "half 1.50", "default 6", "named default -9"]`; the invalid fixture built
  clean (`mfb build -ast -ir tests/syntax/native/native-link-call-shape-invalid`, exit 0).
- GREEN: the runtime test passes; the invalid fixture reports 6 diagnostics (arity x2,
  argument type x2, unknown name + its arity), exit 1.
- Every project holding a `LINK` block (86: `grep -rlE '^\s*LINK "'` over packages,
  repository, examples, tests), `mfb build -ast -ir`, base vs fixed: build log, exit
  code and IR identical for 85; only the new fixture differs.
- `bash scripts/test-fast.sh --test rt_link_call_args --accept native-link-call-shape-invalid`: ok
  (fmt, check, build, skips, tests, release-mfb, accept: 1 fixture).

Goldens expected to move: none existing (the sweep above shows identical IR and
diagnostics for every LINK project); the new fixture's golden is created here.
