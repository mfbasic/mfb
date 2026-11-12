# bug-1673: `mfb man` renders a list item's continuation lines as a separate unindented paragraph — every bullet that wraps in source loses its hanging indent and is re-flowed apart from its marker

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (documentation rendering)

Status: Open
Regression Test: src/docs/render/tests/mod.rs (suggested: a two-line `- ` item renders as one wrapped item with a hanging indent)
Found by: bug hunt 2026-11-11 (I)

Descriptor prose and guide topics write a long bullet over several source lines, continuation
indented two spaces (Markdown's lazy/indented continuation). The renderer treats only the
marker line as the item; the continuation lines become a following paragraph rendered at
column 0, so the item text is split at the source line break and the indentation is lost.

The single correct behavior: an indented (or lazy) continuation line belongs to the list item
above it; the item's whole text is wrapped once to the terminal width with continuation lines
indented under the item text (`render_list_item` already does this for an item whose text
fits on one source line).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64. Source, `src/codegen/builtins/collections/func_drop.rs`:

```
- `count` of 0 or any negative value clamps the start back to 0, so the whole
  list is returned.
- `count` greater than or equal to the length of `value` clamps the start to the
  length, so the result is the empty list.
```

`mfb man collections drop` (verbatim):

```
 • count of 0 or any negative value clamps the start back to 0, so the whole
list is returned.
 • count greater than or equal to the length of value clamps the start to the
length, so the result is the empty list.
```

`mfb man http withHeader` shows the re-flow split as well:

```
 • Setting a name that is already present replaces its value. Setting a name
   that
differs only in case adds a second entry, and both are emitted on the wire. The
```

Expected: continuation text indented to the item text's column and wrapped together with it.

Scale (guess from a python heuristic: a `- `/`* `/`N. ` line followed by a line indented ≥2
spaces that is not itself an item): 233 such continuations in 67 files under
`src/codegen/builtins` and `src/docs/man` (may include some code-fence lines).

## Root Cause

`src/docs/render.rs` — the list branch of the block loop (`if list_item(line).is_some() { while
… let Some(item) = list_item(lines[i]) else { break }; … }`) consumes one source line per item
and stops at the first non-item line, so the indented continuation falls through to the
paragraph branch, which `trim()`s it and wraps it at full width.

## Goal

- The two pages above render each bullet as one item with a hanging indent; single-line items
  and nested items are unchanged (`src/docs/render/tests/mod.rs`).
