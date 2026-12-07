> **Cause (coordinator, phase 55).** `monomorph/lower/resolve.rs` compares a call's argument types against overload members' parameter types in different spellings for a template record instantiation (`Box OF String` versus the mangled `Box$String`), so `resolve_overload` never matches. Fix: compare in one canonical form where the instantiation is decided; reproduce on main without `STATE` first.

# bug-2600: an overload set whose members take instantiations of a template record never matches a call: every call is `TYPE_OVERLOAD_NO_MATCH`

Last updated: 2026-12-06
Effort: small (≤1h)
Severity: LOW
Class: Correctness (a valid program rejected with a wrong diagnostic)

Status: Open
Regression Test: (proposed) tests/rt-behavior/monomorph/overload-over-template-record-rt: `show(Box OF String)` and `show(Box OF Integer)` called with a
`Box["x"]` and a `Box[3]`, each selecting its own member; the same with the members distinguished only by a `STATE Box OF String` / `STATE Box OF Integer`
clause on an `fs::File` parameter

Found by bug-staging-73 agent B while fixing bug-1924 (the overload-by-`STATE` row of its Blast Radius). Not fixed: it waits for a later phase.

## Failing Reproduction

Measured with main's compiler (`/tmp/main-dbg-target/release/mfb build -q`, macOS aarch64, 2026-12-06) of `/tmp/bs73b/r1924c`:

```
IMPORT io
TYPE Box OF T
  item AS T
END TYPE
FUNC show(b AS Box OF String) AS String
  RETURN "string:" & b.item
END FUNC
FUNC show(b AS Box OF Integer) AS String
  RETURN "integer:" & toString(b.item)
END FUNC
FUNC main AS Integer
  LET a = Box["x"]
  LET b = Box[3]
  io::print(show(a))
  io::print(show(b))
  RETURN 0
END FUNC
```

- Observed: two `TYPE_OVERLOAD_NO_MATCH`, "No overload of `show` accepts the argument types (Box$String); its overloads are
  `show(Box OF String) AS String`, `show(Box OF Integer) AS String`." (and the same for `Box$Integer`).
- Expected: builds; prints `string:x` and `integer:3`.

The same happens with the members distinguished only by the `STATE` clause (`FUNC show(f AS fs::File STATE Box OF String)` beside
`FUNC show(f AS fs::File STATE Box OF Integer)`, a call with `RES a AS fs::File STATE Box OF String`).

## What is known

`resolve_overload` (`src/monomorph/lower/resolve.rs`) builds each member's signature from `function_overloads`, the generic HIR declarations, whose parameter
types still spell the instantiation `Box OF String`; the call's argument types come from lowered expressions, which carry the concrete nominal `Box$String`.
`param_type_matches` compares the two spellings, so no member accepts. (Guess: the members' parameter types need `concrete_type` before the comparison, the way
`resolve_function_reference` concretizes its members' signatures.)
