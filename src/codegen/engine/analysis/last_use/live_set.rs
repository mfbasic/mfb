//! bug-1726: the live sets the liveness walk (`super::Liveness`) works on.
//!
//! The walk used to carry a `HashSet<Place>` of owned strings, clone it at every op and
//! keep each clone, so a function with `L` live locals held about `ops × L` strings per
//! pass. Here each place the walk meets is numbered once per pass ([`PlaceIndex`]) and a
//! live set is a bit per number ([`LiveSet`]): copying, joining and comparing one costs
//! a word per 64 places, and killing a local touches only that local's places.

use super::{Place, Places};
use std::collections::HashMap;

/// Every place one liveness pass has met, numbered in the order it met them, with the
/// numbers of each root's places (its `Local` and every `Field` of it).
#[derive(Default)]
pub(super) struct PlaceIndex {
    places: Vec<Place>,
    numbers: HashMap<Place, usize>,
    by_root: HashMap<String, Vec<usize>>,
}

impl PlaceIndex {
    /// The number of `place`, numbering it if this is its first appearance.
    pub(super) fn number(&mut self, place: Place) -> usize {
        if let Some(&number) = self.numbers.get(&place) {
            return number;
        }
        let number = self.places.len();
        self.by_root
            .entry(place.root().to_string())
            .or_default()
            .push(number);
        self.numbers.insert(place.clone(), number);
        self.places.push(place);
        number
    }

    /// The numbers of `root`'s places.
    pub(super) fn of_root(&self, root: &str) -> &[usize] {
        self.by_root.get(root).map_or(&[], Vec::as_slice)
    }

    /// The places of `set`, as the analysis's consumers name them.
    pub(super) fn places(&self, set: &LiveSet) -> Places {
        set.numbers()
            .map(|number| self.places[number].clone())
            .collect()
    }

    /// The places of `set` whose root is one of `roots`.
    pub(super) fn places_of<'r>(
        &self,
        set: &LiveSet,
        roots: impl IntoIterator<Item = &'r str>,
    ) -> Places {
        let mut out = Places::new();
        for root in roots {
            for &number in self.of_root(root) {
                if set.contains(number) {
                    out.insert(self.places[number].clone());
                }
            }
        }
        out
    }
}

/// A set of [`PlaceIndex`] numbers. A word past the end reads as zero, so sets built
/// before and after the index grew compare and join as the sets they denote.
#[derive(Clone, Default, Debug)]
pub(super) struct LiveSet {
    words: Vec<u64>,
}

impl LiveSet {
    pub(super) fn insert(&mut self, number: usize) {
        let word = number / 64;
        if word >= self.words.len() {
            self.words.resize(word + 1, 0);
        }
        self.words[word] |= 1 << (number % 64);
    }

    pub(super) fn remove(&mut self, number: usize) {
        if let Some(word) = self.words.get_mut(number / 64) {
            *word &= !(1 << (number % 64));
        }
    }

    pub(super) fn contains(&self, number: usize) -> bool {
        self.words
            .get(number / 64)
            .is_some_and(|word| word & (1 << (number % 64)) != 0)
    }

    pub(super) fn union_with(&mut self, other: &LiveSet) {
        if other.words.len() > self.words.len() {
            self.words.resize(other.words.len(), 0);
        }
        for (word, other) in self.words.iter_mut().zip(&other.words) {
            *word |= other;
        }
    }

    /// Every number in the set, ascending.
    pub(super) fn numbers(&self) -> impl Iterator<Item = usize> + '_ {
        self.words.iter().enumerate().flat_map(|(index, &word)| {
            (0..64)
                .filter(move |bit| word & (1 << bit) != 0)
                .map(move |bit| index * 64 + bit)
        })
    }
}

impl PartialEq for LiveSet {
    fn eq(&self, other: &Self) -> bool {
        let (short, long) = if self.words.len() <= other.words.len() {
            (&self.words, &other.words)
        } else {
            (&other.words, &self.words)
        };
        short.iter().zip(long.iter()).all(|(a, b)| a == b)
            && long[short.len()..].iter().all(|word| *word == 0)
    }
}

impl Eq for LiveSet {}
