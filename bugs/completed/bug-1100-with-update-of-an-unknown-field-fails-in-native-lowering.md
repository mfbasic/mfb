# bug-1100: `WITH r { z := … }` naming a field the record does not have passes the checks and fails in native lowering, with no code and no location

Last updated: 2026-10-17
Effort: small (<1h)
Severity: MEDIUM
Class: Other (internal error leaked to the user)

Status: Fixed (bug-staging-31, agent A1)
Regression Test: tests/syntax/types/types-with-unknown-field-invalid (acceptance fixture)

Found by bs24-agent-a while working bug-1088, reproduced by the bug-staging-24
coordinator, and placed in a later phase.

**The single correct behavior a fix produces:** the program below is refused by the
front end with a coded, located diagnostic naming `z` and the record type, as an unknown
field in a record constructor or a field access is; `mfb check` reports it too.


## Cause (coordinator, bug-staging-31)

- Rule: a `WITH` update names only fields the record has; an unknown name is the same coded, located diagnostic an unknown field gets in a by-field constructor (and `mfb check` reports it).
- Where: the verifier's `WITH` arm (bug-848 made it ask field visibility) never asks whether the field exists, so lowering hits "native code WITH update references unknown field" (measured on main 9cbb59fec).
- Fix: the WITH arm asks the same "is this a field of the record" question the by-field constructor asks, before visibility; no lowering guard.

## Reproduction (main `7781cd71b`)

```
IMPORT io

TYPE Pt
  x AS Integer
  y AS Integer
END TYPE

FUNC main() AS Nothing
  LET a AS Pt = Pt[x := 1, y := 2]
  LET b AS Pt = WITH a { z := 3 }
  io::print(toString(b.x))
END FUNC
```

```
$ mfb build .
Building withz (executable) for macos-aarch64
error: native code WITH update references unknown field 'z' while lowering bind b AS Pt
```

No rule code, no file or line: the message comes from native lowering, after every
front-end check passed. Related: bug-849 (`WITH` bypasses a private field), the same
`WITH` field resolution.


## Fix (bug-staging-31, agent A1)

The verifier's `WITH` arm (`TypeEnv::check_value_depth`, `IrValue::With`) now asks, for
each update, whether the name is a field of the record (`TypeEnv::record_fields`, the
question a `.` read asks) BEFORE visibility; an unknown name is `TYPE_UNKNOWN_FIELD`
("record `Pt` has no member `z`."), coded and located at the `WITH`, and the update is not
asked anything further. A record whose field set is unresolved is left alone, as a read
leaves it. No lowering guard.

The by-field constructor does NOT in fact ask this question: `Pt[x := 1, y := 2, z := 3]`
builds and drops `z` (main `9cbb59fec`), and `Pt[x := 1, z := 3]` reports only an arity
mismatch. Filed as bug-1250 (needs an owner decision on its code); the `WITH` arm uses the
read's diagnostic.

Spec: `mfb spec language types` §4 (`WITH` paragraph). Man: `mfb man variable` ("Changing a
record: WITH").

**Verification.** The fixture with the staging compiler: `test-accept.sh /tmp/a1-staging-mfb
... types-with-unknown-field-invalid` -> 3 mismatches (exit 0, IR written: the verifier
passed it); with the fix: passes, and `types-duplicate-field-invalid` still passes.

**Expected golden moves: one, besides the new fixture.**
`tests/syntax/canvas/canvas_paint_transform_removed_invalid/golden/build.log` gains a
`TYPE_UNKNOWN_FIELD` ("record `canvas.Paint` has no member `transform`.") at line 31,
`LET turned AS canvas::Paint = WITH ink { transform := none }`, before its existing line-32
diagnostics; measured by test-fast's `build_replay::replay_shard_04` (got
`[TYPE_UNKNOWN_VALUE, TYPE_UNKNOWN_FIELD, TYPE_UNKNOWN_FIELD]`, golden
`[TYPE_UNKNOWN_VALUE, TYPE_UNKNOWN_FIELD]`) and `mfb build -q` of the fixture. Proof the old
line was wrong: (1) written by plan-172-C (`23c119ade`, `git log -S"WITH ink { transform"`);
(2) it protects "the old spelling is refused, each line BY NAME"; (3) only this fixture pins
it (build_replay names no other); (4) the fixture's own header lists "updating a paint's
`transform` with `WITH`" as a refused line, yet its golden had no diagnostic for line 31,
which is bug-1100 (the build stopped on line 32's errors before lowering reached the
`WITH`). Its third line, `canvas::Ellipse[…, angle := 0.5, …]`, is still not refused: that
is bug-1250 (a by-field stray name), not this fix. Otherwise `grep -rl "WITH update
references unknown field" tests` -> nothing.
