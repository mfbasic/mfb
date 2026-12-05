# bug-2511: an `ir::verify` rule about a member access, a constructor or a local read carets the expression around it, or the statement

Last updated: 2026-12-05
Effort: medium (1h–2h)
Severity: LOW
Class: Other (diagnostic location)

Status: Open

Found by: bug-staging-69 agent B, while fixing bug-1892

bug-1892 names the innermost positioned expression a pass is judging. In `ir::verify` only
`IrValue::{Call, CallResult, Binary, Unary, MapLiteral}` carry an `IrSourceLoc`
(`src/ir/value.rs:IrValue::loc`): a member access, a constructor, a `WITH` update and a local read
have none, although the AST and HIR nodes now carry one. The same holds for the shape pass and the
resolver on literals, which have no position anywhere.

## Failing Reproduction

`tests/syntax/diagnostics/semantic-caret-column-invalid`:

```
  22 |   io::print(toString(point.zz))
     |             ^^^^^^^^
… TYPE_UNKNOWN_FIELD: record `Point` has no member `zz`.

  20 |   LET tooMany = Point[1, 2]
     |   ^^^
… TYPE_CONSTRUCTOR_ARITY_MISMATCH: Constructor `Point` has 2 argument(s), expected 1.
```

- Expected: the first under `zz`, the second under `Point`.

## Goal

- The IR nodes those rules judge carry the source position (not serialized into `.ir` or `.mfp`),
  and `IrValue::loc` answers it.
