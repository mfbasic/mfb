# bug-2030: a `PRIVATE TYPE` named as a member of a `UNION` in its own file is `SYMBOL_UNKNOWN_TYPE`

> **Cause (coordinator, phase 36).** Rule: PRIVATE is file-scoped by renaming (`src/ast/scope_privates.rs` module doc): every reference to a PRIVATE type inside its own file follows the rename, in every type position.
> Place: `scope_privates.rs:rewrite_item_refs`, the `Item::Type` arm: it rewrites `includes` and record `fields` but not a UNION's member list (bug-1971 is the same cause: one fix closes both docs).
> Fix: rewrite the union members (and their `INCLUDES`) through the same `rewrite_type_str` map in that arm. Add the two fixtures of bug-1971 (private member; private member beside a same-named PUBLIC type in another file).
> Deletes: nothing.

Last updated: 2026-11-12
Effort: small (<1h)
Severity: MEDIUM
Class: Correctness (valid program rejected)

Status: Open
Regression Test: (proposed) tests/syntax/types/private-type-as-union-member-valid
Found by: bs44-agent-b while working bug-1568 (2026-11-12)

A file-local `PRIVATE TYPE Foo` cannot be listed as a member of a `UNION` declared in the
same file: the union's member line is refused as an unknown type, although the same file can
construct `Foo[..]` and match `CASE Foo(f)` — both of which are rewritten to the private's
file-scoped name.

## Failing Reproduction

mfb at bs44-agent-b be9eaf04be (bug-staging-44 + bugs 1660/1620/1621/1625), macOS aarch64,
`mfb build -q .` on:

```
IMPORT io
PRIVATE TYPE Foo
  a AS Integer
END TYPE
TYPE Bar
  b AS Integer
END TYPE
UNION U
  Foo
  Bar
END UNION
FUNC show(u AS U) AS String
  MATCH u
    CASE Foo(f) : RETURN "foo " & toString(f.a)
    CASE Bar(b) : RETURN "bar " & toString(b.b)
  END MATCH
END FUNC
FUNC main AS Integer
  io::print(show(Foo[1]))
  io::print(show(Bar[2]))
  RETURN 0
END FUNC
```

- Observed: `./src/main.mfb:9 error[2-201-0015 SYMBOL_UNKNOWN_TYPE]: type name could not be resolved`
  at the `Foo` member line.
- Expected: builds; prints `foo 1`, `bar 2`.

## Root Cause (by reading)

`src/ast/scope_privates.rs:rewrite_item_refs`, `Item::Type` arm, rewrites a declaration's
`includes` and `fields` to the file-scoped private names but not its union `variants`, so the
member stays spelled `Foo` after the declaration became `#<hash>$Foo`.

## Fix Design

Rewrite `type_decl.variants[*].name` in the same arm (`rewrite_type_str`), so every type
position of a declaration follows the rename. The same walker carries bug-1568's bare
included-member aliases (`ast::included_members`), so the one-line fix also lets a bare
included member (`Circle`, from `UNION Extra INCLUDES shapes::Shape`) be listed as a member of
another local union; today that spelling is refused the same way.
