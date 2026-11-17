# bug-1722: a `vector::*` record constructor as the value of an inline `TRAP` panics the compiler ("`%%vecnative:N` is not a register operand")

> **Cause (coordinator, phase 37).** `inline_calls.rs` delivers a trapped value with `move_register(RESULT_VALUE_REGISTER, &success.location)`; a register-native vector literal's location is the `%%vecnative:N` marker, which is not a register, so it panics. Fix: `vector_value_as_block(value)` before the move at every such site in the file (as `lower_abi_inline_args` does), not only `lower_checked_value`.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (compiler panic on a valid program; no diagnostic, no location)

Status: Fixed (2026-11-16)
Regression Test: tests/rt-behavior/trap/inline-trap-vector-constructor-rt (Float2/Float3/Fixed2/Integer2 with variable and literal lanes; LET, assignment and FOR EACH self-update; a vector operand inside a trapped call)

Found by: bug hunt 2026-11-11 (L)

Any register-native vector literal (`vector::Float2[…]`, `Float3`, `Fixed2`, `Integer2`, …)
written as the trapped expression of an inline `TRAP` — or anywhere inside one as the
expression's root value — aborts `mfb build` with a Rust panic instead of either compiling
(`mfb spec language error-model` §8 rule 11: a `TRAP` is legal on any well-typed
expression) or a located diagnostic. The same constructor builds and runs without the
`TRAP`, and builds when it is an *argument* inside the trapped expression
(`vector::scale(vector::Float2[z, w], …) TRAP …`) or when a field is read from it
(`vector::Float2[z, w].x TRAP …`).

**The single correct behavior a fix produces:** the program builds (with the
`TYPE_INLINE_TRAP_DEAD_HANDLER` advisory) and `v` holds the constructed vector.

References:

- `mfb spec language error-model` §8 rule 11 ("A `TRAP` is legal on **any** well-typed
  expression in those positions ... An expression that cannot fail draws the advisory
  `TYPE_INLINE_TRAP_DEAD_HANDLER` and runs with its value").
- `mfb man vector`: "Build a vector with the record constructor, `vector::Float3[1.0, 2.0, 3.0]`".
- bugs/completed/bug-783-vector-float3-literals-no-longer-stay-in-registers.md (the
  register-native `%%vecnative` carrier this bug trips over) and
  `.ai/codegen-invariants.md` "Registers are typed values, never text (bug-721)" (the
  guard that now panics instead of emitting garbage).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q -O<n> .`, macOS aarch64;
identical at `-O0`..`-O3` and with `--target linux-x86_64`, `linux-riscv64`, `windows-x86_64`):

```
IMPORT io
IMPORT vector
FUNC main() AS Nothing
  LET v = vector::Float2[1.0, 2.0] TRAP(e)
    RECOVER vector::zeroFloat2
  END TRAP
  io::print(toString(v))
END FUNC
```

- Observed (after the dead-handler advisory):

```
thread 'mfb' (…) panicked at src/target/shared/abi.rs:243:14:
`%%vecnative:4` is not a register operand (bug-721)
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

  No executable is written.
- Expected: builds; prints `(1.00, 2.00)`.

Measured matrix (`LET y = <expr> TRAP(e) RECOVER <expr> END TRAP`, `z`/`w` Floats from a
call, `fx` a Fixed, `k` an Integer):

| expression | result |
| --- | --- |
| `vector::Float2[z, w]`, `vector::Float3[z, w, z]`, `vector::Fixed2[fx, fx]`, `vector::Integer2[k, k]`, `vector::Float2[1.0, 2.0]` | panic ✗ |
| same constructors in `MUT y … ; y = vector::Float2[z, w] TRAP(e) RECOVER y END TRAP` and in a `FOR EACH` self-update | panic ✗ |
| `vector::scale(vector::Float2[z, w], vector::Float2[w, z]) TRAP …` | works ✓ (`(1.12, 1.12)`) |
| `vector::Float2[z, w].x TRAP …` | works ✓ (`2.25`) |
| `LET v = vector::Float2[z, w]` (no `TRAP`) | works ✓ |

Backtrace (`RUST_BACKTRACE=1`): `abi::move_register` ← `inline_calls::lower_checked_value`
← `pending_temps::lower_value` ← `bind_op::lower_bind_op`.

## Root Cause

`src/codegen/engine/value/builder_values/inline_calls.rs:lower_checked_value` delivers
the trapped expression's success value with

```rust
if Self::float_is_dnative(&success) { fmov x, d } else { self.emit(abi::move_register(RESULT_VALUE_REGISTER, &success.location)); }
```

A register-native vector literal (plan-01-vector / bug-783) is lowered by
`src/codegen/builtins/vector/builder_vector_inline.rs` to a `ValueResult` whose
`location` is the pseudo-operand `VECTOR_NATIVE_MARKER` (`%%vecnative:N`) — one register
per lane, not a register — so `abi::move_register` hands it to `abi::reg`, which panics
(`src/target/shared/abi.rs:243`, the bug-721 typed-register guard). The argument-spill
path in the same file already knows this: `lower_abi_inline_args` calls
`self.vector_value_as_block(value)?` before storing an argument, with the comment "Without
this a vector built in place as an argument … reached the store as a `%%vecnative` operand
and the compiler panicked" — which is why the `vector::scale(vector::Float2[…], …)`
contrast case works. `lower_checked_value` (and its siblings at the other
`move_register(RESULT_VALUE_REGISTER, &success.location)` sites in this file,
`lower_inline_conversion_raw_with` / `lower_inline_builtin_raw` / `lower_inline_infallible_raw`)
never got the same conversion.

## Goal

- Every panic row of the matrix builds and prints the constructed vector.
- A `vector::*` constructor anywhere inside a trapped expression keeps working.

### Non-goals (must NOT change)

- Do not drop the register-native vector carrier (bug-783's fix) to make the move legal.
- Do not reject the `TRAP` at the front end; rule 11 makes it legal.

## Blast Radius

- `inline_calls.rs:lower_checked_value` — fixed by this bug (observed to panic).
- `inline_calls.rs:lower_inline_conversion_raw_with`, `lower_inline_builtin_raw`,
  `lower_inline_infallible_raw` — same unconditional `move_register(RESULT_VALUE_REGISTER,
  &success.location)`; latent for any member that returns a register-native vector inline
  (none observed to fail: `vector::abs/normalize/lerp/… TRAP` all built in the sweep,
  which suggests those members already return a block). Audit in Phase 1.
- `lower_abi_inline_args` — already converts; unaffected.

## Fix Design

In `lower_checked_value`, run `let success = self.vector_value_as_block(success)?;`
before the delivery `if`, exactly as the argument-spill path does; then the `Checked`
value is a one-word block pointer like any other record. Expected output shift: none
outside trapped vector constructors.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the rt fixture; confirm it panics today.
- [ ] Audit the three sibling delivery sites for a vector-returning inline member.

Acceptance: fixture fails for the documented reason; audit verdicts recorded.
Commit: —

### Phase 2 — the fix

- [ ] Convert the success value to its block in `lower_checked_value` (and any sibling the
      audit finds).

Acceptance: fixture passes at every `-O` level and on every target; contrast rows unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

Acceptance: gates green.
Commit: —

## Validation Plan

- Regression test: the fixture above.
- Runtime proof: the repro prints `(1.00, 2.00)`.
- Doc sync: none expected.
- Landing gate: rt-behavior suite plus the artifact gate.

## Open Decisions

- None.

## Summary

A one-line omission on the `Checked` delivery path (the argument path has the conversion);
the risk is only in confirming the sibling sites do not need it too.

## Resolution (bug-staging-56)

All four raw-capture delivery sites in `inline_calls.rs` (`lower_checked_value`,
`lower_inline_conversion_raw_with`, `lower_inline_builtin_raw`, `finish_infallible_raw`) now deliver
through one `deliver_ok_value`, which runs `vector_value_as_block` before the move. The builtin and
infallible sites call `register_raw_member_result_temp` BEFORE the conversion, because that
registration skips a register-native vector and `vector_value_as_block` registers the block itself
(registering after would free it twice). `helper_lowering.rs`'s ABI-helper-body delivery keeps the
plain move: a helper body's result is never a register-native vector and its frame has no
statement-scope temp to own a block.

Goldens expected to move: none (previously a compiler panic).
