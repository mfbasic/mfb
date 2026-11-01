# bug-1200: two overloads that differ only in a parameter's `STATE` clause are rejected as duplicates

Last updated: 2026-11-01
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness (overload sets; owner ruling)

Status: Open
Regression Test: (proposed) an rt fixture with `p(x AS fs::File STATE A)` and `p(x AS fs::File STATE B)` printing `AB`

Raised by bs28-agent-o while fixing bug-1060/1061 (it left the duplicate check as it was, since no doc settled it);
owner ruling 2026-11-01: "the full signature should be used".


## Cause (coordinator, bug-staging-29)

- (See the Cause section below; owner ruling 2026-11-01: full signature, STATE included, is the overload identity.)

## Owner ruling (2026-11-01)

An overload's identity is its FULL signature, a parameter's `STATE` clause included. `FUNC p(x AS fs::File STATE A)` and
`FUNC p(x AS fs::File STATE B)` are two members of one overload set, selected by the argument's `STATE`.

## Failing Reproduction

```
IMPORT io
IMPORT fs
TYPE A
  n AS Integer
END TYPE
TYPE B
  s AS String
END TYPE
FUNC p(x AS fs::File STATE A) AS String
  RETURN "A"
END FUNC
FUNC p(x AS fs::File STATE B) AS String
  RETURN "B"
END FUNC
FUNC main AS Integer
  RES fa AS fs::File STATE A = fs::createTempFile()
  RES fb AS fs::File STATE B = fs::createTempFile()
  io::print(p(fa) & p(fb))
  RETURN 0
END FUNC
```

- Observed (main's compiler at fd24c3711, `mfb build -q .`):
  `./src/main.mfb:12 error[2-201-0010 SYMBOL_DUPLICATE_TOP_LEVEL]: top-level symbol is declared more than once`.
- Expected: builds; prints `AB`.

## Cause (coordinator, bug-staging-29)

- Rule (owner): overload identity = the full signature including each parameter's `STATE` clause, in every place a
  signature is keyed: the resolver's duplicate check, the overload's mangled name, and overload selection.
- Where: the resolver's duplicate-top-level check (`SYMBOL_DUPLICATE_TOP_LEVEL`) and the overload-name mangling key on a
  signature with the `STATE` clause dropped (bs28-agent-o: "allowing it would mean changing the resolver's duplicate
  check and the overload names"); bug-1060's fix made selection compare resource bases and leaves the clause check to
  the verifier, so selection must now also prefer the member whose `STATE` matches the argument's.
- Fix: one signature key that includes the `STATE` clause, used by the duplicate check, the mangling and selection; a
  call whose argument STATE matches no member is the ordinary no-match diagnostic. Spec (language functions / overloads)
  states the rule. Mangled names of existing (STATE-free or single-member) overloads must not change.
