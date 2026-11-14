# bug-1689: `mfb test` (and `mfb build -q`) print each source dependency's `Wrote package to ./build/packages/<dep>.mfp` and `uses <dep> - [Unsigned]` on stdout, ahead of the pass/fail tree, although §22 says `mfb test` "builds quietly"

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (output contract; build chatter mixed into the test report stream)

Status: Open
Regression Test: (proposed) `tests/cli/test_quiet_with_source_dependency` — `mfb test` on an executable with a `file:` package dependency prints only the tree and summary on stdout; `mfb build -q` prints only `Wrote executable to …`
Found by: bug hunt 2026-11-11 (g5)

For an executable project with a source package dependency (`"source":
"file:packages/k1"`), `mfb test` prints two build lines on **stdout** before the tree.
`Wrote package to ./build/packages/k1.mfp` comes from compiling the dependency, and
`uses k1 - [Unsigned]` from the trust classification:

```
Wrote package to ./build/packages/k1.mfp
uses k1 - [Unsigned]
* app
  * [P] uses pkg
```

§22 says that without `-v` "mfb test builds quietly". The plan-36 comment in
`parse_test_options` says the same: "`mfb test`'s user-facing output is the pass/fail
tree … Stay quiet by default … so the pass/fail tree on stdout is unchanged". Tooling
that parses the stdout tree (or a `.testrun`-style golden) sees extra lines that depend
on the dependency graph. `mfb build -q` ("Print only the artifact line and any
diagnostics") prints the same two lines before `Wrote executable to ./build/e1.out`.
The host `mfb test` also writes `build/packages/k1.mfp` into the project's `build/`
directory, although the host test path is documented in `src/cli/build/mod.rs` as
"nothing is ever left in the project directory".

**Correct behavior:** under plain `mfb test` (and `mfb build -q`) the per-dependency
`Wrote package` and `uses … - [state]` lines are not printed. `-v` (or a non-quiet
`mfb build`) may print them, on stderr for `mfb test`. A trust problem that refuses the
build is still reported as a diagnostic (it already is, independent of `announce`).

References:

- `mfb spec language test-framework` "Running": "-v/--verbose adds the ordinary verbose
  build reporting … those lines go to stderr, so the tree above and the exit status are
  unchanged. Without it, mfb test builds quietly."
- `mfb build --help`: "-q, --quiet  Print only the artifact line and any diagnostics".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```
mfb init-pkg k1            # src/lib.mfb: EXPORT FUNC answer() AS Integer / RETURN 42
mfb init e1 && mkdir e1/packages && cp -r k1 e1/packages/k1
# e1/project.json: "packages": [{"name":"k1","version":"=0.1.0",
#   "source":"file:packages/k1","direct":true,"requiredBy":[]}]
```

`e1/src/main.mfb`:

```basic
IMPORT io
IMPORT k1
FUNC main() AS Nothing
  io::print(toString(k1::answer()))
END FUNC
TESTING
  TGROUP "app"
    TCASE "uses pkg"
      expectInteger(k1::answer(), 42)
    END TCASE
  END TGROUP
END TESTING
```

```
$ cd e1 && mfb test . 2>/dev/null
Wrote package to ./build/packages/k1.mfp
uses k1 - [Unsigned]
* app
  * [P] uses pkg

Tests: 1  Pass: 1  Fail: 0
$ mfb build -q . 2>/dev/null
Wrote package to ./build/packages/k1.mfp
uses k1 - [Unsigned]
Wrote executable to ./build/e1.out
```

(Observed with a second `expectNTrap` case as well; the tree lines are as for any
suite.) Expected: stdout of `mfb test` starts at `* app`; `mfb build -q` prints only
`Wrote executable to ./build/e1.out`.

## Root Cause

`src/cli/build/options.rs:parse_test_options` sets `announce: true` (as
`parse_build_options` does whatever `-q` says). `announce` gates
`src/cli/build/packages.rs:verify_and_report_packages`'s `println!("uses {name} -
[{}]", …)` and the dependency build's `println!("Wrote package to {}", …)` in
`src/cli/build/mod.rs` (passed through `src/cli/build/source_packages.rs`). Neither
looks at `verbosity`.

## Goal

- The two commands above print exactly the Expected output.

### Non-goals (must NOT change)

- Default (non-`-q`) `mfb build` output, which goldens pin (e.g.
  `tests/rt-behavior/generics/template-in-later-file-import-alias-rt/golden/build.log`).
- Refusal diagnostics (`PACKAGE_UNSIGNED_REMOTE`, `PACKAGE_PIN_MISMATCH`).

## Blast Radius

- `parse_test_options` / `parse_build_options` `announce` derivation — fixed here.
- Goldens of `mfb test` runs with a source dependency (`.testrun`), if any, shift by
  the two removed lines. Grep `uses .* - \[` under `tests/**/golden` with a test-mode
  command before re-baselining.

## Fix Design

Derive `announce` from verbosity: false for `mfb test` unless `-v`, false for
`mfb build -q`. Optionally route the test-mode announcements to stderr when `-v` is
given.
