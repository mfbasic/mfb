# bug-1683: an `EXPORT FUNC name AS alias::func` re-export of a `LINK` function builds into the package but an importer is told "Package `x` does not export `name`" — only a resource's close op works

> **Cause (coordinator, phase 44).** `install_package_type_names` (`src/resolver/packages.rs`) builds an imported package's visible surface from the export table, resource table and global table; a non-close `LINK` function alias lives only in the package IR's `link_aliases` (`src/ir/lower_link.rs:link_aliases`, merged in `src/ir/package.rs`), so the resolver refuses it before the merge. Fix: make a re-exported LINK alias part of the package's visible surface through the same table the close aliases use (and carry its signature), not a second lookup.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (documented package surface unusable across the package boundary)

Status: Open
Regression Test: (proposed) tests/link/link-func-alias-reexport-imported — a binding package re-exporting `abs` as `EXPORT FUNC absval AS c::absval`, and an app calling `cbind::absval(-7)`, must build and print `7`
Found by: bug hunt 2026-11-11 (J)

`mfb spec language modules-and-packages` (§13) defines `[visibility] FUNC alias AS
qualified::name` as "a transparent re-export of a native `LINK` function", and
`mfb man link` says importers "call its exported wrappers". A binding package
with `EXPORT FUNC absval AS c::absval` builds cleanly and its `.mfp` carries the
alias, but an application importing it cannot call it:

```
error[2-201-0011 SYMBOL_UNKNOWN_IDENTIFIER]: identifier could not be resolved
               Package `cbind` does not export `absval`.
```

The one alias that does work is a resource's close op (`EXPORT FUNC close AS
sqlite::close` with `RESOURCE Db CLOSE BY sqlite::close`), because it is reached
through the resource table. The `mfb man link` sqlite example therefore cannot be
completed as written: re-exporting `sqlite::open` the same way fails identically,
so an importer has no way to obtain a `Db` without a hand-written MFBASIC wrapper.

**Correct behavior:** every exported function alias whose target is a `LINK`
function is part of the package's import surface; `cbind::absval(-7)` builds and
returns `7`.

References:

- `mfb spec language modules-and-packages` §13 (function alias = transparent
  re-export of a native `LINK` function).
- `mfb spec language native-libraries` §17 ("Re-exporting the close op").
- `mfb man link` (Binding packages; the sqlite example).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`, macOS aarch64).

Binding package `cbind` (`project.json` `kind: package`, `libraries.c` =
`libSystem.B.dylib` / `libc.so.6` / `msvcrt.dll` as `system` locators),
`src/cbind.mfb`:

```
LINK "c" AS c
  FUNC absval(n AS Integer) AS Integer
    SYMBOL "abs"
    ABI (n CInt32) AS r CInt32
    RETURN r
  END FUNC
  FUNC labsval(n AS Integer) AS Integer
    SYMBOL "labs"
    ABI (n CInt64) AS r CInt64
    RETURN r
  END FUNC
END LINK

EXPORT FUNC absval AS c::absval

EXPORT FUNC wrapped(n AS Integer) AS Integer
  RETURN c::labsval(n)
END FUNC
```

`mfb build -q` → `Wrote package to cbind.mfp`. App (`packages[]` entry
`file:packages/cbind.mfp`), `src/main.mfb`:

```
IMPORT io
IMPORT cbind
FUNC main() AS Nothing
  io::print(toString(cbind::wrapped(-5)))
  io::print(toString(cbind::absval(-7)))
END FUNC
```

- Observed: build fails, `main.mfb:5 error[2-201-0011 SYMBOL_UNKNOWN_IDENTIFIER] ...
  Package `cbind` does not export `absval`.`
- Expected: builds; prints `5` then `7`.

Contrast: `cbind::wrapped` (an ordinary `EXPORT FUNC` calling the LINK function)
resolves; in the sqlite binding, `EXPORT FUNC close AS sqlite::close` (a resource
close op) resolves and runs (`sqlbind::close(db)` printed `closed`), while adding
`EXPORT FUNC open AS sqlite::open` gives the same "does not export `open`" error.

## Root Cause

`src/resolver/packages.rs:install_package_type_names` builds an imported
package's visible surface from the ABI export table (functions and types), the
resource table (each resource type and its close alias), and the global table. A
non-close function alias appears in none of those: it is serialized only in the
package IR's `link_aliases` (`src/ir/lower_link.rs:link_aliases`, merged into the
importer at `src/ir/package.rs` around `for (alias_name, target) in
package.link_aliases`). So the resolver refuses `cbind::absval` before the merge
could supply it. Hypothesis (not verified past the resolver): once it is made
visible, the importer's type check also needs the alias's signature, which the
export table does not carry either.

## Goal

- Exported `LINK` function aliases are visible to and callable by importers, with
  the native target's signature.

### Non-goals (must NOT change)

- Non-exported (`PUBLIC`/private) aliases stay invisible to importers.
- The resource close-op alias path keeps working.

## Blast Radius

- `src/resolver/packages.rs:install_package_type_names` — visibility, fixed here.
- Package export metadata (`AbiIndex::from_project` per the comment there) — the
  alias's signature for the importer's type check; likely part of the fix.
- `mfb man link` sqlite example — re-check that it can be completed once fixed.
