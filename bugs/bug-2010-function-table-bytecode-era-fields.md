# bug-2010: `FUNCTION_TABLE` still carries the bytecode-era `registerCount`/register table, `codeOffset`/`codeLength` and `sourceMap` fields, which nothing reads

Last updated: 2026-11-11
Effort: small (<1h) plus a package-format bump and an `.mfp` rebuild
Severity: LOW
Class: Dead-code

Status: Open (NEEDS AN OWNER DECISION)
Regression Test: none yet

Filed by bs43-agent-b while fixing bug-856, whose owner ruling removed only the per-function cleanup
table ("the package format carries only what something reads") and named these fields as out of scope.

Every `FUNCTION_TABLE` entry (`src/binary_repr/writer/mod.rs:encode_functions`,
`src/binary_repr/reader/mod.rs:read_function_table`) still writes and reads:

- `registerCount u32` and a `registerCount`-long register table (`registerType`, `registerFlags`):
  `lower_function` always builds `registers: Vec::new()`; the reader decodes the records into
  `Function.registers`, and nothing reads them.
- `codeOffset u64`, `codeLength u64`: always 0; the reader's only use is to reject a nonzero value
  ("flat function code stream is no longer supported").
- `sourceMap u32`: always `0xFFFFFFFF`, read into `_source_map` and dropped.

They are the same kind of bytecode-era leftover as the cleanup table bug-856 removed (function bodies
are structured IR in `SECTION_BINARY_REPR`; `package/07_functions.md` says so). Removing them is a
package-format change (an `MFPC_MAJOR_VERSION` bump and a rebuild of every committed `.mfp`, as
bug-856 did), so it needs the owner's ruling first.

## Reproduction

`rg -n 'registers|code_offset|code_length|_source_map' src/binary_repr/reader/mod.rs
src/binary_repr/writer/mod.rs src/binary_repr/writer/functions.rs`: every writer site writes a
constant, every reader site discards or only range-checks the value.

## Goal

The owner rules whether these fields go (format bump) or stay as documented reserved fields.
