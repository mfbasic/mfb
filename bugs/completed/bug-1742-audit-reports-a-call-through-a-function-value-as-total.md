# bug-1742: `mfb audit` reports a call through a function value (`f(x)` on a `FUNC` parameter) or to an imported package function (`ap::hello`) as total, so errors that do escape are under-reported

> **Cause (coordinator, phase 44).** `is_fallible_call` (`src/audit/collect/source.rs`) answers `builtin_declares_error(callee)` for a built-in and `fallible.contains(callee)` otherwise, so a call through a function-typed binding or to an imported package function names nothing in either set and is judged total. Fix: a callee that resolves to neither a built-in nor a project function is conservatively fallible (the spec promises audit never under-reports), including calls through function values and package functions (use the package's declared error info where the interface carries it).

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (audit under-reports error propagation, against the spec's never-under-reports promise)

Status: Fixed (bug-staging-63)
Regression Test: `src/audit/collect/source/tests/walks.rs` `a_call_through_a_function_value_is_fallible`, `a_binding_named_like_a_total_function_is_still_a_function_value`, `a_call_to_an_imported_package_function_is_fallible`. Proposed shape: a function that calls a `FUNC(String) AS Integer` parameter is `fallible: true`, with the call listed `-> return`, and so is its caller

Found by: bug hunt 2026-11-11 (M)

`mfb audit` decides whether a call can fail from its callee name. A call through a
function value (a `FUNC(...)` parameter, a local bound to a `LAMBDA`, a record
field holding one) has a callee that is neither a built-in nor a user function
name. The audit therefore treats it as total. The function making the call is
reported as not fallible, the call does not appear in its flow at all, and every
caller up the chain inherits the wrong verdict. At run time the error that the
function value raises propagates through all of them.

Correct behavior: a call through a function value is fallible. The callee can be any
function of that type, and user functions and lambdas can raise. The spec calls the
analysis "an over-approximation that never under-reports". So `callsParam` and
`caller` below are `fallible: true`, and the call `f` appears in `callsParam`'s
`calls` with propagation `return`.

References:

- `mfb spec tooling audit-format` § Fallibility fixpoint and § Fallible-call table
  ("A call is fallible if its callee is a built-in that declares an error, or if it
  names a user function already in the fallible set"). The table has no row for a
  function-value callee, while the same section promises "an over-approximation that
  never under-reports".
- `mfb spec tooling auditability`: the source-level fallibility model the audit reports.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.
`mfb init a2`, `src/main.mfb`:

```basic
IMPORT io

FUNC callsParam(f AS FUNC(String) AS Integer) AS Integer
  RETURN f("x")
END FUNC

FUNC parse(s AS String) AS Integer
  RETURN toInteger(s)
END FUNC

FUNC caller() AS Integer
  RETURN callsParam(parse)
END FUNC

FUNC main() AS Integer
  LET r AS Integer = caller() TRAP(e)
    io::print("trapped " & toString(e.code))
    RECOVER -1
  END TRAP
  io::print(toString(r))
  RETURN 0
END FUNC
```

```
$ mfb build -q . && ./build/a2.out
trapped 77050003
-1
$ mfb audit --format json . | python3 -c "import json,sys; d=json.load(sys.stdin); [print(f['function'],f['fallible'],[(c['callee'],c['propagation']) for c in f['calls']]) for f in d['sourceFlow']]"
callsParam False []
parse True [('toInteger', 'return')]
caller False []
main True [('io.print', 'return'), ('toString', 'return'), ('io.print', 'return'), ('toString', 'return')]
```

- Observed: `callsParam` and `caller` are `fallible: false` with no calls. In the text
  report they do not appear under "Control flow:" at all. `main`'s guarded
  `caller()` call is missing too, although it is the very call whose
  `ErrInvalidFormat` (77050003) the program traps at run time.
- Expected: `callsParam True [('f', 'return')]`, `caller True [('callsParam', 'return')]`,
  and `main`'s list includes `('caller', 'trap')`.

Contrast: the same chain through a direct call (`RETURN parse("x")`) is reported
fallible at every level.

### Second symptom, same root: a call to an imported package's function

Executable `ae` with a source dependency `ap` (`packages/ap`, declared in
`project.json` `packages[]` as `"source": "file:packages/ap"`):

```basic
' packages/ap/src/ap.mfb
IMPORT io
EXPORT MUT counter AS Integer = 0
EXPORT FUNC hello(s AS String) AS Integer
  io::print(s)
  RETURN toInteger(s)
END FUNC

' src/main.mfb
IMPORT ap
FUNC main() AS Integer
  RETURN ap::hello("x")
END FUNC
```

```
$ mfb build -q . && ./build/ae.out; echo "exit=$?"
x
Thread:   0x00000000
Error:    7-705-0003
Message:  Text parse or non-finite numeric representation conversion failed.
Location: src/ap.mfb:5:10

exit=255
$ mfb audit --format json . | python3 -c "import json,sys; print(json.load(sys.stdin)['sourceFlow'])"
[{'function': 'main', 'path': 'src/main.mfb', 'line': 2, 'fallible': False, 'trap': None, 'calls': []}]
```

The error that ends the program escapes `main` through `ap::hello`, yet `main` is
`fallible: false` with no calls. `mfb spec tooling auditability` says the audit "does
not reconstruct imported function bodies into the source-flow table". That excuses
leaving `hello`'s body out of the table. It does not excuse calling the call site
total. Without the body, the conservative answer is fallible. (That the audit
also does not disclose the dependency's `terminal` capability is the documented
no-bodies limit and is not part of this bug.)

## Root Cause

`src/audit/collect/source.rs:is_fallible_call` returns
`builtin_declares_error(callee)` for a built-in, else
`fallible.contains(callee)`. For `f("x")` the callee is `f`, the parameter. It names
no built-in and no user function, so it is not in the fallible set, and the call
is treated as total. `src/audit/collect/source.rs:fallible_functions` (the fixpoint)
seeds and propagates only through names in that set. Nothing tells the collector
that the callee is a function-typed binding. The AST pass does not track binding types,
except the enum locals tracked for the `toInteger(<enum>)` rule.

The package-call symptom has the same cause. `ap.hello` is not a built-in
(`builtin_declares_error` answers `None` for a package that is not built in) and is
not in the user fallible set, so `fallible.contains` answers false.

Fix direction: treat any call whose callee does not resolve to a project function or
built-in as fallible: a parameter, a local, a member access, or an imported package
function with no body to inspect.
This is the conservative answer the spec promises. The collector already tracks
parameters per function for the enum rule (`enum_valued_bindings`), so the same
walk can collect function-typed parameter and local names.

## Goal

- The repro's JSON reports `callsParam` and `caller` fallible, with the calls
  listed as above. The text report lists both functions under "Control flow:".
- In `ae`, `main` is fallible with the call `ap.hello` listed `-> return`.

### Non-goals (must NOT change)

- Verdicts for direct calls to built-ins and user functions.
- The `toInteger(<enum>)` total rule.

## Blast Radius

- Any higher-order user code: callbacks, strategy parameters, lambdas stored in
  records or lists and called later. Fixed by this bug.
- Calls to a lambda passed to a built-in HOF (`collections::transform(xs, LAMBDA …)`)
  are already reported, because the HOF built-in itself declares errors.
  Unaffected.

## Fix (bug-staging-63)

`is_fallible_call` (`src/audit/collect/source.rs`) now answers by what the audit knows of the callee, not by a
fallible-set membership test alone: a name bound in the calling function (`Bindings::names`: parameters, `LET`/`MUT`,
loop variables, lambda parameters, collected by the same `Visitor` that serves the enum census) is a function value
and fallible, checked before built-ins and project functions (so a parameter named like a total function is still a
function value); a built-in answers from the registry as before; a function or `LINK` function the project declares
(`Callees::declared`) answers from the fixpoint set; every other callee has no body for the audit (a function value
held in a record or list, or an imported package's function: the audit does not reconstruct imported bodies, and the
package interface carries no error information, checked in `ir::ExternalFunctionParam`/`external_package_function_types_from_files`,
which hold types and defaults only) and is fallible. One rule, no case list. Shares `source.rs` with bug-1512 (fixed in the
preceding commit); the two causes differ (traversal positions vs the callee test), so two commits.
Measured with the pre-fix reference compiler (`/tmp/main-dbg-target/release/mfb audit`) and this tree's `target/debug/mfb audit`
on the doc's repro: before, `callsParam`/`caller` absent from Control flow and `main` lists no `caller`; after, `callsParam
(fallible)` with `fallible call f ... -> return`, `caller (fallible)` with `callsParam`, and `main` lists `fallible call caller
at src/main.mfb:16 -> trap`. A project importing a built `.mfp` (`audpkg::add`) lists `fallible call audpkg.add -> return`.
The ungated `LINK` function and direct total calls stay total (`an_ungated_link_call_is_total_...` unchanged, and
`a_call_through_a_function_value_is_fallible` asserts `callsTotal` total).

Observable change beyond the repro, within the doc's own rule: every call to an imported package's function and to any
function value now lists as a fallible call site (previously absent), so reports of programs that use packages gain rows.

Existing goldens expected to move: none from this bug. Measured with `bash scripts/test-accept.sh target/debug/mfb
/tmp/b63b/acc 'audit-*' package-name-mismatch-invalid bug96_audit_tls_http_crypto native-link-free-rt native-resource-link-valid`
(the 14 fixtures carrying a `.audit` golden) on this tree: only the two bug-1512 trap-label mismatches
(`audit-trap-recovery`, `audit-resources`, recorded in that doc); no fixture calls an imported package function or a function
value, and every callee in them is a built-in or a declared function.
Spec: `tooling audit-format` Fallible-call table.
