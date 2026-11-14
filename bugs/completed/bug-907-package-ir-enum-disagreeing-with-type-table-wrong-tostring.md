# bug-907: a package whose IR enum members disagree with its TYPE_TABLE is accepted, and `toString(<enum>)` then returns another member's name

## Cause (coordinator, bug-staging-43)

**Rule:** an `.mfp`'s views of the same declarations (`TYPE_TABLE`, `FUNCTION_TABLE`, the MFBR IR) must agree; the
reader refuses a package whose views disagree (`IMPORT_PACKAGE_INVALID`) before any consumer reads either.
**Where:** `read_package_ir_with_identity` (`src/binary_repr/mod.rs`) is the one place holding both the decoded tables
and the IR. **Fix changes:** one agreement check there (enum member names and ordinals, record/union shapes); and
`compute_enum_names` (`src/codegen/engine/validation/validation.rs`) errors on two names sharing an ordinal instead of
picking one. **Deletes:** nothing. Same rule as 908 (same agent).

Last updated: 2026-10-05
Effort: medium (1h–2h)
Severity: LOW
Class: Correctness

Status: Fixed (bug-staging-43, agent B)
Regression Test: `binary_repr::tests::type_agreement_tests::*` (six), `codegen::engine::validation::validation::tests::two_enum_members_sharing_an_ordinal_are_refused`

A `.mfp` carries each exported enum twice: in `TYPE_TABLE` (ABI-hashed, used by the
importer's front end) and as a declaration inside the `IR` (`MFBR`) payload (used for
lowering). Nothing reconciles the two. If the IR spells a member differently from the
TYPE_TABLE (for example `Red, G, Blue` in IR vs `Red, Green, Blue` in TYPE_TABLE), the
package passes every import-time check (ABI hashes are recomputed from TYPE_TABLE only),
the merged-IR verifier, and links; at run time `toString(Color.Blue)` prints **`Green`**
(and with IR `Red, Grexn, Blue` it prints `Grexn`) while `toInt` still reports ordinal 2.
Every ordinal after the disagreeing member is shifted.

The spec says package IR "remain[s] untrusted input" and the merged verifier enforces
"enum well-formedness"; an enum whose name table has more entries than ordinals is not
well-formed. Correct behavior: either the reader rejects a package whose IR type
declarations disagree with its `TYPE_TABLE` (IMPORT_PACKAGE_INVALID / VERIFY_TYPE), or the
lowering uses a single source so `toString(Color.Blue)` is always the name at ordinal 2.

References:

- `src/docs/spec/package/08_ir-section.md` — "The container's metadata sections ... are a parallel, derived view ... the consumer reconstructs executable IR from the MFBR payload".
- `src/docs/spec/package/12_verifier-rules.md` — "Merge-time semantic verification ... Declarations — ... union include/member and enum well-formedness".
- `src/docs/spec/package/03_metadata-encoding.md` — ABI hashes for exported types are computed from the TYPE_TABLE structure.
- Found by B10 IR-section fuzzing (`/tmp/hardening/B10/fuzz.py 16 2 1500`, case 197: one byte of `Red` zeroed in IR → `toString(Blue)` printed `Green`).

## Failing Reproduction

`patch_mfp.py` (in `/tmp/hardening/B10/repro/`) replaces one byte string inside one MFPC
section, re-lays the section table and re-stamps `packageBinaryHash`/`binaryReprLength`.

```
cd /tmp/hardening/B10/repro
mfb init-pkg epkg && printf 'EXPORT ENUM Color\n  Red\n  Green\n  Blue\nEND ENUM\n' > epkg/src/lib.mfb
(cd epkg && mfb build)
mfb init econs && cd econs && mfb pkg add file:///tmp/hardening/B10/repro/epkg/epkg.mfp
cat > src/main.mfb <<'EOF'
IMPORT io
IMPORT epkg
FUNC main() AS Integer
  LET b AS epkg::Color = epkg::Color.Blue
  io::print("blue=" & toString(b) & " ordinal=" & toString(toInt(b)))
  RETURN 0
END FUNC
EOF
mfb build && ./build/econs.out                      # blue=Blue ordinal=2
# IR section (id 16): str "Green" -> str "G"
python3 ../patch_mfp.py ../epkg/epkg.mfp packages/epkg.mfp 16 05000000477265656e 0100000047
mfb build && ./build/econs.out
```

- Observed: build succeeds (`uses epkg - [Unsigned]`, `Wrote executable`), then `blue=Green ordinal=2`.
  With `... 16 05000000477265656e 05000000477265786e` (IR `Grexn`): `blue=Grexn ordinal=2`.
- Expected: the build rejects the package (IR/TYPE_TABLE disagreement), or prints `blue=Blue ordinal=2`.

Contrast (measured, same harness): reordering IR members (`Blue, Green, Red`) leaves output
correct; changing an IR **record** field type is rejected by the merged verifier
(`TYPE_CONSTRUCTOR_ARGUMENT_MISMATCH`); renaming a member the consumer references is
rejected (`TYPE_UNKNOWN_ENUM_MEMBER`).

## Root Cause

`src/codegen/engine/validation/validation.rs`: `module_tables` inserts
`(type, member) → ordinal` for every IR enum member into `enum_members`, and
`from_module_and_packages` merges the package exports (decoded from TYPE_TABLE) into the
same map. With disagreeing names the map holds `(Red,0) (G,1) (Green,1) (Blue,2)`.
`compute_enum_names` then sorts the entries by `(ordinal, name)` and keeps **all of
them** as the name list — `[Red, G, Green, Blue]` — so
`src/codegen/string/repr/builder_strings.rs:lower_enum_to_string`, which indexes that list
by ordinal, maps ordinal 2 to `Green`. `compute_enum_names` assumes exactly one name per
ordinal and never checks it; `src/ir/binary.rs:verify_package` does not compare IR types
against the TYPE_TABLE.

## Goal

- A package whose IR enum (and record/union) declarations differ from its TYPE_TABLE
  entries is rejected at read time with a package diagnostic, and/or
  `compute_enum_names` errors when two names share an ordinal.

### Non-goals (must NOT change)

- Correctly built packages (TYPE_TABLE and IR agree by construction); the TYPE_TABLE/ABI wire format.

## Blast Radius

- `compute_enum_names` / `lower_enum_to_string` — fixed by this bug
- other `enum_members` consumers (`builder_collection_layout.rs`, `builder_value_semantics.rs`, `builder_values.rs`) read ordinals by name, so they are not shifted — not observed to fail
- record field types — already reconciled by the merged verifier (contrast above)

## Fix (bug-staging-43, agent B)

**Rule restored:** an `.mfp`'s views of the same declarations must agree, and the reader refuses a
package whose views disagree before any consumer reads either.

- `binary_repr/reader/type_agreement.rs:validate_type_table_agrees_with_ir` (new file): every exported
  type the `TYPE_TABLE` defines (re-exported foreign types excepted) is declared in the decoded IR with
  the same shape (one `Shape` value per view, compared whole): a record's fields (name, type spelling,
  in order), a union's concrete variants (included unions expanded by the writer's own
  `concrete_union_variants`) and their fields, an enum's members in ordinal order. A native `LINK`
  resource exported as an opaque type has no IR declaration (the IR payload does not carry native
  resources); its other view is its native `RESOURCE_TABLE` entry.
- Called from both readers that hold the two views: `read_package_ir_with_identity` (as the Cause
  names) and `resolve_package_type_exports`, the type-export reader the resolver's
  `install_package_type_names` calls first. Without the second, the bug's package was refused only in
  NIR lowering as a bare `error: failed to read ...`; with it the build stops at the `IMPORT` with
  `IMPORT_PACKAGE_INVALID`, which is what the Cause asks for. A consequence: a package whose IR does not
  decode is now refused at that same point (see the expected moves).
- `reader/type_decode.rs:decode_type_export`: a `TYPE_TABLE` enum entry's recorded ordinal must equal
  its position (the entry's own two views; the decoder discarded the ordinal).
- `TypeModel::compute_enum_names` returns `Result` and refuses two names at one ordinal instead of
  sorting both into the name list; `finish` propagates it (`from_module`, `from_module_and_packages`).
- Spec: `package/12_verifier-rules.md` "IR payload" bullet.

RED -> GREEN: `cargo test --bin mfb -- type_agreement_tests` -> 5 of 6 failed before the fix (the
agreeing-package control passed), all pass after; the ordinal test was rewritten once to decode the
entry directly, because a whole package with only that edit is already refused by its ABI hash.
`two_enum_members_sharing_an_ordinal_are_refused` needs the new `Result` signature (no runtime RED).

Probe (the bug's reproduction, `/tmp/bs43b-907`, patched with `/tmp/bs43b-tools/patch_section.py`, a
copy of the doc's `patch_mfp.py` built on `mfp_craft.py`): unpatched `blue=Blue ordinal=2`; IR
`Green` -> `G`: `error[2-201-0001 IMPORT_PACKAGE_INVALID] ... exported type \`Color\` disagrees between
the type table and the IR: type table Enum(["Red", "Green", "Blue"]), IR Enum(["Red", "G", "Blue"])`.

**Expected golden moves:** `bash scripts/test-accept.sh target/release/mfb $(mktemp -d) <every fixture
with a packages/ dir or kind package>` (176 names, 174 ran) -> 9 mismatches: the three bug-856 `.info`
moves in that set, and `syntax/security/pkg-03-decode-depth` and `syntax/security/pkg-07-need-overflow`:
their `build.log` now fails `-ast -ir` at the `IMPORT` with `IMPORT_PACKAGE_INVALID` and the same decode
message (`PACKAGE_BINARY_REPRESENTATION_DECODE_FAILED: ... nesting exceeds the 256 level decode limit`;
`Binary Representation truncated: needed 4294967295 bytes`) instead of writing `.ast`/`.ir` and failing
later in `mfb build` with a bare `error:` line, so their `.ast`/`.ir` goldens are no longer produced.
Every other package fixture (libsnd, sqlite3, the native-resource ones included) is unchanged.
Their `.run` merge triggers and `.ast`/`.ir` goldens are obsolete (`tests/rt-behavior/security/README.md`
updated to say all `pkg-0N` fixtures now fail at resolve time). Golden-reading unit tests that go red
until the coordinator regenerates those two fixtures: `build_replay::replay_shard_17` (pkg-03) and
`replay_shard_21` (pkg-07), and `diagnostics::the_package_bearing_syntax_fixtures_reproduce_their_goldens`
(`the project does not resolve` for both) — measured in `bash scripts/test-fast.sh` (tests step: those
three failed, nothing else).

Tests run: `cargo test --bin mfb -- type_agreement_tests two_enum_members_sharing binary_repr::
codegen::engine::validation` (187 passed); the test-accept sweep above; `bash scripts/test-fast.sh`
-> red only on the three golden-replay tests named above (6636 passed, 3 failed).

## Follow-up (bug-staging-43, agent C): two regressions in the full suite at f9945411b3

- **The agreement check compared unnormalized spellings.** `rt_recursive_thread_transfer` failed: the table
  spells a dependency's type by its bare foreign key (`Node`), the IR keeps `dom391.Node`. Fixed by comparing
  in the table's spelling: the writer's two foreign arms in `TypeTable::type_id` became one shared
  `sections::foreign_type_key`, and `type_agreement.rs:table_spelling` maps each IR nominal through it
  (commit `bc014952d0`). Spec: `package/12_verifier-rules.md`.
- **`compute_enum_names` saw a local and an imported `Kind` as one enum.** The cause was upstream:
  `TypeModel::alias_bare_builtin_type_names` aliased `shapes.Kind`'s members onto the bare `Kind` because a
  type declared under the bare leaf did not count as its owner. Now it does (commit `82a36fa0da`). This was
  a pre-existing wrong value before this bug: `/tmp/main-dbg-target/release/mfb` (2026-11-08) printed
  `local=Round,Zed` for a local `ENUM Kind Zed, Yak` beside an imported `Kind Round, Boxy`. New test
  `rt_imported_type_name_collision::a_local_enum_beside_a_same_named_imported_enum_keeps_its_own_names`.
- Expected golden moves: none known (guess; no fixture was run through `test-accept`). A fixture moves only if
  it declares a bare type whose leaf an imported package's type also has, in a different table kind.
