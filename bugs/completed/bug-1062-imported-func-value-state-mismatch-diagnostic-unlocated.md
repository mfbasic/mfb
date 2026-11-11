# bug-1062: `TYPE_STATE_MISMATCH` for a bare file given to an imported FUNC value has no file and line

## Cause (coordinator, bug-staging-42)

**Rule:** every diagnostic carries the location it has; the merged-package check's rendering keeps file and line.
**Where:** `verify::check` (`src/ir/verify/mod.rs`), reached from `merge_packages` (`src/target/shared/nir/lower.rs`),
returns `format!("{}: {}", rule, detail)` and drops the diagnostic's `file`/`line`. The source path can't judge
`j(f)` because `source_external_signatures` (`src/cli/build/front_end.rs`) hands lowering only imported functions
that return an imported resource; its comment forbids handing every signature (thread-return-union test).
**Fix changes:** `check()` reports through the normal located diagnostic rendering (`file:line: rule: detail`).
Changing which imported signatures the source path sees is NOT in scope (the front_end comment's contract);
if the location is not present on the diagnostic at merge time, STOP and report.
**Deletes:** the ad-hoc `format!` rendering.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Diagnostics

Status: Fixed (bug-staging-42, bs42-agent-b)
Regression Test: tests/syntax/resources/imported-func-value-state-located-invalid (source dependency, `.run` marker so the native build runs the merged gate; golden build.log); unit test `ir::verify::tests::members_captures_unions_and_operators::the_merged_gate_names_the_file_and_line`

`LET j = stpkg::bump`, where the imported `bump` takes `fs::File STATE Cur`, then `j(f)` with a bare `f`, is correctly refused, but the diagnostic carries no location. The same call through a reference to a FUNC of the project is located (`main.mfb:15`, bug-1054's fixture).

**Correct behavior:** the diagnostic names `src/main.mfb:7`, the line of `j(f)`.

## Failing Reproduction

Measured 2026-10-11 on macOS aarch64 with main's compiler (`/tmp/main-dbg-target/release/mfb`, main at b6bf0327b) and with the batch 22 staging compiler (8592e4505): `mfb build -q --debug`, run with `N=<n>`, reading the `arena.0.*` counters the program prints to stderr at exit (`N=<n> SRC=<dir> /tmp/bs22/bin/probe.sh <mfb> <name>`). `/tmp/g933/data.txt` is a 6-byte file ("hello\n"). The result is the same on both compilers unless a line says otherwise.

`cd /tmp/bs22-agent-b/pk && <mfb> build -q .` prints, with no file and line:

```
error: TYPE_STATE_MISMATCH: Argument 1 for `j` is declared `STATE stpkg.Cur` but carries no STATE; a parameter cannot attach one — declare `STATE stpkg.Cur` on the owning binding.
```

`project.json`:

```
{ "name": "pk", "version": "0.1.0", "mfb": "1.0", "kind": "executable",
  "sources": [{ "root": "src", "role": "main", "include": ["**/*.mfb"] }],
  "packages": [ { "name": "stpkg", "version": "=0.1.0", "source": "file:packages/stpkg", "direct": true, "requiredBy": [] } ],
  "entry": "main", "targets": ["native"] }
```

`src/main.mfb`:

```
IMPORT io
IMPORT fs
IMPORT stpkg
FUNC main AS Integer
  LET j = stpkg::bump
  RES f AS fs::File = fs::createTempFile()
  io::print(toString(j(f)))
  RETURN 0
END FUNC
```

`packages/stpkg/src/lib.mfb (a `kind: package` project named `stpkg`, version 0.1.0)`:

```
IMPORT fs
EXPORT TYPE Cur
  n AS Integer
END TYPE
EXPORT FUNC bump(x AS fs::File STATE Cur) AS Integer
  x.state.n = x.state.n + 1
  RETURN x.state.n
END FUNC
```

## What is known

Not traced.

Found during batch 22 (reported by bs22-agent-b, reproduced by the coordinator).

## Fix (bug-staging-42)

The location is on the diagnostic at merge time (measured: the probe above now prints
`error: src/main.mfb:7: TYPE_STATE_MISMATCH: Argument 1 for `j` …`). `verify::check`
(`src/ir/verify/mod.rs`) renders the failing diagnostic through
`Diagnostic::located_message` — `file:line: rule: detail`; `file: rule: detail` for line
0; the old `rule: detail` only when the diagnostic carries no file — instead of the
ad-hoc `format!("{}: {}", rule, detail)`, which is deleted. Which imported signatures the
source path sees (`source_external_signatures`) is unchanged.

Expected golden moves: none. Only three goldens carry a merged-gate line
(`grep -rhE "^error: [A-Z][A-Z0-9_]+: " tests`): `tests/syntax/security/pkg-02-type-confusion`,
`pkg-02b-computed-confusion` and `pkg-02c-operator-confusion`. Their crafted package IR
carries no file, so rebuilding each with this compiler (`mfb build <fixture>` in a /tmp
copy) prints the same `error: RULE: detail` line as the golden.

One existing test line was corrected (proof per AGENTS.md "Never edit a test to pass"):
`ir::verify::tests::module_init_thread_start::a_package_callee_is_named_as_its_author_spells_it`
asserted `detail.starts_with(RULE)` on `check`'s error. (1) Written in cd8173a12e (bug-1155)
to pin that the module-init thread rule names a package callee `spawner::spawn`; (2) the
`starts_with` line only pins which rule fired; (3) no other test or spec reads it; (4) it
pins the unlocated `rule: detail` rendering this bug's cause note names as the defect (the
test binding carries file `src/main.mfb`, line 0). Only that line changed, to
`starts_with("src/main.mfb: TYPE_MODULE_INIT_STARTS_THREAD: ")`; the callee-name assertion
is untouched.
