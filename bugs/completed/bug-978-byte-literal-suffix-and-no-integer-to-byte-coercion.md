# bug-978: there is no `Byte` literal suffix, and an Integer literal silently becomes a `Byte` argument — add `3b` and stop the coercion

Last updated: 2026-11-08
Effort: large (3h–1d)
Severity: LOW
Class: Correctness (language surface; owner-confirmed)

Status: Fixed (bs38-agent-b)
Regression Test: tests/rt-behavior/types/byte-literal-suffix-rt; tests/syntax/types/integer-literal-to-byte-parameter-invalid; tests/syntax/types/byte-literal-suffix-overflow-invalid

**Owner decisions (2026-10-05):** a `Byte` is meant for data, not numbers.
1. **Add a `Byte` literal suffix `b`:** `LET b AS Byte = 3b`. It sits beside the existing
   `f` (Float), `F` (Fixed) and `m`/`M` (Money) suffixes.
2. **Remove the Integer-literal → `Byte` coercion for call arguments.** `FUNC f(b AS Byte)`
   called as `f(3)` no longer compiles. Write `f(3b)` or `f(toByte(3))`.

## Today (measured, HEAD 846aa55fd)

- `f(3)` into a user parameter `b AS Byte` compiles and prints `4` (bug-938 item 22c, via
  `expression_compatible`).
- `language/02_lexical-structure.md`: "There are no other suffixes beyond `f`/`F`/`m`/`M`",
  and "an *untyped* numeric literal … coerces to a `Fixed`/`Byte` slot at assignment".

## Lexing rules the suffix must follow (from the existing suffix contract)

- Decimal only, like `f`/`F`/`m`. After `0x…` a `b`/`B` is a hex *digit* (`0x1b` = 27, never a
  suffix). After `0b…` (the binary radix prefix) a trailing `b` is not a suffix either: either
  reject `0b1010b` with `MFB_LEX_MALFORMED_NUMBER` or treat it as digits per the radix rule.
  Decide and state it in the spec.
- Consumed only when not followed by an identifier-continue character (`1b` is a Byte
  literal; `1bar` is `1` then an identifier).
- Lowercase `b` only, or `b`/`B`: pick one and say so. (`F` vs `f` is load-bearing, `m`/`M` is
  not.)
- No fraction or exponent: `1.5b` and `1e2b` are errors.
- Range: `256b` is `TYPE_BYTE_LITERAL_OVERFLOW`. A negated `-3b` is rejected like every negated
  Byte literal (bug-839: no negation for a data carrier).
- A `b`-suffixed literal is intrinsically `Byte`. In a non-Byte slot it is a type error, as
  `2F` is in a Float slot.

## Former open question (now decided)

The decision covers **call arguments**. Should untyped Integer literals also stop coercing
into `Byte` **bindings and collection literals**? Then `LET b AS Byte = 3`, `MUT x AS Byte = 0`,
and `LET bytes AS List OF Byte = [104, 105]` (used throughout `mfb man`, e.g. the
`toString(List OF Byte)` example) would require `3b` / `[104b, 105b]` or `toByte`. The owner's
own example (`LET b AS Byte = 3b`) suggests the suffix is the intended spelling.

**Owner decision (2026-10-05): require the suffix everywhere.** There is no untyped-Integer-literal
→ `Byte` coercion anywhere: not in call arguments, bindings (`LET`/`MUT`/`RES`), record
constructors, `WITH`, `RETURN`, or collection literals. `LET b AS Byte = 3` is a type mismatch whose
detail suggests `3b`. `LET bytes AS List OF Byte = [104b, 105b]`. Every man example, spec example,
fixture and package source is migrated.

## Goal (for the decided part)

- The lexer, the literal typing (`src/ir/verify/values.rs:check_const_literal`), and
  inference (`mfb spec architecture type-inference` § "Literal Coercion") know the `b` suffix.
- An untyped Integer literal in **any** `Byte` slot (argument, binding, field, `RETURN`, collection
  element) is a type mismatch (`TYPE_CALL_ARGUMENT_MISMATCH` / `TYPE_BINDING_MISMATCH` / the slot's
  rule) whose detail suggests `3b`. The `values.rs` untyped-literal→Byte path is removed.
- Spec `02_lexical-structure.md` (suffix list), `04_types.md` (Byte literals),
  `22_type-inference.md`, the grammar, and `mfb man` describe both.

### Non-goals (must NOT change)

- Byte runtime semantics, `toByte`, and checked Byte arithmetic.

## Blast Radius

- Every bare Integer literal in a Byte slot in tests/, examples/, packages/, man examples and
  spec (bindings, `List OF Byte` literals, arguments). After bug-977 removes the main one (`toString` precision),
  measure what remains with a build of the corpus.

## Cause (coordinator, bug-staging-38)

Rule (owner 2026-10-05): a Byte is data, so an untyped Integer literal never becomes a Byte anywhere (argument,
binding, field, WITH, RETURN, collection element); a Byte literal is written with the suffix. Coordinator
decisions the doc leaves open: the suffix is `b` or `B` (like `m`/`M`; `B` has no other meaning); it applies to
decimal literals only, so after `0x` a `b`/`B` is a hex digit, and a binary (`0b`) or other radix literal
followed by `b` is `MFB_LEX_MALFORMED_NUMBER`; both spellings stated in `mfb spec language lexical-structure`.
It lives in the lexer's suffix scan, the literal typing (`src/ir/verify/values.rs:check_const_literal`), and
inference's literal coercion (`mfb spec architecture type-inference` "Literal Coercion"). The fix adds the
suffix there and deletes the untyped-literal -> Byte coercion path, so every Byte slot falls to its ordinary
mismatch rule, with a detail that suggests `3b`. Then migrate the corpus (tests, examples, packages, man,
spec) by building it, not by grep alone. 839 is the same rule (no negated Byte literal); do it in the same
change.

## Fix (bs38-agent-b, bug-staging-38)

Rule restored: a Byte is data, so no untyped literal becomes one in any slot; a Byte literal carries the `b`/`B`
suffix and is a `Byte` by itself.

- **Lexer** (`src/lexer/literals.rs:lex_number`): `b`/`B` joins the suffix scan, decimal only. After a fraction or
  exponent it is `MFB_LEX_MALFORMED_NUMBER` (`1.5b`, `1e2b`). After `0x` it stays a hex digit (`0x1b` = 27); a
  binary/octal literal followed by `b` is `MFB_LEX_MALFORMED_NUMBER` (the existing "not a valid digit" arm). `0b`/`0B`
  followed by no identifier-continue character has no binary digit to prefix, so it is the decimal `0` with the
  suffix (Byte zero). **This is the one spelling consequence the doc did not state; flagged for the coordinator.**
  Without it the Byte zero is unwritable except as `00b`.
- **Literal typing** (`src/numeric.rs:classify_literal`, new `LiteralType::Byte` + `LiteralType::parameter_type`,
  which the four duplicated literal-type matches in shape/lower/captures/monomorph now call).
- **Coercion deleted, everywhere:** lowering's expected-`Byte` arm (`src/ir/lower/expression.rs`); `Byte` as a
  generic-parameter retry candidate (`src/ir/lower/literal_retype.rs:number_candidates`); the `Byte`<-`Integer`
  arms of both `expression_compatible`s (`src/ir/shape/compat.rs`, `src/ir/verify/compat.rs`); both
  `resolve_table_call_with_byte_literals` retries and their `expr_is_byte_literal`/`is_byte_literal` helpers
  (`src/ir/shape/mod.rs`, `src/ir/verify/compat.rs`); and the RECOVER special arm in `src/ir/verify/ops.rs` that
  existed only because lowering coerced `RECOVER 300` to a `Const Byte`. Every Byte slot now falls to its ordinary
  mismatch rule.
- **Hint:** the mismatch detail names the Byte literal to write when the rejected value is an in-range untyped
  integer literal (`numeric::byte_literal_spelling`/`byte_literal_hint`; `byte_literal_hint` in verify and shape;
  `byte_literal_call_hint` for a built-in call, which retries each subset of in-range literal arguments as `Byte`
  only to word the hint).
- **Range** (`src/ir/verify/values.rs`): a `Byte` constant is judged by its own type in the value walk, wherever it is
  written (`toString(256b)`, `LET x = 300b`, `[1b, 999b]`); one whose text is not a whole number in 0..=255 (crafted
  package IR, `"1.5"`) is `TYPE_BYTE_LITERAL_OVERFLOW` too. A negated Byte constant (`-3b`) is
  `TYPE_BYTE_LITERAL_UNDERFLOW` anywhere. `check_literal_range` skips an own-typed Byte constant so it is reported
  once.
- **Reported once at every typed slot:** with the coercion gone, an out-of-range literal in a Byte slot reached the
  slot's mismatch as well as its range error at constructor, `WITH`, list/set/map element, call argument, `RETURN`
  and `MATCH`-pattern slots (the binding/assignment path already suppressed it). Each now reports the range error
  alone, as a binding does. Measured side effect on an existing fixture:
  `syntax/types/literal-range-field-and-match-invalid` line 22 (`CASE 300` on a Byte scrutinee) loses a
  pre-existing duplicate `TYPE_MATCH_PATTERN_MISMATCH` beside its `TYPE_BYTE_LITERAL_OVERFLOW`.
- **Parser** (`src/ast/lexical.rs:consume_numeric_identifier_part`): a qualified member spelled digits + one suffix
  letter (`blake::2b`) now lexes as one suffixed number token; it is still read as the member name.

Measured (`target/release/mfb build -ast -ir`): `LET b AS Byte = 3` is `TYPE_BINDING_MISMATCH` "… expected Byte. A
Byte literal carries the `b` suffix: write `3b`."; the same at a parameter, `RETURN`, default, field, `WITH`,
list/set/map element, generic `collections::append` argument and `MATCH` pattern
(`tests/syntax/types/integer-literal-to-byte-parameter-invalid`). The valid matrix
(`tests/rt-behavior/types/byte-literal-suffix-rt`) prints `3 255 0 42` / `5 7 9 200 17` / `hi! 5 TRUE` / `27 5 10`.
Both RED at HEAD (`/tmp` copy of the baseline binary: `0b` is "A binary literal needs at least one digit", `3b`
does not lex as a literal).

**Corpus migration** (found by building, not grep: every `project.json` under tests/examples/packages/benchmark with
`-ast -ir` and every TESTING project with `mfb test`, baseline vs new; every MFBASIC string and fence extracted from
`src/**` and `tests/**` Rust sources and `src/docs/**` built the same way; grep only for the 16 projects masked by an
uninstalled package dependency, which have no Byte-slot literal). Sources migrated: 44 fixture/test projects plus
`packages/libsnd`, 15 registry examples, the `toString(List OF Byte)` desc, and 20 Rust-embedded test programs.

**Skipped for bug-977 (toString precision):** every `LET p AS Byte = N` used only as a `toString` precision —
`rt-behavior/arithmetic/float-call-boundary-finite-rt`, `float-fma-fusion`,
`rt-behavior/collections/collection-payload-alignment-rt` (its `p`; its Byte map keys are migrated),
`rt-behavior/math/math_package_valid`, `math_simd_signzero_tail_valid`, `rt-behavior/money/bug230_divide_i64_min_divisor`,
`money_operations`, `money_package`, `rt-error/math/func_math_pow_negbase_invalid_rt`, `byte-identity/general` (`prec`;
its `by` is migrated), and `tests/acceptance` `p0`–`p6`/`p5` in general/money/primitives.mfb. Until 977 lands these
fail to build, and with them the unit tests `audit::tests::run_on_valid_project_emits_report_and_returns_zero`
(math_package_valid), `fixture_sweep::fixtures_lower_shard_1` and `corpus_rest::every_remaining_fixture_lowers…`
(float-call-boundary-finite-rt), `linux_riscv64::tests::a_large_frame_spill_store_never_lands_in_a_t0_window`
(byte-identity/general), and `lowers_tostring_with_base_and_overridable` (asserts `toString(255, 16)`'s argument
lowers as Byte).

**Expected golden moves (coordinator proves and regenerates):**
- `.ast` only (a literal's token now reads `7b`; `.ir` unchanged — `artifact-gate fs`/`udp` show 1/7 diffs, the
  `.ast`, every `.ir` and ncodesum identical): byte-identity/fs, byte-identity/udp,
  rt-behavior/collections/{generic-literal-coercion-rt, list-ops-codegen-rt, list-payload-order-rt},
  control-flow/if-select-shapes, encoding/encoding-decode-errors-rt, fs/{fs-atomic-write,
  fs-write-bytes-payload-order-rt, func_fs_appendBytes_valid, func_fs_openData_valid, func_fs_readBytes_valid,
  func_fs_writeAllBytes_valid, func_fs_writeBytesAtomic_valid, func_fs_writeBytes_valid}, functions/many-exits,
  io/io-key-readers-eof, lexical/list-literal-numeric-coercion-rt, native/{libsnd-load-sound-rt,
  libsnd-open-file-info-rt, libsnd-read-samples-rt}, operators/unary-numeric-negation-valid, process/sendbytes,
  security/{unicode-03-ingress-utf8-invariant, unicode-09-expanding-two-pass}, tcp/{func_tcp_stream_valid,
  func_tcp_write_valid}, udp/{func_udp_receive_valid, func_udp_send_valid},
  rt-error/{arithmetic/arithmetic-add-sub-invalid-rt, general/toString_invalid_encoding, types/types-records},
  syntax/tls/connect_valid (`build_replay` replay_shard_*, which lists exactly these as "ast differs").
  `rt-behavior/lexical/lexical-literals` (its change is inside a TESTING block) is not listed by `build_replay`.
- `build.log` (diagnostics): syntax/collections/generic-literal-coercion-invalid (bare `300`/`-1` stay mismatches;
  `[4b, 256b]` is now the overflow alone; a new `append(xs, 7)` row carries the `7b` hint),
  syntax/fs/func_fs_{appendBytes,writeAllBytes,writeBytesAtomic,writeBytes}_invalid (their `[1b]` argument now
  types `List OF Byte` in the mismatch detail), syntax/types/literal-range-field-and-match-invalid (line 20 `255b`;
  line 22's duplicate pattern mismatch gone, above).
- Any `build.log` golden that pins a Byte-slot mismatch detail gains the hint sentence only where the literal is an
  in-range untyped integer; the corpus measured none outside the lists above.
