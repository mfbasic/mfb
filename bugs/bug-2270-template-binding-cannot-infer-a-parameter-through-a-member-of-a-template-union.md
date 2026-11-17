# bug-2270: a template parameter cannot be bound through a MEMBER of a template union — `d(Some[1])` for `FUNC d OF T(o AS Opt OF T)` and `Cell[Some[1]]` for `TYPE Cell OF T { slot AS Opt OF T }` are rejected without an annotation

Last updated: 2026-11-16
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (valid program rejected; owner question on the binding rule)

Status: Open
Regression Test: (proposed) tests/syntax/monomorph/template-union-member-binds-parameter-valid
Found by: bs56-agent-b while fixing bug-1561 (its Goal listed `Cell[Some[1]]` and the unannotated recursive-tree inner node)

A template parameter whose declared type is a template-union instantiation over the
template's own parameter (`o AS Opt OF T`, a field `slot AS Opt OF T`, `kids AS List OF
Tree OF T`) binds `T` from an argument of the UNION instantiation (`Opt OF Integer`) but not
from an argument that is a MEMBER of it (`Some OF Integer`). The binder
(`src/codegen/registry/unify.rs:unify_at`, the `UserOf`/`UserOf` arm) matches a `UserOf` pattern
against a `UserOf` actual by head name and arguments, and `Some` is not `Opt`. This is the
shared bug-1022 binding rule, so a template function CALL and a template record CONSTRUCTOR
fail the same way; bug-1561 ("the constructor binds by the rule a call does") fixed the
constructor's actuals (`template_view`) and cannot go further without changing that rule.

## Failing Reproduction

mfb at bs56-agent-b (after bug-1561), `target/release/mfb build -q .`:

```
IMPORT io
TYPE Some OF T
  value AS T
END TYPE
TYPE None
END TYPE
UNION Opt OF T
  Some OF T
  None
END UNION
FUNC d OF T(o AS Opt OF T) AS String
  MATCH o
    CASE Some(s) : RETURN "some"
    CASE None(n) : RETURN "none"
  END MATCH
END FUNC
FUNC main AS Integer
  io::print(d(Some[1]))
  RETURN 0
END FUNC
```

- Observed: `error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH] ... Call to `d` cannot infer template arguments from `Some OF Integer`.`
- Expected (proposal): builds and prints `some`; `LET a AS Opt OF Integer = Some[1]` / `d(a)` already builds.

The constructor forms: `TYPE Cell OF T { slot AS Opt OF T }` with `LET c = Cell[Some[1]]` is
`TYPE_CALL_ARGUMENT_MISMATCH` (`Constructor `Cell` cannot infer template argument(s) `T``), and
the recursive tree `Branch[[Leaf[2]]]` (`kids AS List OF Tree OF T`, `UNION Tree OF T` over
`Leaf OF T` / `Branch OF T`) with NO expected type does too; under an expected `Tree OF Integer`
it builds (bug-1563).

## Owner question

Should a member instantiation bind a template-union pattern by the union's member list
(`Some OF Integer` against `Opt OF T` binds `T = Integer` because `Opt OF T` carries `Some OF T`)?
It extends the bug-1022 rule ("a member of a union `T` fits it") from a bound bare `T` to a
template-union pattern, and it changes which calls are accepted, so it is not decided here.
Not fixed by bug-1561/bug-1563, whose docs name the bug-1022 rule as a non-goal.
