# bug-1691: a runtime error raised by `expectEqual`/`expectNEqual`'s own comparison (a Fixed compared with an out-of-range Integer) is reported at `(src/main.mfb:0)`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (wrong error location in the test report)

Status: Open
Regression Test: (proposed) `tests/rt-behavior/testing/expect-equal-comparison-error-location-rt` — the repro's first and third cases must report `(src/main.mfb:11)` and `(src/main.mfb:21)`
Found by: bug hunt 2026-11-11 (g5)

`expectEqual(actual, expected)` expands to two bindings and `IF $a = $e THEN FAIL …`.
The synthesized `=` carries **line 0**. A comparison can raise: §4 says
"Integer/Fixed and Float/Fixed comparisons promote the same way and can fail", e.g.
`ErrOverflow` for an Integer outside the Fixed range, or `ErrInvalidFormat` for a
non-finite Float compared with a Fixed. When it does, the case is reported as `runtime
error [77050010] …  (src/main.mfb:0)`, a line that does not exist. The same comparison
written as a plain `IF` in the case reports its real line.

**Correct behavior:** the error is stamped with the assertion's line, as §4 requires
("A promotion-generated error receives the binary expression's source location"); the
assertion is that expression's source. The repro reports `(src/main.mfb:11)` and
`(src/main.mfb:21)`.

References:

- `mfb spec language types` "Promotion failures and equality": comparisons that promote
  to Fixed can raise; "A promotion-generated error receives the binary expression's
  source location".
- `mfb spec language test-framework` "Running": "The (<file>:<line>) is the error's
  stamped origin (Error.source)".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```basic
IMPORT io

FUNC main() AS Nothing
  io::print("main")
END FUNC

TESTING
  TGROUP "g"
    TCASE "Fixed compared with an out-of-range Integer"
      LET f AS Fixed = 3F
      expectEqual(f, 9000000000)
    END TCASE
    TCASE "the same comparison as a plain IF"
      LET f AS Fixed = 3F
      IF f = 9000000000 THEN
        io::print("eq")
      END IF
    END TCASE
    TCASE "expectNEqual"
      LET f AS Fixed = 3F
      expectNEqual(f, 9000000000)
    END TCASE
  END TGROUP
END TESTING
```

```
$ mfb init n7   # src/main.mfb as above
$ cd n7 && mfb test .
* g
  * [F] Fixed compared with an out-of-range Integer
    X runtime error [77050010] Arithmetic overflow or numeric conversion outside the destination range.  (src/main.mfb:0)
  * [F] the same comparison as a plain IF
    X runtime error [77050010] Arithmetic overflow or numeric conversion outside the destination range.  (src/main.mfb:15)
  * [F] expectNEqual
    X runtime error [77050010] Arithmetic overflow or numeric conversion outside the destination range.  (src/main.mfb:0)

Tests: 3  Pass: 0  Fail: 3
```

- Observed: `:0` for both assertion forms.
- Expected: `:11` and `:21`. The plain-`IF` contrast (`:15`) is already correct.

Contrast: an error in evaluating an operand (`expectInteger(boom(1), 1)`) is located at
the failing callee's line, and an assertion **mismatch** is stamped with the assertion's
line. Only the synthesized comparison is unlocated.

## Root Cause

`src/testing/desugar/expect.rs:expand_eq` builds the condition with
`crate::hir::build::binary(ident(&actual_name), BinaryOp::Equal, ident(&expected_name))`.
`src/hir/build.rs:binary` hard-codes `line: 0, column: 0`. The `let_imm` bindings,
`if_then` and `fail_test` all receive `line`, but the `Binary` node does not, and the
promotion check stamps its error from the binary expression's own location.

## Goal

- The repro reports `:11` and `:21`; the contrast case is unchanged.

### Non-goals (must NOT change)

- The assertion's semantics and mismatch text.

## Blast Radius

- `src/testing/desugar/expect.rs:expand_eq` — fixed here (both `=` and the `<>`
  family share it).
- Other users of `hir::build::binary` in synthesized code that can raise (grep
  `build::binary` / `binary(` in `src/testing/`, the coverage helpers, other desugars)
  — audit for the same `:0` stamp.

## Fix Design

Add a located builder (`binary_at(left, op, right, line)`) or set `line` on the node
after construction in `expand_eq`, using the assertion's `line`.
