use super::*;

pub(super) fn text_segment(
    bytes: &mut Vec<u8>,
    code_offset: usize,
    code_len: usize,
    stub_len: usize,
    text_file_size: usize,
) {
    put_u32(bytes, 0x19);
    put_u32(bytes, 232);
    fixed_name(bytes, "__TEXT");
    put_u64(bytes, VM_BASE);
    put_u64(bytes, text_file_size as u64);
    put_u64(bytes, 0);
    put_u64(bytes, text_file_size as u64);
    put_u32(bytes, 5);
    put_u32(bytes, 5);
    put_u32(bytes, 2);
    put_u32(bytes, 0);
    section(
        bytes,
        "__text",
        VM_BASE + code_offset as u64,
        code_len as u64,
        code_offset,
        0x80000400,
        0,
        0,
    );
    section(
        bytes,
        if stub_len == 0 {
            "__unwind_info"
        } else {
            "__stubs"
        },
        VM_BASE + (code_offset + code_len) as u64,
        stub_len as u64,
        code_offset + code_len,
        if stub_len == 0 { 0 } else { 0x80000408 },
        0,
        12,
    );
}

pub(super) fn data_const_segment(
    bytes: &mut Vec<u8>,
    file_offset: usize,
    data_const_size: usize,
    import_count: usize,
    init_count: usize,
    rodata_offset: usize,
    rodata_len: usize,
) {
    let sections = data_const_section_count(import_count, init_count, rodata_len > 0);
    put_u32(bytes, 0x19);
    put_u32(bytes, 72 + sections * 80);
    fixed_name(bytes, "__DATA_CONST");
    put_u64(bytes, VM_BASE + file_offset as u64);
    put_u64(bytes, data_const_size as u64);
    put_u64(bytes, file_offset as u64);
    put_u64(bytes, data_const_size as u64);
    put_u32(bytes, 3);
    put_u32(bytes, 3);
    put_u32(bytes, sections);
    put_u32(bytes, 0x10);
    if import_count > 0 {
        // __got: S_NON_LAZY_SYMBOL_POINTERS, one slot per import.
        section_with_segment(
            bytes,
            "__got",
            "__DATA_CONST",
            VM_BASE + file_offset as u64,
            (import_count * 8) as u64,
            file_offset,
            0x6,
            0,
            0,
            3,
        );
    }
    if init_count > 0 {
        // __mod_init_func: S_MOD_INIT_FUNC_POINTERS (0x9), placed past the GOT.
        let mod_offset = file_offset + import_count * 8;
        section_with_segment(
            bytes,
            "__mod_init_func",
            "__DATA_CONST",
            VM_BASE + mod_offset as u64,
            (init_count * 8) as u64,
            mod_offset,
            0x9,
            0,
            0,
            3,
        );
    }
    if rodata_len > 0 {
        // __const: read-only program constants (string literals, error messages),
        // placed past the GOT/init pointers so `__DATA_CONST`'s SG_READ_ONLY flag
        // maps them read-only once dyld finishes fixups (bug-187). 16-byte aligned
        // (align_power 4) to match the maximum data-object alignment.
        let const_offset = file_offset + rodata_offset;
        section_with_segment(
            bytes,
            "__const",
            "__DATA_CONST",
            VM_BASE + const_offset as u64,
            rodata_len as u64,
            const_offset,
            0,
            0,
            0,
            4,
        );
    }
}

/// Writable `__DATA` segment with a single `__data` section. Holds the program's
/// constant data and the main-arena global; initprot/maxprot are RW so the global
/// can be stored to at runtime. Emitted after `__DATA_CONST` to preserve that
/// segment's index (`rebase_info` hardcodes it).
pub(super) fn data_segment(
    bytes: &mut Vec<u8>,
    file_offset: usize,
    seg_size: usize,
    data_len: usize,
) {
    put_u32(bytes, 0x19);
    put_u32(bytes, 72 + 80);
    fixed_name(bytes, "__DATA");
    put_u64(bytes, VM_BASE + file_offset as u64);
    put_u64(bytes, seg_size as u64);
    put_u64(bytes, file_offset as u64);
    put_u64(bytes, seg_size as u64);
    put_u32(bytes, 3);
    put_u32(bytes, 3);
    put_u32(bytes, 1);
    put_u32(bytes, 0);
    section_with_segment(
        bytes,
        "__data",
        "__DATA",
        VM_BASE + file_offset as u64,
        data_len as u64,
        file_offset,
        0,
        0,
        0,
        3,
    );
}

pub(super) fn mfb_sign_segment(bytes: &mut Vec<u8>, file_offset: usize, metadata_len: usize) {
    put_u32(bytes, 0x19);
    put_u32(bytes, 152);
    fixed_name(bytes, "__MFB");
    put_u64(bytes, VM_BASE + file_offset as u64);
    put_u64(bytes, align(metadata_len, PAGE_SIZE) as u64);
    put_u64(bytes, file_offset as u64);
    put_u64(bytes, metadata_len as u64);
    put_u32(bytes, 1);
    put_u32(bytes, 1);
    put_u32(bytes, 1);
    put_u32(bytes, 0);
    section_with_segment(
        bytes,
        // bug-432: the section name is unified to `.mfbsign` across all three
        // backends so one reader locates the blob by a single name. The segment
        // stays `__MFB` (the natural grouping; `__`-prefixed is the Mach-O
        // convention) — only the section name changed.
        ".mfbsign",
        "__MFB",
        VM_BASE + file_offset as u64,
        metadata_len as u64,
        file_offset,
        0,
        0,
        0,
        0,
    );
}

/// `LC_NOTE` (cmd 0x31, cmdsize 40): the unconditional `MFBasic\0` provenance
/// marker (plan-43). `data_owner` names the vendor; `offset`/`size` point at an
/// out-of-line copy of the descriptor placed before the signature, so the ad-hoc
/// code signature's page hashes cover it.
pub(super) fn note_command(bytes: &mut Vec<u8>, file_offset: usize, size: usize) {
    put_u32(bytes, 0x31);
    put_u32(bytes, NOTE_COMMAND_SIZE as u32);
    let mut data_owner = [0u8; 16];
    data_owner[..MFB_NOTE_OWNER.len()].copy_from_slice(MFB_NOTE_OWNER);
    bytes.extend_from_slice(&data_owner);
    put_u64(bytes, file_offset as u64);
    put_u64(bytes, size as u64);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn segment(
    bytes: &mut Vec<u8>,
    name: &str,
    vmaddr: u64,
    vmsize: u64,
    fileoff: u64,
    filesize: u64,
    maxprot: u32,
    initprot: u32,
    nsects: u32,
) {
    put_u32(bytes, 0x19);
    put_u32(bytes, 72);
    fixed_name(bytes, name);
    put_u64(bytes, vmaddr);
    put_u64(bytes, vmsize);
    put_u64(bytes, fileoff);
    put_u64(bytes, filesize);
    put_u32(bytes, maxprot);
    put_u32(bytes, initprot);
    put_u32(bytes, nsects);
    put_u32(bytes, 0);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn section(
    bytes: &mut Vec<u8>,
    name: &str,
    addr: u64,
    size: u64,
    offset: usize,
    flags: u32,
    reserved1: u32,
    reserved2: u32,
) {
    section_with_segment(
        bytes, name, "__TEXT", addr, size, offset, flags, reserved1, reserved2, 2,
    );
}

/// Narrow a `usize` Mach-O file offset / count / size to the u32 field the load
/// command stores, panicking with a clear message instead of silently truncating
/// a ≥4 GiB value into a wrong offset (bug-88 / bug-168). Reachable only for a
/// >4 GiB output image, which the linker does not otherwise support; a wrapped
/// > offset would produce a structurally invalid, unloadable executable.
fn u32_field(what: &str, value: usize) -> u32 {
    u32::try_from(value).unwrap_or_else(|_| panic!("mach-o: {what} {value} exceeds u32"))
}

#[allow(clippy::too_many_arguments)]
fn section_with_segment(
    bytes: &mut Vec<u8>,
    name: &str,
    segment_name: &str,
    addr: u64,
    size: u64,
    offset: usize,
    flags: u32,
    reserved1: u32,
    reserved2: u32,
    align_power: u32,
) {
    fixed_name(bytes, name);
    fixed_name(bytes, segment_name);
    put_u64(bytes, addr);
    put_u64(bytes, size);
    put_u32(bytes, u32_field("section file offset", offset));
    put_u32(bytes, align_power);
    put_u32(bytes, 0);
    put_u32(bytes, 0);
    put_u32(bytes, flags);
    put_u32(bytes, reserved1);
    put_u32(bytes, reserved2);
    put_u32(bytes, 0);
}

pub(super) fn linkedit_data(bytes: &mut Vec<u8>, command: u32, offset: usize, size: usize) {
    put_u32(bytes, command);
    put_u32(bytes, 16);
    put_u32(bytes, u32_field("linkedit_data offset", offset));
    put_u32(bytes, u32_field("linkedit_data size", size));
}

pub(super) fn symtab(bytes: &mut Vec<u8>, linkedit: &LinkeditLayout) {
    put_u32(bytes, 0x2);
    put_u32(bytes, 24);
    put_u32(bytes, u32_field("symtab offset", linkedit.symtab_offset));
    put_u32(
        bytes,
        u32_field("symtab symbol count", linkedit.symbol_count),
    );
    put_u32(
        bytes,
        u32_field("symtab string offset", linkedit.string_offset),
    );
    put_u32(bytes, u32_field("symtab string size", linkedit.string_size));
}

pub(super) fn dysymtab(bytes: &mut Vec<u8>, linkedit: &LinkeditLayout) {
    // Symbol table order is locals (a `--debug` build's `N_SECT` entries,
    // plan-166), then the undefined imports. No external defined symbols.
    let locals = u32_field("dysymtab nlocalsym", linkedit.local_symbol_count);
    put_u32(bytes, 0xb);
    put_u32(bytes, 80);
    put_u32(bytes, 0);
    put_u32(bytes, locals);
    put_u32(bytes, locals);
    put_u32(bytes, 0);
    put_u32(bytes, locals);
    put_u32(
        bytes,
        u32_field(
            "dysymtab nundefsym",
            linkedit.symbol_count - linkedit.local_symbol_count,
        ),
    );
    put_u32(bytes, 0);
    put_u32(bytes, 0);
    put_u32(bytes, 0);
    put_u32(bytes, 0);
    put_u32(bytes, 0);
    put_u32(bytes, 0);
    put_u32(
        bytes,
        u32_field("dysymtab indirectsymoff", linkedit.indirect_symbol_offset),
    );
    put_u32(
        bytes,
        u32_field("dysymtab nindirectsyms", linkedit.indirect_symbol_count),
    );
    put_u32(bytes, 0);
    put_u32(bytes, 0);
    put_u32(bytes, 0);
    put_u32(bytes, 0);
}

pub(super) fn load_dylinker(bytes: &mut Vec<u8>) {
    let size = dylinker_command_size();
    put_u32(bytes, 0xe);
    put_u32(bytes, size as u32);
    put_u32(bytes, 12);
    bytes.extend_from_slice(b"/usr/lib/dyld\0");
    bytes.resize(align(bytes.len(), 8), 0);
}

pub(super) fn dylinker_command_size() -> usize {
    align(12 + b"/usr/lib/dyld\0".len(), 8)
}

pub(super) fn load_dylib(bytes: &mut Vec<u8>, name: &str) {
    let size = dylib_command_size(name);
    put_u32(bytes, 0xc);
    put_u32(bytes, size as u32);
    put_u32(bytes, 24);
    put_u32(bytes, 2);
    put_u32(bytes, 1356 << 16);
    put_u32(bytes, 1 << 16);
    bytes.extend_from_slice(name.as_bytes());
    bytes.push(0);
    bytes.resize(align(bytes.len(), 8), 0);
}

pub(super) fn dylib_command_size(name: &str) -> usize {
    align(24 + name.len() + 1, 8)
}

/// `LC_RPATH` (plan-46-D §4.3): a loader search path for `dlopen`ing a vendored
/// native library. `{ u32 cmd, u32 cmdsize, u32 path_offset }` followed by the
/// NUL-terminated path, padded to an 8-byte multiple — the same shape
/// [`load_dylib`] builds for `LC_LOAD_DYLIB`.
///
/// `0x8000_001c` is `LC_RPATH | LC_REQ_DYLD`.
pub(super) fn load_rpath(bytes: &mut Vec<u8>, path: &str) {
    let size = rpath_command_size(path);
    put_u32(bytes, 0x8000_001c);
    put_u32(bytes, size as u32);
    put_u32(bytes, 12); // path_offset: the string follows the 12-byte header
    bytes.extend_from_slice(path.as_bytes());
    bytes.push(0);
    bytes.resize(align(bytes.len(), 8), 0);
}

/// The encoded size of one [`load_rpath`] command.
///
/// **This is the only place the arithmetic lives.** `load_commands_size` calls it
/// too, rather than open-coding the same sum: emission, `load_commands_size`, and
/// `load_command_count` are three independent computations feeding `sizeofcmds`
/// and `ncmds`, and if they disagree `dyld` rejects the binary at launch — a
/// failure invisible to a round-trip unit test and fatal at exec (plan-46-D §2.2).
pub(super) fn rpath_command_size(path: &str) -> usize {
    align(12 + path.len() + 1, 8)
}

pub(super) fn dyld_info(bytes: &mut Vec<u8>, linkedit: &LinkeditLayout) {
    put_u32(bytes, 0x8000_0022);
    put_u32(bytes, 48);
    put_u32(
        bytes,
        u32_field("dyld_info rebase offset", linkedit.rebase_offset),
    );
    put_u32(
        bytes,
        u32_field("dyld_info rebase size", linkedit.rebase_size),
    );
    put_u32(
        bytes,
        u32_field("dyld_info fixups offset", linkedit.fixups_offset),
    );
    put_u32(
        bytes,
        u32_field("dyld_info fixups size", linkedit.fixups_size),
    );
    put_u32(bytes, 0);
    put_u32(bytes, 0);
    put_u32(bytes, 0);
    put_u32(bytes, 0);
    put_u32(
        bytes,
        u32_field("dyld_info exports offset", linkedit.exports_offset),
    );
    put_u32(bytes, 0);
}

/// The `LC_UUID` every build without `--debug` carries.
const CONSTANT_UUID: [u8; 16] = [0x4d, 0x46, 0x42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];

pub(super) fn uuid_command(bytes: &mut Vec<u8>, uuid: Option<[u8; 16]>) {
    put_u32(bytes, 0x1b);
    put_u32(bytes, 24);
    bytes.extend_from_slice(&uuid.unwrap_or(CONSTANT_UUID));
}

/// A `--debug` build's `LC_UUID` (plan-166): the first 16 bytes of SHA-256 over
/// the code, the data and the symbol string table, with the RFC 4122 version-4
/// and variant bits set. Symbolicators (`atos`, `sample`, lldb) key symbol
/// caches by UUID, so two different programs must never share one; the same
/// program built twice keeps the same UUID.
pub(super) fn debug_uuid(code: &[u8], data: &[u8], strings: &[u8]) -> [u8; 16] {
    let mut hasher = Sha256::new();
    hasher.update(code);
    hasher.update(data);
    hasher.update(strings);
    let digest = hasher.finalize();
    let mut uuid = [0u8; 16];
    uuid.copy_from_slice(&digest[..16]);
    uuid[6] = (uuid[6] & 0x0f) | 0x40;
    uuid[8] = (uuid[8] & 0x3f) | 0x80;
    uuid
}

pub(super) fn build_version(bytes: &mut Vec<u8>) {
    put_u32(bytes, 0x32);
    put_u32(bytes, 32);
    put_u32(bytes, 1);
    put_u32(bytes, 11 << 16);
    put_u32(bytes, 0);
    put_u32(bytes, 1);
    put_u32(bytes, 3);
    put_u32(bytes, 0);
}

pub(super) fn source_version(bytes: &mut Vec<u8>) {
    put_u32(bytes, 0x2a);
    put_u32(bytes, 16);
    put_u64(bytes, 0);
}

pub(super) fn entry_point(bytes: &mut Vec<u8>, code_offset: usize) {
    put_u32(bytes, 0x8000_0028);
    put_u32(bytes, 24);
    put_u64(bytes, code_offset as u64);
    put_u64(bytes, 0);
}

pub(super) struct LinkeditLayout {
    pub(super) rebase_offset: usize,
    pub(super) rebase_size: usize,
    pub(super) fixups_offset: usize,
    pub(super) fixups_size: usize,
    pub(super) exports_offset: usize,
    pub(super) function_starts_offset: usize,
    /// The `LC_FUNCTION_STARTS` payload's size, its zero padding included.
    pub(super) function_starts_size: usize,
    pub(super) data_in_code_offset: usize,
    pub(super) symtab_offset: usize,
    pub(super) indirect_symbol_offset: usize,
    pub(super) string_offset: usize,
    pub(super) string_size: usize,
    /// Where the last table (the string table) ends; the code signature
    /// follows at the next 16-byte boundary.
    pub(super) end: usize,
    /// Every symtab entry: the `--debug` locals followed by the imports.
    pub(super) symbol_count: usize,
    /// The leading `--debug` locals (plan-166); 0 for every other build.
    pub(super) local_symbol_count: usize,
    pub(super) indirect_symbol_count: usize,
}

/// `__LINKEDIT`'s tables in ld64's canonical order — the fixup streams
/// (rebase + bind, or chained fixups), the export trie, function starts,
/// data-in-code, the symbol table, the indirect symbol table, the string
/// table — each starting exactly where the one before it ends, every size up to
/// the symbol table padded to 8 so the `nlist_64` symbol table lands 8-aligned
/// and the indirect table 4-aligned (bug-958). cctools (`strip`, `install_name_tool`) refuse a
/// file whose tables are out of this order or not contiguous, and dyld's
/// linkedit validation (`dyld_info`) refuses a misaligned symbol table. The
/// code signature follows at the next 16-byte boundary ([`LinkeditLayout::end`]).
pub(super) fn linkedit_layout(
    image: &EncodedImage,
    libraries: &[(String, String)],
    linkedit_file_offset: usize,
    debug: Option<&DebugSymtab>,
) -> LinkeditLayout {
    let local_symbol_count = debug.map_or(0, |debug| debug.entries.len());
    let has_imports = !libraries.is_empty();
    let needs_data_const = has_imports || !image.initializers.is_empty() || rodata_len(image) > 0;
    let mut cursor = linkedit_file_offset;
    // Places one table of `len` bytes at the cursor, its size (the bytes the
    // load command claims, zero padding included) rounded up to `pad`.
    let mut place = |len: usize, pad: usize| {
        let offset = cursor;
        let size = align(len, pad);
        cursor += size;
        (offset, size)
    };
    // Rebase opcodes (for `__mod_init_func` pointers) lead the dyld_info payload,
    // followed by the bind opcodes. `rebase_offset` is 0 when there is nothing to
    // rebase. Both streams end in a DONE opcode (0x00), so their zero padding is
    // more DONE opcodes.
    let rebase_len = rebase_info(image).len();
    let (rebase_offset, rebase_size) = if rebase_len > 0 {
        place(rebase_len, 8)
    } else {
        (0, 0)
    };
    let fixups_len = if needs_data_const {
        bind_info(image, libraries).len()
    } else {
        empty_chained_fixups().len()
    };
    let (fixups_offset, fixups_size) = place(fixups_len, 8);
    let (exports_offset, _) = place(0, 8);
    let (function_starts_offset, function_starts_size) = place(function_starts(debug).len(), 8);
    let (data_in_code_offset, _) = place(0, 8);
    let symbol_count = local_symbol_count
        + if needs_data_const {
            image.imports.len()
        } else {
            0
        };
    let (symtab_offset, _) = place(symbol_count * 16, 8);
    let indirect_symbol_count = if needs_data_const {
        image.imports.len()
    } else {
        0
    };
    // 4-byte entries, so the string table may start 4 past an 8 boundary, as
    // in ld64's own output.
    let (indirect_symbol_offset, _) = place(indirect_symbol_count * 4, 4);
    // The import-less chained-fixups path writes no symtab at all unless a
    // `--debug` build has locals to list.
    let string_len = if needs_data_const || local_symbol_count > 0 {
        string_table(image, debug).len()
    } else {
        0
    };
    let (string_offset, string_size) = place(string_len, 8);
    LinkeditLayout {
        rebase_offset,
        rebase_size,
        fixups_offset,
        fixups_size,
        exports_offset,
        function_starts_offset,
        function_starts_size,
        data_in_code_offset,
        symtab_offset,
        indirect_symbol_offset,
        string_offset,
        string_size,
        end: cursor,
        symbol_count,
        local_symbol_count,
        indirect_symbol_count,
    }
}

pub(super) fn bind_info(image: &EncodedImage, libraries: &[(String, String)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (index, import) in image.imports.iter().enumerate() {
        let ordinal = library_ordinal(libraries, &import.library).unwrap_or(1);
        if ordinal <= 15 {
            // BIND_OPCODE_SET_DYLIB_ORDINAL_IMM (0x10) | ordinal.
            bytes.push(0x10 | ordinal as u8);
        } else {
            // BIND_OPCODE_SET_DYLIB_ORDINAL_ULEB (0x80) + uleb ordinal.
            bytes.push(0x80);
            put_uleb128(&mut bytes, ordinal);
        }
        bytes.push(0x40);
        bytes.extend_from_slice(import.symbol.as_bytes());
        bytes.push(0);
        bytes.push(0x51);
        bytes.push(0x72);
        put_uleb128(&mut bytes, (index * 8) as u64);
        bytes.push(0x90);
    }
    bytes.push(0);
    bytes
}

pub(super) fn symbol_table(image: &EncodedImage, debug: Option<&DebugSymtab>) -> Vec<u8> {
    let strings = string_offsets(image);
    let mut bytes = Vec::new();
    if let Some(debug) = debug {
        // The local names follow the import names in the string table, so the
        // imports' string offsets are the same with and without `--debug`.
        let import_strings = string_table(image, None).len();
        for entry in &debug.entries {
            put_u32(
                &mut bytes,
                u32_field(
                    "symtab local string offset",
                    import_strings + entry.name_offset,
                ),
            );
            bytes.push(N_SECT);
            bytes.push(entry.section_ordinal);
            put_u16(&mut bytes, 0);
            put_u64(&mut bytes, entry.address);
        }
    }
    for import in &image.imports {
        put_u32(
            &mut bytes,
            u32_field("symtab symbol string offset", strings[&import.symbol]),
        );
        bytes.push(0x1);
        bytes.push(0);
        put_u16(&mut bytes, 0);
        put_u64(&mut bytes, 0);
    }
    bytes
}

pub(super) fn string_table(image: &EncodedImage, debug: Option<&DebugSymtab>) -> Vec<u8> {
    let mut bytes = vec![0];
    for import in &image.imports {
        bytes.extend_from_slice(import.symbol.as_bytes());
        bytes.push(0);
    }
    if let Some(debug) = debug {
        bytes.extend_from_slice(&debug.names);
    }
    bytes
}

/// `nlist_64.n_type` of a defined, non-external symbol in a numbered section.
const N_SECT: u8 = 0x0e;

/// The local symbols a `--debug` build lists ahead of the imports (plan-166),
/// plus the `LC_FUNCTION_STARTS` payload. Built once from
/// [`crate::os::debug_symbols::debug_symbols`] with the final addresses, and
/// read by both encode passes.
pub(super) struct DebugSymtab {
    entries: Vec<DebugSymtabEntry>,
    /// Each local name, NUL-terminated, in `entries` order.
    names: Vec<u8>,
    /// ULEB128 deltas of the function start file offsets, a terminating 0, and
    /// zero padding to a multiple of 8 (the ld64 shape).
    function_starts: Vec<u8>,
}

struct DebugSymtabEntry {
    /// Offset into `DebugSymtab::names`.
    name_offset: usize,
    section_ordinal: u8,
    address: u64,
}

/// The address windows `encode_executable_bytes` resolves relocations with.
pub(super) struct SymbolWindows {
    pub(super) code_offset: usize,
    pub(super) rodata_vmaddr: u64,
    pub(super) data_vmaddr: u64,
}

pub(super) fn debug_symtab(
    image: &EncodedImage,
    windows: &SymbolWindows,
) -> Result<DebugSymtab, String> {
    let rodata_size = rodata_len(image);
    let has_writable = image.data.len() > rodata_size;
    let (const_ordinal, data_ordinal) = data_section_ordinals(
        image.imports.len(),
        image.initializers.len(),
        rodata_size > 0,
    );
    let text_vmaddr = VM_BASE + windows.code_offset as u64;
    let mut entries = Vec::new();
    let mut names = Vec::new();
    let mut starts = Vec::new();
    for symbol in crate::os::debug_symbols::debug_symbols(image)? {
        let section_ordinal = match symbol.section {
            EncodedSection::Text => {
                // Aliases share a start, and a zero-sized label at the text end
                // starts no function (the stubs follow it).
                if symbol.size > 0 && starts.last() != Some(&symbol.offset) {
                    starts.push(symbol.offset);
                }
                TEXT_SECTION_ORDINAL
            }
            EncodedSection::Data if symbol.offset < rodata_size => const_ordinal,
            EncodedSection::Data if has_writable => data_ordinal,
            EncodedSection::Data => {
                return Err(format!(
                    "debug symbols: data symbol '{}' at offset {} lands in no section",
                    symbol.name, symbol.offset
                ))
            }
        };
        entries.push(DebugSymtabEntry {
            name_offset: names.len(),
            section_ordinal,
            address: section_vmaddr(
                symbol.section,
                symbol.offset,
                text_vmaddr,
                windows.data_vmaddr,
                Some((windows.rodata_vmaddr, rodata_size)),
            ),
        });
        names.extend_from_slice(symbol.name.as_bytes());
        names.push(0);
    }
    // File offsets from the start of `__TEXT` (file offset 0).
    let mut function_starts = Vec::new();
    let mut previous = 0;
    for offset in starts {
        let file_offset = windows.code_offset + offset;
        put_uleb128(&mut function_starts, (file_offset - previous) as u64);
        previous = file_offset;
    }
    function_starts.push(0);
    function_starts.resize(align(function_starts.len(), 8), 0);
    Ok(DebugSymtab {
        entries,
        names,
        function_starts,
    })
}

/// The `LC_FUNCTION_STARTS` payload: a `--debug` build's list, or the single
/// zero byte (an empty ULEB list) every other build carries.
pub(super) fn function_starts(debug: Option<&DebugSymtab>) -> &[u8] {
    debug.map_or(&[0], |debug| debug.function_starts.as_slice())
}

fn string_offsets(image: &EncodedImage) -> HashMap<String, usize> {
    let mut offsets = HashMap::new();
    let mut offset = 1;
    for import in &image.imports {
        offsets.insert(import.symbol.clone(), offset);
        offset += import.symbol.len() + 1;
    }
    offsets
}

pub(super) fn empty_chained_fixups() -> Vec<u8> {
    let mut bytes = Vec::new();
    put_u32(&mut bytes, 0);
    put_u32(&mut bytes, 32);
    put_u32(&mut bytes, 48);
    put_u32(&mut bytes, 48);
    put_u32(&mut bytes, 0);
    put_u32(&mut bytes, 1);
    put_u32(&mut bytes, 0);
    put_u32(&mut bytes, 0);
    put_u32(&mut bytes, 3);
    put_u32(&mut bytes, 0);
    put_u32(&mut bytes, 0);
    put_u32(&mut bytes, 0);
    bytes
}

/// `CS_ADHOC`: the signature carries no certificate.
const CS_ADHOC: u32 = 0x2;
/// `CS_LINKER_SIGNED`: the signature is the one a linker writes, binding the
/// Mach-O's pages and nothing else.
const CS_LINKER_SIGNED: u32 = 0x2_0000;
/// Superblob index types of the blobs a bundle signature carries beside its
/// CodeDirectory (type 0).
const CSSLOT_REQUIREMENTS: u32 = 2;
const CSSLOT_SIGNATURESLOT: u32 = 0x1_0000;

/// What a bundle's main executable binds beyond its own pages (bug-960): the
/// SHA-256 of the bundle's `Info.plist` (special slot -1) and of its
/// `_CodeSignature/CodeResources` seal (special slot -3).
pub(super) struct BundleSeal {
    pub(super) info_plist: [u8; 32],
    pub(super) code_resources: [u8; 32],
}

/// The console executable's signature: an ad-hoc, linker-signed CodeDirectory
/// over the pages alone, identifier `mfb.<name>`.
pub(super) fn code_signature(unsigned: &[u8], name: &str) -> Vec<u8> {
    signature_superblob(
        unsigned,
        &format!("mfb.{name}"),
        CS_ADHOC | CS_LINKER_SIGNED,
        &[],
        &[],
    )
}

/// A bundle's main-executable signature (bug-960), the shape `codesign -s -`
/// gives one: ad-hoc, identified by the bundle's `CFBundleIdentifier`, with
/// `Info.plist` bound in special slot -1, the (empty) internal requirements in
/// slot -2 and the `CodeResources` seal in slot -3, and the requirements and an
/// empty CMS wrapper as blobs of their own. Without the special slots `codesign`
/// refuses the bundle: "code has no resources but signature indicates they must
/// be present".
///
/// Its length depends only on the image length and `bundle_id`, never on the
/// seal's hashes, so a placeholder seal sizes `LC_CODE_SIGNATURE` and the real
/// one is written over it once the bundle's contents exist.
pub(super) fn bundle_code_signature(
    unsigned: &[u8],
    bundle_id: &str,
    seal: &BundleSeal,
) -> Vec<u8> {
    // An empty requirement set: `{magic, length 12, count 0}`.
    let mut requirements = Vec::new();
    put_be_u32(&mut requirements, 0xfade_0c01);
    put_be_u32(&mut requirements, 12);
    put_be_u32(&mut requirements, 0);
    // An ad-hoc signature's CMS wrapper is empty: `{magic, length 8}`.
    let mut cms = Vec::new();
    put_be_u32(&mut cms, 0xfade_0b01);
    put_be_u32(&mut cms, 8);
    let requirements_hash: [u8; 32] = Sha256::digest(&requirements).into();
    signature_superblob(
        unsigned,
        bundle_id,
        CS_ADHOC,
        &[seal.info_plist, requirements_hash, seal.code_resources],
        &[
            (CSSLOT_REQUIREMENTS, requirements),
            (CSSLOT_SIGNATURESLOT, cms),
        ],
    )
}

/// The one encoder of an embedded signature: a superblob holding a version
/// 0x20400 SHA-256 CodeDirectory over `unsigned` in 4 KiB pages, then `extra`
/// blobs in order. `special[i]` is the hash of special slot `-(i + 1)`.
fn signature_superblob(
    unsigned: &[u8],
    ident: &str,
    flags: u32,
    special: &[[u8; 32]],
    extra: &[(u32, Vec<u8>)],
) -> Vec<u8> {
    let page_size = 4096;
    let page_count = unsigned.len().div_ceil(page_size);
    let ident = ident.as_bytes();
    let ident_offset = 88usize;
    let special_offset = align(ident_offset + ident.len() + 1, 4);
    let hash_offset = special_offset + special.len() * 32;
    let code_directory_len = hash_offset + page_count * 32;
    let header_len = 12 + 8 * (1 + extra.len());
    let superblob_len =
        header_len + code_directory_len + extra.iter().map(|(_, blob)| blob.len()).sum::<usize>();
    let mut bytes = Vec::new();
    // The Code Signature superblob is a 32-bit format: superblob/directory
    // lengths, nCodeSlots (page_count) and codeLimit (image length) are all u32
    // fields. Narrowing a ≥4 GiB image with `as u32` would silently emit an
    // under-covering, invalid ad-hoc signature, so reject it explicitly (bug-88).
    let u32_field = |what: &str, value: usize| -> u32 {
        u32::try_from(value)
            .unwrap_or_else(|_| panic!("mach-o code signature: {what} {value} exceeds u32"))
    };
    put_be_u32(&mut bytes, 0xfade_0cc0);
    put_be_u32(&mut bytes, u32_field("superblob length", superblob_len));
    put_be_u32(&mut bytes, 1 + extra.len() as u32);
    put_be_u32(&mut bytes, 0);
    put_be_u32(&mut bytes, header_len as u32);
    let mut blob_offset = header_len + code_directory_len;
    for (slot, blob) in extra {
        put_be_u32(&mut bytes, *slot);
        put_be_u32(&mut bytes, u32_field("blob offset", blob_offset));
        blob_offset += blob.len();
    }
    put_be_u32(&mut bytes, 0xfade_0c02);
    put_be_u32(
        &mut bytes,
        u32_field("code directory length", code_directory_len),
    );
    put_be_u32(&mut bytes, 0x20400);
    put_be_u32(&mut bytes, flags);
    put_be_u32(&mut bytes, hash_offset as u32);
    put_be_u32(&mut bytes, ident_offset as u32);
    put_be_u32(&mut bytes, special.len() as u32);
    put_be_u32(&mut bytes, u32_field("code slot count", page_count));
    put_be_u32(&mut bytes, u32_field("code limit", unsigned.len()));
    bytes.extend_from_slice(&[32, 2, 0, 12]);
    put_be_u32(&mut bytes, 0);
    put_be_u32(&mut bytes, 0);
    put_be_u32(&mut bytes, 0);
    put_be_u32(&mut bytes, 0);
    put_be_u64(&mut bytes, unsigned.len() as u64);
    put_be_u64(&mut bytes, 0);
    put_be_u64(&mut bytes, unsigned.len() as u64);
    put_be_u64(&mut bytes, 1);
    bytes.extend_from_slice(ident);
    bytes.push(0);
    bytes.resize(header_len + special_offset, 0);
    // Special slots sit below the code hashes, the most negative first.
    for hash in special.iter().rev() {
        bytes.extend_from_slice(hash);
    }
    for page in unsigned.chunks(page_size) {
        bytes.extend_from_slice(&Sha256::digest(page));
    }
    for (_, blob) in extra {
        bytes.extend_from_slice(blob);
    }
    bytes
}

fn fixed_name(bytes: &mut Vec<u8>, name: &str) {
    let mut buffer = [0u8; 16];
    let raw = name.as_bytes();
    buffer[..raw.len().min(16)].copy_from_slice(&raw[..raw.len().min(16)]);
    bytes.extend_from_slice(&buffer);
}
