# bug-880: a native `LINK` wrapper with more than eight MFBASIC parameters fails the build with an internal aarch64 error, regardless of its ABI slot count

## Cause (coordinator, bug-staging-42)

**Rule:** a LINK wrapper receives its MFBASIC arguments by the compiler's own calling convention (index >= 8 on
the stack); only the external C call's integer-slot count is limited.
**Where:** `lower_link_thunk` (`src/codegen/link/thunk/link_thunk/lower_thunk.rs`; the doc's path is stale) calls
`abi::argument_register(index)?` for every parameter in the spill loop and in the `CodeParam.location` setup;
`argument_register` (`src/target/shared/abi.rs`) refuses index >= 8, before the slot check runs.
**Fix changes:** index >= 8 loads through `abi::incoming_stack_arg_load` (the pattern of
`src/codegen/memory/marshal/construct_helpers.rs` and `function_lowering/mod.rs`) with the `stack{k}` location marker,
on every target (one shared path). The C-side slot check is unchanged; making its message a located rule
diagnostic is NOT in scope. **Deletes:** the "<= 8 params, enforced by argument_register" comment.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: LOW
Class: Correctness

Status: Fixed (bug-staging-42, agent A)
Regression Test: tests/rt-behavior/native/native-wrapper-ten-params-rt; unit test `link_thunk::tests::a_wrapper_takes_parameters_past_the_eighth_from_the_stack_on_every_backend`

A `LINK` wrapper `FUNC` declaring nine parameters fails `mfb build` on macOS AArch64 with the
unstructured `error: aarch64 code plan cannot pass argument 8; stack arguments are not implemented`.
This happens even when the C call has a **single** ABI slot (nine parameters all feeding one
`IN` struct through `BIND IN`) — a call the spec's slot-count rule allows. When the wrapper does
declare nine integer slots, the designed, explanatory rejection ("native function `f` declares 9
integer ABI slots, but this target passes only 8 …", which x86-64 does print for seven slots) is
never reached; the internal error preempts it. Ordinary MFBASIC functions with nine parameters
compile and run (`45` for a nine-argument sum), so this is specific to the thunk.

Correct behavior: a wrapper's MFBASIC parameter count is not limited by the external C register
count; only the integer ABI-slot count is, and exceeding that yields the designed message (ideally a
located rule diagnostic).

References:

- src/docs/spec/language/17_native-libraries.md "Integer-slot limit (target-dependent)": "a native function declaring more integer (non-`CDouble`) ABI slots than the target passes in registers is **rejected at build time** … The limit comes from the selected target's external register model".
- Found during B05 hardening of language/17_native-libraries.

## Failing Reproduction

project.json `libraries`: `"c": [{"os":"macos","type":"system","source":"libSystem.dylib"}]`.

```
IMPORT io
TYPE R
  a AS Integer
  b AS Integer
  c AS Integer
  d AS Integer
  e AS Integer
  f AS Integer
  g AS Integer
  h AS Integer
  i AS Integer
END TYPE
LINK "c" AS libc
  CSTRUCT S AS R
    a CInt32
    b CInt32
    c CInt32
    d CInt32
    e CInt32
    f CInt32
    g CInt32
    h CInt32
    i CInt32
  END CSTRUCT
  FUNC firstWord(a AS Integer, b AS Integer, c AS Integer, d AS Integer, e AS Integer, f AS Integer, g AS Integer, h AS Integer, i AS Integer) AS Integer
    SYMBOL "abs"
    ABI (s IN S) AS r CInt32
    BIND IN s
      a = a
      b = b
      c = c
      d = d
      e = e
      f = f
      g = g
      h = h
      i = i
    END BIND
    RETURN r
  END FUNC
END LINK
FUNC main() AS Nothing
  io::print(toString(libc::firstWord(1, 2, 3, 4, 5, 6, 7, 8, 9)))
END FUNC
```

- Observed: `error: aarch64 code plan cannot pass argument 8; stack arguments are not implemented` (build rc=1).
- Expected: builds (one pointer-sized ABI slot).

Matrix (measured):

| Case | Target | Result |
| --- | --- | --- |
| 9 params, 1 struct slot | macos-aarch64 | internal error ✗ |
| 9 params, 9 CInt64 slots | macos-aarch64 | internal error ✗ (designed message never shown) |
| 8 params, 8 CInt64 slots | macos-aarch64 | builds ✓ |
| 7 params, 7 CInt64 slots | `--target linux-x86_64` | designed "declares 7 integer ABI slots … only 6" error ✓ |

## Root Cause

`src/codegen/link/thunk/link_thunk.rs:lower_link_thunk` begins by spilling every incoming wrapper
argument with `abi::argument_register(index)?` for `index in 0..n_params` ("Save incoming wrapper
arguments before any clobbering call"). `src/target/shared/abi.rs:argument_register` errors for
`index >= REGISTER_ARGUMENT_COUNT` (8). The thunk does not use the compiler's convention for
incoming arguments past the eighth, which ordinary functions handle; the external slot-count check
(`int_slot_count > external_int_registers`) comes much later in the same function.

## Goal

- A wrapper with N > 8 MFBASIC parameters builds whenever its external integer-slot count fits; the slot-limit rejection is the only native argument-count error.

### Non-goals (must NOT change)

- The external-slot limit itself (stack staging for C calls is out of scope).

## Blast Radius

- Same pattern at `link_thunk.rs` ~1853 (`location: abi::argument_register(idx)?`) — check.

## Resolution (bug-staging-42, agent A)

**Rule restored.** A LINK wrapper receives its MFBASIC arguments by the compiler's own calling convention: in
`lower_link_thunk` (`src/codegen/link/thunk/link_thunk/lower_thunk.rs`) the entry spill loop reads parameter `index >= 8`
with `abi::incoming_stack_arg_load(t0, index - 8)` (the pattern of `construct_helpers.rs` and
`function_lowering/mod.rs`; `finalize_frame` resolves the incoming-argument base on every target), and the wrapper's
`CodeParam.location` for those parameters is the `stack{k}` marker. One shared path, no per-target code. The C-side
slot check is unchanged and is now the only argument-count error. The "≤8 params, enforced by `argument_register`"
comment is gone. Spec `language/17_native-libraries` ("Integer-slot limit") and `mfb man link` say the limit counts
slots, not wrapper parameters.

**RED -> GREEN.** Pre-fix build: the fixture (ten parameters into one `IN` struct slot, `atol` on the eleven-byte
digit string) failed with `error: aarch64 code plan cannot pass argument 8; stack arguments are not implemented`.
With the fix it prints `1234567890` and `73` (the ninth and tenth arguments alone), so every argument lands in its own
byte, in order. The unit test lowers the same shape on aarch64, x86-64 SysV, Win64 and riscv64 and checks parameters
9 and 10 are `stack0`/`stack1`; and ten `CInt64` slots on aarch64 now give the designed "integer ABI slots" refusal,
not the internal error. The thunk sweep (`every_backend_emits_a_complete_thunk_or_refuses_by_name`) now includes the
fixture. Under the debugger, `bp _mfb_linker_libc_parseDigits` showed `x0..x7 = 49..56` and `finish` returned
`1234567890`.

**Expected golden moves (not regenerated).** None for existing fixtures: a wrapper with at most eight parameters emits
the same spill loop and locations as before (the new arm is only taken for `index >= 8`, and no committed fixture had
a ninth parameter, since it could not build).
