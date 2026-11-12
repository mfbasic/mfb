# bug-856: §15 requires compiled cleanup metadata for drop-close failures, but the `.mfp` cleanup table is always empty, so `pkg info`'s secondary-close audit line can never fire

## Cause (coordinator, bug-staging-43)

**Rule (owner decision):** the package format carries only what something reads. The per-function cleanup table is
always empty and nothing reads it: remove it and its `FUNCTION_TABLE` fields (format bump); the secondary-close audit
is derived instead.
**Deletes:** writer (`src/binary_repr/writer/functions.rs`, `writer/mod.rs` cleanup count/offset/records), reader
(`reader/mod.rs`), `struct Cleanup`, `Function.cleanups`, `CLEANUP_FLAG_RECORD_SECONDARY_CLOSE_FAILURE`, the info
builder's cleanup part, their tests and fixtures.
**Fix changes:** `MFPC_MAJOR_VERSION` 2 -> 3 (`wire/src/mfpc.rs`), with `read_section_table`'s rebuild message made
version-neutral; rebuild the committed `.mfp` files; the audit is derived: a package function triggers it when its IR
binds a resource type whose `RESOURCE_TABLE` entry has `RESOURCE_FLAG_CLOSE_MAY_FAIL` (reuse
`writer/resource_scan.rs`'s walkers on the decoded IR, through one helper). `pkg info`'s audit line and the audit report
keep their meaning (derived); spec/tooling docs updated. The other bytecode-era FUNCTION_TABLE leftovers
(`registers`, `code_offset`/`code_length`, `source_map`) are NOT in the owner's ruling: file a bug, don't remove them.

Last updated: 2026-10-05
Effort: small (<1h)
Severity: LOW
Class: Dead-code

Status: Fixed (bug-staging-43, agent B)
Coordinator note: repro measured by the review agent only; the coordinator did not re-run it.
Regression Test: `audit::collect::findings::tests::package_findings_derive_secondary_close_from_a_close_may_fail_binding`;
`tests/syntax/packages/package-cleanup-audit` (its `.info` now lists `firstLine`)

**Owner decision (2026-10-06, supersedes 2026-10-05): remove the cleanup table.** It is a
bytecode-era structure (PC ranges, a resource register). Structured IR already encodes every
resource lifetime through binding types and scopes, `resource_owners` and `RESOURCE_TABLE`, and
nothing at runtime reads the table. So:
- Remove the per-function cleanup table from the package format entirely, including
  `FUNCTION_TABLE`'s `cleanupCount`/`cleanupOffset` fields. They have no use. Bump the package
  format version, rebuild every committed `.mfp`, and decide how an old-format package is
  rejected (a clear version error).
- Remove the writer and reader code, the `pkg info` "Resource Cleanups" section, the
  `package/07_functions.md` cleanup fields and the `package/09` "Relationship to the
  function-table cleanup fields" section. Remove §15's "compiled cleanup metadata" sentence.
- **Keep the secondary-close audit by deriving it**: `pkg info`'s secondary-close line and
  `AUDIT-RESOURCE-SECONDARY-CLOSE` fire for a package function that binds a resource whose
  `RESOURCE_TABLE` entry has the close-may-fail flag. Spec the derived rule in the same change.

Earlier decision (2026-10-05, superseded): follow the language spec (§15). Compiled cleanup metadata is emitted, so a drop-close
failure can be reported by runtime and audit tooling, and package audit output identifies
those cleanup regions. The writer (`src/binary_repr/writer.rs:lower_function`) stops emitting
an empty cleanup table. `package/09_resource-regions.md` is rewritten to describe the emitted
table instead of "always empty / reserved". The currently dead consumers (`pkg info`'s
secondary-close line, `AUDIT-RESOURCE-SECONDARY-CLOSE`) become reachable from real packages.

Language spec §15 says compiled cleanup metadata must keep what tooling needs to report a
drop-close failure, and that package audit output should identify those cleanup
regions. The package spec says the opposite: the per-function cleanup table is always
emitted empty and is reserved. The writer agrees with the package spec
(`src/binary_repr/writer.rs:lower_function` sets `cleanups: Vec::new()`). That makes the
consumers dead code: `src/cli/pkg.rs`'s "audit: records secondary close failure" line and
`src/audit/collect/findings.rs`'s `AUDIT-RESOURCE-SECONDARY-CLOSE` finding are only
reachable from a hand-built test (`src/binary_repr/tests/gap_tests.rs`).

At runtime, drop-close failures do go to the arena cleanup-failure ledger
(`builder_resource_cleanup.rs:record_secondary_cleanup_failure`, read by
`src/debugger/runtime.rs` as `cleanupFailCount`). Source-level `mfb audit` also emits
`AUDIT-RESOURCE-CLOSE-MAY-FAIL`. So the runtime half of the claim holds. Only the
compiled-package half does not.

Class: UNCLEAR (needs an owner decision). The two specs contradict each other. Either
§15 drops or rewords the compiled-metadata/package-audit sentences, or the writer
starts emitting cleanup records that carry the flag.

References:

- `src/docs/spec/language/15_resource-management.md` line 323: "Compiled cleanup metadata must preserve enough information for runtime and audit tooling to report a drop-close failure. Package audit output should identify cleanup regions that retain this failure metadata."
- `src/docs/spec/package/09_resource-regions.md` line 9: "The producer always emits an **empty** cleanup table for structured functions ... treat the cleanup-table fields as reserved/empty"

## Failing Reproduction

```
mkdir -p /tmp/p/src && cd /tmp/p
cat > project.json <<'J'
{ "name": "pkgaudit", "version": "0.1.0", "mfb": "1.0", "kind": "package",
  "description": "probe", "sources": [{ "root": "src", "role": "lib", "include": ["**/*.mfb"] }],
  "targets": ["native"] }
J
cat > src/lib.mfb <<'M'
IMPORT fs
EXPORT FUNC touch(path AS String) AS Integer
  RES f AS fs::File = fs::open(path, "write")
  RETURN 1
END FUNC
M
mfb build && mfb pkg info pkgaudit.mfp | grep -A2 "Resource Cleanups"
```

- Observed: `cleanups: 0` and `Resource Cleanups:` / `  <none>`, even though a function holds a drop-closed resource.
- Expected (per §15): a cleanup entry flagged `audit: records secondary close failure`, or §15 should not promise one.

## Root Cause

`src/binary_repr/writer.rs:lower_function` always writes `cleanups: Vec::new()` (the
structured-IR design in package/09). Nothing sets `CLEANUP_FLAG_RECORD_SECONDARY_CLOSE_FAILURE`.

## Goal

- The two specs agree. If §15 is reworded, either delete the unreachable consumers in
  `pkg.rs` and `findings.rs` or document them as reserved.

## Summary

This is a contract inconsistency, not a runtime fault. Drop-close failures are still
swallowed safely and still recorded in the runtime ledger.

## Fix (bug-staging-43, agent B)

**Rule restored (owner ruling):** the package format carries only what something reads. The
per-function cleanup table and `FUNCTION_TABLE`'s `cleanupCount`/`cleanupOffset` are gone
(`MFPC_MAJOR_VERSION` 2 -> 3); the secondary-close audit is derived.

- Deleted: `struct Cleanup`, `Function.cleanups`, `CLEANUP_FLAG_RECORD_SECONDARY_CLOSE_FAILURE`,
  `BinaryReprPackageInfoCleanup`, `BinaryReprPackageInfo.{cleanup_count,cleanups}`, the writer's
  cleanup count/offset/records (`writer/mod.rs:encode_functions`, `writer/functions.rs`), the
  reader's (`reader/mod.rs:read_function_table`, min entry 52 -> 40 bytes), the info builder's cleanup
  part, `pkg info`'s `cleanups:` line and `Resource Cleanups` section, the crafted
  `mfp_with_secondary_close_cleanup` fixture and the test that read it, and the audit
  `PackageEntry.cleanups` count (JSON `cleanups`, text `cleanups=`): it counted the removed table.
- Derived: `builder::secondary_close_functions` = the IR functions whose body holds a binding or
  value of a resource type whose `RESOURCE_TABLE` entry has `RESOURCE_FLAG_CLOSE_MAY_FAIL` (the
  writer builds the table from the same IR spellings, so names are compared as they are). Read through
  `binary_repr::read_package_secondary_close_functions(path)`, deliberately not a field of
  `read_package_info`: `package_info` backs every `BinaryReprPackageDecode::name()`, and folding an IR
  decode plus a resource-table read into it made it fail for a package whose resource table cannot be
  interpreted (`manifest::package::tests::compiled::a_package_whose_resource_table_cannot_be_read_still_contributes_its_types`). The walk is `writer/resource_scan.rs`'s walker, now `ops_use_type(ops, is)` /
  `value_uses_type(value, is)` with a type predicate; `ops_use_resource_type` is that walker with
  `is_resource_type_name`. `BinaryReprResourceExport.close_may_fail` lost its `#[allow(dead_code)]`
  (read now). `pkg info` prints `Resource Close Audit:` (`<function>` + `audit: records secondary
  close failure`, or `<none>`); `AUDIT-RESOURCE-SECONDARY-CLOSE` keeps its message, one per function.
- `wire/src/mfpc.rs`: major 3; `read_section_table`'s message is version-neutral (`this package was
  built for another package format version and must be rebuilt`). `mfp_craft.py` writes major 3 and
  walks 40-byte entries.
- Specs: `package/01`, `02`, `07` (fields gone), `09` (the "Relationship to the function-table cleanup
  fields" section replaced by "Derived secondary-close audit"), language §15 (the "compiled cleanup
  metadata" sentence removed), `tooling/04`, `07`, `08`, `architecture/05`.
- Filed bug-2010 for the other bytecode-era fields (`registerCount`/register table,
  `codeOffset`/`codeLength`, `sourceMap`), not removed.

RED -> GREEN: `cargo test --bin mfb -- package_findings_derive_secondary_close` failed before the fix
(`left: 0 right: 1`: no note for a package whose `touch` binds an `fs.File`), passes after (and a
`process.Process` binding, whose close cannot fail, gives none).

### Rebuilt `.mfp` files (all 163 tracked; `git ls-files '*.mfp'`, every one now MFPC major 3)

- `bash scripts/sync-package-mfp.sh target/release/mfb` (release compiler of this tree): every copy
  of every buildable package under `tools/thread-package-sources`, `tools/link-package-sources` and
  `tests/**` (consumer `packages/<name>.mfp` and fixture `golden/<name>.mfp`); 148 files. A second run
  changes no tracked file (it rewrites two untracked `tests/rt-behavior/general/*/build/packages/
  enum_pkg_tiny.mfp` build leftovers, which flip between two same-named sources).
- `python3 tools/security-package-sources/<pkg>/generate.py target/release/mfb` for `pkg-01` ...
  `pkg-08` (10 files; `pkg-01` needs the `cryptography` module, run from a venv; its printed identKey
  equals the one pinned in its `project.json`).
- `packages/libsnd` built with libsnd 1.5.0's manifest (`git show b4114b039^:packages/libsnd/project.json`,
  `config` -> `options`), copied to `repository/tests/fixtures/libsnd.mfp`,
  `tests/rt-behavior/native/libsnd-load-sound-rt/packages/libsnd.mfp`,
  `tests/rt-behavior/native/libsnd-playback-rt/packages/libsnd.mfp`; `packages/sqlite3` built with
  `git show f8eb67b0b^:packages/sqlite3/project.json`, copied to
  `tests/rt-behavior/native/native-link-import-sqlite-rt/packages/sqlite3.mfp` (as `db6a86d343` did).
  Proof each is the same package: `pkg info` of the old file (main's compiler) vs the new (this tree)
  differs only in the path, the hashes/length, the removed `cleanups:` line and the new audit section.
- The frozen `tests/syntax/packages/package-retired-sub-export-invalid/packages/package_simple.mfp`
  was NOT rebuilt (it must keep an export of kind 2): its function table was rewritten in place to the
  v3 layout by the one-off below (`mfp-frozen.txt` records it). `test-accept ... package-retired-sub-
  export-invalid` -> passed: it still fails with `exports a callable of a retired kind (export kind 2)`.

```python
"""bug-856 one-off: rewrite a frozen MFPC-2 package into the MFPC-3 layout,
changing nothing else: drop each FUNCTION_TABLE entry's cleanupCount u32 +
cleanupOffset u64 (offset 40..52 of the 52-byte v2 entry; every cleanup table
is empty, asserted) and stamp major 3. The outer container's packageBinaryHash
and binaryReprLength are recomputed by mfp_craft's serializer."""
import sys
sys.path.insert(0, sys.argv[1])
import mfp_craft as m

path = sys.argv[2]
data = open(path, "rb").read()
container = m.parse_mfp(data)
mfpc = m.parse_mfpc(container.binary_repr)
table = bytes(mfpc.get(m.SECTION_FUNCTION_TABLE))
count = m._read_u32(table, 0)
out = bytearray(table[:4])
off = 4
for _ in range(count):
    param_count = m._read_u32(table, off + 8)
    register_count = m._read_u32(table, off + 16)
    cleanup_count = m._read_u32(table, off + 40)
    assert cleanup_count == 0, cleanup_count
    assert m._read_u64(table, off + 44) == 0
    out += table[off:off + 40]
    tail = 52 + param_count * 16 + register_count * 8
    out += table[off + 52:off + tail]
    off += tail
assert off == len(table), (off, len(table))
mfpc.set(m.SECTION_FUNCTION_TABLE, bytes(out))
container.binary_repr = mfpc.to_bytes()
open(path, "wb").write(container.to_bytes())
print(f"rewrote {path}: {count} function(s), {len(table)} -> {len(out)} table bytes")
```
(run: `python3 -I /tmp/frozen_v2_to_v3.py tools/security-package-sources <that .mfp>`)

### Expected golden moves (not regenerated)

`bash scripts/test-accept.sh target/release/mfb $(mktemp -d)` over `syntax/{packages,security,native,
resources,astrings,threads}/*`, `rt-behavior/{native,threads,trap,project,security}/*`,
`rt-error/threads/*`, `byte-identity/resource-xfer-slots` -> 381 ran, exactly 12 mismatches, all
`.info` goldens: `syntax/packages/{package-cleanup-audit,package-comparable-types,package-private-
overload-export,package-record-comparable,package-shape,package-simple,package-state-audit,
package-trap-builtin,package-workers}`, `syntax/native/native-resource-state-export-valid`,
`syntax/resources/native-resource-link-valid`, `syntax/astrings/roundtrip-package`. In each: the
package binary hash, content hash and binary-representation length (the function table is 12 bytes a
function shorter), `cleanups: 0` removed, `Resource Cleanups:` -> `Resource Close Audit:`; the body is
`<none>` in all but `package_cleanup_audit.info`, which gains `firstLine` / `audit: records secondary
close failure` (its `firstLine` binds an `fs::File`). No `.audit` golden carries a `cleanups` field
(`grep -l cleanups` over `find tests -name '*.audit*'` is empty).

Tests run: the RED->GREEN test by name; `cargo test --bin mfb -- binary_repr:: audit:: cli::pkg
manifest::package` (442 passed); `bash scripts/test-fast.sh --accept package-retired-sub-export-invalid`
-> `test-fast: ok` (workspace libs include `repository`, whose test containers now stamp
`MFPC_MAJOR_VERSION` instead of a literal 2, and `wire`'s frozen-constant test, now 3). Two earlier
test-fast runs were red on what this fix had to change: the repository/wire containers with a literal
major 2, the `no_type_strings` ratchet (a `ParameterType::declared` site, removed), and the
resource-table-unreadable test (fixed by the separate reader above). Not run: integration test binaries
that load committed `.mfp` files directly (for example `tests/net/rt_tls_listener_thread_transfer.rs`);
the full tier is the coordinator's.

## Follow-up (bug-staging-43, agent C): the three `cli_repo_*` reds at f9945411b3

Not a reader of the old layout: every registry reader already shares `mfb_wire::mfpc` (`read_section_table`,
`MFPC_MAJOR_VERSION` 3), and none reads `FUNCTION_TABLE`. The full suite's reused target dir held a
`release/mfb-repo` from 2026-10-17, built before MFPC 3, and `tests/common/mod.rs:repo_exe()` skipped the
build because the file existed; that server refused every v3 container, so each published ABI index read as
empty. `repo_exe()` now always asks Cargo, like `mfb_exe()` (commit `13c69aa352`). No golden moves.
