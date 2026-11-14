# bug-1864: a `FOR` loop with `Byte` start and end and no `STEP` gets an `Integer` counter, because the omitted step is typed `Integer` before promotion

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (type of the loop variable contradicts the spec; a `Byte` loop silently becomes an `Integer` loop)

Status: Open
Regression Test: (proposed) tests/rt-behavior/control-flow/for-byte-implicit-step — the repro below must type `b` as `Byte`, so `s = s + b` builds and the 250b..255b loop raises `ErrOverflow` on the increment past 255
Found by: bug hunt 2026-11-11 (a4)

`mfb spec language control-flow` (`src/docs/spec/language/10_control-flow.md`, the counted-`FOR` paragraph) and
`mfb man flow for` both say: "A counted FOR loop variable takes the numeric type promoted
across the start, end, and STEP operands; the result may be Byte, Integer, Fixed, or Float",
and "STEP is optional and defaults to 1". When `STEP` is left out there is no STEP operand,
so `FOR b = 250b TO 252b` should promote `Byte` with `Byte` and give a `Byte` counter. It
gives an `Integer` counter instead. The only way to get a `Byte` loop today is to write
`STEP 1b`, and the same loop then behaves differently: with an explicit `STEP 1b` the
increment past 255 raises `ErrOverflow` (documented for `Byte` counters), without it the
loop finishes quietly as an `Integer` loop.

`Fixed` and `Float` loops are not affected, because they rank above `Integer` in the
promotion order. Only `Byte` (the one type below `Integer`) is.

**Correct behavior:** an omitted `STEP` takes no part in choosing the loop type. The
counter's type is the promotion of start and end, and the implicit step `1` is built in
that type (the lowering already does this — see Root Cause). If the owner decides instead
that an omitted STEP *is* an `Integer` 1 for promotion, then the spec and `mfb man flow
for` must say so, and say that a `Byte` counter needs `STEP 1b`. One side has to change.
I think the code is the side that is wrong, because it already builds the default step in
the loop type.

References:

- `mfb spec language control-flow` (`src/docs/spec/language/10_control-flow.md`) — the counted-`FOR` paragraph ("takes the numeric type promoted
  across the start, end, and STEP operands; the result may be Byte, ...", "STEP is optional
  and defaults to 1").
- `mfb man flow for` — "The loop variable takes the numeric type promoted across the
  start, end, and step operands, so it may be Byte, Integer, Fixed, or Float."
- The only existing `Byte`-counter fixture writes all three operands as `Byte`:
  `tests/rt-behavior/control-flow/control-flow-behavior/src/main.mfb` line 94
  (`FOR b = toByte(1) TO toByte(5) STEP toByte(2)`). Nothing covers the implicit-step form.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macos-aarch64.

```
' src/main.mfb
IMPORT io

FUNC main() AS Nothing
  MUT s AS Byte = 0b
  FOR b = 250b TO 252b
    s = s + b
  NEXT
  io::print(toString(s))
END FUNC
```

`mfb build -q .`

- Observed:
  ```
  ./src/main.mfb:6 error[2-203-0008 TYPE_ASSIGNMENT_MISMATCH]: assignment value type does not match binding type
                 Assignment to `s` has type Integer, expected Byte.
  ```
  (`s + b` is `Integer`, so `b` is an `Integer`.)
- Expected: the program builds (`b` is `Byte`, `s + b` is `Byte`). At run time it raises
  `ErrOverflow` (250 + 251 is above 255), like any `Byte` overflow.

Contrast, the same loop with and without `STEP 1b` (`toString(b)` works for both types):

```
FUNC implicitStep() AS String
  MUT out AS String = ""
  FOR b = 250b TO 255b
    out = out & toString(b) & " "
  NEXT
  RETURN out
END FUNC

FUNC explicitStep() AS String
  MUT out AS String = ""
  FOR b = 250b TO 255b STEP 1b
    out = out & toString(b) & " "
  NEXT
  RETURN out
END FUNC
' main prints implicitStep() and explicitStep() TRAP(err) RECOVER "raised " & toString(err.code)
```

Observed (same at `-O0` and `-O3`):

```
implicit: 250 251 252 253 254 255
explicit: raised 77050010
```

Expected: both lines `raised 77050010`. Both are the same `Byte` loop by the spec, and the
increment from 255 overflows a `Byte` counter (`mfb man flow for`, Errors: "overflow raises
... an out-of-range Byte result").

## Root Cause

`src/ir/lower/statement.rs:lower_statement_inner` — the `HirStatement::For` arm (the spec paragraph itself cites this symbol):

```rust
let step_type = step
    .as_ref()
    .and_then(|value| expression_type(value, locals, context))
    .unwrap_or(ParameterType::Integer);
let loop_type =
    numeric::typed_promote_loop_numeric_type(&start_type, &end_type, &step_type);
```

An absent `STEP` is given the type `Integer` *before* promotion, so `Byte`/`Byte`/`Integer`
promotes to `Integer`. A few lines below, the same arm builds the implicit step in the
loop's type (`.unwrap_or_else(|| numeric_constant_for_type(&loop_type, "1"))`) and gives
`$for_step` the loop type (`None => loop_type.clone()`). So the step value already follows
the loop type; only the promotion input disagrees. A likely fix is to leave the absent step
out of the promotion (for example, pass the start/end promotion as the step type when `step`
is `None`). That is a guess at the fix; I have not tried it.

## Goal

- `FOR b = 250b TO 252b` types `b` as `Byte`, and the repro builds.
- `FOR b = 250b TO 255b` (no STEP) raises `ErrOverflow` on the increment past 255, the
  same as `STEP 1b` does.
- `FOR i = 1 TO 5`, `FOR f = 0.5F TO 2.5F`, `FOR x = 0.0 TO 1.0` keep their current
  `Integer`/`Fixed`/`Float` counters.

### Non-goals (must NOT change)

- Loops that write an explicit `STEP` keep their current typing.
- Mixed-type loops (`FOR b = 1b TO 10`) stay `Integer`: the `Integer` end still promotes.
- Do not "fix" this by changing the existing `control-flow-behavior` fixture, which writes
  all three operands as `Byte` and is correct today.

## Blast Radius

- `src/ir/lower/statement.rs` `HirStatement::For` — the only place the loop type is picked
  (`grep -rn typed_promote_loop_numeric_type src/` finds just this caller).
- Programs that today write `FOR b = <Byte> TO <Byte>` without STEP get an `Integer`
  counter. After the fix they get a `Byte` counter. A loop whose body depends on `b` being
  `Integer` (for example `b * 1000`) would then hit `Byte` overflow. That is the
  spec-mandated behavior, but it is a behavior change, so it needs a release note.
