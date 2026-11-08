# bug-1351: a top-level `AS Map OF K TO V` with an incomparable key reports `TYPE_REQUIRES_COMPARABLE` twice

Last updated: 2026-11-07
Effort: small (<1h)
Severity: LOW
Class: Other (duplicated diagnostic)

Status: Open
Regression Test: (proposed) a syntax fixture with the program below whose `build.log` golden carries the error once
per line

Found by bs36-agent-a while fixing bug-1002 (bug-staging-36). bug-832 gave the comparability half of a declared
Set/Map type to the collection literal that initializes it, and the local binding stopped repeating it
(`src/ir/verify/ops.rs`, the Bind arm's `check_map_key_ownership`). The top-level binding never got that split:
`src/ir/verify/mod.rs` runs the full `check_map_key_comparable` on the declared type and the `MapLiteral` arm runs it
again on the initializer.

## Failing Reproduction

Measured 2026-11-07 with main's compiler (`/tmp/main-dbg-target/release/mfb`, main c0ef47f596), `build -q .`:

```
IMPORT io
TYPE Box
  xs AS List OF Integer
END TYPE
LET top AS Map OF Box TO Integer = Map OF Box TO Integer {}
FUNC main AS Integer
  LET loc AS Map OF Box TO Integer = Map OF Box TO Integer {}
  io::print("x")
  RETURN 0
END FUNC
```

- Observed: line 5 (top level) `TYPE_REQUIRES_COMPARABLE` twice; line 7 (local) once.
- Expected: once on each line.

## What is known

One judge per rule (the coordinator's bug-1002 ruling): the fix decides which check owns the comparability of a
top-level declared type and makes the other not ask it; it does not filter rendered diagnostics. The ownership half
is already single since bug-1002 (`mark_declared_literal`).
