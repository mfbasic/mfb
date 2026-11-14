# bug-1593: a `LINK` function with more than eight `CDouble`/`CFloat` ABI slots fails every non-Windows build with the unlocated internal error "aarch64 code plan cannot pass float argument 8" (also on linux-x86_64 and riscv64), and Win64's shared 4-slot limit — which counts floats — contradicts the man page's "six on x86-64 … non-floating-point slots"

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Diagnostics (internal error instead of a rule diagnostic) + Spec and man drift

Status: Open
Regression Test: (proposed) tests/syntax/native/native-link-float-slot-limit-invalid — nine `CDouble` slots must give one located diagnostic naming the function, the float-slot count and the target limit, on every `--target`
Found by: bug hunt 2026-11-11 (d5)

The thunk checks the C call's **integer** slot count against the target and emits a
designed message when it is exceeded, but it never checks the **floating-point** slot
count. A ninth by-value `CDouble`/`CFloat` slot is therefore only discovered when
`abi::fp_argument_register(8)` runs out of registers, which aborts the build with an
internal string that has no code, file or line — and names "aarch64" even when the build
target is `linux-x86_64` or `linux-riscv64` (the shared code plan is aarch64-spelled).

The documentation describes the limit only for non-floating-point slots ("A native
function may declare at most as many non-floating-point slots as the target passes in
registers (six on x86-64, eight on AArch64 and riscv64)"; spec: "`CDouble` slots are
counted separately"). Neither says floats have a limit, and both are wrong for
`windows-x86_64`, where the implementation (correctly, per Win64) counts **every** slot,
floats included, against **four** positional registers — and its message then calls them
"integer ABI slots" (`f9` with nine `CDouble`s: "declares 9 integer ABI slots").

**Correct behavior:** (1) more by-value floating-point slots than the target's FP
argument registers is a located rule diagnostic, like the integer case (or float stack
arguments are staged); (2) the man page and spec state the per-target limits including
Win64's four shared positions; (3) the Win64 message says "ABI slots (Win64 counts integer
and floating-point arguments together)" rather than "integer ABI slots".

References:

- `mfb man link` — Native functions, the slot-limit paragraph.
- `mfb spec language native-libraries` §17 — "Integer-slot limit (target-dependent)" and
  the bullet "Win64 assigns those registers by argument position, shared across the two
  banks".
- bugs/completed/bug-880 — the same internal error for the wrapper's ninth parameter
  (fixed; its "Fix changes" left the C-side message unlocated).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64). Project
`/tmp/bughunt/link/r1593/` (vendored `libn.dylib`; linux/windows `system` locators so
cross builds resolve):

```
LINK "n" AS n
  FUNC f9(a AS Float, b AS Float, c AS Float, d AS Float, e AS Float, f AS Float, g AS Float, h AS Float, i AS Float) AS Float
    SYMBOL "f9"
    ABI (a CDouble, b CDouble, c CDouble, d CDouble, e CDouble, f CDouble, g CDouble, h CDouble, i CDouble) AS r CDouble
    RETURN r
  END FUNC
END LINK
FUNC main AS Integer
  io::print(toString(n::f9(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0)))
  RETURN 0
END FUNC
```

| `mfb build [--target T] .` | Observed |
| --- | --- |
| native (macos-aarch64) | `error: aarch64 code plan cannot pass float argument 8; stack arguments are not implemented` |
| `linux-x86_64` | same text, "aarch64" |
| `linux-riscv64` | same text, "aarch64" |
| `windows-x86_64` | `error: native function \`f9\` declares 9 integer ABI slots, but this target passes only 4 integer arguments in registers …` |

`/tmp/bughunt/link/r1593b/` — `ABI (a CInt64, b CDouble, c CDouble, d CDouble, e CDouble)`
(one integer + four doubles): builds and prints `15.00` natively and builds for
linux-x86_64/riscv64, but `windows-x86_64` fails with "declares 5 integer ABI slots" —
a binding with **one** integer slot, which the man page's "six on x86-64" admits.

- Expected: a located diagnostic for `f9` on each target; documentation that predicts the
  Windows result for `i1d4`.

Contrast: an ordinary MFBASIC `FUNC` with ten `Float` parameters builds and runs
(`1045.00`, `/tmp/bughunt/link/p2`); a LINK wrapper with ten `Float` parameters feeding one
`IN` struct of ten `CDouble` fields works (`1045.00`, `/tmp/bughunt/link/p3`); eight
integer + eight double slots interleaved work on aarch64 (`mix88`, C side printed every
value correctly).

## Root Cause

`src/codegen/link/thunk/link_thunk/lower_thunk.rs:lower_link_thunk` computes
`int_slot_count` (all slots when `external_arguments_are_positional()`, else the non-FP
ones) and errors only on that; the FP staging loop calls
`abi::fp_argument_register(flt_idx)?` (`src/target/shared/abi.rs:fp_argument_register`),
whose `Err` is the hard-coded "aarch64 code plan …" string, propagated as the build error.
On Win64 the count is right but the message text is the integer one.

## Goal

- `f9` gets a located rule diagnostic on all four targets; `i1d4` on Windows gets a message
  that does not call doubles integers.
- `mfb man link` and spec §17 describe the float limit and Win64's four shared positions.

### Non-goals (must NOT change)

- Do not lower the integer limits or change Win64's positional counting (it is correct).

## Blast Radius

- `lower_thunk.rs:lower_link_thunk` slot check — fixed here.
- `src/docs/man/link/package.md` (slot-limit paragraph) and
  `src/docs/spec/language/17_native-libraries.md` (Integer-slot limit) — updated here.
- `abi.rs:argument_register` — same "aarch64 code plan" wording for integers, now
  pre-empted by the slot check; unaffected.
