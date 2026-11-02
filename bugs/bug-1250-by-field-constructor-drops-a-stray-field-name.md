# bug-1250: a by-field constructor that names every field plus one the record does not have is accepted, and the stray value is silently dropped

Last updated: 2026-11-01
Effort: small (<1h) once the contract is settled
Severity: MED
Class: Compiler (front end: record constructors)

Status: Open (NEEDS AN OWNER DECISION: the diagnostic for a stray by-field name)
Regression Test: none yet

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
