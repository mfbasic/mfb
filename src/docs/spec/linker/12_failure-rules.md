# Failure Rules

The linker must fail rather than generate a broken executable. It is never valid
to satisfy missing linker support with a placeholder helper, an empty dynamic
dependency, a zero address, or a runtime "unsupported" fallback. Every failure
surfaces as a `Result::Err(String)` that aborts the build.

## Object-plan gate

The structural gate (see `object-plan`) fails the build before any bytes are
encoded when:

- the planned target/container/status is wrong, the model entry symbol (`_main` on macOS/Linux,
  `_start` on Windows) is
  missing from the defined symbols, or a defined symbol (or, on macOS, a dylib)
  is duplicated;
- a relocation's source is not a defined symbol, or its target is neither
  defined, imported, nor external;
- (macOS) the `__TEXT,__text` section is absent, two non-empty sections overlap
  in their file ranges, or a code unit has no operations.

[[src/os/macos/object.rs:validate]] [[src/os/linux/object.rs:validate]]
[[src/os/windows/object.rs:validate]]

## Encode and link

The shared encoder fails when a code plan has no entry symbol or a function
has duplicate labels. [[src/arch/encode_plan.rs:encode_plan]] It also fails when an
instruction's register field names a register of the wrong class (a floating-point
register where a general-purpose one is taken, or the reverse), naming the
instruction. [[src/arch/encode_operand.rs:register_spelled]] The platform linkers fail
when:

- an internal symbol (the entry, an initializer, or a relocation target) does not
  resolve to the expected section — e.g. `entry symbol '…' does not resolve to
  text`, `initializer '…' does not resolve to a text symbol`, or
  `symbol '…' does not resolve`;
- a `(binding, kind)` relocation pair is unsupported — e.g.
  `macOS linker does not support relocation … …` /
  `linux linker does not support relocation … …`;
- an external function relocation has no generated stub —
  `… linker cannot bind external symbol '…' from …`;
- an external data relocation has no GOT slot —
  `… linker cannot bind external data symbol '…' from …`;
- (macOS) an import names a library with no known install path —
  `macOS linker has no dylib path for library '…'` — or a referenced library has
  no dylib ordinal;
- a file write or permission change fails.

[[src/os/macos/link/mod.rs:patch_relocations]] [[src/os/linux/link/mod.rs:patch_relocations]]
[[src/os/windows/link/mod.rs:patch_relocations]]

Initializer-symbol checks apply to Mach-O and dynamic ELF; static ELF and PE
do not consume the initializer list. Relocation patchers also reject offsets
outside the text buffer and displacements outside the encoding's range. Windows
reports missing imports as `windows linker cannot bind external call/data`; its
format-specific checks are listed in `windows-x86_64`.
[[src/os/link_encode.rs:patch_aarch64_reloc]]
[[src/os/linux/link/mod.rs:riscv_hi_lo]]
[[src/os/windows/link/mod.rs:write_rel32]]

A required package export or ABI dependency that cannot be resolved fails earlier,
during the package merge into IR (see `package-linking`), not in the linker —
since packages are merged, not externally linked, an unresolved package symbol
becomes an unresolved internal symbol and is caught by the object-plan gate or
the symbol-resolution checks above.

## See Also

* ./mfb spec linker object-plan — the structural gate that raises many of these failures
* ./mfb spec linker symbols-and-relocations — the symbol and relocation invariants enforced
* ./mfb spec linker pipeline — the stages at which these failures abort the build
