# bug-1390: `collections::reduce` rejects a list-literal seed of resources against a reducer typed `List OF RES Handle`

Last updated: 2026-11-08
Effort: small (<1h)
Severity: LOW
Class: Correctness (valid program rejected)

Status: Open
Regression Test: (proposed) a `tests/rt-behavior/collections/` fixture with the program below that builds and prints `2`

Found by bs37-agent-b while fixing bug-1350 (bug-staging-37), writing that bug's `List OF RES Handle` accumulator case.

## Failing Reproduction

Measured 2026-11-08, macOS aarch64, with the bs37-agent-b compiler (main 851ed466e9 plus bug-1350) and with main's
(`/tmp/main-dbg-target/release/mfb`): `build --debug -q .`

```
IMPORT io
IMPORT fs
IMPORT tcp
IMPORT collections
UNION Handle
  fs::File
  tcp::Socket
END UNION
FUNC mkH AS RES Handle
  RETURN fs::openFile("/tmp/g933/data.txt")
END FUNC
FUNC pickL(acc AS List OF RES Handle, k AS Integer) AS List OF RES Handle
  RETURN [mkH(), mkH()]
END FUNC
FUNC main AS Integer
  LET ks AS List OF Integer = [1, 2, 3]
  LET xs AS List OF RES Handle = collections::reduce(ks, [mkH()], pickL)
  io::print(toString(len(xs)))
  RETURN 0
END FUNC
```

```
error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
  Call to `collections.reduce` has argument type(s) (List OF Integer, List OF Handle,
  FUNC(List OF RES Handle, Integer) AS List OF RES Handle), expected List OF T, U, FUNC(U, T) AS U.
error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined
```

The same seed through a direct call is accepted: `pickL([mkH()], 0)` type-checks, and
`collections::reduce(ks, pickL([mkH()], 0), pickL)` builds and runs. Dropping `RES` from the reducer's types
(`acc AS List OF Handle ... AS List OF Handle`) is refused instead with `TYPE_RESOURCE_REQUIRES_RES`, so no spelling of
the reducer accepts a literal seed. A bare resource seed is not affected: bug-1331's `collections::reduce(three, mkH(),
pick)` with `pick(acc AS Handle, h AS Handle) AS RES Handle` builds.

## What is known

The generic binding of `U` takes the literal's type, `List OF Handle`, without the `RES` element marker the declared
`List OF RES Handle` carries, and then compares it to the reducer's `U` as a different type; an ordinary parameter
accepts the same literal. Not traced to the line: the template-argument inference for builtin signatures
(`resolve_call` and the `U` unification) is the place to look.

## Cause (coordinator, bug-staging-39)

Rule: a generic builtin's template argument binds the same type an ordinary parameter of that declared type
accepts, including the `RES` element marker; `collections::reduce(ks, [mkH()], pickL)` binds `U` as
`List OF RES Handle` just as `pickL([mkH()], 0)` accepts the literal. It lives in the template-argument inference
for builtin signatures (`resolve_call` and the `U` unification), which takes the literal's unmarked
`List OF Handle`. The fix makes the inference judge the seed against the slot through the same compatibility the
ordinary call uses (the literal takes the slot's ownership marker), and adds no reduce- or RES-specific case.
