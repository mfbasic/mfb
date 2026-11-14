# bug-1692: `expectEqual` rejects an enum (comparable, and `toString` prints it) as `TESTING_EXPECT_NOT_PRINTABLE`, while §22 and the diagnostic name `List OF Byte` as printable although `=` never accepts it

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (a valid assertion rejected; spec/diagnostic drift)

Status: Open
Regression Test: (proposed) `tests/rt-behavior/testing/expect-equal-enum-rt` (the enum case runs and reports `X expected Green, got Red`) plus `tests/syntax/testing/expect-equal-list-of-byte-invalid` (`TESTING_EXPECT_INCOMPARABLE` at the line, with no "List OF Byte" printable claim in any message)
Found by: bug hunt 2026-11-11 (g5)

The `expectEqual`/`expectNEqual` operand rule is "comparable with `=` and printable for
the failure message". The printable set (`src/ir/shape/mod.rs:is_printable`) does not
match the language:

1. **Enums are rejected although they qualify.** An enum is comparable (`mfb spec
   language types` §4.11: "Boolean, Nothing, enums, and records of comparable fields
   are comparable"), and the failure detail is rendered through `toString`, which
   prints an enum member's name (`toString(Color.Red)` prints `Red`). Even so,
   `expectEqual(Color.Red, Color.Green)` is a compile error, `TESTING_EXPECT_NOT_PRINTABLE
   … got Color` (twice). Enum-returning code, such as a state machine or a classifier,
   can only be tested by hand through `toString` or `expectString`.
2. **`List OF Byte` is advertised but cannot be used.** §22 says operands must be
   "printable … a scalar, String, Byte, or List OF Byte", and the diagnostic text says
   the same. But `=` rejects any List (§4.11: "List, Set, Map … are not comparable"), so
   `expectEqual(a, b)` on two `List OF Byte` values is always an error. `mfb man
   testing` says the opposite of the spec ("not a List, record, or Map").
**Correct behavior:** an enum operand is printable (rendered by `toString`, as every
non-numeric operand already is). `expectEqual(Color.Red, Color.Green)` compiles and fails
with `X expected Green, got Red`. The §22 text and the diagnostic message list the
printable kinds that can actually reach the check (drop `List OF Byte`, add enums).

References:

- `mfb spec language test-framework` "Assertion builtins": "the operands must be
  comparable with = (TESTING_EXPECT_INCOMPARABLE) and printable for the failure message:
  a scalar, String, Byte, or List OF Byte (TESTING_EXPECT_NOT_PRINTABLE)"; "any other
  type through toString".
- `mfb spec language types` §4.11 Comparable and Orderable Types.
- `mfb man testing` description: "a number, Boolean, String, Byte, or Scalar — not a
  List, record, or Map".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```basic
IMPORT io

ENUM Color
  Red
  Green
END ENUM

FUNC main() AS Nothing
  io::print(toString(Color.Red))
END FUNC

TESTING
  TGROUP "g"
    TCASE "enum"
      expectEqual(Color.Red, Color.Green)
    END TCASE
    TCASE "bytes"
      LET a AS List OF Byte = [1b, 2b]
      LET b AS List OF Byte = [1b, 3b]
      expectEqual(a, b)
    END TCASE
  END TGROUP
END TESTING
```

```
$ mfb init n8   # src/main.mfb as above
$ cd n8 && mfb test .
./src/main.mfb:15 error[2-208-0004 TESTING_EXPECT_NOT_PRINTABLE]: expectEqual/expectNEqual operands must be printable for the failure message
               `expectEqual` operands must be printable (a scalar, String, Byte, or List OF Byte); got Color.
./src/main.mfb:15 error[2-208-0004 TESTING_EXPECT_NOT_PRINTABLE]: …same…; got Color.
./src/main.mfb:20 error[2-208-0003 TESTING_EXPECT_INCOMPARABLE]: expectEqual/expectNEqual operands must be comparable with `=`
               `expectEqual` operands must be comparable with `=`; got List OF Byte and List OF Byte.
./src/main.mfb:20 error[2-203-0061 TYPE_REQUIRES_COMPARABLE]: operation requires a comparable type
               Operator `=` requires compatible comparable operands, got List OF Byte and List OF Byte.
```

(Source windows trimmed; the header and message lines are verbatim.)

- Expected: the enum case builds and runs (`[F] enum` / `X expected Green, got Red`);
  the bytes case reports `TESTING_EXPECT_INCOMPARABLE` with no "List OF Byte"
  printable claim anywhere. (The extra `TYPE_REQUIRES_COMPARABLE` on line 20 is
  bug-1694.)

Contrast: in `FUNC main`, `toString(Color.Red = Color.Green)` builds and prints `FALSE`,
and `toString(Color.Red)` prints `Red`, so both halves of the rule hold for enums.

## Root Cause

- `src/ir/shape/mod.rs:is_printable` accepts `ParameterType::Named(_)` only for
  `Scalar`. An enum is a `Named` type and falls to `false`. It also accepts
  `ListOf(Byte)`, which the comparability gate in
  `src/ir/shape/expressions.rs:check_expect_call` always rejects first.

## Goal

- The enum case builds and reports as Expected.
- §22, the man page and the diagnostic message list the same printable kinds.

### Non-goals (must NOT change)

- Records and unions remain not printable (§22's rule; a record has no `toString`).
- The per-operand `TESTING_EXPECT_NOT_PRINTABLE` emission pinned by
  `src/ir/shape/tests/packages_links_testing_and_fields.rs:expect_equal_operands_must_be_comparable_and_printable`.

## Blast Radius

- `src/ir/shape/mod.rs:is_printable` — fixed here (enum: `is_enum` lookup on the named
  type).
- `src/testing/desugar/expect.rs:render` — enums take the `toString` arm already; no
  change.
- `src/docs/spec/language/22_test-framework.md`, `src/docs/man/**` testing page, and the
  message string in `check_expect_call` — doc sync.
- `tests/syntax/testing/*` goldens that pin the message text "a scalar, String, Byte, or
  List OF Byte" — they shift with the message (an intended change).

## Open Decisions

- Whether `List OF Byte` should instead become comparable for assertions (it has a
  `toString` that decodes UTF-8 and fails on invalid input, so rendering it is not
  safe). The recommendation is no: drop it from the text.
