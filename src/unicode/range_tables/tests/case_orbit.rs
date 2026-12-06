//! bug-1501: the case-orbit run table equals the case-equivalence relation re-derived here
//! from the compile-time folding (`casefold::fold_char`), by a reading that shares no code
//! with `tools/unicode-tables/gen_case_orbit_table.py`.
use super::*;
use std::collections::HashMap;

/// `next` of `cp` in the generated table, by the binary search the emitted code runs.
fn next(cp: u32) -> u32 {
    case_orbit().lookup(cp).parse().expect("integer run value")
}

/// Every scalar grouped by its full case folding; a folding target that is one scalar is
/// a member of its own group.
fn orbits() -> Vec<Vec<u32>> {
    let mut groups: HashMap<Vec<char>, Vec<u32>> = HashMap::new();
    for cp in 0..=0x10FFFFu32 {
        let Some(ch) = char::from_u32(cp) else {
            continue;
        };
        let folded: Vec<char> = crate::unicode::casefold::fold_char(ch).collect();
        if folded != [ch] {
            groups.entry(folded).or_default().push(cp);
        }
    }
    for (target, members) in groups.iter_mut() {
        if let [one] = target.as_slice() {
            members.push(*one as u32);
        }
    }
    let mut orbits: Vec<Vec<u32>> = groups.into_values().filter(|m| m.len() > 1).collect();
    for members in &mut orbits {
        members.sort_unstable();
    }
    orbits
}

#[test]
fn the_table_is_the_case_equivalence_orbits() {
    let orbits = orbits();
    let mut in_orbit = std::collections::HashSet::new();
    for members in &orbits {
        for (i, cp) in members.iter().enumerate() {
            assert!(in_orbit.insert(*cp), "U+{cp:04X} is in two orbits");
            assert_eq!(
                next(*cp),
                members[(i + 1) % members.len()],
                "next of U+{cp:04X} in {members:04X?}"
            );
        }
    }
    for cp in 0..=0x10FFFFu32 {
        if !in_orbit.contains(&cp) {
            assert_eq!(next(cp), 0, "U+{cp:04X} has no case partner");
        }
    }
}

#[test]
fn the_orbits_a_lower_upper_probe_cannot_reach_are_whole() {
    // Kelvin sign, long s, final sigma and the theta variants: their lower/upper forms do
    // not lead back to them from the plain letters.
    for orbit in [
        vec![0x4B, 0x6B, 0x212A],
        vec![0x53, 0x73, 0x17F],
        vec![0x3A3, 0x3C2, 0x3C3],
        vec![0x398, 0x3B8, 0x3D1, 0x3F4],
    ] {
        for (i, cp) in orbit.iter().enumerate() {
            assert_eq!(next(*cp), orbit[(i + 1) % orbit.len()], "U+{cp:04X}");
        }
    }
}
