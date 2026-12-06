> **Cause (coordinator, phase 54).** `monomorph/lower/resolve.rs` reports `TYPE_OVERLOAD_NO_MATCH` for a template-plus-plain overload set from the plain members only. Fix: the candidate list of the diagnostic is the whole set (template members spelled with their `OF T`), one report per call.

# bug-1461: a call no member of a template-plus-plain overload set accepts names only the plain member

Last updated: 2026-11-09
Effort: small (≤1h)
Severity: LOW
Class: Diagnostics

Status: Open
Regression Test: (proposed) a syntax fixture: `t(1)` against `FUNC t OF T(x AS List OF T)` and `FUNC t(x AS String)`
expects one `TYPE_OVERLOAD_NO_MATCH` naming `(Integer)` and both members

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
