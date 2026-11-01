# Windows x86-64

The `windows-x86_64` backend writes a PE32+ (`AMD64`) console `.exe` directly,
with no host linker (`link.exe`, `lld-link`, `ld`, or any toolchain). The compiler
lowers the program into an `EncodedImage` — the same type the ELF and Mach-O
writers consume — and this backend binds it into a finished executable image and
writes it to disk itself. Console builds emit one file, no flavor suffix, inside
the project's `build/` directory: [[src/os/windows/mod.rs:write_linked_executable]]

```text
build/<project>.exe
```

App-mode builds (`mfb build --app`) emit the same single `.exe` linked against the
GUI subsystem and carrying a `.rsrc` resource section (see **App mode** below). The
image is deterministic: encoding the same `EncodedImage` twice produces
byte-identical output. [[src/os/windows/link/mod.rs:write_executable]]

## Container layout

The image is an ASLR-capable PE32+. Constants: preferred image base
`IMAGE_BASE = 0x0001_4000_0000` (`link.exe`'s default x64 EXE base), section
alignment `0x1000` (4 KiB), file alignment `0x200` (512 bytes).
[[src/os/windows/link/pe.rs:IMAGE_BASE]]

`IMAGE_FILE_RELOCS_STRIPPED` is clear; `DYNAMIC_BASE` and `HIGH_ENTROPY_VA`
are set. The loader may choose a different base. RVAs are relative to that base,
not final virtual addresses. The unconditional `.reloc` table contains a 12-byte
block for the `.text` page with two `IMAGE_REL_BASED_ABSOLUTE` padding entries.
The linker patches only RIP-relative references, so it supplies no `DIR64`
fixups to `build_reloc`.
[[src/os/windows/link/pe.rs:build_reloc]]
[[src/os/windows/link/pe.rs:write_image]]

The file opens with a 64-byte `IMAGE_DOS_HEADER` plus a conventional 64-byte DOS
stub (the "This program cannot be run in DOS mode." bytes `link.exe` emits), so
`e_lfanew = 0x80`. The `PE\0\0` signature, COFF header, and PE32+ optional header
follow, then the section table, then each section body at its
`FileAlignment`-aligned `PointerToRawData`.

## PE headers

The COFF header is `Machine = 0x8664` (AMD64), `TimeDateStamp = 0` (determinism),
`SizeOfOptionalHeader = 240` (`0xF0`, asserted at emit), and
`Characteristics = 0x0022` (`EXECUTABLE_IMAGE | LARGE_ADDRESS_AWARE`).
`PointerToSymbolTable` and `NumberOfSymbols` are 0 except in a `--debug` build
(see "COFF symbol table" below).

The PE32+ optional header (`Magic = 0x020B`) carries:

```text
AddressOfEntryPoint  RVA of the entry symbol in .text
ImageBase            0x0001_4000_0000
SectionAlignment     0x1000     FileAlignment        0x200
MajorSubsystemVersion 6         MajorOperatingSystemVersion 6
Subsystem            3 (WINDOWS_CUI console) / 2 (WINDOWS_GUI app mode)
DllCharacteristics   0x8160 (HIGH_ENTROPY_VA | DYNAMIC_BASE | NX_COMPAT | TERMINAL_SERVER_AWARE)
SizeOfStackReserve   0x0080_0000 (8 MiB)   SizeOfStackCommit 0x0010_0000 (1 MiB)
SizeOfHeapReserve    0x0010_0000           SizeOfHeapCommit  0x0000_1000
CheckSum             0 (determinism)       NumberOfRvaAndSizes 16
```

The main stack reserves 8 MiB and initially commits 1 MiB. Windows frame
allocation probes frames larger than 4096 bytes without moving `rsp`: a loop
walks `r11` down from `rsp` one page at a time and stores zero there, `r10`
counting the whole pages, and then one `sub rsp, <frame>` allocates the whole
frame. Pages are touched in descending order, so each store lands on the guard
page directly below the committed stack. The loop keeps every prologue a
constant size, which the unwind tables need (below). It does not rely on the
initial commit to make arbitrary large frames safe.
[[src/arch/x86_64/backend.rs:stack_probe_page_bytes]]
[[src/codegen/engine/util/vreg_frame.rs:push_frame_allocation]]

Two derivation identities hold: `SizeOfHeaders == align(header_bytes,
0x200)` and `SizeOfImage == align(last_rva + last_vsize, 0x1000)`.
Data directory `[5]` Base Relocation is always present; `[1]` Import and `[12]`
IAT are present with imports, `[2]` Resource is present in app mode, and `[3]`
Exception points at `.pdata` whenever any function has a prologue (every real
program). The remaining directories are zero.
[[src/os/windows/link/pe.rs:write_image]]

## Sections

Sections are emitted in the order below. Optional empty data/import sections
are omitted; `.text`, `.reloc`, and `.mfbnote` are always present. Each has its
COFF characteristics word:

```text
.text   0x6000_0020  CODE | EXECUTE | READ          program text + IAT thunks
.rdata  0x4000_0040  INITIALIZED_DATA | READ        read-only constants (rodata_size)
.data   0xC000_0040  INITIALIZED_DATA | READ | WRITE program constants + main-arena global
.idata  0xC000_0040  INITIALIZED_DATA | READ | WRITE import tables (the loader writes the IAT)
.rsrc   0x4000_0040  INITIALIZED_DATA | READ        app-mode resources (GUI builds only)
.reloc  0x4200_0040  INITIALIZED_DATA | DISCARDABLE | READ base relocation block (always)
.xdata  0x4000_0040  INITIALIZED_DATA | READ        UNWIND_INFO records (when any function has a prologue)
.pdata  0x4000_0040  INITIALIZED_DATA | READ        RUNTIME_FUNCTION table (same condition)
.mfbnote 0x4000_0040 INITIALIZED_DATA | READ        MFBasic provenance marker (always)
.mfbsign 0x4000_0040 INITIALIZED_DATA | READ        executable signing metadata (only if signing_metadata)
```

`.rdata` and `.data` come from one `image.data` blob split at `rodata_size`; they
are laid out contiguously, so `data_base_rva + symbol.offset` resolves symbols
in either partition. When both partitions exist, the writer asserts that
`rodata_size` ends at the writable section's RVA. A program with only writable
data emits `.data` and no `.rdata`, and vice versa.

`.xdata` and `.pdata` are the x64 unwind tables Windows, its exception
dispatcher and every debugger walk the stack with. The x86-64 encoder records,
for each function whose prologue codegen annotated (every `sub rsp` that
allocates a frame and every nonvolatile-register save after it), where each
prologue instruction ends; the encoder rejects a Win64 function that moves
`rsp` first with no annotation, a prologue longer than 255 bytes, and any `rsp`
change after the prologue other than an epilogue's `add rsp` directly before
`ret`. [[src/arch/encode_plan.rs:encode_plan_with_unwind]]
Frames are therefore fixed: the tables describe `rsp` at every instruction past
the prologue. An instruction the x86-64 encoder expands into a sequence that
borrows registers (`rbit`, `umulh`/`smulh`, `udiv`/`sdiv` with an operand on
`rax`/`rdx`, the variable shifts through `rcx`, `fcvtas_x_from_d`,
`fcvtzs_v`/`scvtf_v`, `rep_stosb_zero`) saves them to a **scratch slot** in the
frame, not with `push`/`pop`: `finalize_frame` reserves up to 24 bytes above the
locals for a body holding one (giving a frameless leaf a frame of its own) and
writes the slot's `rsp` offset into each such instruction's `scratch_slot`
field, and the encoder saves to and restores from `[rsp+slot+8*i]`. An
expansion that would push for want of the field is a build error naming the
function. Every other target keeps the `push`/`pop` form.
[[src/arch/x86_64/encode/emitter/scratch.rs:scratch_slot_bytes]]
[[src/codegen/engine/util/vreg_frame.rs:annotate_scratch]]
A runtime helper's **call window** — `sub rsp, K` … `call` … `add rsp, K`
around a Windows API call, for the callee's shadow space and stack arguments or
an out-buffer it fills — is folded into the frame by codegen: windows nest, the
frame bottom reserves the deepest **depth sum** `W` of the windows open at once
(shared with the outgoing stack-argument area), and each window gets a fixed base
there, the height of the windows nested inside it, so a window encloses its
inner windows from directly above and a window that encloses none sits at
`rsp+0`. An `rsp`-relative access at offset `d` inside window `w` is
re-addressed `base(w) + d`; a callee called directly inside a window that
encloses none finds its shadow space and stack arguments at `[rsp+0..)` as
before. A frame `finalize_frame` builds grows its bottom; a hand-built one (the
program entry, the thread trampoline) grows its last allocation by `W` and
moves its other `rsp`-relative accesses up by `W`. A window that is not
provably simple (one size, properly nested, no branch across its boundary, no
`ret` inside, a multiple of 16, every interior access inside the open windows,
and no call made directly inside a window larger than the 0x20 shadow space
that also encloses others, whose stack arguments would leave `[rsp+0x20..]`) is
left in place for the encoder to reject. [[src/codegen/engine/util/vreg_frame/call_windows.rs:hoist]]
[[src/codegen/engine/util/vreg_frame/call_windows.rs:hoist_hand_built]]
`.xdata` holds one 4-byte-aligned `UNWIND_INFO` per such function: version 1, no
flags, no frame register, `SizeOfProlog` the end of the last prologue step, and
the unwind codes in descending offset order (`UWOP_ALLOC_SMALL` up to 128
bytes, else `UWOP_ALLOC_LARGE` with a scaled 16-bit or a 32-bit size;
`UWOP_SAVE_NONVOL` / `UWOP_SAVE_XMM128` with a scaled offset, or their `_FAR`
forms), padded to an even slot count. `.pdata` holds one 12-byte
`RUNTIME_FUNCTION { BeginAddress, EndAddress, UnwindInfoAddress }` per record,
sorted by address, each ending where the next function starts (the last at the
end of the compiler's text, before the import thunks). A function with no record
moves no `rsp` in a prologue and is a leaf to the unwinder. Both sections follow
`.reloc`, so `.rdata` and every data symbol's RVA are unaffected.
[[src/os/windows/link/unwind.rs:unwind_info]]

`.mfbnote` follows `.reloc` (and the unwind tables) and carries the `MFBasic\0` owner plus the
shared 16-byte descriptor
so every `.exe` is identifiable as MFBASIC-produced. It has no data-directory
entry. See **./mfb spec linker provenance-marker**.

When the build supplies executable signing metadata, the linker also emits it
verbatim in a read-only `.mfbsign` section — the same 8-character section name the
Linux ELF and macOS Mach-O backends use, so one reader can locate the blob across
every format. It is placed last of all (after `.mfbnote`, so the two trailing
sections never overlap), so its size shifts no other section's RVA, and it gets no
data directory: this is MFBASIC's own `mfb-signing-v1` blob, not Authenticode. On
a signed build the finished image is then sealed: the blob's `contentSignature`
placeholder is filled over the whole file (`./mfb spec package-manager signing`).
An unsigned build (the common case) omits the section entirely.
[[src/os/windows/link/mod.rs:write_executable]]

## Imports: `.idata` and the IAT thunk

When the image has imports the linker builds a single `.idata` section, in this
order: the import directory table (one 20-byte `IMAGE_IMPORT_DESCRIPTOR` per DLL
plus a zero-terminator descriptor), then per-DLL Import Lookup Tables (ILTs),
per-DLL Import Address Tables (IATs, byte-identical to the ILTs at emit time), the
hint/name table, and the DLL name strings. Each ILT/IAT entry is an import-by-name:
a `u64` holding the RVA of its hint/name entry with **bit 63 clear**; each table is
zero-terminated. Data directory `[1]` points at the descriptor table and `[12]` at
the first IAT. [[src/os/windows/link/mod.rs:build_idata]]

The loader overwrites each IAT slot with the resolved function address at load
time. To reach an imported function from `.text` without a load-time text fixup,
the linker appends one 12-byte thunk per `Function` import to `.text`:

```text
FF 25 <disp32>        jmp [rip + disp32]   ; disp32 = iat_slot_rva − (thunk_rva + 6)
CC CC CC CC CC CC     int3 padding to 12 bytes
```

The thunk jumps *through* the IAT slot, so it needs no relocation of its own — the
one indirection the loader already patches. A `Data`-kind import still occupies an
IAT slot but gets no thunk. [[src/os/windows/link/mod.rs:append_thunks]]

## Relocations

x86-64 references are RIP-relative `rel32` in a single instruction, so the linker
patches the disp32 field in place with `rel32 = target_rva − (site_rva + 4)`. The
`(binding, kind)` arms are: [[src/os/windows/link/mod.rs:patch_relocations]]

```text
internal call_pc32   -> defined symbol's RVA (text or data)
data     data_pc32   -> defined symbol's RVA
external call_pc32   -> the import's FF 25 thunk RVA   (the PE analog of a PLT stub)
external data_pc32 / got_pc32 -> the import's IAT slot RVA
```

An `external call` binds to the symbol's thunk, so a call site stays a plain
direct `call rel32` in `.text`; the built-in import surface is function-only
today, so the data arm exists for completeness. The entry symbol must resolve to
`.text`. Any other `(binding, kind)` pair, or a `rel32`/thunk displacement outside
the `±2 GiB` reach, is a hard link error (see **Failure rules**).

## Native `LINK` bindings and vendored DLLs

User `LINK` bindings are **not** ordinary imports (see **Import selection** — they
are a runtime `dlopen`-style load, not an `.idata` entry, so a missing library is
a startup error handled by the generated entry rather than an OS-loader error).
[[src/codegen/link/thunk/link_thunk/mod.rs:lower_link_initializer]] Windows has no
`dlopen`, so `_mfb_linker_init` uses the Win32 loader: `LoadLibraryExA` in place
of `dlopen`, `GetProcAddress` in place of `dlsym`. These come from `kernel32.dll`
(plus `shlwapi.dll` for `PathRemoveFileSpecA`) as ordinary `.idata` imports,
declared by `win_x86_64::link_imports` only when the program has `LINK` bindings.

Windows also has no rpath, so a **vendored** library is located at run time rather
than through an image tag. The initializer builds the absolute path
`<exe_dir>\vendor\<name>` — `GetModuleFileNameA` → `PathRemoveFileSpecA` →
`lstrcatA "\vendor\"` → `lstrcatA <name>` into a writable scratch buffer
(`_mfb_linker_win_pathbuf`) — and calls
`LoadLibraryExA(path, NULL, LOAD_WITH_ALTERED_SEARCH_PATH)`, so the DLL and its
own dependencies resolve from the exe-relative `build/vendor/` directory. A
`system` locator is loaded by bare name (`LoadLibraryExA(name, NULL, 0)`, default
search). The scratch buffer and the `\vendor\` string are emitted only for a build
that vendors at least one library. See `./mfb spec language native-libraries` for the
cross-platform vendor-search table. [[src/target/win_x86_64/code.rs:emit_lib_open]]

## COFF symbol table

A `--debug` build appends a COFF symbol table listing every symbol of the shared
debug model (see `./mfb spec linker symbols-and-relocations`), in its order. It
sits at `PointerToSymbolTable`, which is the end of the last section's
`FileAlignment`-padded raw data, and `NumberOfSymbols` is the record count. It is
file data only: no section, RVA, `SizeOfImage`, data directory, `CheckSum` or
`TimeDateStamp` changes, so the mapped image is the same as without it. A signed
build seals after the table is appended, so the content signature covers it.
[[src/os/windows/link/pe.rs:CoffSymbolTable]]
[[src/os/windows/link/mod.rs:coff_symbol_table]]

Each record is 18 bytes, with no auxiliary records:

```text
Name[8]            a name of 8 bytes or fewer inline, NUL-padded; a longer name
                   as u32 0, then u32 offset into the string table
Value              offset within the record's section: text offset in .text;
                   for data, offset in .rdata below rodata_size, otherwise
                   offset - rodata_size in .data
SectionNumber      1-based index in emitted order: .text is 1, then .rdata and
                   .data when present
Type               0x20 (function) for text, 0 for data
StorageClass       2 (IMAGE_SYM_CLASS_EXTERNAL)
NumberOfAuxSymbols 0
```

The string table follows the records: a `u32` total size that counts itself, then
each long name NUL-terminated, in record order. String offsets count the size
field, so the first long name is at offset 4.

`Value` is section-relative. That convention was measured: `llvm-nm` prints
`ImageBase + section RVA + Value` (`140001000 T _main` for `.text` at RVA
`0x1000`, Value 0), and the Windows loader runs an image carrying the table.
With StorageClass 2, `llvm-nm` shows `T` (text), `R` (`.rdata`) and `D`
(`.data`). The import thunks appended after
the encoder's text get no record.

WinDbg, Visual Studio, WPA/ETW and other Microsoft tools read symbols only from a
PDB and ignore this table; the compiler writes no PDB and no CodeView debug
directory. `llvm-nm` and `llvm-objdump -t` read it.

## Determinism

The image is reproducible: `TimeDateStamp` and `CheckSum` are zero, and imports
are grouped by DLL in **first-appearance order** over `image.imports`, never via
`HashMap` iteration — so the descriptor, ILT, IAT, and name-string order are
stable. Encoding the same `EncodedImage` twice yields identical bytes.
[[src/os/windows/link/mod.rs:group_imports_by_dll]]

## App mode

For a given encoded image, the PE writer's GUI flag changes the subsystem and
resource section: the PE `Subsystem` becomes `WINDOWS_GUI` (2) so the loader does not
attach a console, and a `.rsrc` section is emitted carrying the DPI-awareness
manifest (always), plus the app icon and version info when the build supplies them
(data directory `[2]` Resource points at it). A console build emits no `.rsrc` and
has no resource-directory entry. Actual app builds also supply a Win32
bootstrap and toolkit imports. [[src/target/win_x86_64/plan.rs:app_mode_imports]]
The `.exe` is a single file in
both modes — there is no `.app`/AppImage bundle equivalent on Windows.
[[src/os/windows/link/rsrc.rs:build_rsrc]]

## Object plan and failure rules

`NativeObjectPlan::lower_plan` emits a `container: "pe"`, `image_base:
0x1_4000_0000` `.nobj` plan whose `validate` accepts only
`target == "windows-x86_64"` — the structural gate the ELF/Mach-O plans have.
[[src/os/windows/object.rs:validate]]

The linker fails rather than emit a broken executable:

- The entry symbol not resolving to `.text` is
  `entry symbol '…' does not resolve to text`.
- An external call with no thunk is
  `windows linker cannot bind external call '…' from …`; the data variant is
  `windows linker cannot bind external data '…' from …`.
- An unsupported `(binding, kind)` relocation pair is
  `windows linker does not support relocation … …`.
- A relocation offset past the end of `.text` is
  `windows linker: relocation offset … out of range`; a displacement beyond
  `±2 GiB` names the overflowing `rel32`/IAT-thunk delta.

[[src/os/windows/link/mod.rs:patch_relocations]] [[src/os/windows/link/mod.rs:write_executable]]

## See Also

* ./mfb spec linker symbols-and-relocations — the neutral relocation kinds and
  import/GOT bindings this backend realizes as thunks and IAT slots
* ./mfb spec linker static-and-dynamic-output — the import-free vs. imports-present
  image shapes
* ./mfb spec linker import-selection — the per-call `(library, symbol)` mapping
* ./mfb spec architecture x86_64-instruction-set — the x86-64 encoder these
  relocations patch
