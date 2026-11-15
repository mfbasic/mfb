# bug-2070: a `LINK` wrapper parameter that only a `BUFFER … SIZE` expression reads is never type-checked — a `String` sizes the buffer from its pointer

Last updated: 2026-11-14
Effort: small (<1h)
Severity: LOW
Class: Correctness (invalid binding accepted; the run-time SIZE range gate is the only thing between the pointer value and an allocation)

Status: Open
Regression Test: (proposed) a `tests/syntax/native/` invalid fixture: a `String`/`Float` parameter read only by `BUFFER buf SIZE <param>` is rejected at build time
Found by: bug-1590 (bs46-agent-b), 2026-11-14

bug-1590 pairs every wrapper parameter with the ctype of the ABI slot or `BIND IN` field
it feeds (`src/ir/verify/link_pairing.rs:check_link_type_pairing`). A parameter that
feeds neither — one a `BUFFER … SIZE` expression alone reads — has no ctype, so it is not
checked. The LINK expression language is integer-only (`IrLinkExpr`; the thunk loads
the parameter's raw 8-byte word), so a non-`Integer` parameter there is read as its bits:
a `String`'s heap pointer, a `Float`'s binary64 pattern.

## Failing Reproduction

`/tmp/bs46b/p2070/` (libc), built with the bs46-agent-b compiler (`mfb build -q .`,
macOS aarch64):

```
IMPORT io
IMPORT collections
LINK "c" AS c
  FUNC readSome(fd AS Integer, n AS String) AS List OF Byte
    SYMBOL "read"
    ABI (fd CInt32, buf OUT CBuffer, count CInt64) AS got CInt64
    CONST count = 4
    BUFFER buf SIZE n
    RETURN buf LENGTH got
  END FUNC
END LINK
FUNC main() AS Nothing
  LET b = c::readSome(0, "abc") TRAP(e)
    io::print("trap " & toString(e.code))
    RECOVER []
  END TRAP
  io::print("len " & toString(len(b)))
END FUNC
```

- Observed: builds with no diagnostic; `echo abcdef | ./build/p2070.out` prints
  `trap 77050002` then `len 0` (the String's pointer value, as a size, fails the SIZE
  range gate).
- Expected: a build error naming `n` — a `BUFFER … SIZE` operand is an integer.

## Root Cause

No rule relates a SIZE-only parameter's type to the integer expression language:
`check_link_type_pairing` checks a parameter only through the slot or `BIND IN` field
it binds, and `check_buffer_slots` rule 9 checks only that a SIZE identifier resolves.

## Goal

- A parameter read by a `BUFFER … SIZE` (or any LINK expression) that is not `Integer`
  is a located build error.

### Non-goals (must NOT change)

- `Integer` SIZE parameters and `CONST` pins.
