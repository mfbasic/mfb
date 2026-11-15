//! plan-191-A: "Switch lowering strategies" (Level 1, codegen stage). The
//! cluster planner behind a sparse `MATCH`: the distinct `(key, arm)` pairs of a
//! match the dense jump table (plan-171-F, `builder_control/match_table.rs`)
//! does not take whole are partitioned, in key order, into
//!
//! - **table** clusters: a sub-range dense enough for its own bounded
//!   `br_table` (the caller's table rule, `table_fits`);
//! - **bit-test** clusters: keys within one 64-bit word whose arms are few, so
//!   `1 << (key - base)` tested against one mask per arm replaces a compare
//!   per key ([`bit_test_worthwhile`]);
//! - **single** keys, each one compare.
//!
//! The code generator then dispatches over the clusters with a balanced binary
//! search on their sorted lower bounds ([`LEAF_CLUSTERS`] or fewer clusters
//! are tested in turn). The planner is pure — no code, no level check; the
//! caller gates the row with `level_enabled(1)`.

/// At most this many clusters are tested in turn; more split by a binary
/// search (Open Decision 2 of plan-191-A: LLVM's leaf size).
pub(crate) const LEAF_CLUSTERS: usize = 3;

/// Bits in a machine word: the widest bit-test cluster span.
const WORD_BITS: i128 = 64;

/// One cluster of a planned switch, covering the keys `low()..=high()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Cluster {
    /// One key, one compare.
    Single { key: i64, arm: usize },
    /// A dense sub-range: one entry per key of `min..=max` (`None` = a hole).
    Table {
        min: i64,
        max: i64,
        entries: Vec<Option<usize>>,
    },
    /// Keys within `base..=base + 63`: bit `key - base` of `tests[i].0` set
    /// means the key goes to arm `tests[i].1`. `min`/`max` are the cluster's
    /// smallest and largest key (`base <= min`; `base` is 0 when every key is
    /// a bit index already, which saves the rebase).
    Bits {
        base: i64,
        min: i64,
        max: i64,
        tests: Vec<(u64, usize)>,
    },
}

impl Cluster {
    pub(crate) fn low(&self) -> i64 {
        match self {
            Cluster::Single { key, .. } => *key,
            Cluster::Table { min, .. } | Cluster::Bits { min, .. } => *min,
        }
    }

    /// Only the planner's tests read the upper bound (they check the clusters
    /// are disjoint and ascending); the search splits on lower bounds.
    #[cfg(test)]
    pub(crate) fn high(&self) -> i64 {
        match self {
            Cluster::Single { key, .. } => *key,
            Cluster::Table { max, .. } | Cluster::Bits { max, .. } => *max,
        }
    }
}

/// Whether `keys` keys over `arms` distinct arms are worth one bit-test
/// cluster rather than a compare each: one mask test per arm must save at least
/// the shift's cost (LLVM's thresholds: 3 keys for one arm, 5 for two, 6 for
/// three; never more than three arms).
pub(crate) fn bit_test_worthwhile(keys: usize, arms: usize) -> bool {
    match arms {
        1 => keys >= 3,
        2 => keys >= 5,
        3 => keys >= 6,
        _ => false,
    }
}

/// Partition distinct `(key, arm)` pairs into clusters, sorted by key.
/// `table_fits(count, min, max)` is the jump-table rule for `count` keys
/// spanning `min..=max`, and no table spans more than `max_table_span` keys.
/// Returns the clusters in ascending key order.
pub(crate) fn plan_clusters(
    keys: &[(i64, usize)],
    table_fits: impl Fn(usize, i64, i64) -> bool,
    max_table_span: u64,
) -> Vec<Cluster> {
    let mut sorted = keys.to_vec();
    sorted.sort_by_key(|(key, _)| *key);
    sorted.dedup_by_key(|(key, _)| *key);
    let mut clusters = Vec::new();
    let span = |i: usize, j: usize| i128::from(sorted[j].0) - i128::from(sorted[i].0) + 1;
    let parts = partition(
        &sorted,
        |i, j| table_fits(j - i + 1, sorted[i].0, sorted[j].0),
        |i, j| span(i, j) > i128::from(max_table_span),
    );
    for part in parts {
        let (i, j) = part;
        if i == j {
            clusters.push(Cluster::Single {
                key: sorted[i].0,
                arm: sorted[i].1,
            });
            continue;
        }
        let (min, max) = (sorted[i].0, sorted[j].0);
        let mut entries = vec![None; (max - min + 1) as usize];
        for &(key, arm) in &sorted[i..=j] {
            entries[(key - min) as usize] = Some(arm);
        }
        clusters.push(Cluster::Table { min, max, entries });
    }
    group_bit_tests(clusters)
}

/// The fewest-parts partition of `sorted[0..n]` into ranges `(i, j)` that are a
/// single key (`i == j`) or satisfy `fits(i, j)`; among equally few parts, the
/// one leaving the fewest keys as singles. `too_wide(i, j)` (monotonic in `j`)
/// ends the search for ranges starting at `i`, so the work is O(n · w) calls of
/// `fits` for ranges of at most `w` keys.
fn partition(
    sorted: &[(i64, usize)],
    fits: impl Fn(usize, usize) -> bool,
    too_wide: impl Fn(usize, usize) -> bool,
) -> Vec<(usize, usize)> {
    let n = sorted.len();
    // best[i] = (parts, singles) for the suffix starting at i; next[i] = its first range end.
    let mut best = vec![(0usize, 0usize); n + 1];
    let mut next = vec![0usize; n];
    for i in (0..n).rev() {
        best[i] = (best[i + 1].0 + 1, best[i + 1].1 + 1);
        next[i] = i;
        for j in i + 1..n {
            if too_wide(i, j) {
                break;
            }
            if !fits(i, j) {
                continue;
            }
            let candidate = (best[j + 1].0 + 1, best[j + 1].1);
            if candidate < best[i] {
                best[i] = candidate;
                next[i] = j;
            }
        }
    }
    let mut parts = Vec::new();
    let mut i = 0;
    while i < n {
        parts.push((i, next[i]));
        i = next[i] + 1;
    }
    parts
}

/// Merge runs of adjacent single keys into bit-test clusters where
/// [`bit_test_worthwhile`]: the same fewest-parts partition as the tables,
/// over each run of singles between two tables.
fn group_bit_tests(clusters: Vec<Cluster>) -> Vec<Cluster> {
    let mut out = Vec::new();
    let mut run: Vec<(i64, usize)> = Vec::new();
    for cluster in clusters {
        match cluster {
            Cluster::Single { key, arm } => run.push((key, arm)),
            table => {
                flush_singles(&mut run, &mut out);
                out.push(table);
            }
        }
    }
    flush_singles(&mut run, &mut out);
    out
}

fn flush_singles(run: &mut Vec<(i64, usize)>, out: &mut Vec<Cluster>) {
    let keys = std::mem::take(run);
    let fits = |i: usize, j: usize| bit_test_worthwhile(j - i + 1, distinct_arms(&keys[i..=j]));
    let too_wide =
        |i: usize, j: usize| i128::from(keys[j].0) - i128::from(keys[i].0) + 1 > WORD_BITS;
    for (i, j) in partition(&keys, fits, too_wide) {
        if i == j {
            out.push(Cluster::Single {
                key: keys[i].0,
                arm: keys[i].1,
            });
            continue;
        }
        let (min, max) = (keys[i].0, keys[j].0);
        // Keys already in 0..=63 index the word directly: no rebase.
        let base = if min >= 0 && max < WORD_BITS as i64 {
            0
        } else {
            min
        };
        let mut tests: Vec<(u64, usize)> = Vec::new();
        for &(key, arm) in &keys[i..=j] {
            let bit = 1u64 << (key - base) as u32;
            match tests.iter_mut().find(|(_, seen)| *seen == arm) {
                Some((mask, _)) => *mask |= bit,
                None => tests.push((bit, arm)),
            }
        }
        out.push(Cluster::Bits {
            base,
            min,
            max,
            tests,
        });
    }
}

fn distinct_arms(keys: &[(i64, usize)]) -> usize {
    let mut arms: Vec<usize> = keys.iter().map(|(_, arm)| *arm).collect();
    arms.sort_unstable();
    arms.dedup();
    arms.len()
}

#[cfg(test)]
#[path = "switch_lowering_tests.rs"]
mod tests;
