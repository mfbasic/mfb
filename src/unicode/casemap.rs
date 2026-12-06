//! Unicode full upper- and lower-case mappings, read from the generated
//! `case_mappings.txt` (`tools/unicode-tables/gen_case_tables.py` over the vendored
//! `third_party/unicode/UnicodeData-16.0.0.txt` and `SpecialCasing-16.0.0.txt`). The
//! one source for both the compile-time fold (`backend::upper` / `backend::lower`)
//! and the runtime case tables (`runtime_tables`), pinned to the same Unicode
//! version as `casefold` and the classifier tables (bug-1500). The Rust toolchain's
//! `char::to_uppercase` / `to_lowercase` are NOT used: they track the toolchain's
//! Unicode release, so a toolchain bump would silently move the answers.
use std::collections::HashMap;
use std::sync::OnceLock;

const DATA: &str = include_str!("case_mappings.txt");

type Table = HashMap<char, Vec<char>>;

fn tables() -> &'static (Table, Table) {
    static TABLES: OnceLock<(Table, Table)> = OnceLock::new();
    TABLES.get_or_init(|| {
        let scalar = |hex: &str| {
            char::from_u32(u32::from_str_radix(hex, 16).expect("case mapping hex scalar"))
                .expect("case mapping scalar")
        };
        let (mut upper, mut lower) = (Table::new(), Table::new());
        for line in DATA
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
        {
            let mut fields = line.splitn(3, ';');
            let kind = fields.next().expect("case mapping kind");
            let from = scalar(fields.next().expect("case mapping source"));
            let to = fields
                .next()
                .expect("case mapping target")
                .split(' ')
                .map(scalar)
                .collect();
            match kind {
                "U" => upper.insert(from, to),
                "L" => lower.insert(from, to),
                other => panic!("unknown case mapping kind {other:?}"),
            };
        }
        (upper, lower)
    })
}

fn mapped(table: &'static Table, ch: char) -> impl Iterator<Item = char> {
    match table.get(&ch) {
        Some(mapped) => mapped.clone().into_iter(),
        None => vec![ch].into_iter(),
    }
}

/// The full uppercase mapping of one scalar (the scalar itself when it has none).
pub(crate) fn upper_char(ch: char) -> impl Iterator<Item = char> {
    mapped(&tables().0, ch)
}

/// The full lowercase mapping of one scalar (the scalar itself when it has none).
pub(crate) fn lower_char(ch: char) -> impl Iterator<Item = char> {
    mapped(&tables().1, ch)
}

#[cfg(test)]
#[path = "casemap_tests.rs"]
mod tests;
