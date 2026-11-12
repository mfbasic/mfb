# Functions

The `FUNCTION_TABLE` stores all functions, native wrapper functions, imported function references, and package initializer functions. The table *describes* each function (name, signature, kind, flags, parameters, declared return/effect); the function *body* is the structured Binary Representation carried in the `IR` section.

```text
functionCount   u32
FunctionEntry[functionCount]
```

## Function entry

The function entry stores signature metadata and reserved body-location, register, and source-map fields. All fields shown below are written and read: [[src/binary_repr/writer/mod.rs:encode_functions]]

```text
name            stringId
kind            u16
flags           u16
paramCount      u32
returnType      typeId
registerCount   u32      (always 0 for structured functions)
codeOffset      u64      (always 0)
codeLength      u64      (always 0)
sourceMap       u32      (always 0xFFFFFFFF)

repeated paramCount times:        (parameter table)
  paramName     stringId
  paramType     typeId
  paramFlags    u32
  defaultConst  constId or 0xFFFFFFFF

repeated registerCount times:     (register table — currently empty)
  registerType  typeId
  registerFlags u32
```

There is no per-function cleanup table: MFPC 2 carried a `cleanupCount`/`cleanupOffset` pair and
an always-empty table of PC-range records, which nothing read; MFPC 3 removed them (bug-856), and a
v2 package is refused with the rebuild message (see `binary-representation`). Resource lifetimes are
the IR's (see `resource-regions`).

Because function bodies are carried by the `IR` section as structured Binary Representation, the function table records **zero-length** code regions and the producer (`lower_function`) builds every function with an **empty register table** (`registers: Vec::new()`). The reader supplies an empty code slice and rejects any nonzero `codeOffset` or `codeLength` at the range check (`truncated function code`). [[src/binary_repr/reader/mod.rs:read_function_table]] So while the register and `sourceMap` fields are present in the byte layout, they are always `0`/`0xFFFFFFFF` in current output (bug-2010 asks whether they go too): a function's `IF`/`WHILE`/`FOREACH`/`MATCH`/`TRAP` structure, its resource regions, and its single bottom trap are represented directly as nested Binary Representation nodes, not via these tables.

Function kinds:

```text
1 = binary representation function (structured Binary Representation body)
```

Kind `1` (`FUNCTION_BINARY_REPR`) is the **only** kind the current compiler emits — every lowered function, including ones that wrap imported or native targets, is written as kind `1`. [[src/binary_repr/mod.rs:FUNCTION_BINARY_REPR]] Other kind numbers (imported / native wrapper / built-in reference / package initializer) are not produced by the current encoder.

Function flags (u16):

```text
bit 1 = private
bit 2 = isolated
bit 3 = reserved (never written, rejected on read)
bit 5 = returnsNothingOnSuccess
```

There is **no** "exported" flag bit. A function is exported precisely when it is kind `1` and the private bit is clear (`is_exported_function`); `lower_function` sets the private bit for any non-`export` visibility. [[src/binary_repr/sections/mod.rs:is_exported_function]] A function declared to return `Nothing` sets `returnsNothingOnSuccess`; an `ISOLATED` function sets the isolated bit. Bit 0 and bit 4 are unused. The reader rejects a function record that sets bit 3, with the same rebuild-the-package error as export kind `2`. [[src/binary_repr/reader/abi_index.rs:retired_sub_error]]

The `returnType` is the declared success type. The effective runtime result is always the internal `#Result OF returnType`, consistent with the language rule that every call auto-unwraps or auto-propagates unless trapped. Whether a function contains a trap is read directly from its Binary Representation body (a `Trap` region), not from a flag/PC pair.

## Parameters

Each parameter records its name, type, `paramFlags`, and a `defaultConst`: a `CONST_POOL` index for a literal default, the `FUNCTION_TABLE` index of the parameter's hidden default function when bit 3 is set, or `0xFFFFFFFF` when the parameter has no default.

Parameter flags (`paramFlags` u32):

```text
bit 0 = has default
bit 1 = resource non-owning  (reserved; never written, refused on read)
bit 2 = resource consume     (reserved; never written, refused on read)
bit 3 = default function     (defaultConst is a FUNCTION_TABLE index)
```

A default that names nothing (a string, number, scalar or boolean literal, `NOTHING`, or a built-in package constant) is stored as a `CONST_POOL` entry under bit 0 alone. Any other default is **computed**: the compiler lowers it into a private, parameterless hidden default function named `$default$<function>$<index>` that returns the parameter's type (`mfb spec language functions`), and the record sets bits 0 **and** 3 with `defaultConst` holding that function's index. The writer refuses any other default value shape. [[src/binary_repr/writer/functions.rs:lower_param_default]]

Bit 0 and `defaultConst` are two views of one fact, read by different consumers: the ABI hash decides "has a default" from `defaultConst != 0xFFFFFFFF` (`function_sig_hash`), the importer from bit 0 (`export_default`). So the reader refuses a record where they disagree — bit 0 clear with a `defaultConst`, or bit 0 set with `0xFFFFFFFF` — and one that sets bit 1 or 2, with `function <f> parameter <p> has an invalid default record`. A removed default therefore always changes the ABI hash an importer sees. [[src/binary_repr/reader/mod.rs:validate_param_default_flags]]

A package is untrusted input, and an importer calls the function a bit-3 record names on every call that omits the argument, so the reader refuses — never repairs — a record where bit 3 is set without bit 0, the index is outside the function table, or the target is not private, takes parameters, does not return the parameter's type, or is not named as a hidden default function. [[src/binary_repr/reader/mod.rs:validate_default_functions]] An importer decodes each exported parameter's default (a literal back to its value, or the hidden function's name) and passes it when a call omits the argument. [[src/binary_repr/builder.rs:export_default]]

The non-owning/consume bits are defined by the format but are **not currently produced** — no per-parameter ownership annotation syntax (such as `MOVE`) exists, and resource ownership is enforced by the compiler rather than encoded in these per-parameter bits today.

## See Also

* ./mfb spec package ir-section — where function bodies now live, apart from these describing entries
* ./mfb spec language functions — the source `FUNC` declarations these entries describe
* ./mfb spec package type-table — the signature types entries reference
