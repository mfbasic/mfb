# bug-1250: a by-field constructor that names every field plus one the record does not have is accepted, and the stray value is silently dropped

Last updated: 2026-11-02
Effort: small (<1h) once the contract is settled
Severity: MED
Class: Compiler (front end: record constructors)

Status: Fixed (bug-staging-32, agent B2)
Regression Test: tests/syntax/types/types-constructor-unknown-field-invalid (acceptance fixture); `ir::shape::tests::constructor_fields`

Found by bs31 agent A1 while working bug-1100 (comparing the `WITH` arm with the
by-field constructor it was told to mirror).


## Cause (coordinator, bug-staging-32)

- Rule: every by-name field access asks one question, "is this a field of the record": a `.` read and a `WITH` update (bug-1100) already answer it with `TYPE_UNKNOWN_FIELD`; a by-field constructor must too (coordinator decision, recorded below).
- Where: `src/ir/lower/construct.rs:lower_constructor_args` relies on an arity error to catch a stray name, so `Pt[x := 1, y := 2, z := 3]` (every real field plus one more) builds and drops `z`.
- Fix: the constructor check asks the same field-existence question for every named argument (located `TYPE_UNKNOWN_FIELD`), before arity; the canvas fixture's `Ellipse[..., angle := ...]` line gains its refusal (golden move to prove).

## Reproduction (main `9cbb59fec`, `/tmp/main-dbg-target/release/mfb build -q .`)

```
IMPORT io

TYPE Pt
  x AS Integer
  y AS Integer
END TYPE

FUNC main() AS Nothing
  LET b AS Pt = Pt[x := 1, y := 2, z := 3]
  io::print(toString(b.x))
END FUNC
```

```
Wrote executable to ./build/withz.out
```

`z := 3` is not a field of `Pt`; the program builds and the value is dropped. With a field
left out instead (`Pt[x := 1, z := 3]`) the refusal is
`TYPE_CONSTRUCTOR_ARITY_MISMATCH: Constructor `Pt` has 1 argument(s), expected 2.`, which
does not name `z` either.

A committed golden already pins the hole: `tests/syntax/canvas/canvas_paint_transform_removed_invalid`
says its `canvas::Ellipse[…, angle := 0.5, …]` line (plan-172-C removed `Ellipse.angle`) is
"refused BY NAME", but its golden has no diagnostic for that line.

## Cause

`ir::lower::construct::lower_constructor_args` (bug-1021): when some name is not a field it
skips defaulting and keeps only the named fields' values, relying on "today's diagnostics
(the arity and argument mismatches)" to refuse it. When every real field is ALSO named, the
argument count matches and nothing refuses the stray name; the IR constructor carries no
names, so the verifier cannot see it.

## The single correct behavior a fix produces

The constructor is refused with a coded, located diagnostic naming `z` and `Pt`.
`mfb spec language types` §4 ("a name that is not a field of the type keeps its arity and
argument diagnostics") does not settle which code: `TYPE_UNKNOWN_FIELD` (what a `.` read and,
after bug-1100, a `WITH` update report) is the natural one. Owner to confirm.

## Coordinator decision (bug-staging-31, 2026-11-01)

The code is `TYPE_UNKNOWN_FIELD`, the same diagnostic a `.` read and a `WITH` update (bug-1100) give for a field the
record does not have: one "is this a field" question for every by-name field access. Scheduled for a later phase; the
canvas fixture's `Ellipse[..., angle := ...]` line then gains its refusal (golden move to prove).


## Fix (bug-staging-32, agent B2)

The shape pass's constructor arm (`ir::shape` `walk_expression`, `HirExpression::Constructor`)
asks, for every named argument, whether the name is a field of the record, before arity, and
reports `TYPE_UNKNOWN_FIELD` ("record `Pt` has no member `z`.") at that argument's line. It
lives in `ir::shape` because the evidence is erased: lowering places the named values into
field order and the IR constructor carries no names. The field list it asks is lowering's own
(`ir::lower::construct::constructor_fields`, now the one lookup both use: the record's fields,
or a union variant's), so the two cannot disagree.

With the stray name refused by its own rule, lowering no longer special-cases it
(`lower_constructor_args` dropped `every_name_is_a_field`): every field a by-field constructor
leaves out takes its default, so `Pt[x := 1, w := 4]` is the one `TYPE_UNKNOWN_FIELD` for `w`,
not that plus the former cascade `TYPE_CONSTRUCTOR_ARITY_MISMATCH` ("has 1 argument(s), expected
2", which named neither `w` nor the by-field rule). A positional constructor keeps its arity
error.

Spec: `mfb spec language types` §4 (by-field constructor paragraph). Man: `mfb man types`
(constructors).

**Verification.** `test-accept.sh /tmp/main-dbg-target/release/mfb … types-constructor-unknown-field-invalid`
-> 1 mismatch (main reports only line 19's arity error; lines 18 and 20 build silently); with the
fix: passes. `cargo test --release --bin mfb -- ir::shape::tests::constructor_fields` -> 3 passed.

**Expected golden move: one, besides the new fixture (not regenerated).**
`tests/syntax/canvas/canvas_paint_transform_removed_invalid/golden/build.log` gains
`TYPE_UNKNOWN_FIELD` ("record `canvas.Ellipse` has no member `angle`.") at line 33, rendered
after the shape pass's line-32 `TYPE_UNKNOWN_VALUE` and before verify's line-31/32
`TYPE_UNKNOWN_FIELD`s (measured: `target/release/mfb build -q -ast -ir` of the fixture). It is
replayed by `build_replay` (listed in `build_replay_corpus.txt`), which therefore goes red until
regenerated: test-fast's `build_replay::replay_shard_04` got `[TYPE_UNKNOWN_VALUE, TYPE_UNKNOWN_FIELD,
TYPE_UNKNOWN_FIELD, TYPE_UNKNOWN_FIELD]`, golden `[TYPE_UNKNOWN_VALUE, TYPE_UNKNOWN_FIELD, TYPE_UNKNOWN_FIELD]`, and
that was test-fast's only failure (6459 passed, 1 failed in the bin unit tests; every other step ok). Proof the old golden was wrong: (1) written by plan-172-C (`23c119ade`,
`git log -S"angle := 0.5"`); (2) it protects "the old spelling is refused, each line BY NAME";
(3) only this fixture and the replay corpus name it (`grep -rln canvas_paint_transform_removed_invalid src tests scripts`);
(4) the fixture's own header lists "giving an ellipse an `angle`" as refused, yet the golden had
no diagnostic for line 33: this bug.
