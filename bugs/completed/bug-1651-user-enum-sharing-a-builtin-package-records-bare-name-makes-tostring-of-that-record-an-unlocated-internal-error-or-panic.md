# bug-1651: a user `ENUM` whose bare name matches a built-in package's record (`ENUM Color` + `IMPORT color`, `ENUM Url` + `net`, `ENUM Rate` + `money`, `ENUM Float3` + `vector`) makes `toString(<that package's record>)` an unlocated `error: native toString does not accept argument type 'color.Color'` — or, for `vector`, a compiler panic

> **Cause (coordinator, phase 34).** Rule: a program's own top-level `ENUM`/type named like a package's record never changes how a package-qualified value is classified (the doc's spec sentence for §18.3).
> Place: `src/ir/shape/mod.rs:ShapeKinds::is_enum` (and `union_accepts`): the `builtins::TypeKinds` oracle falls back to the bare leaf of a qualified name (`builtin_qualified_bare_leaf`), so the program's `ENUM Color` answers for `color.Color`.
> Fix: the doc's Phase 2: the bare-leaf fallback respects a program-declared owner of the bare leaf (it answers only for an UNQUALIFIED name, or only when the program declares no type with that leaf), in that one function; add the one spec sentence to §18.3. Tests: the doc's four pairs (`Color`+`color`, `Url`+`net`, `Rate`+`money`, `Float3`+`vector`): `toString` of the package value builds and prints.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; unlocated internal error; compiler panic)

Status: Fixed (bug-staging-53, agent B)
Regression Test: tests/rt-behavior/general/tostring-package-override-beside-same-named-user-enum-rt (+ guard tests/syntax/types/tointeger-package-record-beside-same-named-user-enum-invalid) — `ENUM Color`, `ENUM Url`, `ENUM Rate`, `ENUM Float3` declared in the program, each beside `toString` of the package value (`color::rgb(1, 2, 3)` → `#010203ff`, `net::toUrl("http://example.com/")` → `http://example.com/`, `money::toRate("0.5")` → `0.5`, `vector::Float3[1.0, 2.0, 3.0]` → `(1.00, 2.00, 3.00)`) and of a run-time value of the user enum
Found by: bug hunt 2026-11-11 (g8)

A program that declares `ENUM Color … END ENUM` and imports `color` cannot render a colour:
`io::print(toString(color::rgb(1, 2, 3)))` fails the build with the bare, unlocated line
`error: native toString does not accept argument type 'color.Color' while lowering eval call
io.print` — no file, no line, no rule id. The same happens for `ENUM Url` + `toString(net::toUrl(…))`
(`'net.Url'`), `ENUM Rate` + `toString(money::toRate(…))` (`'money.Rate'`), and `ENUM Color` +
`LET c = color::rgb(1, 2, 3)` / `toString(c)`. With `ENUM Float3` and
`toString(vector::Float3[1.0, 2.0, 3.0])` the compiler **panics**: `thread 'mfb' panicked at
src/target/shared/abi.rs:243:14: `%%vecnative:0` is not a register operand (bug-721)`. Rename the
enum (`ENUM Hue`) and every one of these programs builds and prints the documented text; declare a
user `TYPE Color` (a record) instead of an enum and `toString(color::rgb(1, 2, 3))` prints
`#010203ff` while `toString(Color[1])` is a located `TYPE_CALL_ARGUMENT_MISMATCH`, exactly as the
spec describes. The program's own enum is unaffected: `toString(pick(1))` on the user `Color`
prints its member name.

The spec says a built-in package's `toString` override "is keyed by that type's package-qualified
identity, so it is never selected for a user type that merely shares its bare name" — the same
qualified identity must also keep the user's type from being mistaken for the package's.

**The single correct behavior a fix produces:** the enum oracle the general built-ins consult
answers for the type it is asked about — `color.Color` is the package record, not the program's
`Color` enum — so `toString(color::rgb(1, 2, 3))` gap-fills to `color`'s override and prints
`#010203ff` whether or not the program declares an `ENUM Color`; no program reaches "native
toString does not accept" or the `%%vecnative` panic.

References:

- `mfb spec language builtin-functions` §18.3 — "A built-in package's override
  (`toString(color::Color)`, `toString(net::Url)`, the nine `toString(vector::VecN)` renderers) is
  keyed by that type's package-qualified identity, so it is never selected for a user type that
  merely shares its bare name: a program's own `TYPE Color` is a `TYPE_CALL_ARGUMENT_MISMATCH` at
  the call".
- `mfb man color` — "toString on a colour renders the lossless #rrggbbaa form"; `mfb man vector` —
  "print one with toString, which gives (1.00, 2.00, 3.00)"; `mfb man money` — `toString(Rate)`.
- `mfb spec diagnostics` — every build failure is a located, rule-coded diagnostic; a bare
  `error:` line from lowering is an internal error.
- bugs/completed/bug-907-…md, follow-up (commit `82a36fa0da`): the *lowering-side* twin of this
  bug — `TypeModel::alias_bare_builtin_type_names` aliased an imported type's members onto a
  same-named local enum. That fix landed after the probe binary was built and is confirmed to
  remove the run-time symptom (see matrix); the *resolver-side* oracle below is untouched by it.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64), and
identically on `/tmp/main-dbg-target/release/mfb` (built 2026-11-12 08:33, after 82a36fa0da):

```
IMPORT io
IMPORT color
ENUM Color
  A, B
END ENUM
FUNC main() AS Nothing
  io::print(toString(color::rgb(1, 2, 3)))
END FUNC
```

- Observed:
  ```
  error: native toString does not accept argument type 'color.Color' while lowering eval call io.print
  ```
  (exit 1; no location, no rule id.)
- Expected: builds; prints `#010203ff`.

Same observed line with `'net.Url'` for `ENUM Url` + `IMPORT net` + `toString(net::toUrl("http://example.com/"))`,
and `'money.Rate'` for `ENUM Rate` + `IMPORT money` + `toString(money::toRate("0.5"))`.

```
IMPORT io
IMPORT vector
ENUM Float3
  A, B
END ENUM
FUNC main() AS Nothing
  io::print(toString(vector::Float3[1.0, 2.0, 3.0]))
END FUNC
```

- Observed:
  ```
  thread 'mfb' (…) panicked at src/target/shared/abi.rs:243:14:
  `%%vecnative:0` is not a register operand (bug-721)
  ```
  `RUST_BACKTRACE=1`: `abi::store_u64` ← `builder_strings::to_string::lower_to_string` ←
  `lower_call_value` ← … ← `lower_function`.
- Expected: builds; prints `(1.00, 2.00, 3.00)`.

Contrast (works today):

- `ENUM Hue` instead of `ENUM Color` (or `Url`/`Rate`/`Float3`): every program above builds and
  prints the documented text; `toString(pick(1))` of the user enum prints `Green`.
- `TYPE Color` (a record) beside `IMPORT color`: `toString(color::rgb(1, 2, 3))` prints `#010203ff`;
  `toString(Color[1])` is `TYPE_CALL_ARGUMENT_MISMATCH … argument type(s) (Color)` at its line.
- `ENUM Color` + `IMPORT color` with the colour only used through `color::toHex(…)` (no `toString`)
  builds and prints `#010203`.

| Environment | compiler | `ENUM Color` + `toString(color::rgb(…))` | `ENUM Color` + `toString(pick(1))` (run-time enum) |
| --- | --- | --- | --- |
| macOS aarch64 | `/tmp/bughunt-target/release/mfb` (f9945411b3, built 05:53) | unlocated `error: native toString does not accept …` ✗ | exit 139 (segfault) ✗ — the bug-907 follow-up symptom |
| macOS aarch64 | `/tmp/main-dbg-target/release/mfb` (built 08:33, after 82a36fa0da) | unlocated `error: native toString does not accept …` ✗ | prints `Green` ✓ |

(The `ENUM AttrTypeFlag` + `IMPORT astrings` form of the lowering twin — `error: enum
`AttrTypeFlag` has two members at ordinal 0: `Bold` and `Red`` on the probe binary — likewise
builds and prints `Green` on the 08:33 build; it is bug-907's follow-up, not this bug.)

## Root Cause

`src/ir/shape/mod.rs:ShapeKinds::is_enum` (the `builtins::TypeKinds` oracle the general built-in
resolver consults for `Accepts::Enum`, `src/codegen/builtins/general/mod.rs:Accepts::matches`):

```
let name = t.name();
self.0.get(t)
    .or_else(|| {
        let bare = builtins::builtin_qualified_bare_leaf(&name);
        self.0.get(&ParameterType::named(bare))
    })
    .is_some_and(|shape| shape.is_enum)
```

Asked whether `color.Color` is an enum, it finds no shape under the qualified key (the built-in
package's record is not in the walker's declared-type map under that spelling, or is and is not
an enum) and falls back to the **bare leaf** `Color` — which is the program's `ENUM Color` — and
answers *yes*. `toString`'s accepted-forms table contains "an enum", so the built-in claims the
argument, gap-fill never consults `color`'s `toString(color::Color)` override (§18.3), and the call
is lowered natively. In `src/codegen/string/repr/builder_strings/to_string.rs:lower_to_string`
the type model (correctly package-qualified since bug-632/bug-907) has no enum members for
`color.Color`, so the value falls to the type `match` and its `other =>` arm — the unlocated
`Err("native toString does not accept argument type '{other}'")`. For `vector::Float3` the value
is the register-native `%%vecnative:N` pseudo-operand (bug-1722 describes the carrier), which the
enum/record paths of `lower_to_string` try to `store_u64`, and `abi.rs:243` panics. Renaming the
enum removes the bare-leaf hit, so the built-in rejects the record and gap-fill selects the
override — the contrast cases. A user `TYPE Color` is a record shape (`is_enum` false), so the
fallback finds it and still answers no.

The same `or_else` bare-leaf fallback is in `ShapeKinds::union_accepts` just below (bug-988) and is
the resolver-side mirror of the `alias_bare_builtin_type_names` aliasing the bug-907 follow-up
just corrected on the lowering side: both treat a package-qualified name as interchangeable with
the program's bare name when the program happens to declare one.

## Goal

- The two reproductions build and print `#010203ff` and `(1.00, 2.00, 3.00)`; the `net`/`money`
  variants print `http://example.com/` and `0.5`.
- `toString(pick(1))` on the user enum keeps printing the member name in the same program.
- No build path ends in a bare `error: native toString does not accept …` or the `%%vecnative`
  panic for a well-typed program.

### Non-goals (must NOT change)

- The bare-leaf fallback's legitimate purpose — a `.mfp` spelling a *built-in* type bare (`File`
  for `fs.File`, plan-97) — keeps working for built-in packages' own types.
- Gap-fill order (§18.3): the built-in still wins for every type it genuinely supports.

## Blast Radius

- `src/ir/shape/mod.rs:ShapeKinds::is_enum` — fixed by this bug.
- `src/ir/shape/mod.rs:ShapeKinds::union_accepts` — same bare-leaf fallback; a user `UNION Json`
  beside `IMPORT json` is the sibling hazard (latent; not probed).
- `src/codegen/engine/types/type_utils.rs:FieldTypes::is_enum` (`self.enums.contains_key(t)`) — the
  codegen-side oracle; no bare fallback, unaffected — which is why the lowering refuses rather than
  mis-renders.
- `toInteger(<enum>)` uses the same `Accepts::Enum` — `toInteger(color::rgb(1, 2, 3))` beside
  `ENUM Color` is the same hazard (latent; include in the fixture).
- `src/codegen/string/repr/builder_strings/to_string.rs:lower_to_string` — its `other =>` arm should
  stay an internal invariant, not a user-reachable message; no change needed once the oracle is right.

## Fix Design

In `ShapeKinds::is_enum` (and `union_accepts`), take the bare-leaf fallback only when the qualified
name's package is a *built-in* package **and** the bare entry is that package's own type — or,
simpler, when the program itself declares a type under the bare leaf, that declaration owns the
bare spelling (the exact rule the bug-907 follow-up adopted for `alias_bare_builtin_type_names`:
"a type declared under the bare leaf itself owns it, as the empty package"), so a qualified
`color.Color` never resolves to the program's `Color`. Rejected: catching the `other =>` arm and
re-routing to the override at lowering time — the resolver must select the override so the
call's return type and fallibility are right.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [x] Add the rt fixture above; confirm `mfb build` fails with the two observed messages.
- [x] Probe `UNION Json` + `json::stringify(json::JsonNull[NOTHING])` and `toInteger(color::rgb(…))`
      beside `ENUM Color`; record verdicts here.

Acceptance: fixture red for the documented reason.
Commit: —

### Phase 2 — the fix

- [x] Make the bare-leaf fallback in `ShapeKinds::is_enum`/`union_accepts` respect a program-declared
      owner of the bare leaf.
- [x] Spec: add one sentence to §18.3 saying a program's same-named `ENUM` never changes how a
      package-qualified value is classified.

Acceptance: fixture green; `tests/syntax/**` and `tests/rt-behavior/{color,vector,net,money}/**`
unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`; the only delta is the new fixture.

## Outcome

- RED at the branch base (`target/release/mfb build -q <copy of the rt fixture>`): `error: native
  toString does not accept argument type 'color.Color' while lowering eval call io.print`.
- Cause note measured: fixing `ShapeKinds` alone left the build failing with the same line. The
  oracle that decides the override at lowering is the twin `src/ir/lower/mod.rs` `impl TypeKinds
  for TypeIndex` (`is_enum`, plan-140-B), whose bare-leaf fallback answered with the program's
  `ENUM Color` the same way. The same rule is restored in both places: the fallback never answers
  with a type the program declares.
  - `src/ir/shape/mod.rs`: `TypeShape::program_declared` (declared in a non-`internal` HIR file);
    one `ShapeKinds::shape` lookup used by `is_enum` and `union_accepts` skips a program-declared
    bare entry.
  - `src/ir/lower/mod.rs`: `TypeIndex::program_enums` (enums declared in a non-`internal` file);
    `is_enum`'s fallback skips them.
  - `src/ir/verify/compat.rs` `TypeEnv::is_enum` has no fallback; unaffected.
- GREEN: the rt fixture prints `#010203ff` / `#010203ff` / `http://example.com/` / `0.5` /
  `(1.00, 2.00, 3.00)` / `Green Away High B` (all four pairs, plus the user enums' own
  `toString`), `bash scripts/test-accept.sh target/release/mfb <tmp>
  tostring-package-override-beside-same-named-user-enum-rt
  tointeger-package-record-beside-same-named-user-enum-invalid` → 2 test(s) ran, passed.
- Phase 1 probes (`mfb build -q` + run, /tmp):
  - `toInteger(color::rgb(1, 2, 3))` beside `ENUM Color`: already `TYPE_CALL_ARGUMENT_MISMATCH` (+
    the `TYPE_UNKNOWN_VALUE` follow-on) at the base (`/tmp/main-dbg-target/release/mfb`) and after
    the fix, identical to the same program with `ENUM Hue`; the syntax fixture pins it as a guard
    (not a RED test).
  - user `UNION Json` beside `IMPORT json`, `json::stringify(json::JsonNull[NOTHING])` and a MATCH
    on the user union: builds and prints `null` / `1` both at the base and after the fix (latent
    hazard not reachable through this call).
  - A program `ENUM AttrTypeFlag` beside `IMPORT astrings`: `toString(astrings::AttrTypeFlag.Bold)`
    still prints `Bold` (the built-in enum is keyed by its qualified name, so the fallback is not
    involved).
- Spec §18.3 gains the sentence.
- Existing goldens expected to move: none. The change only alters an answer when a program
  declares a type whose name is a built-in package type's bare leaf AND the value asked about is
  that package's qualified type; such programs failed the build before (unlocated) — no
  committed golden can pin a successful build of one.
