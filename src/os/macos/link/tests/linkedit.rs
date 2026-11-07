// ---------------------------------------------------------------------------
// macos/link/commands.rs `linkedit_layout` — bug-958: `__LINKEDIT` is laid out
// in ld64's canonical order, each table contiguous with the one before it and at
// its natural alignment, which is what cctools (`strip`, `install_name_tool`) and
// dyld's linkedit validation (`dyld_info`) require. Before the fix the pieces
// were packed back to back in their own order: function starts and data-in-code
// after the string table, and `symoff` at whatever odd offset the bind stream
// ended on.
// ---------------------------------------------------------------------------

use super::bundles_and_debug::{debug_image, exit_zero_image};
use super::*;

/// One `__LINKEDIT` table as the load commands describe it.
#[derive(Debug)]
struct Piece {
    name: &'static str,
    offset: usize,
    size: usize,
}

/// The `__LINKEDIT` file offset, its tables in ld64's canonical order, and the
/// code signature's offset.
fn linkedit_pieces(bytes: &[u8]) -> (usize, Vec<Piece>, usize) {
    let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let u64_at = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) as usize;
    let piece = |name, offset, size| Piece { name, offset, size };
    let mut linkedit = None;
    let mut fixups = Vec::new();
    let mut function_starts = None;
    let mut data_in_code = None;
    let mut symtab = Vec::new();
    let mut indirect = None;
    let mut signature = None;
    let mut command = 32;
    for _ in 0..u32_at(16) {
        match u32_at(command) as u32 {
            0x19 if &bytes[command + 8..command + 18] == b"__LINKEDIT" => {
                linkedit = Some(u64_at(command + 40));
            }
            0x8000_0022 => {
                for (index, name) in ["rebase", "bind", "weak bind", "lazy bind", "export"]
                    .into_iter()
                    .enumerate()
                {
                    let field = command + 8 + index * 8;
                    fixups.push(piece(name, u32_at(field), u32_at(field + 4)));
                }
            }
            0x8000_0034 => fixups.insert(
                0,
                piece("chained fixups", u32_at(command + 8), u32_at(command + 12)),
            ),
            0x8000_0033 => fixups.push(piece(
                "exports trie",
                u32_at(command + 8),
                u32_at(command + 12),
            )),
            0x26 => {
                function_starts = Some(piece(
                    "function starts",
                    u32_at(command + 8),
                    u32_at(command + 12),
                ))
            }
            0x29 => {
                data_in_code = Some(piece(
                    "data in code",
                    u32_at(command + 8),
                    u32_at(command + 12),
                ))
            }
            0x2 => {
                symtab.push(piece(
                    "symbol table",
                    u32_at(command + 8),
                    u32_at(command + 12) * 16,
                ));
                symtab.push(piece(
                    "string table",
                    u32_at(command + 16),
                    u32_at(command + 20),
                ));
            }
            0xb => {
                indirect = Some(piece(
                    "indirect symbol table",
                    u32_at(command + 56),
                    u32_at(command + 60) * 4,
                ))
            }
            0x1d => signature = Some(u32_at(command + 8)),
            _ => {}
        }
        command += u32_at(command + 4);
    }
    let strings = symtab.pop().expect("LC_SYMTAB");
    let mut pieces = fixups;
    pieces.extend(function_starts);
    pieces.extend(data_in_code);
    pieces.extend(symtab);
    pieces.extend(indirect);
    pieces.push(strings);
    (
        linkedit.expect("__LINKEDIT segment"),
        pieces,
        signature.expect("LC_CODE_SIGNATURE"),
    )
}

/// Every non-empty table starts exactly where the one before it in canonical
/// order ends (an empty one sits at that point or at 0), the symbol table is
/// 8-aligned, the indirect symbol table 4-aligned, and the code signature
/// follows the string table at the next 16-byte boundary.
fn assert_canonical_linkedit(bytes: &[u8]) {
    let (linkedit, pieces, signature) = linkedit_pieces(bytes);
    let mut cursor = linkedit;
    for piece in &pieces {
        if piece.size == 0 {
            assert!(
                piece.offset == cursor || piece.offset == 0,
                "empty {} at {:#x}, expected {cursor:#x}: {pieces:#x?}",
                piece.name,
                piece.offset
            );
            continue;
        }
        assert_eq!(
            piece.offset, cursor,
            "{} out of place: {pieces:#x?}",
            piece.name
        );
        cursor += piece.size;
    }
    let at = |name: &str| pieces.iter().find(|piece| piece.name == name).unwrap();
    assert_eq!(at("symbol table").offset % 8, 0, "{pieces:#x?}");
    assert_eq!(at("indirect symbol table").offset % 4, 0, "{pieces:#x?}");
    assert_eq!(signature, cursor.next_multiple_of(16), "{pieces:#x?}");
}

/// The `LC_DYLD_INFO_ONLY` path (imports and constants), with and without
/// `--debug`, and with a rebase stream (an initializer) in front of the binds.
#[test]
fn dyld_info_linkedit_is_canonical_and_aligned() {
    let debug = debug_image();
    assert_canonical_linkedit(
        &encode_executable_bytes(ExecutableShape::Console, "le", &debug).unwrap(),
    );
    let plain = EncodedImage {
        debug_symbols: false,
        unwind: Vec::new(),
        ..debug_image()
    };
    assert_canonical_linkedit(
        &encode_executable_bytes(ExecutableShape::Console, "le", &plain).unwrap(),
    );
    for debug_symbols in [false, true] {
        let with_rebase = EncodedImage {
            initializers: vec!["_helper".to_string()],
            debug_symbols,
            ..debug_image()
        };
        assert_canonical_linkedit(
            &encode_executable_bytes(ExecutableShape::Console, "le", &with_rebase).unwrap(),
        );
    }
}

/// The import-less `LC_DYLD_CHAINED_FIXUPS` path, with and without `--debug`.
#[test]
fn chained_fixups_linkedit_is_canonical_and_aligned() {
    assert_canonical_linkedit(
        &encode_executable_bytes(ExecutableShape::Console, "le", &exit_zero_image(Vec::new()))
            .unwrap(),
    );
    let debug = EncodedImage {
        debug_symbols: true,
        unwind: Vec::new(),
        ..exit_zero_image(Vec::new())
    };
    assert_canonical_linkedit(
        &encode_executable_bytes(ExecutableShape::Console, "le", &debug).unwrap(),
    );
}

/// `_main` calls the imported `_exit(0)`; `_init0` (an initializer, so a rebase
/// stream leads the binds) returns.
#[cfg(target_os = "macos")]
fn exit_through_import_image(debug_symbols: bool) -> EncodedImage {
    let words: [u32; 3] = [
        0xD65F_03C0, // _init0: ret
        0xD280_0000, // _main:  movz x0, #0
        0x9400_0000, //         bl _exit (external branch26, patched)
    ];
    let mut text = Vec::new();
    for word in words {
        put_u32(&mut text, word);
    }
    EncodedImage {
        text,
        symbols: vec![text_symbol("_init0", 0), text_symbol("_main", 4)],
        relocations: vec![EncodedRelocation {
            offset: 8,
            target: "_exit".to_string(),
            kind: "branch26".to_string(),
            binding: "external".to_string(),
            library: Some("libSystem".to_string()),
        }],
        imports: vec![import("libSystem", "_exit")],
        initializers: vec!["_init0".to_string()],
        debug_symbols,
        ..none()
    }
}

/// Apple's own tools accept the output on every path: `dyld_info -fixups`
/// lists the binds, `install_name_tool` rewrites an `LC_RPATH` in place (it runs
/// cctools' `__LINKEDIT` order check first), and the edited binary, re-signed
/// ad hoc, still runs. `strip` and the CLI's real outputs are covered by
/// `tests/cli/cli_macho_apple_tools.rs`.
#[cfg(target_os = "macos")]
#[test]
fn apple_binary_tools_process_the_executable() {
    let run = |program: &str, args: &[&str], path: &std::path::Path| {
        let output = std::process::Command::new(program)
            .args(args)
            .arg(path)
            .output()
            .unwrap_or_else(|err| panic!("run {program}: {err}"));
        assert!(
            output.status.success(),
            "{program} {args:?} failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let rpaths = || vec!["@loader_path/aa".to_string()];
    let images = [
        (
            "imports",
            EncodedImage {
                rpaths: rpaths(),
                ..exit_through_import_image(false)
            },
        ),
        (
            "imports_debug",
            EncodedImage {
                rpaths: rpaths(),
                ..exit_through_import_image(true)
            },
        ),
        ("chained", exit_zero_image(rpaths())),
        (
            "chained_debug",
            EncodedImage {
                debug_symbols: true,
                unwind: Vec::new(),
                ..exit_zero_image(rpaths())
            },
        ),
    ];
    for (name, image) in images {
        let dir = tempfile::tempdir().unwrap();
        let path = write_executable(dir.path(), name, &image).expect("link");
        let fixups = run("dyld_info", &["-fixups"], &path);
        if !image.imports.is_empty() {
            assert!(fixups.contains("libSystem/_exit"), "{name}: {fixups}");
        }
        run(
            "install_name_tool",
            &["-rpath", "@loader_path/aa", "@loader_path/bb"],
            &path,
        );
        let commands = run("otool", &["-l"], &path);
        assert!(commands.contains("@loader_path/bb"), "{name}: {commands}");
        run("codesign", &["-f", "-s", "-"], &path);
        let status = std::process::Command::new(&path).status().expect("run");
        assert_eq!(status.code(), Some(0), "{name}");
    }
}
