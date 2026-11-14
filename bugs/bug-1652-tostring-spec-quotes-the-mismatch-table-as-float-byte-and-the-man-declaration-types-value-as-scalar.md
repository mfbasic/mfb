# bug-1652: `mfb spec language builtin-functions` quotes `toString`'s mismatch table as "Integer, Float[, Byte], Fixed[, Byte], Money[, Byte], …" while the compiler renders "Float[, Integer], Fixed[, Integer], Money[, Integer]", and `mfb man general toString` declares the parameter as `value AS Scalar` — the name of one concrete type, not "any scalar kind"

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (spec/man drift)

Status: Open
Regression Test: (proposed) a citation-sweep row in `tests/syntax/general/tostring-argument-mismatch-invalid` pinning the rendered table text `Integer, Float[, Integer], Fixed[, Integer], Money[, Integer], Boolean, String, Byte, Scalar, AttributedString, List OF Byte, or an enum`, so a future spelling change moves both the fixture and the spec sentence together
Found by: bug hunt 2026-11-11 (g8)

Two documentation surfaces describe `toString`'s accepted argument lists, and both disagree
with what the compiler does.

1. `mfb spec language builtin-functions` §18.2 ("Argument checking") says the
   `TYPE_CALL_ARGUMENT_MISMATCH` message for `toString` is `"expected Integer, Float[, Byte],
   Fixed[, Byte], Money[, Byte], Boolean, String, Byte, Scalar, AttributedString, List OF Byte, or
   an enum"`. The compiler prints `expected Integer, Float[, Integer], Fixed[, Integer], Money[,
   Integer], Boolean, String, Byte, Scalar, AttributedString, List OF Byte, or an enum`, and the
   §18.1 table on the same page, the man page ("precision (opt) │ Integer"), and the registry's own
   doc comment (`src/codegen/builtins/general/mod.rs:518`: "`Integer, Float[, Integer], …, or an
   enum`") all say the precision is an Integer. A `Byte` precision is in fact *rejected*:
   `toString(1.5, 3b)` is `TYPE_CALL_ARGUMENT_MISMATCH … argument type(s) (Float, Byte)`. The
   `[, Byte]` spelling is the pre-bug-837 message (that doc quotes it verbatim as the *old* text)
   and was re-introduced into the spec by `93d4893278` (2026-11-08).

2. `mfb man general toString` renders the declaration as `general::toString(value AS Scalar,
   [precision AS Integer]) AS String` and the parameter row as `value │ Scalar`. `Scalar` is a
   concrete MFBASIC type — the single Unicode scalar value (`mfb man types`: "`Scalar` — a single
   32-bit Unicode scalar value … written between backticks"). A reader of the declaration row is
   told `toString(42)` does not type-check, which contradicts the same page's description and
   examples. The row comes from `src/codegen/builtins/general/func_to_string.rs:115`
   (`ParameterType::named("Scalar")` as the one declared parameter type, standing in for "any
   scalar kind" — the §18.1 list Integer/Float/Fixed/Money/Boolean/String/Byte/Scalar/
   AttributedString/List OF Byte/enum).

**The single correct behavior a fix produces:** the spec sentence quotes the message the compiler
renders (`Float[, Integer], Fixed[, Integer], Money[, Integer]`), and the man declaration/parameter
row names the accepted kinds (for example `value AS Integer | Float | Fixed | Money | Boolean |
String | Byte | Scalar | AttributedString | List OF Byte | enum`, or a per-overload listing as
`io::print` already renders its two overloads) rather than the type name `Scalar`.

References:

- `mfb spec language builtin-functions` §18.1 — the `toString` table row: "optional Integer
  precision (alias decimals, default 2) in 0..32".
- `mfb spec language builtin-functions` §18.2 — the quoted-message sentence
  (`src/docs/spec/language/18_builtin-functions.md:124`).
- `mfb man general toString` — Declaration and Parameters sections; "precision (opt) │ Integer".
- bugs/completed/bug-837-tostring-mismatch-diagnostic-omits-money.md — the message's history; its
  "Observed" block is the `Float[, Byte]` spelling the spec now reproduces.
- `.ai/spec-content.md` / `.ai/man-content.md` — a man declaration is the contract a developer
  reads; it may not name a type the call does not require.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64).

```
IMPORT io
TYPE Pt
  x AS Integer
END TYPE
FUNC main() AS Nothing
  io::print(toString(Pt[1]))
  io::print(toString(1.5, 3b))
END FUNC
```

- Observed (`mfb build -q .`):
  ```
  ./src/main.mfb:6 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: …
                 Call to `toString` has argument type(s) (Pt), expected Integer, Float[, Integer], Fixed[, Integer], Money[, Integer], Boolean, String, Byte, Scalar, AttributedString, List OF Byte, or an enum.
  ./src/main.mfb:7 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: …
                 Call to `toString` has argument type(s) (Float, Byte), expected Integer, Float[, Integer], …
  ```
- `mfb spec language builtin-functions | grep 'Float\[, '` → `expected Integer, Float[, Byte],
  Fixed[, Byte], Money[, Byte], Boolean, String, Byte, Scalar, AttributedString, List OF Byte, or
  an enum`.
- `mfb man general toString | sed -n '/Declaration/,/Parameters/p'` →
  `general::toString(value AS Scalar, [precision AS Integer]) AS String`.
- Expected: the spec quotes `Float[, Integer], Fixed[, Integer], Money[, Integer]`; the man
  declaration does not type `value` as the `Scalar` type.

Contrast: `mfb man io print` renders its two overloads separately (`value AS String`, `value AS
AttributedString`), which is the shape a reader expects; `toInteger`'s man page (same `named`
placeholder pattern, guess — check `func_to_integer.rs`) likely has the same drift.

## Root Cause

- Spec: `src/docs/spec/language/18_builtin-functions.md:124` was written (`93d4893278`) from the
  bug-837 doc's *observed* (old) message rather than from the renderer
  (`src/codegen/builtins/general/mod.rs:Form::render` / the `Accepts::label` table, where the
  precision position is `Accepts::Integer` → "Integer").
- Man: `src/codegen/builtins/general/func_to_string.rs:115` declares the single `Implementation`
  parameter as `ParameterType::named("Scalar")`, and the man renderer prints a parameter's type
  name verbatim; nothing marks it as a kind placeholder.

## Goal

- The §18.2 sentence matches the rendered message character for character.
- The man Declaration/Parameters rows for `toString` (and any sibling general built-in using the
  same placeholder) name the accepted kinds, not the `Scalar` type.

### Non-goals (must NOT change)

- The compiler's message text and the accepted-forms table (`Float[, Integer]` is correct: a Byte
  precision is rejected and the §18.1 table says Integer).
- The `Scalar` type's own meaning anywhere else.

## Blast Radius

- `src/docs/spec/language/18_builtin-functions.md:124` — fixed by this bug.
- `src/codegen/builtins/general/func_to_string.rs:115` — fixed by this bug; audit
  `func_to_integer.rs`, `func_to_float.rs`, `func_to_fixed.rs`, `func_to_money.rs`, `func_len.rs`,
  `func_type_name.rs` for the same `named("Scalar")`/placeholder declaration.
- bugs/completed/bug-837 — history only; unchanged.

## Fix Design

Replace the quoted message in the spec with the renderer's output (or render it by citation to
`Form::render` so the sweep pins it). For the man page, either give the descriptor one
`Implementation` per accepted kind so the renderer lists overloads as it does for `io::print`, or
teach the man renderer a kind-placeholder spelling for general built-ins and use it here.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the citation-sweep row pinning the rendered message; grep the general built-ins'
      descriptors for `named("Scalar")` and list each here.

### Phase 2 — the fix

- [ ] Correct `18_builtin-functions.md:124`; correct the `toString` (and sibling) declaration rows.

### Phase 3 — validation

- [ ] `mfb man general toString` and `mfb spec language builtin-functions` render the corrected text;
      `cargo test` man/spec citation sweeps pass.
