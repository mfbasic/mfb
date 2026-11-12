# bug-1763: naming a template `FUNC` as a value (a `thread::start` entry, a `transform` callback) reports `SYMBOL_UNKNOWN_IDENTIFIER` "is not declared in this scope"

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (wrong diagnostic; valid-looking program rejected with no reason)

Status: Open
Regression Test: (proposed) tests/syntax/templates/template-func-as-value-invalid — `thread::start(first, [3, 4])` for an `ISOLATED FUNC first OF T`, and `collections::transform([1, 2], twice)` for a `FUNC twice OF T`, each pinned to the diagnostic the owner picks (see Goal)

Found by: bug hunt 2026-11-11 (N)

A template function is declared in the file, yet using it as a function value, without
calling it, reports that it does not exist. This happens when it is passed as a
`thread::start` entry (`ISOLATED FUNC first OF T(w AS ThreadWorker OF T TO T, xs AS List
OF T) AS T`) or as a callback (`collections::transform(xs, twice)`). The message is
`Identifier `first` is not declared in this scope.` That is false. The user sees a
declared name reported as missing and gets no hint that the template is the reason.

**The correct behavior a fix produces:** one of two things, and which one is an owner
decision. Either the template is instantiated from the context (`T` bound from `data` /
the expected `FUNC` type, as a call of the same template would be), or a diagnostic
says a template function cannot be named as a value and names the template, for example
"`first` is a template (`OF T`); a template FUNC cannot be used as a function value —
wrap it in a non-template FUNC". Under no reading is "not declared" correct.

References:

- `mfb spec language threads` (16_threads.md): "A thread entry point must name an
  `ISOLATED FUNC` — that is the whole rule." That spec does not exclude templates.
- `mfb spec language templates` (03_templates.md): covers template calls, with no rule
  about naming a template FUNC as a value. `mfb spec language functions` §6: "Naming a
  function yields a function value of its type".

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64):

```
IMPORT io
IMPORT thread
IMPORT collections

ISOLATED FUNC first OF T(w AS ThreadWorker OF T TO T, xs AS List OF T) AS T
  RETURN collections::get(xs, 0)
END FUNC

FUNC main AS Integer
  RES a = thread::start(first, [3, 4])
  io::print("int " & toString(thread::waitFor(a)))
  RETURN 0
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:10 error[2-201-0011 SYMBOL_UNKNOWN_IDENTIFIER]: identifier could not be resolved
                 Identifier `first` is not declared in this scope.
  ```
- Expected: `int 3` (if templates instantiate from context), or a diagnostic that says
  `first` is a template and cannot be named as a value.

The same symptom without threads:

```
FUNC twice OF T(x AS T) AS List OF T
  RETURN [x, x]
END FUNC
FUNC main AS Integer
  LET ys = collections::transform([1, 2], twice)
  ...
```

This reports `Identifier `twice` is not declared in this scope.` at the `transform`
line.

A contrast that works: calling the template (`twice(1)`), or naming a non-template FUNC
as a value.

## Root Cause

Not traced. Guess: templates are kept out of the value-namespace symbol table used for
a bare identifier in expression position. They are only reachable through the call
path (monomorph `instantiate_function`). So name resolution
(`SYMBOL_UNKNOWN_IDENTIFIER`, `src/ir/lower` / the HIR resolver) never learns that the
name is a known template. To confirm: grep for where `SYMBOL_UNKNOWN_IDENTIFIER`'s
"is not declared in this scope" message is built, and check whether template FUNC
declarations are inserted into the scope it consults.

## Goal

- The reproduction no longer says "not declared". It either runs (`int 3`) or reports a
  located diagnostic that names `first` as a template.
- If the owner chooses "not a value", `mfb spec language templates` says so in one
  sentence and cites the rule.

### Non-goals (must NOT change)

- Template calls and their binding rules (bug-1022).
- Non-template FUNC references as values.

## Blast Radius

- Every place a bare identifier can be a function value: a `thread::start` entry, a
  callback argument, `LET f = name`, a record field or list element of FUNC type. Only
  the first two were measured. Guess: all of them share one resolver path.
