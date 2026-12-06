# fmt

Reformat MFBASIC source for consistent indentation and capitalization

## Synopsis

```
mfb fmt [options] [path]
```

## Package

`tooling` — developer commands (`mfb man tooling`).

## Imports

None. `mfb fmt` is a command-line tool, invoked from the shell.

## Description

`mfb fmt` rewrites MFBASIC source in place, normalizing only **leading
whitespace** and **keyword capitalization**. Keywords are uppercased to match
the MFBASIC convention; identifiers, package members (`pkg::name`), and field
accesses (`value.field`) are left untouched even when they spell a keyword.
String contents, comments, blank lines, and the interiors of `DOC` and `LINK`
block bodies are preserved.

The formatter is deliberately lexical, not AST-based: it re-tokenizes each
physical line with a small scanner rather than parsing, so comments and blank
lines survive and a malformed line is still re-emitted rather than rejected.
The transform is pure and deterministic — the same input and indent width always
produce the same output.

Indentation is computed as `level * indent-width` spaces, so the formatter never
emits a tab for computed indentation. A continuation line keeps its original
leading whitespace and has only its trailing whitespace stripped. A line is a
continuation when the line before it ends in a trailing `_`, or when it sits
inside a `[ ]`, `{ }` or `( )` opened on an earlier line — a list, map or set
literal, a record constructor, a `WITH` update, call arguments or a parameter
list written over several lines (`mfb man types list`). Such a layout is never
joined onto one line or re-indented.

Inside brackets, a line that starts with a comma is rewritten so the comma ends
the line before it instead; the comma's old place becomes a space, so the item
stays in its column:

```
LET codes = [ "AED"
            , "AFN"
            ]
```

becomes

```
LET codes = [ "AED",
              "AFN"
            ]
```

Running `mfb fmt` again changes nothing.

A UTF-8 byte-order mark at the very start of a file is not part of the source: `mfb fmt` ignores it, so a file that otherwise needs no change is left as it is, and a file it rewrites is written back without the mark.

With no `path`, `mfb fmt` formats the project in the current directory. A
directory argument must be a project root (it must contain `project.json`); the
files the project selects are formatted. A single `.mfb` file may be given
instead.

Nesting is capped: a file that opens more than 1024 blocks without closing them
is refused with the `MFB_PARSE_BLOCK_TOO_DEEP` diagnostic at the line that
crosses the cap, and is left exactly as it was. (The compiler already rejects
any program nested past 256 statement blocks, so no program that builds is ever
refused.) Each rewrite is written in full to a temporary file beside the source
and then renamed over it, so an interrupted run never leaves a file truncated.

## Options

| Option | Description |
| --- | --- |
| `--check` | Report whether files are already formatted without writing changes; exit non-zero if any file would change. |
| `--indent <N>` | Number of spaces per indentation level, from `0` through `256` (default: `2`). `0` removes computed indentation. `--indent=N` also works. |

## Parameters

| Parameter | Type | Description |
| --- | --- | --- |
| `path` | file or directory | What to format. Defaults to the current directory. |

## Errors

No errors. `mfb fmt` reports problems on standard error; it does not raise
MFBASIC runtime errors.

| Exit | Meaning |
| --- | --- |
| `0` | All files are formatted (or were rewritten). |
| `1` | `--check` found unformatted files, or a file or project could not be read or formatted. |
| `2` | Bad command line: an unknown flag, a bad or missing `--indent` value, or a second path. | A source nested past the 1024-block cap
is reported with `MFB_PARSE_BLOCK_TOO_DEEP` and not rewritten.

## Examples

Format a whole project in place:

```
mfb fmt
```

Check formatting in CI without rewriting, using a four-space indent:

```
mfb fmt --check --indent 4
```

## See also

- `mfb man tooling`
- `mfb spec tooling fmt`
