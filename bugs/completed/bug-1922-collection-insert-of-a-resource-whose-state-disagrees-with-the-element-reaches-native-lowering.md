# bug-1922: `collections::append`/`insert`/`prepend`/`set` of a resource whose `STATE` disagrees with the collection's element `STATE` passes every check and dies in native lowering

> **Cause (coordinator, phase 29).** Rule: a resource's STATE must agree with the element type's STATE wherever it is stored (list literals and constructors already refuse a mismatch with the STATE agreement check); `collections::append/insert/prepend/set` store one too.
> Place: `src/ir/verify/calls.rs:check_argument_state_agreement` (gated by `state_agreement_applies`) runs for a user function's declared parameter types only; for a generic collection builtin the element parameter is the template `T`, bound through an assignability that peels `RES`/`STATE` (spec architecture type-inference "Structural Assignability"), so `File STATE P` fits `T = File STATE Q`.
> Fix: run the same agreement check on the builtin's BOUND element type (after `T` is bound from the collection argument) for the insertion builtins, in the verify counterpart of the collections arm (or `ir/shape/expressions.rs:check_builtin_call` if that is where `T` is bound), reusing `check_argument_state_agreement`; no builtin-name list beyond what `is_insertion_builtin` already is. Matching states keep building and keep the payload.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: small (<1h)
Severity: MED
Class: Correctness (invalid program accepted; unlocated internal compiler error)

Status: Fixed
Regression Test: tests/syntax/resources/collection-insert-state-mismatch-invalid (append/prepend/insert/list set/map set, three directions, a `Thread` view, and a matching-state control)
Found by: bug hunt 2026-11-11 (V)

A resource collection's element can carry a uniform `STATE T`
(`List OF RES fs::File STATE Q`, `Map OF K TO RES … STATE Q`), and the spec says every
later declaration must agree with a resource's fixed `STATE` (`TYPE_STATE_MISMATCH`).
The generic collection builtins never ask. Each case below type-checks cleanly and then
fails the build in native codegen with an unlocated message and no rule code:

- a bare resource appended to a `STATE Q` list,
- a `STATE P` resource appended to a bare list,
- a `STATE P` resource appended to a `STATE Q` list.

`insert`, `prepend` and the map `set` behave the same. A `Thread` with a view `STATE`
behaves the same as an `fs::File`.

The list-literal and constructor paths already refuse the same mismatch at the source:
`LET l AS List OF RES Thread OF Integer TO Integer STATE P = [thread::start(work, 9)]` is
`TYPE_LIST_ELEMENT_MISMATCH` and `Holder[1, thread::start(work, 7)]` is
`TYPE_CONSTRUCTOR_ARGUMENT_MISMATCH`. Only the builtin-call route leaks through.

**Correct behavior:** each such call is rejected at the call with one located
`TYPE_STATE_MISMATCH` naming the element `STATE` and the argument's, as a `p AS fs::File
STATE Q` parameter given the same argument is. No program reaches native lowering with a
mismatched element. The `STATE P` into `STATE Q` case matters most: if the native check
were relaxed instead, it would store a `P` payload and read it back as a `Q`.

References:

- `mfb spec language resource-management` §15.5: "A resource's `STATE` type is fixed
  once, at the binding that creates it, and carries no runtime tag. Every later
  declaration that names a `STATE` is therefore checked against that fixed type and must
  agree (`TYPE_STATE_MISMATCH`)". Also §15.6: "A resource collection element may carry
  `STATE` … binding it with `RES x AS fs::File STATE Cursor` and reading `x.state` is
  checked for agreement".
- `.ai/codegen-invariants.md` (diagnostics): a user error must not surface as an internal
  lowering error.
- Related (fixed): bug-935 (`append(xs, [f])` internal error, same message family),
  bug-1063 (a `STATE` resource into a union-with-`STATE` list not wrapped).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).
Project from `mfb init`, `src/main.mfb`:

```
IMPORT io
IMPORT fs
IMPORT collections
TYPE P
  n AS Integer
END TYPE
TYPE Q
  n AS Integer
END TYPE
FUNC main AS Integer
  RES f AS fs::File STATE P = fs::openFile("/etc/hosts")
  f.state.n = 4
  MUT fl AS List OF RES fs::File STATE Q = []
  fl = collections::append(fl, f)
  io::print(toString(collections::get(fl, 0).state.n))
  RETURN 0
END FUNC
```

- Observed (exit 1, the whole output):
  `error: native collection list item must be fs.File STATE Q, got fs.File STATE P while lowering assign fl`
- Expected: `error[2-203-0129 TYPE_STATE_MISMATCH]` located at line 14.

Every variant measured (same program, one line changed):

| Element type | Argument | Call | Observed |
| --- | --- | --- | --- |
| `fs::File STATE P` | bare `RES f AS fs::File` | `append` | `native collection list item must be fs.File STATE P, got fs.File` |
| bare `fs::File` | `fs::File STATE P` | `append` | `native collection list item must be fs.File, got fs.File STATE P` |
| `fs::File STATE Q` | `fs::File STATE P` | `insert(fl, 0, f)` | `native collection insert item must be fs.File STATE Q, got fs.File STATE P` |
| `fs::File STATE Q` | `fs::File STATE P` | `prepend(fl, f)` | `native collection prepend item must be …` |
| `Map OF String TO RES fs::File STATE Q` | `fs::File STATE P` | `set(m, "a", f)` | `native collection set map value must be fs.File STATE Q, got fs.File STATE P` |
| `Thread OF Integer TO Integer STATE P` | `thread::start(work, 8)` (bare) | `append` | `native collection list item must be Thread OF Integer TO Integer STATE P, got Thread OF Integer TO Integer` |

Contrast (works or is correctly refused today):

- Matching states (`STATE P` into `STATE P`) build and read back the owner's write: a
  pool of `List OF RES Thread OF String TO Integer STATE P`, and a record
  `RES Thread … STATE P` field read through a `WITH` copy, both correct.
- `RES u AS Thread OF Integer TO Integer STATE Q = t` and `fq(t)` with a `STATE Q`
  parameter both report `TYPE_STATE_MISMATCH`.
- List literal: `TYPE_LIST_ELEMENT_MISMATCH`. Record constructor:
  `TYPE_CONSTRUCTOR_ARGUMENT_MISMATCH`.

## Root Cause

`src/ir/verify/calls.rs:check_argument_state_agreement` (gated by
`state_agreement_applies`) runs for a user function's declared parameter types. For a
generic collection builtin the element parameter is the template `T`, bound from the
collection argument. The assignability that binds and checks it peels `RES`/`STATE`
before comparing (see `src/docs/spec/architecture/22_type-inference.md` "Structural
Assignability": both predicates peel `RES`). So `fs.File STATE P` fits `T = fs.File STATE
Q` and no agreement check follows. Native lowering
(`src/codegen/collection/…`, messages "native collection list item must be …",
"… insert item …", "… prepend item …", "… set map value …") compares the full types and
aborts. Hypothesis (not traced line by line): the fix is to run the same STATE agreement
the user-call path runs, on the builtin's bound element type, in the collections arm of
`src/ir/shape/expressions.rs:check_builtin_call` or its verify counterpart.

## Goal

- The six table rows each report exactly one located `TYPE_STATE_MISMATCH` and no
  internal error.
- Matching-state inserts keep building and keep the payload (owner's write visible
  through the element).

### Non-goals (must NOT change)

- Do not make native lowering accept a mismatched element, and do not "re-attach" a
  default `STATE` on insert. Attachment happens once, at the owning binding (§15.5).
- Resource-union wrapping (bug-1063) stays as it is.

## Blast Radius

- Every generic collection builtin that takes an element or map value: `append`,
  `insert`, `prepend`, map `set`, and list `set(fl, 0, f)` (measured:
  `native collection set list item must be fs.File STATE Q, got fs.File STATE P`). The
  list form of `append` with a stateful element list is a guess, not measured.
- The `STATE`-plane `thread::transfer` check (`TYPE_STATE_MISMATCH` at the transfer)
  already does this agreement for threads. It is the model to follow.

## Resolution (bs48 agent A, 2026-11-15)

`ir::verify`'s collections arm (`compat.rs:check_builtin_call_args`), after the call
resolves, runs `check_inserted_state_agreement` (`calls.rs`) for an insertion builtin
(`resource_escape::is_insertion_builtin`, the existing set, no new name list): the element
type is read off the collection argument (`List`/`Set` element, `Map` value, `RES`
peeled), and every argument that is a resource that element accepts
(`state_agreement_applies`, the gate the parameter rule uses) is judged by the same
agreement table as a parameter, `check_state_agreement_at`, which
`check_argument_state_agreement` now calls with `StatePosition::Parameter` (its messages
byte-identical).

One deviation from "reuse `check_argument_state_agreement`" as written: that check treats
a BARE parameter as the opt-out (any state or none), which would leave the doc's row
"`STATE P` into a bare list" passing and still dying in native lowering. An element is not a
parameter — it outlives the call, like a thread plane's resource — so the shared table has a
second position, `Element`, where bare accepts only bare (`check_thread_transfer_state`'s
rule). The doc's Goal settles that row as a mismatch, so no contract beyond the doc moves.

Measured (worktree release compiler, `mfb build -q`), each one located
`TYPE_STATE_MISMATCH` at the call line and no internal error: `append` P into Q, bare into
P, P into bare; `insert` and `prepend` P into Q; list `set` and map `set` P into Q; a bare
`Thread OF Integer TO Integer` into a `STATE P` list. Matching states (`STATE P` into
`STATE P`) build and read the owner's write back (`4`). RED: the same probes on the
worktree compiler at 3edbc03b76 pass `-ast -ir` and fail the full build with the doc's
`native collection … item must be …` messages. GREEN: the fixture's golden (8 diagnostics,
the control clean).

The 17 fixtures/examples whose sources hold a `STATE` and a collection insertion
(`grep -rlE STATE tests examples repository --include='*.mfb' | xargs grep -lE
'collections::(append|prepend|insert|set)|\bappend\(|\bset\('`) report the same
`TYPE_STATE_MISMATCH` count under `mfb build -ast -ir` as their goldens (none), including
the union-with-STATE lists (`bug427_list_union_state_rt`, `bug429_owned_list_union_drain_rt`).

Spec: `mfb spec language resource-management` §15.6.

Goldens expected to move: none. Only programs that failed native lowering now fail earlier,
and no golden pins one (a golden pinning a compiler error outside `tests/syntax` is refused by
`only_syntax_goldens_may_pin_a_compiler_diagnostic`).
