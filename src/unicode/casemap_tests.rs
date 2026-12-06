//! bug-1500: the generated case mappings equal the vendored Unicode 16.0.0 data, read
//! here by a second, independent parser, and leave the Unicode 17 additions alone.
use super::*;

const UNICODE_DATA: &str = include_str!("../../third_party/unicode/UnicodeData-16.0.0.txt");
const SPECIAL_CASING: &str = include_str!("../../third_party/unicode/SpecialCasing-16.0.0.txt");

fn scalars(hexes: &str) -> Vec<char> {
    hexes
        .split_whitespace()
        .map(|h| char::from_u32(u32::from_str_radix(h, 16).unwrap()).unwrap())
        .collect()
}

/// The vendored UCD rows, indexed by scalar: UnicodeData's rows and SpecialCasing's
/// unconditional `(lower, upper)` entries.
struct Ucd {
    data: std::collections::HashMap<u32, Vec<&'static str>>,
    special: std::collections::HashMap<u32, (Vec<char>, Vec<char>)>,
}

fn ucd() -> Ucd {
    let hex = |h: &str| u32::from_str_radix(h, 16).unwrap();
    let data = UNICODE_DATA
        .lines()
        .map(|l| l.split(';').collect::<Vec<_>>())
        .map(|f| (hex(f[0]), f))
        .collect();
    let special = SPECIAL_CASING
        .lines()
        .map(|l| l.split('#').next().unwrap().trim())
        .filter(|l| !l.is_empty())
        .map(|l| l.split(';').map(str::trim).collect::<Vec<_>>())
        // A non-empty fifth field is a condition (Final_Sigma, `lt`, `tr`, `az`).
        .filter(|f| f.get(4).is_none_or(|c| c.is_empty()))
        .map(|f| (hex(f[0]), (scalars(f[1]), scalars(f[3]))))
        .collect();
    Ucd { data, special }
}

impl Ucd {
    /// The UCD's full (upper, lower) mapping of `ch`.
    fn full(&self, ch: char) -> (Vec<char>, Vec<char>) {
        if let Some((lower, upper)) = self.special.get(&(ch as u32)) {
            return (upper.clone(), lower.clone());
        }
        let simple = |field: &str| {
            if field.is_empty() {
                vec![ch]
            } else {
                scalars(field)
            }
        };
        match self.data.get(&(ch as u32)) {
            Some(f) => (simple(f[12]), simple(f[13])),
            None => (vec![ch], vec![ch]),
        }
    }
}

#[test]
fn every_mapping_equals_the_vendored_ucd() {
    // Every scalar the UCD data names, plus the ranges around the Unicode 17 additions.
    let ucd = ucd();
    let mut named: Vec<char> = ucd
        .data
        .keys()
        .filter_map(|cp| char::from_u32(*cp))
        .collect();
    named.extend(('\u{A7C0}'..='\u{A7E0}').chain('\u{16E40}'..='\u{16EFF}'));
    for ch in named {
        let (upper, lower) = ucd.full(ch);
        assert_eq!(
            upper_char(ch).collect::<Vec<_>>(),
            upper,
            "upper U+{:04X}",
            ch as u32
        );
        assert_eq!(
            lower_char(ch).collect::<Vec<_>>(),
            lower,
            "lower U+{:04X}",
            ch as u32
        );
    }
}

#[test]
fn the_unicode_17_case_pairs_are_left_alone() {
    // Latin U+A7CE/CF, U+A7D2/D3, U+A7D4/D5 and Beria Erfe U+16EA0..U+16EB8 / U+16EBB..U+16ED3
    // gained case mappings in Unicode 17; in the pinned 16.0.0 they are unassigned.
    let added = [0xA7CE, 0xA7CF, 0xA7D2, 0xA7D3, 0xA7D4, 0xA7D5]
        .into_iter()
        .chain(0x16EA0..=0x16EB8)
        .chain(0x16EBB..=0x16ED3);
    for cp in added {
        let ch = char::from_u32(cp).unwrap();
        assert_eq!(
            upper_char(ch).collect::<Vec<_>>(),
            vec![ch],
            "upper U+{cp:04X}"
        );
        assert_eq!(
            lower_char(ch).collect::<Vec<_>>(),
            vec![ch],
            "lower U+{cp:04X}"
        );
    }
}

#[test]
fn full_and_unconditional_special_casing_applies() {
    assert_eq!(upper_char('ß').collect::<String>(), "SS");
    assert_eq!(lower_char('İ').collect::<String>(), "i\u{307}");
    // Final_Sigma is conditional, so it is not applied.
    assert_eq!(lower_char('Σ').collect::<String>(), "σ");
}
