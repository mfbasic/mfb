# bug-1792: `mfb man lambda`'s "MUT-capturing lambda that escapes" example fails for a second, unrelated reason — the assignment-bodied lambda is `FUNC() AS Nothing`, so it is also `TYPE_RETURN_MISMATCH` against the declared `FUNC() AS Integer`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (man drift)

Status: Open
Regression Test: (proposed) tests/syntax/functions/lambda-mut-capture-escape-man-example-invalid — the man example (after correction), golden pinning exactly one diagnostic, `TYPE_LAMBDA_CAPTURE_UNSUPPORTED`

Found by: bug hunt 2026-11-11 (e8)

`mfb man lambda` (source `src/docs/man/lambda/package.md`, Examples) shows:

```
FUNC makeCounter() AS FUNC() AS Integer
  MUT total AS Integer = 0
  RETURN LAMBDA() -> total = total + 1   ' escapes: rejected
END FUNC
```

The page continues: "the capture is rejected as `TYPE_LAMBDA_CAPTURE_UNSUPPORTED`." The
same page also says that an assignment body's "result type is Nothing", so
`LAMBDA() -> total = total + 1` is a `FUNC() AS Nothing`. Returning it from a
`FUNC() AS Integer` function is a return-type mismatch whatever it captures. The
compiler reports both errors. A reader who copies the example to see the capture
rejection also gets a type error that the page never mentions. A reader who adapts it by
removing the `MUT` still gets a failing build, and the page gives no hint why.

The compiler is right and the page is wrong. The example should demonstrate only the
rule it is about.

**The single correct behavior a fix produces:** the example's declared return type
matches its lambda (`AS FUNC() AS Nothing`), or the body reads the `MUT` instead of
assigning it (`RETURN LAMBDA() -> total + 1`). Building it then reports exactly one
diagnostic, `TYPE_LAMBDA_CAPTURE_UNSUPPORTED`, as the page says.

References:

- `mfb man lambda`, sections "The non-escaping callback exception" ("Use an assignment as
  the body (its result type is Nothing …)") and Examples.
- `.ai/man-content.md`. Man prose is verified only by rendering it and running its
  examples.

## Failing Reproduction

mfb at HEAD f9945411b3. The man example plus a `main`:

```
FUNC makeCounter() AS FUNC() AS Integer
  MUT total AS Integer = 0
  RETURN LAMBDA() -> total = total + 1   ' escapes: rejected
END FUNC

FUNC main() AS Nothing
  LET c = makeCounter()
END FUNC
```

- Observed (`mfb build -q .`):
  ```
  ./src/main.mfb:3 error[2-203-0019 TYPE_LAMBDA_CAPTURE_UNSUPPORTED]: lambda capture is invalid
                 Lambda captures mutable local `total`; mutable captures are invalid.
  ./src/main.mfb:3 error[2-203-0041 TYPE_RETURN_MISMATCH]: return value type does not match function success type
                 RETURN value has type FUNC() AS Nothing, expected FUNC() AS Integer.
  ```
- Expected (per the page): only the `TYPE_LAMBDA_CAPTURE_UNSUPPORTED` diagnostic.

Contrast: with `RETURN LAMBDA() -> total + 1`, only `TYPE_LAMBDA_CAPTURE_UNSUPPORTED` is
reported (the same rule; checked with the read-only variant in
`/tmp/bughunt/closures`).

## Root Cause

Documentation. `src/docs/man/lambda/package.md` gives the example a return type
(`FUNC() AS Integer`) that does not match its assignment body, whose type is Nothing.

## Goal

- The example builds to exactly the one diagnostic the prose names.

### Non-goals (must NOT change)

- The compiler. Both diagnostics are correct.

## Blast Radius

- `src/docs/man/lambda/package.md`, the makeCounter example: fixed by this bug.
- `src/docs/spec/language/06_functions.md` and the man page's other assignment-bodied
  examples have the right types (forEach actions are `FUNC(T) AS Nothing`). They are
  unaffected.
