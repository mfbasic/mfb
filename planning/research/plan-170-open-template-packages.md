# plan-170 research: open user templates across package boundaries

Last updated: 2026-11-11
Plan: `planning/plan-170-open-template-package-spike.md` (archived to `planning/completed/` on landing)
Status: research record. **Nothing here is implemented.** Every "proposal", "candidate" or
"would" below is a design option, not current behavior. The current contract is
`./mfb spec language templates` §"Current package limitation".

Provenance of every measurement: compiler built from this worktree at `1c9ad0cfab`
(`cargo build --bin mfb`, dev profile; `mfb --version` → `MFBasic Compiler 0.1.0`, Local
Development), host `Darwin arm64` (macOS AArch64), Python 3.14.5. Executables are built at the
default `-O1`. `--ir`/`--nir` inspections use `-O0`, so inlining cannot hide a symbol.
`MFB_HOME` points into the scratch root, so no developer key store or registry takes part.

Replay: extract Appendix A and run it. The extraction command is under the appendix
heading. `python3 /tmp/mfb-template-spike-replay.py target/debug/mfb` → exit 0,
`115/115 checks passed`, in 69.1 s wall time (`time` of the final run; the builds run one after another, and an earlier run on the same host took 24.8 s). `MFB_SPIKE_VERBOSE=1`
prints every command with its exit status and output, with `$ROOT` in place of the
scratch path. Appendix B quotes from that transcript.

## Scope

Question: can an ordinary package publish a template (`FUNC f OF T`, `TYPE Box OF T`,
`UNION Opt OF T`) that an importer specializes over a type only the importer declares? If
not, where is the information lost, and which representation should a future design
investigate?

In scope: today's behavior, measured by probes; the compiler information flow from parse
to native merge; a comparison of five candidate approaches against the plan's §5
criteria; risks; a recommendation and the experiments it needs.

Out of scope (plan §1 non-goals): any compiler, format, manifest, registry or golden
change. No source injection, template serialization, specialization cache or new export
syntax. Two compiler defects were found and filed instead of fixed: bug-1492 and
bug-1493 (see Probe Results).

## Baseline

What the documentation says today, and what the probes show:

| Claim | Source | Measured |
|---|---|---|
| An ordinary library cannot export an open template, and a source dependency is compiled to `.mfp` before its importer. | `./mfb spec language templates` §"Current package limitation" | Holds (probes B, C, E). |
| Template bodies resolve names in their declaring file: its `IMPORT` aliases, `PRIVATE` functions, bindings and types. | same, ¶"A template is written in one file" | Holds within one compilation (probe F). |
| Concrete wrappers are the way to publish a template-backed API. | same, §"Publishing a concrete template-backed API" | Holds (probe D). |
| The type table has no open-template declaration; it holds only concrete instantiations. | `./mfb spec package type-table` (kinds 1–13) | Holds (pkg info of B, E, E2). |
| *Not documented:* `EXPORT` on a template exports the closed instantiations the package itself made (`identity$Integer`, `Box$Integer`). | — | Measured (B2, B3, E2). Two of them form a callable imported overload set (B3). One alone is not callable (bug-1493). Without `EXPORT` on `TYPE Box OF T`, `EXPORT FUNC boxInt(...) AS Box OF Integer` fails with `EXPORT_NAMES_NON_EXPORTED_TYPE` (contrast run in Appendix B.6). So `EXPORT` on a type template is load-bearing for its closed instantiations. |
| *Not documented:* the uninstantiated template body is name-resolved at the definition site but type-checked only when instantiated. | — | Measured (F3, F4). |

## Probe Results

Labels are the replay script's `check` labels. "Measured" means the script asserts the
exit status, stdout and diagnostic text. "Source trace" means the answer comes from reading
the named symbol.

| Case (plan §4) | Probe | Result | Kind |
|---|---|---|---|
| Same-compilation control | A | Local `identity OF T` over the application's `Item` builds, runs and prints `42`. The concrete symbol in `--ir` is `identity$Item` (only that one). | Measured |
| Source dependency | B | Producer `genericlib` (`EXPORT FUNC identity OF T` + `EXPORT FUNC answer`) builds with **exit 0 and no diagnostic**. Its `.mfp` exports only `FUNC answer`. Consumer: exit 1, `main.mfb:10 error[2-201-0011 SYMBOL_UNKNOWN_IDENTIFIER]` "Package `genericlib` does not export `identity`.", raised by the resolver at the call. The cached `build/packages/genericlib.mfp` written by the importer's build lists the same exports. | Measured |
| (added) EXPORT template + own instantiations | B2, B3 | One in-package call `identity(5)` → exports `useIt`, `identity$Integer`. The importer's `instone::identity(3)` gives exit 1 with only `TYPE_UNKNOWN_VALUE` (**bug-1493**). Two in-package calls → `identity$Integer`, `identity$String`. The importer's `insttwo::identity(3)` / `("text")` builds and prints `3`/`text`. The importer's `insttwo::identity(Item[1])` gives exit 1 with only `TYPE_UNKNOWN_VALUE` (**bug-1492**, which also reproduces with plain overloads). | Measured |
| Installed artifact | C | The exact `.mfp` from B, copied to `packages/genericlib.mfp` after the library source is deleted: the consumer gets the identical diagnostic. `mfb pkg info` shows the identical export list, `FUNC answer`. Source and installed forms expose the same interface. | Measured |
| Concrete wrapper | D | `PRIVATE identity OF T` + `EXPORT identityInteger/identityString`: the importer prints `42` and `wrapped`. Exports are only the two wrappers. | Measured |
| Open TYPE / UNION | E, E2 | Local `Box OF Item` and `Opt OF Item` (record + union template) print `5`, `some 6`. Package `typelib` with `EXPORT TYPE Box OF T`, `EXPORT TYPE Some OF T`, `EXPORT UNION Opt OF T` builds with exit 0. It exports only `FUNC answer` and the concrete `TYPE None`. **Type-name availability:** `typelib::Box OF Integer` (a closed argument) and `typelib::Box OF Item` both fail with `SYMBOL_UNKNOWN_TYPE` "Type `typelib.Box OF Integer` is not a built-in or top-level project type". **Constructor resolution:** `typelib::Box[...]` → "Package `typelib` does not export `Box`", and `typelib::Some[...]` → "does not export `Some`". **Signature serialization (E2):** `EXPORT FUNC boxInt(v AS Integer) AS Box OF Integer` exports `TYPE Box$Integer`. The importer can use it by inference (`LET b = closedlib::boxInt(3)`, `b.inner` → `3`) but cannot spell it: `LET b AS closedlib::Box OF Integer` gives `SYMBOL_UNKNOWN_TYPE`. | Measured |
| Declaration environment | F, F2, F3, F4 | Two-file project, where `a_lib.mfb` declares `IMPORT strings AS s`, `PRIVATE LET PREFIX`, `PRIVATE FUNC decorate` and `FUNC tagged OF T(value AS T, width AS Integer = 3)`, and `main.mfb` declares its own `PRIVATE decorate` returning `"WRONG"`. Output: `TAG:3:42`, `TAG:9:x`. The body binds to the declaring file's private helper, global and alias, and the default `3` is applied at the call. `--ir` shows `tagged$Integer`, `tagged$String`, two distinct `#<hash>$decorate` and one `#<hash>$PREFIX`. Package form (F2): the producer builds with exit 0. The package keeps the private global `LET #39e5507f10a7e790$PREFIX AS String` (visibility private) but drops `tagged`. So inventory: a template's private helpers and globals reach the package **only if some concrete code there uses them**. F3: an uninstantiated body naming `undefinedThing` fails at the definition site in both exe and pkg (`SYMBOL_UNKNOWN_IDENTIFIER`). F4: an uninstantiated body `RETURN "not an integer"` in a `... AS Integer` template builds with **exit 0** in both. Instantiating it (`broken(1)`) fails with `main.mfb:2 TYPE_RETURN_MISMATCH`. Package-qualified calls inside a body (`s::upper`) resolve through the declaring file's alias. | Measured |
| Identity and repetition | G, G2 | One local template instantiated for the app's `Item` (two sites) and for `otherpkg::Item` (two sites, in two files) prints `1 2 3` / `4`. `--ir` holds exactly `identity$Item` and `identity$otherpkg$Item`, so the owner is part of the specialization key, and repeated sites dedupe within one compilation. G2: two packages each instantiate a private `identity` for Integer and both run (`101 202`). `-O0 --nir` holds two copies, `38feab7d4bab33ec.dupa.#39e5507f10a7e790$identity$Integer` and `d7d3f453c7f8c862.dupb.#39e5507f10a7e790$identity$Integer`. The merge prefix keeps them apart. **The file-scope private hash is identical** in both packages (`#39e5507f10a7e790`, the hash of the path `src/lib.mfb`). | Measured |
| Built-in comparator | H | `collections::sortBy(items, LAMBDA(a AS Item) -> a.value)` over the importer's `Item` prints `123`, and `collections::contains(items, Item[2])` prints `TRUE`. `--ir` names the instance `#collections_sortBy$Item$Integer`. The compiler-only `#` sigil marks it as the injected collections body instantiated in the importer's compilation. Why it works: source trace in Information Flow, rows 3 and 7. | Measured + source trace |

Filed defects (reproductions in their documents; the replay script asserts today's
behavior, so these assertions flip when the bugs are fixed):

- `bugs/bug-1492-imported-overload-no-match-reports-only-unknown-value.md`: a call that no
  member of an imported overload set accepts reports only `TYPE_UNKNOWN_VALUE`. The spec
  promises the call rule's `TYPE_CALL_ARGUMENT_MISMATCH` (`./mfb spec architecture
  monomorphization`, "No survivor").
- `bugs/bug-1493-lone-exported-template-instantiation-not-callable.md`: a lone exported
  instantiation is not callable (`imported_overload_set` requires ≥2), while two work (B3).

Not filed as defects: these follow from the documented "no open template export"
contract, and the report treats them as design questions (Risks R6, R7):

- `EXPORT` on a template is silently accepted when no instantiation is exported (B, E).
- An importer cannot spell an exported closed instantiation (E2).

## Information Flow

Template declarations traced from source to native merge. "Earliest loss point" is the
first stage after which an open template can no longer be recovered by a later stage.

| # | Stage (symbol) | Information entering | Information leaving | Loss |
|---|---|---|---|---|
| 1 | Parse: `src/ast/items.rs:parse_template_params` | Source text | AST `TYPE`/`UNION`/`FUNC` items carrying `template_params` and visibility (`EXPORT` included) | none |
| 2 | `src/ast/scope_privates.rs:scope_privates` (with `src/internal_name.rs:file_scope_hash`) | AST of this compilation's files | Each `PRIVATE` top-level renamed `#<FNV-1a(project-relative path)>$name`, and its in-file references rewritten. The hash input is **only the relative path**: no package identity (G2, F2 show `#39e5507f10a7e790` for `src/lib.mfb` in three packages). The collision guard reports only *different* paths with one hash. | none, but an identity hazard for any design that brings two packages' source into one compilation (R3) |
| 3 | `src/ast/manifest.rs:parse_project` → `src/codegen/builtins/collections/mod.rs:augmented_project` (→ `registry::inject_late_pass`) | AST + `IMPORT collections` | The collections generic source is added as an `internal` file before resolution. This is the built-in precedent: compiler-owned source enters the importer's compilation | none (built-ins only) |
| 4 | `src/resolver/mod.rs:resolve_project` (pre-monomorph) | AST, and each import's `.mfp` read by `src/resolver/packages.rs:install_package_type_names` | Definition-site **name** checks of every body, including uninstantiated templates (F3). For an import: the visible surface is the `.mfp`'s exported type names, function names and **the base of each mangled export** (`identity` from `identity$Integer`). `src/resolver/resolution/types.rs` refuses other `pkg::x` names ("does not export", B/C/E) | The importer never sees a package's templates: they are absent from the `.mfp` (row 9) |
| 5 | `src/resolver/mod.rs:augment_project` | AST | Built-in companions (`http`, `tls`, `net`, registry packages) injected as `internal` files | none |
| 6 | `src/hir/mod.rs:elaborate` | Augmented AST | Generic HIR; templates still carry `template_params` | none |
| 7 | `src/monomorph/mod.rs:monomorphize_project`: `Monomorphizer::new` / `run` / `instantiate_function` / `instantiate_type` / `into_project` (`src/monomorph/lower/`) | Generic HIR of **this compilation only**, plus the imported packages' concrete export signatures (`src/monomorph/helpers.rs:collect_imported_functions`, `collect_imported_records`, `collect_imported_enums`) | `new` splits `type_templates`/`function_templates` from concrete items. `run` lowers from concrete roots only. Instantiations are keyed by template + concrete type args, with owner-qualified args (`identity$otherpkg$Item`, G). They are bounded by `MAX_TEMPLATE_INSTANTIATION_DEPTH` (256) and `MAX_TOTAL_INSTANTIATIONS` (4096), collision-suffixed through `concrete_symbol_keys` (bug-226), and hosted in the declaring file (bug-911). **Type checks of a template body happen here and only per instantiation** (F4). `into_project` emits no template item at all: the `HirItem::Type`/`Function` arms match only `template_params.is_empty()`, and the rest fall to `_ => {}` | **Earliest loss point.** After `into_project`, an open template and every private helper only it used are gone. Only instantiations reached from this compilation's own concrete roots survive. In F2, `tagged` is dropped, while its private helper `decorate` and global `PREFIX` stay in the package as unexported code: `run` lowers every concrete function, and `into_project` always emits a `HirItem::Binding` |
| 8 | `src/resolver/mod.rs:resolve_augmented`, IR lowering, `src/ir/shape/mod.rs:export_names_non_exported_type_diagnostics`, `ir::verify` | Concrete HIR | Concrete IR. Export-surface rules see `Box$Integer`, never `Box OF T` (E2 contrast) | — (already lost) |
| 9 | `src/binary_repr/writer/mod.rs:lower_package_project` / `lower_project_with_external_functions` | Concrete IR | `.mfp`: `TYPE_TABLE` kinds 1–13, all concrete; `EXPORT_TABLE` with callable kind `1` only (kind `2` is reserved and rejected, `decode_callable_export_kind`); exported types listed only in `ABI_INDEX` (kinds 3/4/5), each export carrying a structural `sigHash` (`src/binary_repr/sections/mod.rs:function_sig_hash` / `type_sig_hash`); `IR` (`MFBR` v6); `GLOBAL_TABLE`. No section, kind or flag can carry an open declaration | Format has no carrier |
| 10 | Importer: `src/cli/build/source_packages.rs:build_source_dependencies` → `build_source_dependency` → `build_project` | A dependency declared by directory | A `.mfp` in `build/packages/` before the importer's own front end starts. The source form therefore goes through rows 1–9 in the dependency's own compilation (B's cached `.mfp` = producer's) | Source deps inherit the `.mfp` loss by construction |
| 11 | Native merge: `src/target/shared/nir/lower.rs:merge_packages` | Executable IR + each `.mfp`'s IR | Package symbols prefixed `<identity-hash>.<pkg>.` (G2). `LinkOnceIndex` dedupes only built-in entries (bug-1094), so identical user instantiations in two packages stay two copies | — |

Why the built-in comparator (H) works: the collections generic **source** enters the
importer's compilation at row 3, so row 7 sees `sortBy`'s template next to the importer's
`Item` and instantiates it there. Ordinary packages enter only at row 4 (export names) and
row 7 (concrete signatures). The privileges the injected file holds are listed under
Candidate Comparison, *Trust boundary*.

## Candidate Comparison

(Phase 2.)

## Risks

(Phase 2.)

## Recommendation

(Phase 3.)

## Follow-up

(Phase 3.)

## Appendix A — replay script

Extract it with:

```
python3 -c "import re;t=open('planning/research/plan-170-open-template-packages.md').read();open('/tmp/mfb-template-spike-replay.py','w').write(re.search(r'<!-- replay-script -->\n\x60\x60\x60python\n(.*?)\x60\x60\x60\n',t,re.S).group(1))"
python3 /tmp/mfb-template-spike-replay.py target/debug/mfb
```

<!-- replay-script -->
```python
#!/usr/bin/env python3
"""plan-170 replay: open user templates across package boundaries.

Usage: python3 /tmp/mfb-template-spike-replay.py <path-to-mfb>

Creates fresh temporary projects (under a new mkdtemp directory), builds and
runs each probe, and asserts every exit status, runtime value, emitted symbol
and diagnostic recorded in planning/research/plan-170-open-template-packages.md.
Exits 0 only when every assertion holds. MFB_HOME points into the scratch
directory, so the developer's key store and registry auth never take part.
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

MFB = os.path.abspath(sys.argv[1])
ROOT = tempfile.mkdtemp(prefix="mfb-template-spike-")
ENV = dict(os.environ, MFB_HOME=os.path.join(ROOT, "home"))
FAILURES = []
RESULTS = []

ITEM = "TYPE Item\n  value AS Integer\nEND TYPE\n"


def project(dir_, name, kind, files, packages=()):
    """Write ROOT/dir_ as a project; `packages` are manifest dependency entries."""
    path = os.path.join(ROOT, dir_)
    os.makedirs(os.path.join(path, "src"), exist_ok=True)
    manifest = {
        "name": name, "version": "0.1.0", "mfb": "1.0", "kind": kind,
        "description": "plan-170 spike probe",
        "sources": [{"root": "src", "role": "main", "include": ["**/*.mfb"]}],
        "packages": list(packages),
    }
    if kind == "executable":
        manifest["entry"] = "main"
    with open(os.path.join(path, "project.json"), "w") as f:
        json.dump(manifest, f, indent=2)
    for fname, text in files.items():
        with open(os.path.join(path, "src", fname), "w") as f:
            f.write(text)
    return path


def dep(name):
    """A direct source dependency on sibling directory ../<name>; nothing else
    requires it, so `direct: true` and an empty `requiredBy` are the correct
    closure fields (spec tooling project-manifest, Dependency Entries)."""
    return {"name": name, "version": "=0.1.0", "source": f"file:../{name}",
            "direct": True, "requiredBy": []}


VERBOSE = os.environ.get("MFB_SPIKE_VERBOSE") == "1"


def mfb(*args):
    p = subprocess.run([MFB, *args], capture_output=True, text=True, env=ENV)
    out = p.stdout + p.stderr
    if VERBOSE:
        shown = [a.replace(ROOT, "$ROOT") for a in args]
        print(f"$ mfb {' '.join(shown)}  -> exit {p.returncode}\n{out.replace(ROOT, '$ROOT')}")
    return p.returncode, out


def check(label, cond, detail):
    RESULTS.append((label, bool(cond)))
    if not cond:
        FAILURES.append(f"{label}: {detail}")


def build(label, path, expect_exit, contains=()):
    code, out = mfb("build", path)
    check(f"{label} exit", code == expect_exit, f"exit {code}, wanted {expect_exit}\n{out}")
    for needle in contains:
        check(f"{label} contains {needle!r}", needle in out, f"missing {needle!r}\n{out}")
    return out


def run(label, build_out, expect_stdout):
    exe = next((l.split("Wrote executable to ", 1)[1].strip()
                for l in build_out.splitlines() if "Wrote executable to " in l), None)
    check(f"{label} executable", exe is not None, build_out)
    if exe is None:
        return
    p = subprocess.run([exe], capture_output=True, text=True)
    if VERBOSE:
        print(f"$ {exe.replace(ROOT, '$ROOT')}  -> exit {p.returncode}\n{p.stdout}{p.stderr}")
    check(f"{label} run exit", p.returncode == 0, f"exit {p.returncode}\n{p.stdout}{p.stderr}")
    check(f"{label} stdout", p.stdout == expect_stdout, f"got {p.stdout!r}, wanted {expect_stdout!r}")


def exports(label, mfp, expect):
    """The `Exports:` entries `mfb pkg info` lists, in order."""
    code, out = mfb("pkg", "info", mfp)
    check(f"{label} pkg info exit", code == 0, out)
    block = out.split("Exports:", 1)[1].split("Package State:", 1)[0] if "Exports:" in out else ""
    found = [l.strip() for l in block.splitlines() if re.match(r"^  (FUNC|TYPE|LET|MUT) ", l)]
    check(f"{label} exports", found == expect, f"got {found}, wanted {expect}\n{out}")


def ir_names(label, path, pattern):
    code, out = mfb("build", "-O0", "--ir", path)
    check(f"{label} --ir exit", code == 0, out)
    name = os.path.basename(path)
    with open(os.path.join(path, f"{json.load(open(os.path.join(path, 'project.json')))['name']}.ir")) as f:
        return sorted(set(re.findall(pattern, f.read())))


IDENTITY = "FUNC identity OF T(value AS T) AS T\n  RETURN value\nEND FUNC\n"

# --- A. Same-compilation control ------------------------------------------
a = project("local", "local", "executable", {"main.mfb": "IMPORT io\n\n" + ITEM + "\n" + IDENTITY + """
FUNC main() AS Integer
  LET item AS Item = Item[42]
  LET out AS Item = identity(item)
  io::print(toString(out.value))
  RETURN 0
END FUNC
"""})
run("A local", build("A local", a, 0), "42\n")
names = ir_names("A local", a, r'"(identity\$[^"]*)"')
check("A symbol", names == ["identity$Item"], names)

# --- B. Source dependency exporting an open template ----------------------
GENERIC = "EXPORT " + IDENTITY + "\nEXPORT FUNC answer() AS Integer\n  RETURN 7\nEND FUNC\n"
lib = project("genericlib", "genericlib", "package", {"lib.mfb": GENERIC})
build("B producer", lib, 0)       # EXPORT on a template is accepted silently
exports("B producer", os.path.join(lib, "genericlib.mfp"), ["FUNC answer"])
APP = "IMPORT io\nIMPORT genericlib\n\n" + ITEM + """
FUNC main() AS Integer
  LET item AS Item = Item[42]
  LET out AS Item = genericlib::identity(item)
  io::print(toString(out.value))
  RETURN 0
END FUNC
"""
NOT_EXPORTED = ["SYMBOL_UNKNOWN_IDENTIFIER", "Package `genericlib` does not export `identity`.",
                "main.mfb:10"]
b = project("app", "app", "executable", {"main.mfb": APP}, [dep("genericlib")])
build("B consumer", b, 1, NOT_EXPORTED)
exports("B cached", os.path.join(b, "build", "packages", "genericlib.mfp"), ["FUNC answer"])

# --- B2/B3. EXPORT template + the package's own instantiations ---------------
# B2: one in-package instantiation. Exported as `identity$Integer`, but an
# importer's `identity(3)` types Unknown with no root diagnostic (bug-1492).
ONE = "EXPORT " + IDENTITY + "\nEXPORT FUNC useIt() AS Integer\n  RETURN identity(5)\nEND FUNC\n"
TWO = ONE + "\nEXPORT FUNC useText() AS String\n  RETURN identity(\"a\")\nEND FUNC\n"
for label, src, expect in [("one", ONE, ["FUNC useIt", "FUNC identity$Integer"]),
                           ("two", TWO, ["FUNC useIt", "FUNC useText", "FUNC identity$Integer",
                                         "FUNC identity$String"])]:
    lib_dir = project(f"inst{label}", f"inst{label}", "package", {"lib.mfb": src})
    build(f"B-{label} producer", lib_dir, 0)
    exports(f"B-{label} producer", os.path.join(lib_dir, f"inst{label}.mfp"), expect)
p = project("instone-app", "instoneapp", "executable", {"main.mfb": """IMPORT io
IMPORT instone

FUNC main() AS Integer
  LET n AS Integer = instone::identity(3)
  io::print(toString(n))
  RETURN 0
END FUNC
"""}, [dep("instone")])
build("B2 lone instantiation", p, 1, ["main.mfb:5", "TYPE_UNKNOWN_VALUE",
                                      "Initializer for binding `n` does not have a known type."])
p = project("insttwo-app", "insttwoapp", "executable", {"main.mfb": """IMPORT io
IMPORT insttwo

FUNC main() AS Integer
  LET n AS Integer = insttwo::identity(3)
  io::print(toString(n))
  io::print(insttwo::identity("text"))
  RETURN 0
END FUNC
"""}, [dep("insttwo")])
run("B3 two instantiations", build("B3 two instantiations", p, 0), "3\ntext\n")
p = project("insttwo-item", "insttwoitem", "executable", {"main.mfb": "IMPORT io\nIMPORT insttwo\n\n" + ITEM + """
FUNC main() AS Integer
  LET out AS Item = insttwo::identity(Item[1])
  io::print(toString(out.value))
  RETURN 0
END FUNC
"""}, [dep("insttwo")])
ITEM_VS_SET = build("B3 importer Item vs closed set", p, 1, ["main.mfb:"])

# --- C. Installed artifact (the exact .mfp, no library source) ------------
c = project("installed", "installed", "executable", {"main.mfb": APP}, [dep("genericlib")])
os.makedirs(os.path.join(c, "packages"))
shutil.copy(os.path.join(lib, "genericlib.mfp"), os.path.join(c, "packages", "genericlib.mfp"))
shutil.rmtree(lib)
build("C installed consumer", c, 1, NOT_EXPORTED)
exports("C installed", os.path.join(c, "packages", "genericlib.mfp"), ["FUNC answer"])

# --- D. Concrete wrappers ---------------------------------------------------
wrap = project("wraplib", "wraplib", "package", {"lib.mfb": "PRIVATE " + IDENTITY + """
EXPORT FUNC identityInteger(value AS Integer) AS Integer
  RETURN identity(value)
END FUNC

EXPORT FUNC identityString(value AS String) AS String
  RETURN identity(value)
END FUNC
"""})
d = project("wrapapp", "wrapapp", "executable", {"main.mfb": """IMPORT io
IMPORT wraplib

FUNC main() AS Integer
  io::print(toString(wraplib::identityInteger(41) + 1))
  io::print(wraplib::identityString("wrapped"))
  RETURN 0
END FUNC
"""}, [dep("wraplib")])
run("D wrapper", build("D wrapper", d, 0), "42\nwrapped\n")
exports("D wrapper", os.path.join(d, "build", "packages", "wraplib.mfp"),
        ["FUNC identityInteger", "FUNC identityString"])

# --- E. Open TYPE / UNION ---------------------------------------------------
TEMPLATES = """TYPE Box OF T
  inner AS T
END TYPE

TYPE Some OF T
  value AS T
END TYPE

TYPE None
  value AS Nothing
END TYPE

UNION Opt OF T
  Some OF T
  None
END UNION
"""
e = project("typelocal", "typelocal", "executable", {"main.mfb": "IMPORT io\n\n" + ITEM + TEMPLATES + """
FUNC describe(opt AS Opt OF Item) AS String
  MATCH opt
    CASE Some(s)
      RETURN "some " & toString(s.value.value)
    CASE None(n)
      RETURN "none"
  END MATCH
END FUNC

FUNC main() AS Integer
  LET b AS Box OF Item = Box[Item[5]]
  io::print(toString(b.inner.value))
  LET o AS Opt OF Item = Some[Item[6]]
  io::print(describe(o))
  RETURN 0
END FUNC
"""})
run("E local", build("E local", e, 0), "5\nsome 6\n")

EXPORTED_TEMPLATES = (TEMPLATES.replace("TYPE Box", "EXPORT TYPE Box")
                      .replace("TYPE Some", "EXPORT TYPE Some")
                      .replace("TYPE None", "EXPORT TYPE None")
                      .replace("UNION Opt", "EXPORT UNION Opt"))
tlib = project("typelib", "typelib", "package",
               {"lib.mfb": EXPORTED_TEMPLATES + "\nEXPORT FUNC answer() AS Integer\n  RETURN 1\nEND FUNC\n"})
build("E producer", tlib, 0)
exports("E producer", os.path.join(tlib, "typelib.mfp"), ["FUNC answer", "TYPE None"])
for label, body, expect in [
    ("closed-arg", "  LET b AS typelib::Box OF Integer = typelib::Box[1]\n",
     ["SYMBOL_UNKNOWN_TYPE", "Type `typelib.Box OF Integer` is not a built-in or top-level project type.",
      "Package `typelib` does not export `Box`."]),
    ("importer-arg", "  LET b AS typelib::Box OF Item = typelib::Box[Item[2]]\n",
     ["SYMBOL_UNKNOWN_TYPE", "Type `typelib.Box OF Item` is not a built-in or top-level project type.",
      "Package `typelib` does not export `Box`."]),
    ("union", "  LET o AS typelib::Opt OF Item = typelib::Some[Item[3]]\n",
     ["SYMBOL_UNKNOWN_TYPE", "Type `typelib.Opt OF Item` is not a built-in or top-level project type.",
      "Package `typelib` does not export `Some`."]),
]:
    p = project("typeapp-" + label, "typeapp", "executable",
                {"main.mfb": "IMPORT io\nIMPORT typelib\n\n" + ITEM + "\nFUNC main() AS Integer\n" + body + "  RETURN 0\nEND FUNC\n"},
                [dep("typelib")])
    build(f"E consumer {label}", p, 1, expect)

# --- E2. A closed instantiation in an exported signature ---------------------
clib = project("closedlib", "closedlib", "package", {"lib.mfb": """EXPORT TYPE Box OF T
  inner AS T
END TYPE

EXPORT FUNC boxInt(v AS Integer) AS Box OF Integer
  RETURN Box[v]
END FUNC
"""})
build("E2 producer", clib, 0)
exports("E2 producer", os.path.join(clib, "closedlib.mfp"), ["FUNC boxInt", "TYPE Box$Integer"])
# Contrast: without EXPORT on the template, its closed instantiation cannot be
# named by an exported signature, so EXPORT on a TYPE template is load-bearing.
p = project("closedlib-noexport", "closedlibnoexport", "package", {"lib.mfb": """TYPE Box OF T
  inner AS T
END TYPE

EXPORT FUNC boxInt(v AS Integer) AS Box OF Integer
  RETURN Box[v]
END FUNC
"""})
build("E2 contrast unexported template", p, 1, [
    "lib.mfb:5", "EXPORT_NAMES_NON_EXPORTED_TYPE",
    "EXPORT FUNC `boxInt` names `Box OF Integer` in its return type, but `Box OF Integer` is not exported"])
p = project("closedapp", "closedapp", "executable", {"main.mfb": """IMPORT io
IMPORT closedlib

FUNC main() AS Integer
  LET b = closedlib::boxInt(3)
  io::print(toString(b.inner))
  RETURN 0
END FUNC
"""}, [dep("closedlib")])
run("E2 inferred", build("E2 inferred", p, 0), "3\n")
p = project("closedapp2", "closedapp2", "executable", {"main.mfb": """IMPORT io
IMPORT closedlib

FUNC main() AS Integer
  LET b AS closedlib::Box OF Integer = closedlib::boxInt(3)
  io::print(toString(b.inner))
  RETURN 0
END FUNC
"""}, [dep("closedlib")])
build("E2 spelled", p, 1, ["SYMBOL_UNKNOWN_TYPE",
                           "Type `closedlib.Box OF Integer` is not a built-in or top-level project type."])

# --- F. Declaration environment ----------------------------------------------
LIBFILE = """IMPORT strings AS s

PRIVATE LET PREFIX AS String = "tag"

PRIVATE FUNC decorate(text AS String) AS String
  RETURN s::upper(PREFIX) & ":" & text
END FUNC

FUNC tagged OF T(value AS T, width AS Integer = 3) AS String
  RETURN decorate(toString(width)) & ":" & toString(value)
END FUNC
"""
MAINFILE = """IMPORT io

PRIVATE FUNC decorate(text AS String) AS String
  RETURN "WRONG"
END FUNC

FUNC main() AS Integer
  io::print(tagged(42))
  io::print(tagged("x", 9))
  RETURN 0
END FUNC
"""
f = project("envlocal", "envlocal", "executable", {"a_lib.mfb": LIBFILE, "main.mfb": MAINFILE})
run("F local", build("F local", f, 0), "TAG:3:42\nTAG:9:x\n")
names = ir_names("F local", f, r'"name": "([^"]*(?:tagged|decorate|PREFIX)[^"]*)"')
check("F symbols", [n for n in names if n.startswith("tagged")] == ["tagged$Integer", "tagged$String"], names)
check("F file-scoped privates", sum(1 for n in names if re.match(r"#[0-9a-f]{16}\$decorate$", n)) == 2
      and any(re.match(r"#[0-9a-f]{16}\$PREFIX$", n) for n in names), names)

elib = project("envlib", "envlib", "package",
               {"lib.mfb": LIBFILE.replace("FUNC tagged", "EXPORT FUNC tagged")
                + "\nEXPORT FUNC answer() AS Integer\n  RETURN 1\nEND FUNC\n"})
build("F package producer", elib, 0)
exports("F package producer", os.path.join(elib, "envlib.mfp"), ["FUNC answer"])
code, out = mfb("pkg", "info", os.path.join(elib, "envlib.mfp"))
check("F package keeps private global", re.search(r"LET #[0-9a-f]{16}\$PREFIX AS String", out)
      and "visibility: private" in out, out)

# Definition-site checks on an uninstantiated template
for label, kind, vis in [("exe", "executable", ""), ("pkg", "package", "EXPORT ")]:
    files = {"main.mfb" if kind == "executable" else "lib.mfb":
             vis + "FUNC broken OF T(value AS T) AS Integer\n  RETURN undefinedThing\nEND FUNC\n"
             + ("\nFUNC main() AS Integer\n  RETURN 0\nEND FUNC\n" if kind == "executable"
                else "\nEXPORT FUNC answer() AS Integer\n  RETURN 1\nEND FUNC\n")}
    p = project(f"badname-{label}", f"badname{label}", kind, files)
    build(f"F3 unresolved name ({label})", p, 1,
          ["SYMBOL_UNKNOWN_IDENTIFIER", "Identifier `undefinedThing` is not declared in this scope."])
    files = {k: v.replace("RETURN undefinedThing", 'RETURN "not an integer"') for k, v in files.items()}
    p = project(f"badtype-{label}", f"badtype{label}", kind, files)
    build(f"F4 type error, uninstantiated ({label})", p, 0)
    if kind == "executable":
        files = {k: v.replace("  RETURN 0\nEND FUNC\n", "  RETURN broken(1)\nEND FUNC\n") for k, v in files.items()}
        p = project("badtype-used", "badtypeused", kind, files)
        build("F4 type error, instantiated", p, 1, ["main.mfb:2"])

# --- G. Identity and repetition ----------------------------------------------
project("otherpkg", "otherpkg", "package", {"lib.mfb": """EXPORT TYPE Item
  value AS Integer
END TYPE

EXPORT FUNC make(v AS Integer) AS Item
  RETURN Item[v]
END FUNC
"""})
g = project("identapp", "identapp", "executable", {
    "main.mfb": "IMPORT io\nIMPORT otherpkg\n\n" + ITEM + "\n" + IDENTITY + """
FUNC main() AS Integer
  LET mine AS Item = identity(Item[1])
  LET theirs AS otherpkg::Item = identity(otherpkg::make(2))
  LET again AS Item = identity(Item[3])
  io::print(toString(mine.value) & " " & toString(theirs.value) & " " & toString(again.value))
  io::print(toString(useElsewhere()))
  RETURN 0
END FUNC
""",
    "second.mfb": """IMPORT otherpkg

FUNC useElsewhere() AS Integer
  LET t AS otherpkg::Item = identity(otherpkg::make(4))
  RETURN t.value
END FUNC
"""}, [dep("otherpkg")])
run("G identity", build("G identity", g, 0), "1 2 3\n4\n")
names = ir_names("G identity", g, r'"(identity\$[^"]*)"')
check("G symbols", names == ["identity$Item", "identity$otherpkg$Item"], names)

W = "PRIVATE " + IDENTITY + """
EXPORT FUNC NAME(value AS Integer) AS Integer
  RETURN identity(value) + DELTA
END FUNC
"""
project("dupa", "dupa", "package", {"lib.mfb": W.replace("NAME", "viaA").replace("DELTA", "100")})
project("dupb", "dupb", "package", {"lib.mfb": W.replace("NAME", "viaB").replace("DELTA", "200")})
j = project("dupapp", "dupapp", "executable", {"main.mfb": """IMPORT io
IMPORT dupa
IMPORT dupb

FUNC main() AS Integer
  io::print(toString(dupa::viaA(1)) & " " & toString(dupb::viaB(2)))
  RETURN 0
END FUNC
"""}, [dep("dupa"), dep("dupb")])
run("G2 two packages", build("G2 two packages", j, 0), "101 202\n")
code, out = mfb("build", "-O0", "--nir", j)
check("G2 --nir exit", code == 0, out)
nir = open(os.path.join(j, "dupapp.nir")).read()
syms = sorted(set(re.findall(r"[0-9a-f]{16}\.dup[ab]\.#[0-9a-f]{16}\$identity\$Integer", nir)))
check("G2 one copy per package", len(syms) == 2 and ".dupa." in syms[0] and ".dupb." in syms[1], syms)

# --- H. Built-in source generic over an importer record ----------------------
h = project("builtinapp", "builtinapp", "executable", {"main.mfb": "IMPORT io\nIMPORT collections\n\n" + ITEM + """
FUNC main() AS Integer
  LET items AS List OF Item = [Item[3], Item[1], Item[2]]
  LET sorted AS List OF Item = collections::sortBy(items, LAMBDA(a AS Item) -> a.value)
  MUT text AS String = ""
  FOR EACH it IN sorted
    text = text & toString(it.value)
  NEXT
  io::print(text)
  io::print(toString(collections::contains(items, Item[2])))
  RETURN 0
END FUNC
"""})
run("H builtin", build("H builtin", h, 0), "123\nTRUE\n")
names = ir_names("H builtin", h, r'"name": "([^"]*collections[^"]*)"')
check("H symbol", names == ["#collections_sortBy$Item$Integer"], names)

# ---------------------------------------------------------------------------
for label, ok in RESULTS:
    print(("PASS " if ok else "FAIL ") + label)
print(f"{len(RESULTS) - len(FAILURES)}/{len(RESULTS)} checks passed; scratch {ROOT}")
if FAILURES:
    print("\n".join(FAILURES), file=sys.stderr)
    sys.exit(1)
shutil.rmtree(ROOT)
```

## Appendix B — transcript excerpts

TRAN#!/usr/bin/env python3
"""plan-170 replay: open user templates across package boundaries.

Usage: python3 /tmp/mfb-template-spike-replay.py <path-to-mfb>

Creates fresh temporary projects (under a new mkdtemp directory), builds and
runs each probe, and asserts every exit status, runtime value, emitted symbol
and diagnostic recorded in planning/research/plan-170-open-template-packages.md.
Exits 0 only when every assertion holds. MFB_HOME points into the scratch
directory, so the developer's key store and registry auth never take part.
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

MFB = os.path.abspath(sys.argv[1])
ROOT = tempfile.mkdtemp(prefix="mfb-template-spike-")
ENV = dict(os.environ, MFB_HOME=os.path.join(ROOT, "home"))
FAILURES = []
RESULTS = []

ITEM = "TYPE Item\n  value AS Integer\nEND TYPE\n"


def project(dir_, name, kind, files, packages=()):
    """Write ROOT/dir_ as a project; `packages` are manifest dependency entries."""
    path = os.path.join(ROOT, dir_)
    os.makedirs(os.path.join(path, "src"), exist_ok=True)
    manifest = {
        "name": name, "version": "0.1.0", "mfb": "1.0", "kind": kind,
        "description": "plan-170 spike probe",
        "sources": [{"root": "src", "role": "main", "include": ["**/*.mfb"]}],
        "packages": list(packages),
    }
    if kind == "executable":
        manifest["entry"] = "main"
    with open(os.path.join(path, "project.json"), "w") as f:
        json.dump(manifest, f, indent=2)
    for fname, text in files.items():
        with open(os.path.join(path, "src", fname), "w") as f:
            f.write(text)
    return path


def dep(name):
    """A direct source dependency on sibling directory ../<name>; nothing else
    requires it, so `direct: true` and an empty `requiredBy` are the correct
    closure fields (spec tooling project-manifest, Dependency Entries)."""
    return {"name": name, "version": "=0.1.0", "source": f"file:../{name}",
            "direct": True, "requiredBy": []}


VERBOSE = os.environ.get("MFB_SPIKE_VERBOSE") == "1"


def mfb(*args):
    p = subprocess.run([MFB, *args], capture_output=True, text=True, env=ENV)
    out = p.stdout + p.stderr
    if VERBOSE:
        shown = [a.replace(ROOT, "$ROOT") for a in args]
        print(f"$ mfb {' '.join(shown)}  -> exit {p.returncode}\n{out.replace(ROOT, '$ROOT')}")
    return p.returncode, out


def check(label, cond, detail):
    RESULTS.append((label, bool(cond)))
    if not cond:
        FAILURES.append(f"{label}: {detail}")


def build(label, path, expect_exit, contains=()):
    code, out = mfb("build", path)
    check(f"{label} exit", code == expect_exit, f"exit {code}, wanted {expect_exit}\n{out}")
    for needle in contains:
        check(f"{label} contains {needle!r}", needle in out, f"missing {needle!r}\n{out}")
    return out


def run(label, build_out, expect_stdout):
    exe = next((l.split("Wrote executable to ", 1)[1].strip()
                for l in build_out.splitlines() if "Wrote executable to " in l), None)
    check(f"{label} executable", exe is not None, build_out)
    if exe is None:
        return
    p = subprocess.run([exe], capture_output=True, text=True)
    if VERBOSE:
        print(f"$ {exe.replace(ROOT, '$ROOT')}  -> exit {p.returncode}\n{p.stdout}{p.stderr}")
    check(f"{label} run exit", p.returncode == 0, f"exit {p.returncode}\n{p.stdout}{p.stderr}")
    check(f"{label} stdout", p.stdout == expect_stdout, f"got {p.stdout!r}, wanted {expect_stdout!r}")


def exports(label, mfp, expect):
    """The `Exports:` entries `mfb pkg info` lists, in order."""
    code, out = mfb("pkg", "info", mfp)
    check(f"{label} pkg info exit", code == 0, out)
    block = out.split("Exports:", 1)[1].split("Package State:", 1)[0] if "Exports:" in out else ""
    found = [l.strip() for l in block.splitlines() if re.match(r"^  (FUNC|TYPE|LET|MUT) ", l)]
    check(f"{label} exports", found == expect, f"got {found}, wanted {expect}\n{out}")


def ir_names(label, path, pattern):
    code, out = mfb("build", "-O0", "--ir", path)
    check(f"{label} --ir exit", code == 0, out)
    name = os.path.basename(path)
    with open(os.path.join(path, f"{json.load(open(os.path.join(path, 'project.json')))['name']}.ir")) as f:
        return sorted(set(re.findall(pattern, f.read())))


IDENTITY = "FUNC identity OF T(value AS T) AS T\n  RETURN value\nEND FUNC\n"

# --- A. Same-compilation control ------------------------------------------
a = project("local", "local", "executable", {"main.mfb": "IMPORT io\n\n" + ITEM + "\n" + IDENTITY + """
FUNC main() AS Integer
  LET item AS Item = Item[42]
  LET out AS Item = identity(item)
  io::print(toString(out.value))
  RETURN 0
END FUNC
"""})
run("A local", build("A local", a, 0), "42\n")
names = ir_names("A local", a, r'"(identity\$[^"]*)"')
check("A symbol", names == ["identity$Item"], names)

# --- B. Source dependency exporting an open template ----------------------
GENERIC = "EXPORT " + IDENTITY + "\nEXPORT FUNC answer() AS Integer\n  RETURN 7\nEND FUNC\n"
lib = project("genericlib", "genericlib", "package", {"lib.mfb": GENERIC})
build("B producer", lib, 0)       # EXPORT on a template is accepted silently
exports("B producer", os.path.join(lib, "genericlib.mfp"), ["FUNC answer"])
APP = "IMPORT io\nIMPORT genericlib\n\n" + ITEM + """
FUNC main() AS Integer
  LET item AS Item = Item[42]
  LET out AS Item = genericlib::identity(item)
  io::print(toString(out.value))
  RETURN 0
END FUNC
"""
NOT_EXPORTED = ["SYMBOL_UNKNOWN_IDENTIFIER", "Package `genericlib` does not export `identity`.",
                "main.mfb:10"]
b = project("app", "app", "executable", {"main.mfb": APP}, [dep("genericlib")])
build("B consumer", b, 1, NOT_EXPORTED)
exports("B cached", os.path.join(b, "build", "packages", "genericlib.mfp"), ["FUNC answer"])

# --- B2/B3. EXPORT template + the package's own instantiations ---------------
# B2: one in-package instantiation. Exported as `identity$Integer`, but an
# importer's `identity(3)` types Unknown with no root diagnostic (bug-1492).
ONE = "EXPORT " + IDENTITY + "\nEXPORT FUNC useIt() AS Integer\n  RETURN identity(5)\nEND FUNC\n"
TWO = ONE + "\nEXPORT FUNC useText() AS String\n  RETURN identity(\"a\")\nEND FUNC\n"
for label, src, expect in [("one", ONE, ["FUNC useIt", "FUNC identity$Integer"]),
                           ("two", TWO, ["FUNC useIt", "FUNC useText", "FUNC identity$Integer",
                                         "FUNC identity$String"])]:
    lib_dir = project(f"inst{label}", f"inst{label}", "package", {"lib.mfb": src})
    build(f"B-{label} producer", lib_dir, 0)
    exports(f"B-{label} producer", os.path.join(lib_dir, f"inst{label}.mfp"), expect)
p = project("instone-app", "instoneapp", "executable", {"main.mfb": """IMPORT io
IMPORT instone

FUNC main() AS Integer
  LET n AS Integer = instone::identity(3)
  io::print(toString(n))
  RETURN 0
END FUNC
"""}, [dep("instone")])
build("B2 lone instantiation", p, 1, ["main.mfb:5", "TYPE_UNKNOWN_VALUE",
                                      "Initializer for binding `n` does not have a known type."])
p = project("insttwo-app", "insttwoapp", "executable", {"main.mfb": """IMPORT io
IMPORT insttwo

FUNC main() AS Integer
  LET n AS Integer = insttwo::identity(3)
  io::print(toString(n))
  io::print(insttwo::identity("text"))
  RETURN 0
END FUNC
"""}, [dep("insttwo")])
run("B3 two instantiations", build("B3 two instantiations", p, 0), "3\ntext\n")
p = project("insttwo-item", "insttwoitem", "executable", {"main.mfb": "IMPORT io\nIMPORT insttwo\n\n" + ITEM + """
FUNC main() AS Integer
  LET out AS Item = insttwo::identity(Item[1])
  io::print(toString(out.value))
  RETURN 0
END FUNC
"""}, [dep("insttwo")])
ITEM_VS_SET = build("B3 importer Item vs closed set", p, 1, ["main.mfb:"])

# --- C. Installed artifact (the exact .mfp, no library source) ------------
c = project("installed", "installed", "executable", {"main.mfb": APP}, [dep("genericlib")])
os.makedirs(os.path.join(c, "packages"))
shutil.copy(os.path.join(lib, "genericlib.mfp"), os.path.join(c, "packages", "genericlib.mfp"))
shutil.rmtree(lib)
build("C installed consumer", c, 1, NOT_EXPORTED)
exports("C installed", os.path.join(c, "packages", "genericlib.mfp"), ["FUNC answer"])

# --- D. Concrete wrappers ---------------------------------------------------
wrap = project("wraplib", "wraplib", "package", {"lib.mfb": "PRIVATE " + IDENTITY + """
EXPORT FUNC identityInteger(value AS Integer) AS Integer
  RETURN identity(value)
END FUNC

EXPORT FUNC identityString(value AS String) AS String
  RETURN identity(value)
END FUNC
"""})
d = project("wrapapp", "wrapapp", "executable", {"main.mfb": """IMPORT io
IMPORT wraplib

FUNC main() AS Integer
  io::print(toString(wraplib::identityInteger(41) + 1))
  io::print(wraplib::identityString("wrapped"))
  RETURN 0
END FUNC
"""}, [dep("wraplib")])
run("D wrapper", build("D wrapper", d, 0), "42\nwrapped\n")
exports("D wrapper", os.path.join(d, "build", "packages", "wraplib.mfp"),
        ["FUNC identityInteger", "FUNC identityString"])

# --- E. Open TYPE / UNION ---------------------------------------------------
TEMPLATES = """TYPE Box OF T
  inner AS T
END TYPE

TYPE Some OF T
  value AS T
END TYPE

TYPE None
  value AS Nothing
END TYPE

UNION Opt OF T
  Some OF T
  None
END UNION
"""
e = project("typelocal", "typelocal", "executable", {"main.mfb": "IMPORT io\n\n" + ITEM + TEMPLATES + """
FUNC describe(opt AS Opt OF Item) AS String
  MATCH opt
    CASE Some(s)
      RETURN "some " & toString(s.value.value)
    CASE None(n)
      RETURN "none"
  END MATCH
END FUNC

FUNC main() AS Integer
  LET b AS Box OF Item = Box[Item[5]]
  io::print(toString(b.inner.value))
  LET o AS Opt OF Item = Some[Item[6]]
  io::print(describe(o))
  RETURN 0
END FUNC
"""})
run("E local", build("E local", e, 0), "5\nsome 6\n")

EXPORTED_TEMPLATES = (TEMPLATES.replace("TYPE Box", "EXPORT TYPE Box")
                      .replace("TYPE Some", "EXPORT TYPE Some")
                      .replace("TYPE None", "EXPORT TYPE None")
                      .replace("UNION Opt", "EXPORT UNION Opt"))
tlib = project("typelib", "typelib", "package",
               {"lib.mfb": EXPORTED_TEMPLATES + "\nEXPORT FUNC answer() AS Integer\n  RETURN 1\nEND FUNC\n"})
build("E producer", tlib, 0)
exports("E producer", os.path.join(tlib, "typelib.mfp"), ["FUNC answer", "TYPE None"])
for label, body, expect in [
    ("closed-arg", "  LET b AS typelib::Box OF Integer = typelib::Box[1]\n",
     ["SYMBOL_UNKNOWN_TYPE", "Type `typelib.Box OF Integer` is not a built-in or top-level project type.",
      "Package `typelib` does not export `Box`."]),
    ("importer-arg", "  LET b AS typelib::Box OF Item = typelib::Box[Item[2]]\n",
     ["SYMBOL_UNKNOWN_TYPE", "Type `typelib.Box OF Item` is not a built-in or top-level project type.",
      "Package `typelib` does not export `Box`."]),
    ("union", "  LET o AS typelib::Opt OF Item = typelib::Some[Item[3]]\n",
     ["SYMBOL_UNKNOWN_TYPE", "Type `typelib.Opt OF Item` is not a built-in or top-level project type.",
      "Package `typelib` does not export `Some`."]),
]:
    p = project("typeapp-" + label, "typeapp", "executable",
                {"main.mfb": "IMPORT io\nIMPORT typelib\n\n" + ITEM + "\nFUNC main() AS Integer\n" + body + "  RETURN 0\nEND FUNC\n"},
                [dep("typelib")])
    build(f"E consumer {label}", p, 1, expect)

# --- E2. A closed instantiation in an exported signature ---------------------
clib = project("closedlib", "closedlib", "package", {"lib.mfb": """EXPORT TYPE Box OF T
  inner AS T
END TYPE

EXPORT FUNC boxInt(v AS Integer) AS Box OF Integer
  RETURN Box[v]
END FUNC
"""})
build("E2 producer", clib, 0)
exports("E2 producer", os.path.join(clib, "closedlib.mfp"), ["FUNC boxInt", "TYPE Box$Integer"])
# Contrast: without EXPORT on the template, its closed instantiation cannot be
# named by an exported signature, so EXPORT on a TYPE template is load-bearing.
p = project("closedlib-noexport", "closedlibnoexport", "package", {"lib.mfb": """TYPE Box OF T
  inner AS T
END TYPE

EXPORT FUNC boxInt(v AS Integer) AS Box OF Integer
  RETURN Box[v]
END FUNC
"""})
build("E2 contrast unexported template", p, 1, [
    "lib.mfb:5", "EXPORT_NAMES_NON_EXPORTED_TYPE",
    "EXPORT FUNC `boxInt` names `Box OF Integer` in its return type, but `Box OF Integer` is not exported"])
p = project("closedapp", "closedapp", "executable", {"main.mfb": """IMPORT io
IMPORT closedlib

FUNC main() AS Integer
  LET b = closedlib::boxInt(3)
  io::print(toString(b.inner))
  RETURN 0
END FUNC
"""}, [dep("closedlib")])
run("E2 inferred", build("E2 inferred", p, 0), "3\n")
p = project("closedapp2", "closedapp2", "executable", {"main.mfb": """IMPORT io
IMPORT closedlib

FUNC main() AS Integer
  LET b AS closedlib::Box OF Integer = closedlib::boxInt(3)
  io::print(toString(b.inner))
  RETURN 0
END FUNC
"""}, [dep("closedlib")])
build("E2 spelled", p, 1, ["SYMBOL_UNKNOWN_TYPE",
                           "Type `closedlib.Box OF Integer` is not a built-in or top-level project type."])

# --- F. Declaration environment ----------------------------------------------
LIBFILE = """IMPORT strings AS s

PRIVATE LET PREFIX AS String = "tag"

PRIVATE FUNC decorate(text AS String) AS String
  RETURN s::upper(PREFIX) & ":" & text
END FUNC

FUNC tagged OF T(value AS T, width AS Integer = 3) AS String
  RETURN decorate(toString(width)) & ":" & toString(value)
END FUNC
"""
MAINFILE = """IMPORT io

PRIVATE FUNC decorate(text AS String) AS String
  RETURN "WRONG"
END FUNC

FUNC main() AS Integer
  io::print(tagged(42))
  io::print(tagged("x", 9))
  RETURN 0
END FUNC
"""
f = project("envlocal", "envlocal", "executable", {"a_lib.mfb": LIBFILE, "main.mfb": MAINFILE})
run("F local", build("F local", f, 0), "TAG:3:42\nTAG:9:x\n")
names = ir_names("F local", f, r'"name": "([^"]*(?:tagged|decorate|PREFIX)[^"]*)"')
check("F symbols", [n for n in names if n.startswith("tagged")] == ["tagged$Integer", "tagged$String"], names)
check("F file-scoped privates", sum(1 for n in names if re.match(r"#[0-9a-f]{16}\$decorate$", n)) == 2
      and any(re.match(r"#[0-9a-f]{16}\$PREFIX$", n) for n in names), names)

elib = project("envlib", "envlib", "package",
               {"lib.mfb": LIBFILE.replace("FUNC tagged", "EXPORT FUNC tagged")
                + "\nEXPORT FUNC answer() AS Integer\n  RETURN 1\nEND FUNC\n"})
build("F package producer", elib, 0)
exports("F package producer", os.path.join(elib, "envlib.mfp"), ["FUNC answer"])
code, out = mfb("pkg", "info", os.path.join(elib, "envlib.mfp"))
check("F package keeps private global", re.search(r"LET #[0-9a-f]{16}\$PREFIX AS String", out)
      and "visibility: private" in out, out)

# Definition-site checks on an uninstantiated template
for label, kind, vis in [("exe", "executable", ""), ("pkg", "package", "EXPORT ")]:
    files = {"main.mfb" if kind == "executable" else "lib.mfb":
             vis + "FUNC broken OF T(value AS T) AS Integer\n  RETURN undefinedThing\nEND FUNC\n"
             + ("\nFUNC main() AS Integer\n  RETURN 0\nEND FUNC\n" if kind == "executable"
                else "\nEXPORT FUNC answer() AS Integer\n  RETURN 1\nEND FUNC\n")}
    p = project(f"badname-{label}", f"badname{label}", kind, files)
    build(f"F3 unresolved name ({label})", p, 1,
          ["SYMBOL_UNKNOWN_IDENTIFIER", "Identifier `undefinedThing` is not declared in this scope."])
    files = {k: v.replace("RETURN undefinedThing", 'RETURN "not an integer"') for k, v in files.items()}
    p = project(f"badtype-{label}", f"badtype{label}", kind, files)
    build(f"F4 type error, uninstantiated ({label})", p, 0)
    if kind == "executable":
        files = {k: v.replace("  RETURN 0\nEND FUNC\n", "  RETURN broken(1)\nEND FUNC\n") for k, v in files.items()}
        p = project("badtype-used", "badtypeused", kind, files)
        build("F4 type error, instantiated", p, 1, ["main.mfb:2"])

# --- G. Identity and repetition ----------------------------------------------
project("otherpkg", "otherpkg", "package", {"lib.mfb": """EXPORT TYPE Item
  value AS Integer
END TYPE

EXPORT FUNC make(v AS Integer) AS Item
  RETURN Item[v]
END FUNC
"""})
g = project("identapp", "identapp", "executable", {
    "main.mfb": "IMPORT io\nIMPORT otherpkg\n\n" + ITEM + "\n" + IDENTITY + """
FUNC main() AS Integer
  LET mine AS Item = identity(Item[1])
  LET theirs AS otherpkg::Item = identity(otherpkg::make(2))
  LET again AS Item = identity(Item[3])
  io::print(toString(mine.value) & " " & toString(theirs.value) & " " & toString(again.value))
  io::print(toString(useElsewhere()))
  RETURN 0
END FUNC
""",
    "second.mfb": """IMPORT otherpkg

FUNC useElsewhere() AS Integer
  LET t AS otherpkg::Item = identity(otherpkg::make(4))
  RETURN t.value
END FUNC
"""}, [dep("otherpkg")])
run("G identity", build("G identity", g, 0), "1 2 3\n4\n")
names = ir_names("G identity", g, r'"(identity\$[^"]*)"')
check("G symbols", names == ["identity$Item", "identity$otherpkg$Item"], names)

W = "PRIVATE " + IDENTITY + """
EXPORT FUNC NAME(value AS Integer) AS Integer
  RETURN identity(value) + DELTA
END FUNC
"""
project("dupa", "dupa", "package", {"lib.mfb": W.replace("NAME", "viaA").replace("DELTA", "100")})
project("dupb", "dupb", "package", {"lib.mfb": W.replace("NAME", "viaB").replace("DELTA", "200")})
j = project("dupapp", "dupapp", "executable", {"main.mfb": """IMPORT io
IMPORT dupa
IMPORT dupb

FUNC main() AS Integer
  io::print(toString(dupa::viaA(1)) & " " & toString(dupb::viaB(2)))
  RETURN 0
END FUNC
"""}, [dep("dupa"), dep("dupb")])
run("G2 two packages", build("G2 two packages", j, 0), "101 202\n")
code, out = mfb("build", "-O0", "--nir", j)
check("G2 --nir exit", code == 0, out)
nir = open(os.path.join(j, "dupapp.nir")).read()
syms = sorted(set(re.findall(r"[0-9a-f]{16}\.dup[ab]\.#[0-9a-f]{16}\$identity\$Integer", nir)))
check("G2 one copy per package", len(syms) == 2 and ".dupa." in syms[0] and ".dupb." in syms[1], syms)

# --- H. Built-in source generic over an importer record ----------------------
h = project("builtinapp", "builtinapp", "executable", {"main.mfb": "IMPORT io\nIMPORT collections\n\n" + ITEM + """
FUNC main() AS Integer
  LET items AS List OF Item = [Item[3], Item[1], Item[2]]
  LET sorted AS List OF Item = collections::sortBy(items, LAMBDA(a AS Item) -> a.value)
  MUT text AS String = ""
  FOR EACH it IN sorted
    text = text & toString(it.value)
  NEXT
  io::print(text)
  io::print(toString(collections::contains(items, Item[2])))
  RETURN 0
END FUNC
"""})
run("H builtin", build("H builtin", h, 0), "123\nTRUE\n")
names = ir_names("H builtin", h, r'"name": "([^"]*collections[^"]*)"')
check("H symbol", names == ["#collections_sortBy$Item$Integer"], names)

# ---------------------------------------------------------------------------
for label, ok in RESULTS:
    print(("PASS " if ok else "FAIL ") + label)
print(f"{len(RESULTS) - len(FAILURES)}/{len(RESULTS)} checks passed; scratch {ROOT}")
if FAILURES:
    print("\n".join(FAILURES), file=sys.stderr)
    sys.exit(1)
shutil.rmtree(ROOT)
