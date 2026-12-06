> **Cause (coordinator, phase 54).** `monomorph/lower/resolve.rs` reports `TYPE_OVERLOAD_NO_MATCH` for a template-plus-plain overload set from the plain members only. Fix: the candidate list of the diagnostic is the whole set (template members spelled with their `OF T`), one report per call.

# bug-1461: a call no member of a template-plus-plain overload set accepts names only the plain member

Last updated: 2026-11-09
Effort: small (≤1h)
Severity: LOW
Class: Diagnostics

Status: Fixed (bug-staging-73, agent B)
Regression Test: tests/syntax/functions/bug1461_template_overload_no_match_invalid

Found by bs41-agent-a while fixing bug-836 (bug-staging-41). Not fixed: it waits for a later phase.

## Failing Reproduction

Measured with main's compiler (`/tmp/main-dbg-target/release/mfb`) and bs41-agent-a's tree after bug-836, macOS
aarch64, `mfb build -q .` of `/tmp/bs41a/r1461`:

```
IMPORT io
FUNC t OF T(x AS List OF T) AS Integer
  RETURN 1
END FUNC
FUNC t(x AS String) AS Integer
  RETURN 2
END FUNC
FUNC main() AS Nothing
  io::print(toString(t(1)))
END FUNC
```

- Observed (both compilers): `TYPE_CALL_ARGUMENT_MISMATCH` "Argument 1 for `t` has type Integer, expected String."
  The template member is not mentioned.
- Expected: the no-match rule bug-836 gave a plain overload set (spec `language functions`: a template and a plain
  FUNC of one name are distinct overloads of one set; no match is a resolution error): `TYPE_OVERLOAD_NO_MATCH`, "No
  overload of `t` accepts the argument types (Integer); its overloads are …" naming both.

## What is known

- bug-836 reports the no-match in `resolve_overload` (`src/monomorph/lower/resolve.rs`, `report_call_no_match`) for a
  set of two or more plain declarations. Here the plain set has ONE member (`candidates.len() <= 1` returns early) and
  the template is tried on its own path (`instantiate.rs`); when its unification fails the call falls through to the
  plain member, which the verifier then checks alone.

## Fix (bug-staging-73, agent B)

### The rule restored

A template and the plain `FUNC`s of its name are ONE overload set (spec `language functions`), so a call none of
them accepts is one `TYPE_OVERLOAD_NO_MATCH` naming every member, reported where the members are still visible
(`resolve_overload`'s `report_call_no_match`). Two defects kept that from happening:

- `resolve_overload` returned early for a sole plain member (`candidates.len() <= 1`) and never compared the call
  against it, so the verifier later checked the plain member alone (`TYPE_CALL_ARGUMENT_MISMATCH`, the template never
  named). A set of one plain member beside templates is now judged like any other set; a match still takes the old
  path (`sole_file_sibling`), the member being declared under its own name.
- With two or more plain members the report listed the plain members only. It now lists the whole set, a template
  member spelled as its declaration is (`` `one OF T(List OF T) AS Integer` ``, `` `pair OF (K, V)(Map OF K TO V)` ``).

The template's refusal that was already reported must not be reported twice: `instantiate_function` returned
`Option<String>`, so "no template took this call" (hand it on to the plain members) and "refused, already reported"
(resolve no further) were the same `None`, and a refused template call went on to `resolve_overload`. It now returns
`TemplateCall::{Selected, Declined, Refused}`; `Refused` keeps the public callee and resolves nothing further.

### Measured

- RED, main's compiler (`/tmp/main-dbg-target/release/mfb build -q`) over the new fixture: one `TYPE_OVERLOAD_NO_MATCH`
  (the `two` call), naming the plain members only; the `one` and `pair` calls report nothing from monomorph.
- GREEN: three `TYPE_OVERLOAD_NO_MATCH`, each naming every member (see `golden/build.log`); the matching calls in the same
  file (`one("a")`, `one([1, 2])`, `two(TRUE)`, `pair("p")`) are not reported.
- `scripts/test-accept.sh` over the 30 fixtures whose sources declare a template FUNC: all pass. No existing golden moves.

Spec: `language functions` (overload resolution), `architecture monomorphization` (no survivor).
