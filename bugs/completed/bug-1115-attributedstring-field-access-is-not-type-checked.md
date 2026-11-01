# bug-1115: field access on an `AttributedString` is not type-checked — `a.text` compiles and `a.foo` crashes the lowering

Last updated: 2026-11-01
Effort: small (≤1h)
Severity: MEDIUM
Class: Type checker

Status: Fixed (2026-11-01, bug-staging-28)
Regression Test: `tests/runtime/rt_opaque_builtin_field_access.rs`

`AttributedString` is opaque: `mfb man astrings` says `a.text` does not
compile. It does. `io::print(a.text)` builds and prints the visible text, and an
unknown field, `a.foo`, passes the checker and then fails in native lowering
with an internal message instead of a diagnostic.

**The correct behavior a fix produces:** every field access on an
`AttributedString` is rejected by the type checker with a located diagnostic
(the one a field access on any other non-record value gets), and nothing
reaches the lowering.

References:

- Found by plan-125-D Phase 6, finding `astrings-overview` 1.


## Cause (coordinator, bug-staging-28)

- Rule: `AttributedString` is an opaque built-in with no user-visible fields (`mfb man astrings`; plan-89-A); any field access on it is the located diagnostic a field access on a non-record value gets.
- Where: the opacity is enforced only at construction (`src/ir/verify/compat.rs`, the `AttributedString` arm refusing `AttributedString[...]`); the field-access check treats it as a record with fields, so `a.text` passes and `a.foo` reaches lowering.
- Fix: one "opaque built-in" predicate that both the constructor check and the field-access check ask, replacing the constructor's name arm; no second name test at the field-access site.

## Failing Reproduction

```
IMPORT astrings
IMPORT io

FUNC main() AS Integer
  LET a AS AttributedString = astrings::fromString("xy")
  io::print(a.text)
  RETURN 0
END FUNC
```

- Observed: builds; prints `xy`. With `a.foo`: `error: native code record
  'AttributedString' has no field 'foo' while lowering eval call io.print`.
- Expected: a type-checker error at the field access, in both cases.

## Fix (bs28-agent-o, bug-staging-28)

**Cause (traced).** `ir::verify` knew `AttributedString` was opaque in two places,
each by its own name test: the constructor check (`check_constructor`,
`is_named("AttributedString")`) and the `WITH` check (`base_name ==
"AttributedString"`). `check_member_access` asked neither: the type has no
user-visible field table, so `record_fields` returned `None` and the access fell into
"left unchecked". Lowering then typed `a.text` off the codegen-internal record (so it
compiled and printed `xy`), and `a.foo` reached native lowering.

**Fix.** One predicate, `ir::verify::is_opaque_builtin` (doc: a compiler-owned value
type with no user-visible fields), asked by all three checks; the constructor's and
the `WITH` check's name tests are gone. `check_member_access` reports
`TYPE_FIELD_ACCESS_REQUIRES_RECORD` (the code a primitive gets) at the access, naming
the type as an opaque built-in. No new error code.

**Regression test.** `tests/runtime/rt_opaque_builtin_field_access.rs`:
`every_field_access_on_an_attributed_string_is_a_located_diagnostic` (`a.text` and
`a.foo` as a call argument, `a.text` in a binding and in a comparison; located at
line 6, nothing reaches lowering) fails with main's compiler
(`MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo test --release --test
rt_opaque_builtin_field_access`) and passes here;
`the_opaque_rules_share_one_predicate_and_to_string_still_reads_the_text` guards the
constructor/`WITH` refusals and `toString(a)` (passes on both).

**Expected golden moves (measured on one fixture, not regenerated):**
`tests/syntax/astrings/opacity-invalid/golden/build.log` gains one error at line 8,
`TYPE_FIELD_ACCESS_REQUIRES_RECORD` on `a.text` (rendered after the shape pass's
existing `TYPE_UNKNOWN_VALUE` for the same line, before line 10's constructor error),
from `check_member_access`'s new opaque arm. Measured:
`target/release/mfb build -ast -ir tests/syntax/astrings/opacity-invalid` diffed
against the golden; that is the only difference. No other fixture reads a field off
an `AttributedString` (`regex::findMatch(attr, …).text` reads a `Match`) — guess for
the rest of the corpus, from a grep of every `.mfb` naming `AttributedString`/
`astrings::`.

Until the coordinator re-baselines that golden, `scripts/test-fast.sh` is red on
exactly one unit test, `codegen::engine::tests::builtins_codegen::build_replay::replay_shard_01`:
`syntax/astrings/opacity-invalid: got [TYPE_UNKNOWN_VALUE, TYPE_FIELD_ACCESS_REQUIRES_RECORD,
TYPE_READ_ONLY_RECORD_CONSTRUCTOR, TYPE_READ_ONLY_RECORD_UPDATE], golden [TYPE_UNKNOWN_VALUE,
TYPE_READ_ONLY_RECORD_CONSTRUCTOR, TYPE_READ_ONLY_RECORD_UPDATE]`. The golden is proven wrong
on its own terms: the fixture (plan-89-A, 006d75d69) states line 8 "Field read on the
opaque type: `text` is not user-visible" and must be rejected; its golden pinned only the
shape pass's incidental `TYPE_UNKNOWN_VALUE` for the binding, while `io::print(a.text)`
compiled (the reproduction above), and `mfb spec stdlib astrings` states `a.text` does not
compile. Not regenerated here (round rules: the coordinator regenerates).
