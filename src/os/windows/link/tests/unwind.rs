//! plan-169-A Phase 3: the linked `.exe` carries `.xdata` and `.pdata`, data
//! directory `[3]` points at `.pdata`, and every `RUNTIME_FUNCTION` and
//! `UNWIND_INFO` decodes back to what the encoder recorded.

use super::*;
use crate::arch::image::{EncodedUnwind, UnwindOp};

/// A text image of four functions at 0x00, 0x40, 0x80, 0xC0 (listed out of
/// address order), three with prologue records.
fn framed_image() -> EncodedImage {
    let mut img = image(vec![0xC3; 0x100]);
    img.symbols = ["_start", "c", "a", "b"]
        .iter()
        .zip([0x00, 0xC0, 0x40, 0x80])
        .map(|(name, offset)| EncodedSymbol {
            name: name.to_string(),
            section: EncodedSection::Text,
            offset,
        })
        .collect();
    img.unwind = vec![
        // c: ALLOC_LARGE, 32-bit form (≥ 512 KiB), and the far saves.
        EncodedUnwind {
            function: "c".to_string(),
            ops: vec![
                (11, UnwindOp::Alloc(0x0010_0008)),
                (
                    19,
                    UnwindOp::SaveNonvol {
                        reg: 3,
                        offset: 0x8_0000,
                    },
                ),
                (
                    27,
                    UnwindOp::SaveXmm128 {
                        reg: 9,
                        offset: 0x10_0000,
                    },
                ),
            ],
        },
        // a: ALLOC_SMALL and one SAVE_NONVOL (3 slots: padded to 4).
        EncodedUnwind {
            function: "a".to_string(),
            ops: vec![
                (4, UnwindOp::Alloc(0x28)),
                (
                    9,
                    UnwindOp::SaveNonvol {
                        reg: 12,
                        offset: 0x20,
                    },
                ),
            ],
        },
        // b: ALLOC_LARGE, 16-bit form, and a SAVE_XMM128 (4 slots: no pad).
        EncodedUnwind {
            function: "b".to_string(),
            ops: vec![
                (7, UnwindOp::Alloc(0x3518)),
                (
                    15,
                    UnwindOp::SaveXmm128 {
                        reg: 6,
                        offset: 0x30,
                    },
                ),
            ],
        },
    ];
    img
}

fn exception_directory(bytes: &[u8]) -> (u32, u32) {
    let opt = le_u32(bytes, 0x3C) as usize + 24;
    (
        le_u32(bytes, opt + 112 + 3 * 8),
        le_u32(bytes, opt + 112 + 3 * 8 + 4),
    )
}

#[test]
fn pdata_is_sorted_with_extents_and_directory_three_points_at_it() {
    let bytes = write_executable(&framed_image(), false, None, None).expect("link");
    let (pdata_va, pdata_size) = section_extent(&bytes, b".pdata").expect(".pdata");
    let (xdata_va, _) = section_extent(&bytes, b".xdata").expect(".xdata");
    let (reloc_va, _) = section_extent(&bytes, b".reloc").expect(".reloc");
    let (note_va, _) = section_extent(&bytes, b".mfbnote").expect(".mfbnote");
    let (text_va, _) = section_extent(&bytes, b".text").expect(".text");
    assert!(reloc_va < xdata_va && xdata_va < pdata_va && pdata_va < note_va);
    assert_eq!(exception_directory(&bytes), (pdata_va, pdata_size));
    assert_eq!(pdata_size, 36);
    let pdata = read_at_rva(&bytes, pdata_va, 36);
    let entries: Vec<(u32, u32, u32)> = (0..3)
        .map(|i| {
            (
                le_u32(&pdata, i * 12) - text_va,
                le_u32(&pdata, i * 12 + 4) - text_va,
                le_u32(&pdata, i * 12 + 8) - xdata_va,
            )
        })
        .collect();
    // Sorted by address; each ends where the next function starts, the last at
    // the end of the encoded text. `UNWIND_INFO`s are laid out in that order,
    // each a multiple of 4 bytes (a: 4 + 4 slots, b: 4 + 4 slots).
    assert_eq!(
        entries,
        vec![(0x40, 0x80, 0), (0x80, 0xC0, 12), (0xC0, 0x100, 24)]
    );
}

fn info_at(bytes: &[u8], index: usize) -> Vec<u8> {
    let (pdata_va, _) = section_extent(bytes, b".pdata").expect(".pdata");
    let rva = le_u32(&read_at_rva(bytes, pdata_va + 12 * index as u32, 12), 8);
    let header = read_at_rva(bytes, rva, 4);
    let slots = usize::from(header[2]).next_multiple_of(2);
    read_at_rva(bytes, rva, 4 + 2 * slots)
}

#[test]
fn every_unwind_code_form_decodes_slot_by_slot() {
    let bytes = write_executable(&framed_image(), false, None, None).expect("link");
    // a: version 1, prolog 9, 3 codes + pad. Codes in descending offset order:
    // SAVE_NONVOL r12 (op 4, info 12) @9 then its offset/8; ALLOC_SMALL
    // (op 2, info 0x28/8-1 = 4) @4; one zero pad slot.
    assert_eq!(
        info_at(&bytes, 0),
        vec![1, 9, 3, 0, 9, 0xC4, 4, 0, 4, 0x42, 0, 0]
    );
    // b: SAVE_XMM128 xmm6 (op 8, info 6) @15, offset/16 = 3; ALLOC_LARGE
    // 16-bit form (op 1, info 0) @7, size/8 = 0x6A3. Four slots, no pad.
    assert_eq!(
        info_at(&bytes, 1),
        vec![1, 15, 4, 0, 15, 0x68, 3, 0, 7, 0x01, 0xA3, 0x06]
    );
    // c: SAVE_XMM128_FAR xmm9 (op 9) @27 + 32-bit offset; SAVE_NONVOL_FAR rbx
    // (op 5, info 3) @19 + 32-bit offset; ALLOC_LARGE 32-bit form (op 1,
    // info 1) @11 + 32-bit size. Nine slots, padded to ten.
    assert_eq!(
        info_at(&bytes, 2),
        vec![
            1, 27, 9, 0, //
            27, 0x99, 0x00, 0x00, 0x10, 0x00, //
            19, 0x35, 0x00, 0x00, 0x08, 0x00, //
            11, 0x11, 0x08, 0x00, 0x10, 0x00, //
            0, 0,
        ]
    );
}

#[test]
fn an_image_with_no_prologue_record_has_no_unwind_tables() {
    let bytes = write_executable(&image(vec![0xC3]), false, None, None).expect("link");
    assert!(section_named(&bytes, b".pdata").is_none());
    assert!(section_named(&bytes, b".xdata").is_none());
    assert_eq!(exception_directory(&bytes), (0, 0));
}

#[test]
fn a_misaligned_save_offset_is_refused() {
    let mut img = framed_image();
    img.unwind[1].ops[1].1 = UnwindOp::SaveNonvol {
        reg: 12,
        offset: 0x21,
    };
    let error = write_executable(&img, false, None, None)
        .err()
        .expect("a save offset the codes cannot scale must not link");
    assert!(
        error.contains("'a'") && error.contains("multiple of 8"),
        "{error}"
    );
}
