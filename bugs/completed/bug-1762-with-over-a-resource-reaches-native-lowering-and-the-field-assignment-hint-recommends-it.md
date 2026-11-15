# bug-1762: `WITH` over a resource handle has no diagnostic. Through a record's `RES` field it reaches native lowering as an internal error, and the `MFB_PARSE_RECORD_FIELD_ASSIGNMENT` hint tells users to write exactly that

> **Cause (coordinator, phase 29).** Rule: `WITH` updates a RECORD; a resource handle is not a record (spec records/resources): a `WITH` over a resource is a located build error, and no hint may recommend it.
> Place: three places in the doc: `src/ir/verify/values.rs:check_value_depth` (`IrValue::WithUpdate` arm rejects opaque built-ins, Error/ErrorLoc and read-only records but not a resource base), `src/ir/shape/calls.rs:with_update_typed` (returns false for a bare resource target, leaving `Unknown` and only a cascade), and the `MFB_PARSE_RECORD_FIELD_ASSIGNMENT` hint text that recommends exactly that `WITH`.
> Fix: one rejection rule for a resource target of `WITH` (a new located code if none fits; look for the existing `TYPE_WITH_*` family first), reported once from the shape pass so the verifier never sees it; the hint stops recommending `WITH` for a resource-bearing field. Do not special-case `h.handle`.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: small (<1h)
Severity: MED
Class: Correctness (internal compiler error; wrong remedy in a diagnostic)

Status: Fixed (bug-staging-48, agent B)
Regression Test: tests/syntax/resources/with-over-resource-invalid (`WITH h.handle { … }` and `WITH g { … }` each report one located TYPE_READ_ONLY_RECORD_UPDATE; `f.state = WITH f.state { … }` stays valid), tests/syntax/resources/with-over-resource-state-chain-hint-invalid (the `h.handle.state.pos = 5` hint); unit tests `rejects_with_update_over_a_resource` (ir/verify/tests/matches_with_updates_and_money.rs), `a_state_write_through_a_field_is_hinted_to_bind_the_handle` (ast/tests/parse_errors.rs)

Found by: bug hunt 2026-11-11 (N)

A resource is not a record, so `WITH <resource> { … }` has no meaning. A handle's
`STATE` is written in place (`f.state.pos = v`, or `f.state = WITH f.state { … }`),
never by rebuilding the handle. Today the compiler does not say so:

1. **Through a record's `RES` field**, `WITH h.handle { state := WITH h.handle.state {
   pos := 5 } }` passes every check, and the build dies in native lowering:
   `error: native code WITH target 'fs.File STATE Cursor' is not a record while lowering
   bind h2 AS Holder`. There is no file, line or rule code.
2. **On a bare `RES` binding**, `WITH f { state := … }` reports only the cascades
   `TYPE_UNKNOWN_VALUE` ("Initializer … does not have a known type") and
   `TYPE_RESOURCE_REQUIRES_RES`. Nothing says that `WITH` cannot take a resource.
3. **The parser's hint sends users into case 1.** For the write the spec says is "not a
   form the language provides", `h.handle.state.pos = 5`, the
   `MFB_PARSE_RECORD_FIELD_ASSIGNMENT` message says "Update the record with `h = WITH h
   { handle := WITH h.handle { state := WITH h.handle.state { pos := <value> } } }`".
   Following that advice produces the internal error above. The same hint appears for a
   thread handle held in a record (`h.t.state.sent = …` on a
   `RES Thread OF … STATE PState` field).

**The correct behavior a fix produces:** a `WITH` whose target is a resource (or a
resource field) reports one located error that names the resource. The error says a
resource's `STATE` is written in place through a `RES` binding. When the chain passes
through `.state`, the record-field-assignment hint recommends the spec's remedy (bind
the handle with `RES x AS … STATE T = h.handle`, then `x.state.pos = v`) instead of a
nested `WITH` over the handle.

References:

- `mfb spec language resource-management` §15, "Writing `STATE` through a record-field
  chain is not spelled directly. `h.handle.state.pos = 5` is not a form the language
  provides … To write, bind the handle first — the rebind is an alias", followed by the
  `RES f … = h.handle` / `f.state.pos = 5` example.
- Same section: "`s.state` … is updated either by assigning a single field in place
  (`s.state.field = value`) or by assigning a whole-state `WITH` update (`s.state = WITH
  s.state { … }`) … These are the only member-target assignments in the language."
- `.ai/codegen-invariants.md` (diagnostics): a user error must not surface as an
  internal lowering error.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64):

```
IMPORT io
IMPORT fs

TYPE Cursor
  pos AS Integer
END TYPE

TYPE Holder
  name AS String
  handle AS RES fs::File STATE Cursor
END TYPE

FUNC main AS Integer
  fs::writeText("/tmp/bughunt/thrcrypto/x.txt", "hello")
  RES f AS fs::File STATE Cursor = fs::open("/tmp/bughunt/thrcrypto/x.txt", "read")
  MUT h AS Holder = Holder["one", f]
  LET h2 AS Holder = WITH h { handle := WITH h.handle { state := WITH h.handle.state { pos := 5 } } }
  io::print(toString(h2.handle.state.pos))
  RETURN 0
END FUNC
```

- Observed (exit 1, no location, no rule code):
  `error: native code WITH target 'fs.File STATE Cursor' is not a record while lowering bind h2 AS Holder`
- Expected: one located `error[…]` at line 17 saying `WITH` cannot update the resource
  `h.handle`, with the bind-then-write remedy.

The same program with line 17 replaced by `h.handle.state.pos = 5` (the spec's own
example) shows the hint:

```
./src/main.mfb:17 error[1-102-0013 MFB_PARSE_RECORD_FIELD_ASSIGNMENT]: record field assignment is not supported
               Cannot assign to record field `pos` — `=` in statement position is the equality operator, so this is a discarded comparison, not a write. Update the record with `h = WITH h { handle := WITH h.handle { state := WITH h.handle.state { pos := <value> } } }`.
```

Replaced by `LET z = WITH f { state := WITH f.state { pos := 7 } }` (a bare `RES`), it
gives:

```
./src/main.mfb:17 error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined
               Initializer for binding `z` does not have a known type.
./src/main.mfb:17 error[2-203-0082 TYPE_RESOURCE_REQUIRES_RES]: resource must be bound with RES
               binding `z` holds resource `fs.File`; bind it with `RES`, not `LET`/`MUT`.
```

Contrast cases that work: `f.state = WITH f.state { pos := 9 }` (prints `9`).
`LET s AS Cursor = WITH f.state { pos := 3 }`. `WITH h { handle := g }` (replacing the
field with another handle) builds and runs.

## Root Cause

Two missing checks and one hint that does not know about resources:

- `src/ir/verify/values.rs` `check_value_depth`, `IrValue::WithUpdate` arm. It reduces
  the target with `resource_base_type(type_)` and rejects only opaque built-ins,
  `Error`/`ErrorLoc` and read-only records. A resource base (`fs.File`, a `Thread`, a
  user `RESOURCE`) is not rejected, so a `WITH` over `h.handle` (which `infer_type`
  types from the field's `RES fs::File STATE Cursor`) goes on to codegen.
  `src/codegen/engine/control/builder_control/field_with.rs` then fails with "is not a
  record".
- `src/ir/shape/calls.rs:with_update_typed` (the shape checker's "did the checker type
  this WITH") returns `false` for a bare resource target, so the binding is left
  `Unknown`. The only reports are the `TYPE_UNKNOWN_VALUE` cascade and the RES-binding
  rule, with no primary cause.
- The hint is built in the parser (`MFB_PARSE_RECORD_FIELD_ASSIGNMENT`, bug-468) from
  the member chain alone. It nests one `WITH` per segment and has no special case for a
  `.state` segment. Guess: the parser cannot know the field is a resource, but a chain
  containing `.state` is the only way to reach STATE through a field, so the hint could
  say "bind the resource with RES and write `x.state.<field> = …`" whenever a `state`
  segment is followed by more segments.

## Goal

- The reproduction reports a located primary diagnostic (a new rule, or an existing
  read-only/opaque-update rule extended to resources) and no internal error.
- `WITH f { … }` on a bare `RES` reports that same primary diagnostic. The
  `TYPE_UNKNOWN_VALUE` cascade is suppressed.
- The hint for `h.handle.state.pos = 5` recommends the RES-alias form from §15.

### Non-goals (must NOT change)

- `s.state = WITH s.state { … }` and `s.state.field = v` on a `RES` binding stay valid.
- `WITH h { handle := g }` (a record update that swaps the handle field) stays valid.

## Blast Radius

- `ir/verify/values.rs` `WithUpdate` arm — fixed by this bug.
- `ir/shape/calls.rs:with_update_typed` — fixed by this bug (primary diagnostic).
- Parser hint for `MFB_PARSE_RECORD_FIELD_ASSIGNMENT` — fixed by this bug.
- The same `WITH` over a `RES Thread … STATE P` record field. Measured: `LET h2 AS
  Holder = WITH h { t := WITH h.t { state := WITH h.t.state { sent := 1 } } }` gives
  `error: native code WITH target 'Thread OF List OF Integer TO Integer STATE PState' is
  not a record while lowering bind h2 AS Holder while lowering while`. It has the same
  cause and is fixed by the same change.

## Resolution

- **The Cause note's place was measured and corrected.** It said to report from the shape
  pass so the verifier never sees it. Lowering does not erase the evidence:
  `ir/lower/expression.rs` stamps `IrValue::WithUpdate::type_` with the target's own type
  (`fs.File STATE Cursor` for `h.handle`), and the sibling "WITH cannot update this target"
  rules (opaque built-in, `Error`/`ErrorLoc`, read-only record) already live in
  `ir/verify/values.rs:check_value_depth`. Per `.ai/compiler.md` (a rule whose evidence
  survives lowering belongs in `ir::verify`) the rule is there, and it also guards
  decoded package IR. It is still reported once: the shape pass emits nothing for it.
- **The rule:** a `WITH` whose target is a resource (or a resource union, by `is_resource_or_resource_union`; the union case is not measured) is
  `TYPE_READ_ONLY_RECORD_UPDATE` (the existing "cannot be updated" rule; no `TYPE_WITH_*`
  family exists), located at the `WITH`, naming the resource type and the in-place remedy.
  The `Thread … STATE P` field case from Blast Radius reports the same rule (measured with
  a probe).
- **Cascade:** `ir/shape/calls.rs:with_update_typed` counts a resource target as typed (as
  it already does for the `Error`/`ErrorLoc` targets verify rejects), so `LET z = WITH g {…}`
  no longer adds `TYPE_UNKNOWN_VALUE`. The binding's own `TYPE_RESOURCE_REQUIRES_RES` (a
  `LET` of a resource-typed value) is a separate rule and remains.
- **Hint:** `ast/stmt.rs:state_through_field_hint`. The parser has no types, and a record
  may declare a field named `state` (measured: `TYPE R state AS Integer END TYPE` builds
  and runs), so the hint cannot know whether `h.handle` is a resource. When a `.state`
  member follows a field, it names both readings: bind the holder with `RES` and write
  through it (the §15 remedy, measured: `RES handle = h.handle` / `handle.state.pos = 5`
  prints `5` through `h.handle.state.pos`), or the nested `WITH` if it is a record. Other
  chains keep their hint unchanged.
- Spec: `language types` (WITH over a resource; the hint's two readings) and
  `language resource-management` §15.

### Goldens expected to move

None (prediction, not measured: no gate was run). No existing fixture holds a `WITH` over a
resource (`grep -rnE "WITH [A-Za-z_.]+ *\{ *state *:=" tests examples packages` finds only
the new fixture), and the one golden with the field-assignment hint
(`tests/syntax/types/types-record-field-assign-invalid`) has no `.state` chain.
