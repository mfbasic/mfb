//! The Win64 unwind tables (plan-169-A §4.4): `.xdata` holds one `UNWIND_INFO`
//! per function whose prologue the encoder recorded ([`EncodedImage::unwind`]),
//! and `.pdata` one 12-byte `RUNTIME_FUNCTION` per such function, sorted by
//! address, which data directory `[3]` (Exception) points at.
//!
//! Windows reads them for every stack walk — exception dispatch, crash reports,
//! debuggers, profilers. A function with no entry is a leaf to the unwinder: its
//! return address is at `[rsp]`. That is exactly right for a function that never
//! moves `rsp` and wrong for every other, which is why every framed function gets
//! one.

use crate::arch::image::{EncodedImage, EncodedSection, UnwindOp};

/// `UNWIND_INFO` version 1, no handler flags (byte 0).
const UNWIND_INFO_VERSION_1: u8 = 1;
const UWOP_ALLOC_LARGE: u8 = 1;
const UWOP_ALLOC_SMALL: u8 = 2;
const UWOP_SAVE_NONVOL: u8 = 4;
const UWOP_SAVE_NONVOL_FAR: u8 = 5;
const UWOP_SAVE_XMM128: u8 = 8;
const UWOP_SAVE_XMM128_FAR: u8 = 9;
/// The largest allocation `UWOP_ALLOC_SMALL` expresses (`OpInfo * 8 + 8`).
const ALLOC_SMALL_MAX: u32 = 128;
/// The largest allocation the two-slot `UWOP_ALLOC_LARGE` form expresses (a
/// 16-bit count of 8-byte units).
const ALLOC_LARGE_SCALED_MAX: u32 = 0xFFFF * 8;

/// The built tables: the `.xdata` body and the `.pdata` body for a given
/// `.xdata` placement.
pub(super) struct UnwindTables {
    pub(super) xdata: Vec<u8>,
    /// Per function, in address order: (begin offset in `.text`, end offset,
    /// offset of its `UNWIND_INFO` in `.xdata`).
    entries: Vec<(u32, u32, u32)>,
}

impl UnwindTables {
    /// The tables for `image`, or `None` when no function has a prologue to
    /// describe (no `.xdata`/`.pdata` sections, no directory).
    pub(super) fn build(image: &EncodedImage) -> Result<Option<Self>, String> {
        if image.unwind.is_empty() {
            return Ok(None);
        }
        let mut starts: Vec<usize> = image
            .symbols
            .iter()
            .filter(|symbol| symbol.section == EncodedSection::Text)
            .map(|symbol| symbol.offset)
            .collect();
        starts.sort_unstable();
        starts.dedup();
        let mut records: Vec<(usize, &crate::arch::image::EncodedUnwind)> = image
            .unwind
            .iter()
            .map(|record| {
                image
                    .symbols
                    .iter()
                    .find(|symbol| {
                        symbol.section == EncodedSection::Text && symbol.name == record.function
                    })
                    .map(|symbol| (symbol.offset, record))
                    .ok_or_else(|| {
                        format!(
                            "windows linker: unwind info names '{}', which is no text symbol",
                            record.function
                        )
                    })
            })
            .collect::<Result<_, _>>()?;
        records.sort_by_key(|(start, _)| *start);
        let mut xdata = Vec::new();
        let mut entries = Vec::with_capacity(records.len());
        for (start, record) in records {
            let end = starts
                .iter()
                .copied()
                .find(|&offset| offset > start)
                .unwrap_or(image.text.len());
            let info = xdata.len() as u32;
            xdata.extend(unwind_info(&record.function, &record.ops)?);
            entries.push((start as u32, end as u32, info));
        }
        Ok(Some(UnwindTables { xdata, entries }))
    }

    /// The `.pdata` body: `RUNTIME_FUNCTION { BeginAddress, EndAddress,
    /// UnwindInfoAddress }`, all image RVAs, sorted by `BeginAddress`.
    pub(super) fn pdata(&self, text_rva: u32, xdata_rva: u32) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.entries.len() * 12);
        for &(begin, end, info) in &self.entries {
            bytes.extend_from_slice(&(text_rva + begin).to_le_bytes());
            bytes.extend_from_slice(&(text_rva + end).to_le_bytes());
            bytes.extend_from_slice(&(xdata_rva + info).to_le_bytes());
        }
        bytes
    }
}

/// One function's `UNWIND_INFO`: the header, then its unwind codes in
/// **descending** prologue-offset order (the unwinder undoes the last step
/// first), padded to an even slot count, the whole record a multiple of 4 bytes.
/// `ops` is in code order, each with the offset where its instruction ends.
pub(super) fn unwind_info(function: &str, ops: &[(u8, UnwindOp)]) -> Result<Vec<u8>, String> {
    let mut codes: Vec<[u8; 2]> = Vec::new();
    for &(end, op) in ops.iter().rev() {
        let slot = |op: u8, info: u8| [end, op | (info << 4)];
        let half = |value: u32| [(value & 0xFF) as u8, (value >> 8) as u8];
        let words = |value: u32| [half(value & 0xFFFF), half(value >> 16)];
        let misaligned = |what: &str, value: u32, unit: u32| {
            format!(
                "function '{function}': {what} {value} is not a multiple of {unit}, which \
                 its unwind info cannot express"
            )
        };
        match op {
            UnwindOp::Alloc(bytes) => {
                if bytes == 0 || bytes % 8 != 0 {
                    return Err(misaligned("frame allocation", bytes, 8));
                }
                if bytes <= ALLOC_SMALL_MAX {
                    codes.push(slot(UWOP_ALLOC_SMALL, (bytes / 8 - 1) as u8));
                } else if bytes <= ALLOC_LARGE_SCALED_MAX {
                    codes.push(slot(UWOP_ALLOC_LARGE, 0));
                    codes.push(half(bytes / 8));
                } else {
                    codes.push(slot(UWOP_ALLOC_LARGE, 1));
                    codes.extend(words(bytes));
                }
            }
            UnwindOp::SaveNonvol { reg, offset } => {
                if offset % 8 != 0 {
                    return Err(misaligned("save offset", offset, 8));
                }
                if offset / 8 <= 0xFFFF {
                    codes.push(slot(UWOP_SAVE_NONVOL, reg));
                    codes.push(half(offset / 8));
                } else {
                    codes.push(slot(UWOP_SAVE_NONVOL_FAR, reg));
                    codes.extend(words(offset));
                }
            }
            UnwindOp::SaveXmm128 { reg, offset } => {
                if offset % 16 != 0 {
                    return Err(misaligned("xmm save offset", offset, 16));
                }
                if offset / 16 <= 0xFFFF {
                    codes.push(slot(UWOP_SAVE_XMM128, reg));
                    codes.push(half(offset / 16));
                } else {
                    codes.push(slot(UWOP_SAVE_XMM128_FAR, reg));
                    codes.extend(words(offset));
                }
            }
        }
    }
    let count = u8::try_from(codes.len()).map_err(|_| {
        format!(
            "function '{function}' needs {} unwind code slots; at most 255 fit",
            codes.len()
        )
    })?;
    let size_of_prolog = ops.last().map_or(0, |&(end, _)| end);
    let mut bytes = vec![UNWIND_INFO_VERSION_1, size_of_prolog, count, 0];
    for code in &codes {
        bytes.extend_from_slice(code);
    }
    if codes.len() % 2 == 1 {
        bytes.extend_from_slice(&[0, 0]);
    }
    Ok(bytes)
}
