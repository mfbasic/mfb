# bug-1708: `mfb pkg info` (and the build's pin-mismatch line and `pkg verify`) print package-sourced strings (exports, globals, imports, used symbols, manifest name/version, close-audit functions) unescaped — a crafted `.mfp` injects ESC sequences and forged lines into the report

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Security (terminal spoofing)

Status: Open
Regression Test: (proposed) `src/cli/pkg/tests/` — `pkg info` on a package whose STRING_POOL export name contains `\x1b]0;X` and whose used-symbol name contains `\n`, asserting stdout carries no byte < 0x20 other than the line terminators the report itself writes (escaped as `\u{1b}` / `\u{a}`)

Found by: bug hunt 2026-11-11 (b6)

bug-210 (completed) routed the untrusted `.mfp` *header* fields of `mfb pkg info` through
`crate::terminal_safe::safe` so "ESC/`\r`/`\n` in a crafted package can [not] overwrite/
recolor the terminal or forge a "result: valid" line". The same report also prints strings
decoded from the *payload* (STRING_POOL), and those sites were left raw: every export name,
every global's name and type, every import's package name, every used-symbol name, the
manifest name and version, and the Resource Close Audit function names. STRING_POOL only
requires valid UTF-8, so ESC, CR, LF and bidi overrides pass straight to the operator's
terminal — the "forge the report used to decide trust" threat bug-210 describes.

**The single correct behavior a fix produces:** every string `pkg info` prints that comes from
the package (header or payload) passes through `terminal_safe::safe` (or `empty_marker`), so
the report never contains a raw C0/C1 control or bidi/format code point from the file.

References:

- `bugs/completed/bug-210-untrusted-string-terminal-rendering.md` — the contract and the
  sanitizer; its fix covered only the header fields.
- `src/cli/pkg/info.rs:empty_marker` doc comment: "Header fields come from an untrusted
  `.mfp`, so an embedded ESC/newline or bidi override must not reach the operator's terminal
  verbatim".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64). `geo.mfp` is a
normal unsigned package exporting `greet`; `wrap.mfp` imports `geo` and uses `add`/`mk`. The
crafted files replace a STRING_POOL entry with a same-length string and re-stamp
`packageBinaryHash` (`/tmp/bughunt/mfpfuzz/tools/mkhdr.py:rebuild`), so every table offset
stays valid and the package still reads cleanly:

- `esc2.mfp`: pool entry `greet` (5 bytes) → `\x1b]0;X` (OSC 0, "set window title").
- `wrap_nl.mfp`: pool entry `add` (3 bytes) → `\n  `.

```
$ mfb pkg info esc2.mfp | sed -n '/^Exports/,/^Package State/p' | cat -v
Exports:
  FUNC add
    sigHash: 1a051e11...
  FUNC mk
    sigHash: b90bee51...
  FUNC ^[]0;X
    sigHash: 64c61bc0...
...
$ mfb pkg info wrap_nl.mfp | sed -n '/^Imports/,$p' | cat -vet
Imports:$
  geo$
    ident: geo$
    ...
    used symbols:$
      $
  $
        sigHash: 1a051e11...$
```

- Observed: a raw ESC (`^[`) reaches stdout; a used-symbol name splits the report across
  forged lines.
- Expected: `FUNC \u{1b}]0;X` and `\u{a}  ` — the escaped forms `terminal_safe::safe`
  produces for the header fields today.

Contrast (works today): the same ESC placed in a header field (`author`, `url`, `ident`) is
escaped by `pkg info` (bug-210).

The header `version` is still printed raw by two other commands. `geo.mfp` with header
version `\x1b[31m` (5 bytes, hash re-stamped), installed in a project pinning `geo` 1.2.3:

```
$ mfb build -q . 2>&1 | grep $'\x1b' | cat -v
               package `geo` is pinned to version 1.2.3, but the installed package is version ^[[31m; refusing to build
$ mfb pkg verify 2>&1 | cat -v
geo @ 1.2.3 : Needs Update (^[[31m) [Unsigned]
```

## Root Cause

`src/cli/pkg/info.rs` (the `pkg info` printer after the header block) formats these with
plain `{}`: `info.manifest_name`, `info.manifest_version`, `export.name`, `global.name`,
`global.type_`, each `secondary_close_functions` entry, `import.package_name`, and
`symbol.name`. Only the header fields and `manifest_ident`/`ident_key`/`author`/`url` go
through `empty_marker`/`safe`.

## Goal

- Neither reproduction emits a raw control byte; both show `\u{..}` escapes.

### Non-goals (must NOT change)

- Output for well-formed names (sanitizer borrows unchanged strings).

## Blast Radius

- `src/cli/pkg/info.rs` payload print sites listed above — fixed by this bug.
- `src/cli/build/packages.rs:verify_and_report_packages` — `PACKAGE_PIN_MISMATCH` detail
  interpolates `header.version` raw (measured above) — fixed by this bug.
- `src/cli/pkg/verify.rs` `package_verify_line` — `(<actual-version>)` raw (measured above)
  — fixed by this bug.
- `mfb pkg doc` — writes HTML; names are HTML-escaped (`<script>` in DOC text measured as
  `&lt;script&gt;`), raw ESC lands only in the file — unaffected.
- Reader error strings that interpolate payload names (e.g. "ABI_INDEX export `<name>` sigHash
  disagrees …", printed by `pkg info`/build) — same hazard, not separately measured; audit
  them with the fix.

## Fix Design

Wrap each listed site in `crate::terminal_safe::safe(...)` (or `empty_marker` where an empty
value is possible), mirroring the header block.

## Validation Plan

- Regression test(s): the test above.
- Runtime proof: rerun both reproductions; `cat -v` shows no `^[`, no extra lines.
- Doc sync: none expected.
