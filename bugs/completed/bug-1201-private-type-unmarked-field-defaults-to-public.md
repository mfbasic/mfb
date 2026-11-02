# bug-1201: an unmarked field of a `PRIVATE` type is `PUBLIC`; owner ruling: it is `PRIVATE`

Last updated: 2026-11-01
Effort: small (<1h)
Severity: MEDIUM
Class: Correctness (visibility; owner ruling)

Status: Fixed (bs30-agent-y, bug-staging-30)
Regression Test: tests/syntax/types/types-private-type-unmarked-field-invalid; src/ir/verify/tests/field_visibility.rs
(`an_unmarked_field_of_a_private_type_is_private`, `an_unmarked_field_takes_its_types_default`)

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

## Fix (bs30-agent-y, bug-staging-30)

- `src/ir/verify/env.rs:build`: the one default — an unmarked field takes `ir_visibility(type.visibility)`; the old
  match capped a `PRIVATE` type's default at `PUBLIC`. `visible_from_here` then answers the read, the constructor and
  `WITH` unchanged. The field's visibility is assigned nowhere else (lowering keeps `None` for an unmarked field;
  `put_field_payload` writes only `EXPORT` types' fields, where unmarked still reads as `EXPORT`).
- Found while fixing: the verifier's diagnostic text named a file-private type by its mangled IR name
  (``Field `#99f256039a259dfa$Token::secret` is not visible``; pre-existing at dff99c2fa for an explicit `PRIVATE`
  field and for `TYPE_UNKNOWN_FIELD` on a `PRIVATE TYPE`). `TypeEnv::emit` now renders its detail through
  `internal_name::display_text`, which drops every `#<16 hex>$` prefix (the untypeable private-name form) — the
  same rule `display_name` applies to one name.
- Spec: language types §4 and modules-and-packages state the ruling (bug-848's PUBLIC sentence reverted).
- Fixture sweep: every committed project declaring a `PRIVATE TYPE` (packages json_schema, xml, zip, timezones, tar,
  jwt; rt-behavior native-private-resource-rt and the three template-in-later-file fixtures) builds clean with the fix
  (`mfb build -ast -ir` on a /tmp copy of each: rc=0, no diagnostic), so none reads an unmarked field of a `PRIVATE`
  type from another file and none was changed.

### Expected golden moves

- New: `tests/syntax/types/types-private-type-unmarked-field-invalid/golden/build.log` (this fix's RED fixture).
- None other expected: no committed golden contains a mangled private name (`grep -rlE '#[0-9a-f]{16}\$' tests
  src/docs` → empty), and the PRIVATE TYPE projects above build unchanged.
