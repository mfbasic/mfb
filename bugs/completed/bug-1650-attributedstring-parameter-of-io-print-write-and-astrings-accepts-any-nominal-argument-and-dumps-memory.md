# bug-1650: the `AttributedString` parameter of `io::print`, `io::write` and every `astrings::` member accepts a `Scalar`, a user record, a union, an enum, a `List` or an `Error` without a diagnostic, and the program then segfaults or prints raw arena memory

> **Cause (coordinator, phase 26).** Rule: bug-638's rule in `src/codegen/registry/unify.rs:leaf_matches` strict mode: a nominal parameter demands identity; `mfb man io print` says only `String` or `AttributedString` are accepted.
> Place: the tail of `leaf_matches`: after the scalar and registry-value-type arms, `value_type_accepts` returns `None` for a nominal the registry does not declare (`AttributedString`, `Scalar`) and the function falls through to `true`, so such a parameter accepts any argument (`io::print`, `io::write`, every `astrings::` member, 28 `named("AttributedString")` descriptors).
> Fix: in strict mode a Named pattern with no registry declaration accepts only itself (and the identity the unwrapped `Res`/STATE forms already give), so the fall-through stops answering `true` for it. Measure first: make that tail `false` in strict mode and run the registry/shape tests; the one thing that relied on the coarse `true` is a descriptor spelling a container as a Named blob (`Named("List OF String")`, fs::pathJoin): retype such a descriptor structurally, never allow-list names in `leaf_matches`.
> Deletes: the "stays coarse" comment and fall-through for strict mode; lenient dispatch is unchanged.

Last updated: 2026-11-14
Effort: medium (1h–2h)
Severity: HIGH
Class: Memory-safety (type-checker soundness — invalid program accepted; out-of-bounds read; information disclosure)

Status: Fixed (bug-staging-45, phase 26)
Regression Test: tests/syntax/io/print-non-text-argument-invalid; `codegen::registry::tests::strict_matching_holds_undeclared_nominals_to_their_identity`
Found by: bug hunt 2026-11-11 (g8)

`io::print(`a`)` compiles. So do `io::write(`a`)`, `io::print(sc(`b`))` with a run-time
`Scalar`, `io::print(Pt[1, 2])` for a user `TYPE Pt`, `io::print(u)` for a user `UNION`,
`io::print(Color.Red)` for a user `ENUM`, `io::print(l)` for a `List OF Integer`,
`io::print(error(5, "x"))`, and `astrings::toMarkdown(`a`)` / `astrings::addAttribute(`a`,
…)` / `astrings::getAttributes(`a`, 0)` / `astrings::clearAttributes(`a`)` /
`astrings::removeAttribute(`a`, …)`. None of them is a `String` or an `AttributedString`,
which `mfb man io print` says are the only two types accepted ("There is no implicit
conversion, so any other value must be converted first"). Every sibling position rejects the
same arguments correctly: `io::printError(`a`)`, `io::writeError(`a`)`, `strings::upper(`a`)`,
`fs::exists(`a`)`, a user `FUNC f(s AS String)` called with a `Scalar`, `LET s AS String = `a``,
and even `io::print(7b)` / `io::print(1.5)` / `io::print(NOTHING)` all report
`TYPE_CALL_ARGUMENT_MISMATCH` / `TYPE_BINDING_MISMATCH`.

At run time the accepted program treats the argument's register as a String-block pointer:
a `Scalar` segfaults (`EXC_BAD_ACCESS` at address `0x61`, the code point of `a`), an enum
segfaults, a record or an `Error` prints its raw bytes, and a `List OF Integer` of one
element writes **1,376,256 bytes of arena memory** to standard output before dying with
SIGPIPE/segfault — an out-of-bounds read of whatever the arena holds.

**The single correct behavior a fix produces:** a registry parameter typed
`AttributedString` accepts exactly an `AttributedString` argument (and the `String`
overload exactly a `String`), so every call above is `TYPE_CALL_ARGUMENT_MISMATCH` at its own
line with the message "Call to `io.print` has argument type(s) (Scalar), expected String" (the
wording the Byte/Float/Nothing cases already produce); nothing reaches lowering.

References:

- `mfb man io print` — "Exactly one argument, either a String or an AttributedString … There is
  no implicit conversion, so any other value must be converted first — for example with
  toString." (`mfb man io write` says the same.)
- `mfb spec language types` §4.1 — Scalar "is non-numeric" and distinct from String; no coercion
  between the two exists anywhere ("There is no implicit conversion anywhere in the language",
  `mfb man general toString`).
- bugs/completed/bug-638-builtin-package-calls-accept-the-wrong-record-type.md — the fix that made
  strict matching nominal for every *registry-declared* record/enum/union, whose census lists
  "Non-registry nominals: `Scalar` and `AttributedString` (scalar nominals)" as the two leaves
  deliberately left coarse. This bug is that leftover.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64). Also
reproduces byte-for-byte on `/tmp/main-dbg-target/release/mfb` (built 2026-11-12 08:33, after
the bs43-agent-c merge 57f6705b0e).

```
IMPORT io
FUNC main() AS Nothing
  io::print("start")
  io::print(`a`)
  io::print("end")
END FUNC
```

- Observed: builds with no diagnostic; running prints `start` then exits 139 (SIGSEGV).
  `lldb`: `EXC_BAD_ACCESS (code=1, address=0x61)` at `ldr x21, [x0]` — the writer dereferences
  the Scalar's code point (`0x61` = `a`) as the String block pointer.
- Expected: `./src/main.mfb:4 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: … Call to
  `io.print` has argument type(s) (Scalar), expected String.`

Same shape, same result (built, no diagnostic, `start` then 139) for `io::print(sc(`b`))`
with `FUNC sc(s AS Scalar) AS Scalar`, for `io::write(`c`)`, for `io::print(Color.Red)` with a
user `ENUM Color`, for `astrings::toMarkdown(`a`)`, and for a four-line program that only
binds `astrings::addAttribute(`a`, 0, 0, astrings::bold())`, `astrings::getAttributes(`a`, 0)`,
`astrings::clearAttributes(`a`)` and `astrings::removeAttribute(`a`, 0, 0, astrings::bold())`.

Raw-memory variants (same header, `IMPORT astrings` present or not):

```
  TYPE Pt
    x AS Integer
    y AS Integer
  END TYPE
  …
  LET l AS List OF Integer = [1]
  io::print(Pt[1, 2])          ' prints the bytes 02 0a  (od -c: "\002\n")
  io::print(error(5, "x"))     ' prints the bytes 030 \0 \0 \0 \0 \n
  io::print(l)                 ' prints 1,376,256 bytes of arena contents (measured:
                               '   ./build/d10_list.out | wc -c), then dies with SIGPIPE/SIGSEGV
```

Contrast (rejected today, correct):

```
io::print(7b)            → Call to `io.print` has argument type(s) (Byte), expected String.
io::print(NOTHING)       → … (Nothing), expected String.
io::printError(`a`)      → Call to `io.printError` has argument type(s) (Scalar), expected String.
strings::upper(`a`)      → Call to `strings.upper` has argument type(s) (Scalar), expected String.
LET s AS String = `a`    → TYPE_BINDING_MISMATCH … initializer type Scalar, expected String.
LET x AS AttributedString = `d`  → TYPE_BINDING_MISMATCH … initializer type Scalar, expected AttributedString.
FUNC f(a AS AttributedString) … f(`b`)  → TYPE_CALL_ARGUMENT_MISMATCH (user function path).
```

The pattern: a primitive argument (`Byte`, `Float`, `Nothing`) is rejected because it fails the
`String` overload and the scalar-vs-nominal rule against `AttributedString`; a *nominal*
argument of any kind (`Scalar` is spelled as a nominal, see below; records, unions, enums,
lists, `Error`) passes the `AttributedString` overload. A member with only a `String`
parameter (`printError`, `upper`) has no nominal overload to fall into and rejects correctly.

## Root Cause

`src/codegen/registry/unify.rs:leaf_matches` (strict mode, i.e. argument validation reached from
`ir::shape::check_builtin_call` / `ir::verify::check_builtin_call_args`): after the
"two unequal scalars never match" and "scalar vs nominal never match" rules, a nominal pattern
is held to identity only through `value_type_accepts(&pattern.name(), concrete)`, which
returns `None` — "a nominal the registry does not declare (`Scalar`, `AttributedString`) stays
coarse" — and the function then returns `true` for **any** concrete. `AttributedString` is not a
registry record/enum/union (it is a compiler-owned type), so a parameter of that type accepts
every argument the scalar rule did not already reject: the Unicode `Scalar` type is itself a
`Named("Scalar")` (the same comment calls it a "scalar nominal"; `is_scalar()` is false for it,
which is why it is not caught by the scalar-vs-nominal rule), and so are user records, unions,
enums and `Error`; a `List OF T` concrete against a non-resource `Named` pattern is also kept
coarse by the resource-gated container rule a few lines above ("a NON-resource leaf keeps the
pre-existing coarse `true` below"). bug-638 closed this hole for every registry-declared
nominal and explicitly left these two leaves open; `io::print`/`io::write`
(`src/codegen/builtins/io/func_print.rs`, `func_write.rs`) and every `astrings::` member carry a
`ParameterType::named("AttributedString")` parameter and so inherit the hole. The lowering
(`func_print.rs:lower_print`, shared by both overloads) then hands the argument register to the
writer as a string-object pointer, which is the crash / memory dump.

## Goal

- Every call in the reproduction is `TYPE_CALL_ARGUMENT_MISMATCH` at its line, with the same
  "expected String" wording the Byte/Float cases produce (the alternates list for `print` is
  `String` — `expected_arguments: Some("String")`); nothing lowers.
- `io::print(astrings::fromString("x"))`, `io::print("x")`, every `strings::` Tier-A overload on an
  `AttributedString`, and `json::stringify(JsonNull)`-style union widening keep working.

### Non-goals (must NOT change)

- Lenient (overload-dispatch / return-inference) matching stays coarse; only strict argument
  validation tightens.
- Union-variant widening for registry unions (`value_type_accepts`'s union arm, bug-988).
- Do not "fix" by making `lower_print` call `toString` on a Scalar: the man page promises no
  implicit conversion.

## Blast Radius

- `src/codegen/registry/unify.rs:leaf_matches` — fixed by this bug (the strict fallthrough for
  `AttributedString` and `Scalar` leaves).
- Every registry parameter typed `named("AttributedString")`: `io::print`, `io::write`
  (`src/codegen/builtins/io/`), all `astrings::` members, the `strings::` Tier-A overloads
  (`strings::upper`, `trim`, `left`, … — today they are rejected because the `String` overload is
  tried first and the mismatch message is emitted before the `AttributedString` overload is
  consulted, guess; include two in the fixture to pin it), `term::drawText`/`term::measureText`
  AttributedString overloads (`mfb man term measureText`: "value may also be an AttributedString")
  — same hazard, verify each.
- Every parameter typed `Scalar` in the registry (`toString(Scalar)`, `toByte(Scalar)`,
  `strings::fromScalars`, `strings::isLetter` …): with `Scalar` spelled as a nominal, a *record*
  argument against a `Scalar` parameter takes the same coarse path — latent, not observed to
  fail here (`toString(Pt[1, 2])` is rejected because the general built-ins use their own
  `Accepts` table, not `leaf_matches`); check `strings::isLetter(Pt[1])`.
- `ir::shape::compatible` (user-function path) — unaffected; compares nominal identity, which is
  why `f(`b`)` is rejected.

## Fix Design

In `leaf_matches` strict mode, treat the two compiler-owned nominals as identities: when the
pattern is `Named("AttributedString")` or `Named("Scalar")` (or either side `is_named` one of
them), return `pattern == concrete` (after the existing `Res` unwrapping) instead of falling
through to `true`. Equivalently, extend `value_type_accepts` with an arm for the compiler-owned
nominal set so the existing `if let Some(accepts)` handles them. Add the unit test beside
`strict_matching_holds_builtin_value_types_to_their_identity` (bug-638). Rejected alternative:
special-casing `print`/`write` in their descriptors — the hole is in the matcher, and every
`astrings::` member has it too.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add `tests/syntax/io/print-non-text-argument-invalid` with the ten calls above; confirm the
      build currently succeeds for each (the test fails for that reason).
- [ ] Walk every `named("AttributedString")` and `Scalar` parameter in `src/codegen/builtins/**`
      and record a verdict per member here.

Acceptance: the fixture builds today (wrong); the audit list is complete.
Commit: —

### Phase 2 — the fix

- [ ] Tighten `leaf_matches` strict mode for the compiler-owned nominals; add the registry unit
      test.
- [ ] Confirm `tests/rt-behavior/astrings/*` and `tests/rt-behavior/io/*` still build and pass.

Acceptance: the fixture's expected diagnostics match; no `.run` golden moves.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all` and `scripts/test-accept.sh`; the only expected delta is
      the new fixture.
- [ ] Re-run the reproduction: every line is a located `TYPE_CALL_ARGUMENT_MISMATCH`.

## Fix

Measured first, as the Cause note asks: with the strict tail of
`src/codegen/registry/unify.rs:leaf_matches` made `false`, `cargo test --release --bin mfb
-- codegen::registry ir::shape ir::verify` ran 718 passed, 1 failed. The one failure was
not a blob-spelled descriptor (`fs::pathJoin` is already `list_of(String)`, guarded by
`descriptor_named_types_are_bare_nominals`) but an assertion in
`strict_matching_separates_resource_params_from_value_union_params`: a bare, unregistered
`Json` pattern accepting `JsonNull` in strict mode. A temporary census test over every
registry parameter (removed again) found exactly two unregistered `Named` leaves after
qualification, `AttributedString` and `Scalar`, so no descriptor names a bare `Json`; the
widening that line meant to protect lives in `value_type_accepts`'s union arm and is
pinned with the real spellings by `strict_matching_holds_builtin_value_types_to_their_identity`
(`json.Json` takes `json.JsonBool`/`json.JsonObj`, `http.Stream` takes `tcp.Socket`). The
line was written by plan-111-C (`423d5bf3b7`, 2026-08-30), before bug-638 moved widening
into the union arm, and it states the coarse leftover this bug's Cause note removes. Only
that assertion (now: the bare nominal accepts only itself) and its doc bullet changed.

The rule: in strict mode, after the registry arm, a `Named` pattern the registry does not
declare returns `false` (identity was already answered by the `pattern == concrete` test,
after the `Res` unwrap). Non-nominal leaves and lenient dispatch keep the coarse `true`. No
name is allow-listed.

RED: `scripts/test-accept.sh /tmp/bs45a/mfb-base3 … print-non-text-argument-invalid`
mismatches (base reports only the `strings::upper` line). GREEN with the fixed compiler.

Goldens expected to move: none. Measured: `-ir` output and diagnostics of the 776
project fixtures under `tests/` and `examples/` whose source mentions `astrings`,
`AttributedString`, `Scalar` or a backtick Scalar literal are byte-identical between the
base and fixed compilers except the new fixture (`/tmp/bs45a/irdiff.sh`).

Filed: bug-2040 (the rejected call's `LET`/`RETURN` also reports `TYPE_UNKNOWN_VALUE`,
pre-existing; the fixture keeps its astrings calls in `RETURN`s and pins that pair).
