# bug-1201: an unmarked field of a `PRIVATE` type is `PUBLIC`; owner ruling: it is `PRIVATE`

Last updated: 2026-11-01
Effort: small (<1h)
Severity: MEDIUM
Class: Correctness (visibility; owner ruling)

Status: Open
Regression Test: (proposed) a two-file syntax fixture: the read below is TYPE_MEMBER_NOT_VISIBLE

Raised by bs29-agent-q during bug-848/849 (it followed the bug doc's default and changed the spec sentence to match the
code); owner ruling 2026-11-01, option A.

## Owner ruling (2026-11-01)

A field with no visibility marker inside a `PRIVATE TYPE` is `PRIVATE` (visible only in the declaring file). Inside an
`EXPORT TYPE` an unmarked field stays `EXPORT`; inside an unmarked (package) type it stays `PUBLIC`. An explicit marker
always wins (a `PRIVATE` type may still mark a field `PUBLIC`).

## Failing Reproduction

`src/token.mfb`:
```
PRIVATE TYPE Token
  secret AS String
END TYPE

FUNC newToken() AS Token
  RETURN Token["s3cret"]
END FUNC
```
`src/main.mfb`:
```
IMPORT io
FUNC main() AS Integer
  LET t = newToken()
  io::print(t.secret)
  RETURN 0
END FUNC
```
- Observed (bug-staging-29 compiler, phase 10): builds; prints `s3cret`.
- Expected: `src/main.mfb:4 error[TYPE_MEMBER_NOT_VISIBLE]` for `t.secret`.

## Cause (coordinator, bug-staging-30)

- Rule (owner): the default visibility of an unmarked field follows its type's visibility: EXPORT type -> EXPORT,
  PUBLIC (unmarked) type -> PUBLIC, PRIVATE type -> PRIVATE.
- Where: the place that assigns an unmarked field its visibility when lowering a `TYPE` declaration (bug-848's
  `visible_from_here` then answers correctly); today it picks EXPORT for an EXPORT TYPE and PUBLIC otherwise.
- Fix: one default rule keyed on the type's visibility; the spec sentences (language types §4, modules-and-packages)
  that bug-848's commit set to PUBLIC are reverted to the ruling. Check any committed fixture/package that relies on
  reading an unmarked field of a PRIVATE type from another file (grep; mark such fields PUBLIC only if the fixture's
  intent requires it, with proof).
