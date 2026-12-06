use std::collections::HashMap;
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

const UTF8PROC_DATA: &str = include_str!("../../third_party/utf8proc/utf8proc_data.c");
/// The Unicode release of the vendored utf8proc data (bug-906): the grapheme
/// boundary class of every code point, assigned or not, comes from these two.
const GRAPHEME_BREAK_PROPERTY: &str =
    include_str!("../../third_party/unicode/GraphemeBreakProperty-17.0.0.txt");
const EMOJI_DATA: &str = include_str!("../../third_party/unicode/emoji-data-17.0.0.txt");
const U16_MAX: u16 = u16::MAX;

pub(crate) struct UnicodeRuntimeTables {
    pub(crate) stage1: Vec<u16>,
    pub(crate) stage2: Vec<u16>,
    pub(crate) properties: Vec<PackedProperty>,
    pub(crate) combinations_second: Vec<u32>,
    pub(crate) combinations_combined: Vec<u32>,
    pub(crate) nfd_entries: Vec<NfdEntry>,
    pub(crate) nfd_sequences: Vec<u32>,
    pub(crate) uppercase_entries: Vec<NfdEntry>,
    pub(crate) uppercase_sequences: Vec<u32>,
    pub(crate) lowercase_entries: Vec<NfdEntry>,
    pub(crate) lowercase_sequences: Vec<u32>,
    pub(crate) casefold_entries: Vec<NfdEntry>,
    pub(crate) casefold_sequences: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PackedProperty {
    pub(crate) combining_class: u16,
    pub(crate) comb_index: u16,
    pub(crate) comb_length: u16,
    pub(crate) flags: u16,
    pub(crate) boundclass: u16,
    pub(crate) indic_conjunct_break: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NfdEntry {
    pub(crate) codepoint: u32,
    pub(crate) sequence_offset: u32,
    pub(crate) sequence_length: u32,
}

impl PackedProperty {
    const COMB_IS_SECOND: u16 = 1 << 0;
    const COMP_EXCLUSION: u16 = 1 << 1;
    const IGNORABLE: u16 = 1 << 2;
    const CONTROL_BOUNDARY: u16 = 1 << 3;
    // plan-70-A: the vendored `charwidth:2` (0/1/2 terminal columns) and
    // `ambiguous_width:1` (East Asian Ambiguous) fields pack into the previously
    // unused `flags` bits 4–6.
    const CHARWIDTH_SHIFT: u16 = 4;
    const CHARWIDTH_MASK: u16 = 0b11 << 4;
    const AMBIGUOUS: u16 = 1 << 6;
    /// bug-1788: the Unicode `Emoji` property (`emoji-data.txt`), which utf8proc's
    /// data does not carry. It is what lets a following U+FE0F make a base
    /// character an emoji presentation sequence (`_mfb_rt_cell_cluster`).
    const EMOJI: u16 = 1 << 7;

    /// The terminal display width (0/1/2 columns) of this codepoint, from the
    /// utf8proc `charwidth` field packed into `flags` bits 4–5. This is retained
    /// as a test oracle for the shipped table; generated code reads the same bits
    /// directly out of the embedded table.
    #[cfg(test)]
    pub(crate) fn charwidth(&self) -> u16 {
        (self.flags & Self::CHARWIDTH_MASK) >> Self::CHARWIDTH_SHIFT
    }

    fn encode_le(&self, output: &mut Vec<u8>) {
        // 6 live u16 fields = a 12-byte record. Offsets: combining_class 0,
        // comb_index 2, comb_length 4, flags 6, boundclass 8,
        // indic_conjunct_break 10. Must match the reader offsets in
        // `target/shared/code/private/unicode.rs`.
        for value in [
            self.combining_class,
            self.comb_index,
            self.comb_length,
            self.flags,
            self.boundclass,
            self.indic_conjunct_break,
        ] {
            output.extend_from_slice(&value.to_le_bytes());
        }
    }
}

pub(crate) fn tables() -> &'static UnicodeRuntimeTables {
    static TABLES: OnceLock<UnicodeRuntimeTables> = OnceLock::new();
    TABLES.get_or_init(parse_tables)
}

pub(crate) fn stage1_hex() -> String {
    u16_hex(&tables().stage1)
}

pub(crate) fn stage2_hex() -> String {
    u16_hex(&tables().stage2)
}

pub(crate) fn properties_hex() -> String {
    let mut bytes = Vec::new();
    for property in &tables().properties {
        property.encode_le(&mut bytes);
    }
    bytes_hex(&bytes)
}

/// The two-stage trie lookup, in Rust.
///
/// The emitted runtime performs this same lookup itself, against the same tables,
/// in generated code. This Rust copy is the executable statement of the algorithm:
/// the specification cites it by name (`unicode/01_tables-and-algorithms.md:57`,
/// `[[src/unicode/runtime_tables.rs:property_for_codepoint]]`), and its own tests
/// check the shipped tables actually decode. Deleting it would leave the spec
/// citing nothing and the tables checked only indirectly (bug-326-D4).
// Test-only executable oracle for the emitted two-stage lookup and packed table.
#[cfg(test)]
pub(crate) fn property_for_codepoint(codepoint: u32) -> PackedProperty {
    let tables = tables();
    // The two-stage trie only covers U+0000..=U+10FFFF; anything above has no
    // stage1 slot. utf8proc's own `utf8proc_get_property` returns the index-0
    // (unassigned) property for `uc >= 0x110000` rather than indexing OOB, so
    // the reference lookup matches instead of panicking (bug-394 item 11).
    if codepoint > 0x10FFFF {
        return tables.properties[0];
    }
    let stage1 = tables.stage1[(codepoint >> 8) as usize] as usize;
    let stage2 = tables.stage2[stage1 + (codepoint & 0xff) as usize] as usize;
    tables.properties[stage2]
}

pub(crate) fn combinations_second_hex() -> String {
    u32_hex(&tables().combinations_second)
}

pub(crate) fn combinations_combined_hex() -> String {
    u32_hex(&tables().combinations_combined)
}

pub(crate) fn nfd_entries_hex() -> String {
    let mut bytes = Vec::with_capacity(tables().nfd_entries.len() * 16);
    for entry in &tables().nfd_entries {
        bytes.extend_from_slice(&entry.codepoint.to_le_bytes());
        bytes.extend_from_slice(&entry.sequence_offset.to_le_bytes());
        bytes.extend_from_slice(&entry.sequence_length.to_le_bytes());
        bytes.extend_from_slice(&0_u32.to_le_bytes());
    }
    bytes_hex(&bytes)
}

pub(crate) fn nfd_sequences_hex() -> String {
    u32_hex(&tables().nfd_sequences)
}

pub(crate) fn uppercase_entries_hex() -> String {
    mapping_entries_hex(&tables().uppercase_entries)
}

pub(crate) fn uppercase_sequences_hex() -> String {
    u32_hex(&tables().uppercase_sequences)
}

pub(crate) fn lowercase_entries_hex() -> String {
    mapping_entries_hex(&tables().lowercase_entries)
}

pub(crate) fn lowercase_sequences_hex() -> String {
    u32_hex(&tables().lowercase_sequences)
}

pub(crate) fn casefold_entries_hex() -> String {
    mapping_entries_hex(&tables().casefold_entries)
}

pub(crate) fn casefold_sequences_hex() -> String {
    u32_hex(&tables().casefold_sequences)
}

fn parse_tables() -> UnicodeRuntimeTables {
    let (nfd_entries, nfd_sequences) = build_nfd_tables();
    let (uppercase_entries, uppercase_sequences) = build_mapping_tables(|value| {
        super::casemap::upper_char(value)
            .map(|ch| ch as u32)
            .collect()
    });
    let (lowercase_entries, lowercase_sequences) = build_mapping_tables(|value| {
        super::casemap::lower_char(value)
            .map(|ch| ch as u32)
            .collect()
    });
    let (casefold_entries, casefold_sequences) = build_mapping_tables(|value| {
        super::casefold::fold_char(value)
            .map(|ch| ch as u32)
            .collect()
    });
    let (stage1, stage2, properties) = with_ucd_overlay(
        parse_numeric_array("utf8proc_stage1table")
            .into_iter()
            .map(to_u16)
            .collect(),
        parse_numeric_array("utf8proc_stage2table")
            .into_iter()
            .map(to_u16)
            .collect(),
        parse_properties(),
    );
    UnicodeRuntimeTables {
        stage1,
        stage2,
        properties,
        combinations_second: parse_numeric_array("utf8proc_combinations_second")
            .into_iter()
            .map(to_u32)
            .collect(),
        combinations_combined: parse_numeric_array("utf8proc_combinations_combined")
            .into_iter()
            .map(to_u32)
            .collect(),
        nfd_entries,
        nfd_sequences,
        uppercase_entries,
        uppercase_sequences,
        lowercase_entries,
        lowercase_sequences,
        casefold_entries,
        casefold_sequences,
    }
}

fn build_nfd_tables() -> (Vec<NfdEntry>, Vec<u32>) {
    build_mapping_tables(|value| value.to_string().nfd().map(|ch| ch as u32).collect())
}

fn build_mapping_tables<F>(mut mapped: F) -> (Vec<NfdEntry>, Vec<u32>)
where
    F: FnMut(char) -> Vec<u32>,
{
    let mut entries = Vec::new();
    let mut sequences = Vec::new();
    for codepoint in 0..=0x10ffff {
        let Some(value) = char::from_u32(codepoint) else {
            continue;
        };
        let sequence = mapped(value);
        if sequence.len() == 1 && sequence[0] == codepoint {
            continue;
        }
        let sequence_offset = sequences.len() as u32;
        let sequence_length = sequence.len() as u32;
        sequences.extend(sequence);
        entries.push(NfdEntry {
            codepoint,
            sequence_offset,
            sequence_length,
        });
    }
    (entries, sequences)
}

fn mapping_entries_hex(entries: &[NfdEntry]) -> String {
    let mut bytes = Vec::with_capacity(entries.len() * 16);
    for entry in entries {
        bytes.extend_from_slice(&entry.codepoint.to_le_bytes());
        bytes.extend_from_slice(&entry.sequence_offset.to_le_bytes());
        bytes.extend_from_slice(&entry.sequence_length.to_le_bytes());
        bytes.extend_from_slice(&0_u32.to_le_bytes());
    }
    bytes_hex(&bytes)
}

fn parse_numeric_array(name: &str) -> Vec<i64> {
    let body = array_body(name);
    body.split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(parse_value)
        .collect()
}

fn parse_properties() -> Vec<PackedProperty> {
    let body = array_body("utf8proc_properties");
    body.lines()
        .filter_map(|line| {
            let start = line.find('{')?;
            let end = line.rfind('}')?;
            let fields = line[start + 1..end]
                .split(',')
                .map(str::trim)
                .filter(|field| !field.is_empty())
                .collect::<Vec<_>>();
            assert_eq!(fields.len(), 21, "unexpected utf8proc property field count");

            let mut flags = 0_u16;
            if parse_bool(fields[11]) {
                flags |= PackedProperty::COMB_IS_SECOND;
            }
            if parse_bool(fields[13]) {
                flags |= PackedProperty::COMP_EXCLUSION;
            }
            if parse_bool(fields[14]) {
                flags |= PackedProperty::IGNORABLE;
            }
            if parse_bool(fields[15]) {
                flags |= PackedProperty::CONTROL_BOUNDARY;
            }
            // charwidth (field 16) is an integer 0/1/2; ambiguous_width (field 17)
            // is emitted inconsistently in utf8proc_data.c — the index-0 record
            // uses the integer `0`, every other row uses `false`/`true` — so it
            // must go through `parse_value` (which maps both), NOT `parse_bool`
            // (which panics on `0`). Verified by reading rows 0/1 of the table.
            let charwidth = to_u16(parse_value(fields[16]));
            flags |=
                (charwidth << PackedProperty::CHARWIDTH_SHIFT) & PackedProperty::CHARWIDTH_MASK;
            if parse_value(fields[17]) != 0 {
                flags |= PackedProperty::AMBIGUOUS;
            }

            Some(PackedProperty {
                combining_class: to_u16(parse_value(fields[1])),
                comb_index: to_u16(parse_value(fields[9])),
                comb_length: to_u16(parse_value(fields[10])),
                flags,
                boundclass: to_u16(parse_value(fields[19])),
                indic_conjunct_break: to_u16(parse_value(fields[20])),
            })
        })
        .collect()
}

/// bug-906, bug-1788: the utf8proc trie with every code point's boundary class set
/// to its [`ucd_boundclasses`] value and its `EMOJI` flag set to the vendored
/// `emoji-data.txt`'s `Emoji` property ([`ucd_emoji`]). utf8proc gives an unassigned
/// code point its default record, whose class is OTHER, while the UCD gives reserved
/// Default_Ignorable code points `Control` and reserved emoji-block ones
/// Extended_Pictographic; and utf8proc carries no `Emoji` property at all.
///
/// A code point whose record carries another class or flag gets a copy of that
/// record with the UCD values, added once per (record, class, emoji) triple. A
/// 256-entry stage2 block that changes is appended (shared between stage1 slots when
/// identical), never rewritten in place: utf8proc shares blocks between stage1
/// slots, so an in-place edit would reach code points the overlay does not name.
/// Blocks that do not change keep their utf8proc offsets.
fn with_ucd_overlay(
    stage1: Vec<u16>,
    mut stage2: Vec<u16>,
    mut properties: Vec<PackedProperty>,
) -> (Vec<u16>, Vec<u16>, Vec<PackedProperty>) {
    let ucd = ucd_boundclasses();
    let emoji = ucd_emoji();
    let mut derived: HashMap<(u16, u16, bool), u16> = HashMap::new();
    let mut appended: HashMap<Vec<u16>, u16> = HashMap::new();
    let mut new_stage1 = Vec::with_capacity(stage1.len());
    for (high, &base) in stage1.iter().enumerate() {
        let base = base as usize;
        let original = &stage2[base..base + 256];
        let block: Vec<u16> = original
            .iter()
            .enumerate()
            .map(|(low, &index)| {
                let class = ucd[(high << 8) | low];
                let is_emoji = emoji[(high << 8) | low];
                let record = properties[index as usize];
                if record.boundclass == class
                    && (record.flags & PackedProperty::EMOJI != 0) == is_emoji
                {
                    return index;
                }
                *derived.entry((index, class, is_emoji)).or_insert_with(|| {
                    let flags = (record.flags & !PackedProperty::EMOJI)
                        | if is_emoji { PackedProperty::EMOJI } else { 0 };
                    properties.push(PackedProperty {
                        boundclass: class,
                        flags,
                        ..record
                    });
                    to_u16((properties.len() - 1) as i64)
                })
            })
            .collect();
        if block == original {
            new_stage1.push(base as u16);
            continue;
        }
        let offset = *appended.entry(block).or_insert_with_key(|block| {
            let offset = to_u16(stage2.len() as i64);
            stage2.extend_from_slice(block);
            offset
        });
        new_stage1.push(offset);
    }
    (new_stage1, stage2, properties)
}

/// Whether each code point U+0000..=U+10FFFF has the Unicode `Emoji` property, from
/// the vendored `emoji-data.txt` (the release utf8proc's data tracks).
fn ucd_emoji() -> Vec<bool> {
    let mut emoji = vec![false; 0x110000];
    for (range, value) in ucd_records(EMOJI_DATA) {
        if value == "Emoji" {
            for codepoint in range {
                emoji[codepoint] = true;
            }
        }
    }
    emoji
}

/// The UAX #29 boundary class of every code point U+0000..=U+10FFFF, in
/// utf8proc's `UTF8PROC_BOUNDCLASS_*` numbering: its GraphemeBreakProperty.txt
/// value, else EXTENDED_PICTOGRAPHIC when emoji-data.txt lists it, else OTHER.
/// The two files list unassigned code points too, which utf8proc's table does not.
fn ucd_boundclasses() -> Vec<u16> {
    let other = boundclass_value("UTF8PROC_BOUNDCLASS_OTHER");
    let mut classes = vec![other; 0x110000];
    let mut pictographic = vec![false; 0x110000];
    for (range, value) in ucd_records(GRAPHEME_BREAK_PROPERTY) {
        let class = match value {
            "Prepend" => "PREPEND",
            "CR" => "CR",
            "LF" => "LF",
            "Control" => "CONTROL",
            "Extend" => "EXTEND",
            "Regional_Indicator" => "REGIONAL_INDICATOR",
            "SpacingMark" => "SPACINGMARK",
            "L" => "L",
            "V" => "V",
            "T" => "T",
            "LV" => "LV",
            "LVT" => "LVT",
            "ZWJ" => "ZWJ",
            other => panic!("unknown Grapheme_Cluster_Break value `{other}`"),
        };
        let class = boundclass_value(&format!("UTF8PROC_BOUNDCLASS_{class}"));
        for codepoint in range {
            classes[codepoint] = class;
        }
    }
    for (range, value) in ucd_records(EMOJI_DATA) {
        if value == "Extended_Pictographic" {
            for codepoint in range {
                pictographic[codepoint] = true;
            }
        }
    }
    let extended_pictographic = boundclass_value("UTF8PROC_BOUNDCLASS_EXTENDED_PICTOGRAPHIC");
    for (class, pictographic) in classes.iter_mut().zip(pictographic) {
        if pictographic && *class == other {
            *class = extended_pictographic;
        }
    }
    classes
}

/// The `range ; value` records of a UCD data file, comments and blanks skipped.
fn ucd_records(file: &str) -> impl Iterator<Item = (std::ops::RangeInclusive<usize>, &str)> {
    file.lines().filter_map(|line| {
        let data = line.split('#').next()?.trim();
        if data.is_empty() {
            return None;
        }
        let (range, value) = data.split_once(';')?;
        let range = range.trim();
        let (first, last) = range.split_once("..").unwrap_or((range, range));
        let parse = |hex: &str| usize::from_str_radix(hex, 16).expect("UCD code point");
        Some((parse(first)..=parse(last), value.trim()))
    })
}

fn array_body(name: &str) -> &'static str {
    let marker = "static const ".to_string();
    let start = UTF8PROC_DATA
        .find(&marker)
        .and_then(|index| {
            UTF8PROC_DATA[index..]
                .find(&format!("{name}[] = {{"))
                .map(|offset| index + offset)
        })
        .unwrap_or_else(|| panic!("utf8proc table `{name}` not found"));
    let body_start = UTF8PROC_DATA[start..]
        .find('{')
        .map(|offset| start + offset + 1)
        .expect("utf8proc table open brace");
    let body_end = UTF8PROC_DATA[body_start..]
        .find("};")
        .map(|offset| body_start + offset)
        .expect("utf8proc table close brace");
    &UTF8PROC_DATA[body_start..body_end]
}

fn parse_value(value: &str) -> i64 {
    match value {
        "UINT16_MAX" => U16_MAX as i64,
        "true" => 1,
        "false" => 0,
        // The general-category (field 0), bidi-class (field 2), and
        // decomposition (fields 3–7: decomp_type + the case/decomp seqindexes)
        // columns are never consumed — `parse_properties` reads only fields
        // 1,9–11,13–17,19,20 — so a `UTF8PROC_CATEGORY_*`/`UTF8PROC_DECOMP_TYPE_*`
        // string never reaches here. Bidi class still maps (to 0) for symmetry;
        // the 30-arm category lookup and the 16-arm decomp_type lookup it used
        // to need were dead and were removed (bug-343 A4; plan-77 U1).
        _ if value.starts_with("UTF8PROC_BIDI_CLASS_") => 0,
        _ if value.starts_with("UTF8PROC_BOUNDCLASS_") => boundclass_value(value) as i64,
        _ if value.starts_with("UTF8PROC_INDIC_CONJUNCT_BREAK_") => {
            indic_conjunct_break_value(value) as i64
        }
        _ => {
            if let Some(hex) = value.strip_prefix("0x") {
                i64::from_str_radix(hex, 16).expect("utf8proc hex integer")
            } else {
                value.parse::<i64>().expect("utf8proc integer")
            }
        }
    }
}

fn parse_bool(value: &str) -> bool {
    match value {
        "true" => true,
        "false" => false,
        other => panic!("utf8proc boolean field `{other}` is not true/false"),
    }
}

fn to_u16(value: i64) -> u16 {
    u16::try_from(value).expect("utf8proc value fits u16")
}

fn to_u32(value: i64) -> u32 {
    u32::try_from(value).expect("utf8proc value fits u32")
}

fn u16_hex(values: &[u16]) -> String {
    let mut bytes = Vec::with_capacity(values.len() * 2);
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes_hex(&bytes)
}

fn u32_hex(values: &[u32]) -> String {
    let mut bytes = Vec::with_capacity(values.len() * 4);
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes_hex(&bytes)
}

fn bytes_hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push_str(&format!("{byte:02x}"));
    }
    output
}

fn boundclass_value(value: &str) -> u16 {
    match value {
        "UTF8PROC_BOUNDCLASS_START" => 0,
        "UTF8PROC_BOUNDCLASS_OTHER" => 1,
        "UTF8PROC_BOUNDCLASS_CR" => 2,
        "UTF8PROC_BOUNDCLASS_LF" => 3,
        "UTF8PROC_BOUNDCLASS_CONTROL" => 4,
        "UTF8PROC_BOUNDCLASS_EXTEND" => 5,
        "UTF8PROC_BOUNDCLASS_L" => 6,
        "UTF8PROC_BOUNDCLASS_V" => 7,
        "UTF8PROC_BOUNDCLASS_T" => 8,
        "UTF8PROC_BOUNDCLASS_LV" => 9,
        "UTF8PROC_BOUNDCLASS_LVT" => 10,
        "UTF8PROC_BOUNDCLASS_REGIONAL_INDICATOR" => 11,
        "UTF8PROC_BOUNDCLASS_SPACINGMARK" => 12,
        "UTF8PROC_BOUNDCLASS_PREPEND" => 13,
        "UTF8PROC_BOUNDCLASS_ZWJ" => 14,
        "UTF8PROC_BOUNDCLASS_E_BASE" => 15,
        "UTF8PROC_BOUNDCLASS_E_MODIFIER" => 16,
        "UTF8PROC_BOUNDCLASS_GLUE_AFTER_ZWJ" => 17,
        "UTF8PROC_BOUNDCLASS_E_BASE_GAZ" => 18,
        "UTF8PROC_BOUNDCLASS_EXTENDED_PICTOGRAPHIC" => 19,
        "UTF8PROC_BOUNDCLASS_E_ZWG" => 20,
        other => panic!("unknown utf8proc boundclass `{other}`"),
    }
}

fn indic_conjunct_break_value(value: &str) -> u16 {
    match value {
        "UTF8PROC_INDIC_CONJUNCT_BREAK_NONE" => 0,
        "UTF8PROC_INDIC_CONJUNCT_BREAK_LINKER" => 1,
        "UTF8PROC_INDIC_CONJUNCT_BREAK_CONSONANT" => 2,
        "UTF8PROC_INDIC_CONJUNCT_BREAK_EXTEND" => 3,
        other => panic!("unknown utf8proc indic conjunct break `{other}`"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_utf8proc_runtime_tables() {
        // The scrape of the vendored utf8proc arrays.
        assert_eq!(parse_numeric_array("utf8proc_stage1table").len(), 4352);
        assert_eq!(parse_numeric_array("utf8proc_stage2table").len(), 46336);
        assert_eq!(parse_properties().len(), 8385);
        // The shipped trie: utf8proc's, plus the stage2 blocks and records the UCD
        // boundary-class and `Emoji` overlay adds (bug-906, bug-1788).
        let tables = tables();
        assert_eq!(tables.stage1.len(), 4352);
        assert_eq!(tables.stage2.len(), 53760);
        assert_eq!(tables.properties.len(), 8427);
        assert_eq!(
            tables.combinations_second.len(),
            tables.combinations_combined.len()
        );
        assert_eq!(tables.combinations_second.len(), 961);
        assert!(!tables.nfd_entries.is_empty());
        assert!(!tables.nfd_sequences.is_empty());
    }

    #[test]
    fn unassigned_codepoints_carry_their_ucd_boundclass() {
        // bug-906: utf8proc gives every unassigned code point its default record
        // (OTHER), but GraphemeBreakProperty.txt assigns reserved Default_Ignorable
        // code points `Control` and emoji-data.txt marks reserved emoji-block code
        // points Extended_Pictographic. The runtime trie carries the UCD value.
        for control in [
            0x2065, 0xfff0, 0xfff8, 0xe0000, 0xe0002, 0xe001f, 0xe0080, 0xe0fff,
        ] {
            assert_eq!(
                property_for_codepoint(control).boundclass,
                4,
                "U+{control:X}"
            );
        }
        for pictographic in [0x1f02c, 0x1f02f, 0x1fa58, 0x1fafa, 0x1fffd] {
            assert_eq!(
                property_for_codepoint(pictographic).boundclass,
                19,
                "U+{pictographic:X}"
            );
        }
        // Every other field of such a code point is still the unassigned record's.
        let mut unassigned = tables().properties[0];
        unassigned.boundclass = 4;
        assert_eq!(property_for_codepoint(0xe0fff), unassigned);
    }

    #[test]
    fn every_codepoint_boundclass_matches_the_vendored_ucd() {
        let ucd = ucd_boundclasses();
        for codepoint in 0..=0x10ffff_u32 {
            assert_eq!(
                property_for_codepoint(codepoint).boundclass,
                ucd[codepoint as usize],
                "U+{codepoint:04X}"
            );
        }
    }

    /// bug-1788: the `EMOJI` flag of every code point is the vendored `emoji-data.txt`'s
    /// `Emoji` property, and no other flag bit moved.
    #[test]
    fn every_codepoint_emoji_flag_matches_the_vendored_ucd() {
        let ucd = ucd_emoji();
        for codepoint in 0..=0x10ffff_u32 {
            assert_eq!(
                property_for_codepoint(codepoint).flags & PackedProperty::EMOJI != 0,
                ucd[codepoint as usize],
                "U+{codepoint:04X}"
            );
        }
        for emoji in [0x23, 0x2a, 0x31, 0xa9, 0x263a, 0x2764, 0x1f3f3, 0x1f600] {
            assert!(ucd[emoji], "U+{emoji:X} is an Emoji");
        }
        for plain in [
            0x20, 0x41, 0x65, 0x301, 0x200d, 0xfe0e, 0xfe0f, 0x20e3, 0x65e5,
        ] {
            assert!(!ucd[plain], "U+{plain:X} is not an Emoji");
        }
        // The overlay only adds the flag: the width, the ambiguity and the
        // composition bits are utf8proc's.
        assert_eq!(property_for_codepoint(0x2764).charwidth(), 1);
        assert_eq!(property_for_codepoint(0x1f600).charwidth(), 2);
        assert_eq!(property_for_codepoint(0xfe0f).charwidth(), 0);
    }

    #[test]
    fn packs_properties_as_fixed_size_records() {
        let hex = properties_hex();
        assert_eq!(hex.len(), tables().properties.len() * 12 * 2);
    }

    #[test]
    fn looks_up_grapheme_break_properties() {
        assert_eq!(property_for_codepoint('a' as u32).boundclass, 1);
        assert_eq!(property_for_codepoint(0x0301).boundclass, 5);
        assert_eq!(property_for_codepoint(0x200d).boundclass, 14);
        assert_eq!(property_for_codepoint(0x1f1fa).boundclass, 11);
        assert_eq!(property_for_codepoint(0x1f468).boundclass, 19);
    }

    #[test]
    fn charwidth_field_is_parsed_from_the_utf8proc_table() {
        // plan-70-A Phase 1 falsification: the `charwidth`/`ambiguous_width`
        // fields are addressed positionally (16/17) in the C initializer, so the
        // index must be proven against real codepoints before any codegen depends
        // on it. Wide CJK/emoji = 2, ASCII/Latin = 1, a combining mark = 0.
        assert_eq!(property_for_codepoint('日' as u32).charwidth(), 2);
        assert_eq!(property_for_codepoint('本' as u32).charwidth(), 2);
        assert_eq!(property_for_codepoint('A' as u32).charwidth(), 1);
        assert_eq!(property_for_codepoint('e' as u32).charwidth(), 1);
        assert_eq!(property_for_codepoint(0x0301).charwidth(), 0); // COMBINING ACUTE
        assert_eq!(property_for_codepoint(0x1f44d).charwidth(), 2); // 👍
        assert_eq!(property_for_codepoint(0x200b).charwidth(), 0); // ZERO WIDTH SPACE
        assert_eq!(property_for_codepoint(0x200d).charwidth(), 0); // ZWJ
    }

    #[test]
    fn ambiguous_width_bit_is_parsed_and_carried() {
        // Field 17 (ambiguous_width) plumbs into flags bit 6. It is dormant
        // (policy: East-Asian Ambiguous = narrow), but must be stored so a future
        // policy flip is a one-line codegen change. Prove the bit is set for a
        // known East-Asian Ambiguous codepoint (U+00A7 SECTION SIGN) and clear for
        // a plain ASCII letter.
        assert_ne!(
            property_for_codepoint(0x00a7).flags & PackedProperty::AMBIGUOUS,
            0
        );
        assert_eq!(
            property_for_codepoint('A' as u32).flags & PackedProperty::AMBIGUOUS,
            0
        );
    }

    #[test]
    fn out_of_range_codepoints_return_the_default_property() {
        // A codepoint above U+10FFFF has no trie entry; utf8proc's own
        // `utf8proc_get_property` returns the index-0 (unassigned) property for
        // `uc >= 0x110000` rather than indexing out of bounds. The reference
        // lookup must match, not panic (bug-394 item 11).
        let default = tables().properties[0];
        assert_eq!(property_for_codepoint(0x110000), default);
        assert_eq!(property_for_codepoint(u32::MAX), default);
    }

    #[test]
    fn every_hex_serializer_emits_even_length_hex() {
        // Each `*_hex` serializer is only used by codegen, never by the runtime
        // tests, so drive them all once. A hex string is two chars per byte, so it
        // is always even length; the underlying tables are all non-empty.
        for (label, hex) in [
            ("stage1", stage1_hex()),
            ("stage2", stage2_hex()),
            ("properties", properties_hex()),
            ("combinations_second", combinations_second_hex()),
            ("combinations_combined", combinations_combined_hex()),
            ("nfd_entries", nfd_entries_hex()),
            ("nfd_sequences", nfd_sequences_hex()),
            ("uppercase_entries", uppercase_entries_hex()),
            ("uppercase_sequences", uppercase_sequences_hex()),
            ("lowercase_entries", lowercase_entries_hex()),
            ("lowercase_sequences", lowercase_sequences_hex()),
            ("casefold_entries", casefold_entries_hex()),
            ("casefold_sequences", casefold_sequences_hex()),
        ] {
            assert!(!hex.is_empty(), "{label} hex should be non-empty");
            assert_eq!(hex.len() % 2, 0, "{label} hex should be even length");
            assert!(
                hex.bytes().all(|b| b.is_ascii_hexdigit()),
                "{label} hex should be all hex digits"
            );
        }
    }

    #[test]
    fn u16_and_u32_hex_encode_little_endian() {
        assert_eq!(u16_hex(&[0x0102]), "0201");
        assert_eq!(u32_hex(&[0x0102_0304]), "04030201");
    }

    #[test]
    fn field_value_tables_map_last_arm_and_bools() {
        // The `E_ZWG` boundclass and the boolean parser's success arms are not
        // exercised by every corpus walk; assert them directly.
        assert_eq!(boundclass_value("UTF8PROC_BOUNDCLASS_E_ZWG"), 20);
        assert_eq!(
            indic_conjunct_break_value("UTF8PROC_INDIC_CONJUNCT_BREAK_EXTEND"),
            3
        );
        assert!(parse_bool("true"));
        assert!(!parse_bool("false"));
    }

    #[test]
    #[should_panic(expected = "not true/false")]
    fn parse_bool_rejects_non_boolean() {
        let _ = parse_bool("maybe");
    }

    #[test]
    #[should_panic(expected = "unknown utf8proc boundclass")]
    fn boundclass_rejects_unknown() {
        let _ = boundclass_value("UTF8PROC_BOUNDCLASS_BOGUS");
    }

    #[test]
    #[should_panic(expected = "unknown utf8proc indic conjunct break")]
    fn indic_conjunct_break_rejects_unknown() {
        let _ = indic_conjunct_break_value("UTF8PROC_INDIC_CONJUNCT_BREAK_BOGUS");
    }

    #[test]
    fn builds_flattened_nfd_tables() {
        let tables = tables();
        let entry = tables
            .nfd_entries
            .iter()
            .find(|entry| entry.codepoint == 'é' as u32)
            .expect("NFD entry for e acute");
        let start = entry.sequence_offset as usize;
        let end = start + entry.sequence_length as usize;
        assert_eq!(&tables.nfd_sequences[start..end], &['e' as u32, 0x0301]);

        let hangul = tables
            .nfd_entries
            .iter()
            .find(|entry| entry.codepoint == '가' as u32)
            .expect("NFD entry for Hangul syllable");
        let start = hangul.sequence_offset as usize;
        let end = start + hangul.sequence_length as usize;
        assert_eq!(&tables.nfd_sequences[start..end], &[0x1100, 0x1161]);
    }
}
