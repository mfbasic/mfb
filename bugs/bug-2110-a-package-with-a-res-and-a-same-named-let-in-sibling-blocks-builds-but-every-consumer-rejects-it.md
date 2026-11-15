# bug-2110: a package whose function has `RES f` and `LET f` in sibling blocks builds, but every consumer's build rejects it with `TYPE_RES_REQUIRES_RESOURCE`

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (a valid package is unusable; false diagnostic on the consumer side)

Status: Open
Regression Test: (proposed) tests/rt-behavior/packages/sibling-res-let-same-name-mfp-rt — the package below consumed as a source directory and as a `.mfp`; both must build and print `42`

Found by: bug-1781 (bug-staging-48, agent B), while checking the decoded-package path of that fix

bug-1781 made a local binding's `RES` marker the binding's own (`IrOp::Bind::resource`),
so `RES f` in one `IF` arm and `LET f = 42` in its sibling arm build in a program. The
marker is a checker input that the `.mfp` does not carry: the package decoder restores it
from the function's encoded `resource_owners` table (`ir/binary/mod.rs:restore_bind_markers`),
and that table is keyed by binding **name**. So in a decoded package function the `LET f`
is marked `RES` again, and the merged-project verifier (`verify_semantics`, run on every
consumer's native build) rejects it.

Before bug-1781 the package itself failed to build with the same error, so this is not a
new rejection of something that worked; it is the same false error moved from the
package's own build to every consumer's.

**The single correct behavior a fix produces:** the decoded IR of a package says which
binding is `RES` per binding, so a consumer accepts any package the source path accepts.

## Failing Reproduction

mfb at bs48-agent-b after bug-1781 (`target/release/mfb build -q .`, macOS aarch64). A copy
of `tests/rt-behavior/packages/source-package-dependency-rt` with:

`packages/source_pkg_tiny/src/lib.mfb`:

```
IMPORT fs
IMPORT io

EXPORT FUNC probe(path AS String) AS Integer
  MUT n AS Integer = 0
  IF len(path) > 100 THEN
    RES f = fs::open(path, "r")
    io::print(fs::readAll(f))
  ELSE
    LET f = 42
    n = f
  END IF
  RETURN n
END FUNC
```

`src/main.mfb`:

```
IMPORT io
IMPORT source_pkg_tiny

FUNC main() AS Nothing
  io::print(toString(source_pkg_tiny::probe("x")))
END FUNC
```

- Observed: `Wrote package to ./build/packages/source_pkg_tiny.mfp`, then
  `error: src/lib.mfb:10: TYPE_RES_REQUIRES_RESOURCE: binding `f` is declared `RES` but `Integer` is not a resource type; use `LET`/`MUT`.` (exit 1).
- Expected: builds; prints `42`.

## Root Cause

The `.mfp` encodes no per-binding `RES` marker (`ir/binary/op_codec.rs:encode_op`, the
`Bind` arm), and its only record of `RES` is the name-keyed owner table
(`./mfb spec package ir-section`). Same class as bug-1960 (owner identity per declaration,
stopped at the package-format level): the decoded consumers of `resource_owners` (the
verifier here; codegen's close machinery) cannot tell two same-named bindings apart.

## Fix Design (sketch, needs the owner)

Either encode the `Bind` marker (a `.mfp` format change: a bool beside `explicit_type`,
with a format version bump), or give owner-table entries a declaration identity (bug-1960).
Both change the package format, so the owner decides; this doc does not pick one.

## Validation Plan

- The fixture above, as a source directory and as a `.mfp`, builds and prints `42`.
- Doc sync: `./mfb spec package ir-section` (the `Bind` encoding / owner table).
