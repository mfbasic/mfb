# bug-2290: `LET g AS Integer = collections::get([], 0)` is refused with `TYPE_UNKNOWN_VALUE` although the declared type seeds `T` (type-inference rule 3); the NATIVE generic members (`get`, ...) read the call's type from the unseeded argument types

Last updated: 2026-11-16
Effort: medium (1h–2h)
Severity: LOW
Class: Correctness (a program the spec's expected-type table accepts is refused, with a diagnostic that blames the binding)

Status: Open
Regression Test: (proposed) tests/rt-behavior/collections/empty-literal-seeded-native-member-rt — `LET g AS Integer = collections::get([], 0) TRAP(e) RECOVER 7 END TRAP` prints `7`

Found by: bs58-agent-b while fixing bug-1881 (2026-11-16)

bug-1881 made the declared type of a position seed `T` for the source-generic (`Body::Mfb`)
members, in the monomorphizer (`src/monomorph/lower/instantiate.rs:bind_template` /
`bind_seeded`). A NATIVE generic member (`Body::abi_inline`, e.g.
`src/codegen/builtins/collections/func_get.rs`) is not instantiated there: its call type comes
from `crate::codegen::builtins::resolve_call_return_type_with_kinds` over the argument types
alone (the bug-989 ordering), so `collections::get([], 0)` is `Unknown`.

## Failing Reproduction

mfb at bs58-agent-b (macOS aarch64), one `main` after `IMPORT io` / `IMPORT collections`:

```
LET g AS Integer = collections::get([], 0)
io::print(toString(g))
```

- Observed: `./src/main.mfb:4 error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined` / `Initializer for binding `g` does not have a known type.`
- Expected: builds (the empty list takes `List OF Integer` from the seed `T := Integer`), and `get` raises `ErrIndexOutOfRange` at run time (bug-1881 "Open Decisions": a legal program the spec's table accepts).

## Root Cause (by reading)

`ir::shape`'s `checker_types_unknown` (`src/ir/shape/calls.rs:check_initializer_known`) and
lowering's `expression_type` ask the registry for the call's return type from the argument types
only; no oracle takes the expected type. The fix is the same rule as bug-1881 (arguments first,
the seed fills what is `Unknown`) applied where a native generic call's type is decided.

## Goal

- Every native generic member whose `T` only the expected type can fix builds at a typed
  `LET`/`MUT`/`RETURN`/`RECOVER` as the source-generic ones do after bug-1881.

### Non-goals

- bug-1880: a call with no expected type anywhere stays refused.
- The bug-989 ordering (arguments decide first).
