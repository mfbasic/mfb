//! plan-191-A: the switch cluster planner.

use super::*;

/// plan-171-F's rule: at least 4 keys filling at least 40% of a span of at most
/// 1024 slots.
fn table_rule(count: usize, min: i64, max: i64) -> bool {
    let span = (i128::from(max) - i128::from(min) + 1) as u64;
    count >= 4 && span <= 1024 && (count as u64) * 100 >= span * 40
}

fn plan(keys: &[(i64, usize)]) -> Vec<Cluster> {
    plan_clusters(keys, table_rule, 1024)
}

/// Every key goes to its own arm and every other value in the clusters' span
/// to none — the dispatch the clusters describe, evaluated directly.
fn dispatch(clusters: &[Cluster], value: i64) -> Option<usize> {
    for cluster in clusters {
        match cluster {
            Cluster::Single { key, arm } if *key == value => return Some(*arm),
            Cluster::Table { min, max, entries } if (*min..=*max).contains(&value) => {
                return entries[(value - min) as usize]
            }
            Cluster::Bits {
                base,
                min,
                max,
                tests,
            } if (*min..=*max).contains(&value) => {
                let bit = 1u64 << (value - base);
                return tests
                    .iter()
                    .find(|(mask, _)| mask & bit != 0)
                    .map(|(_, arm)| *arm);
            }
            _ => {}
        }
    }
    None
}

fn assert_dispatches(keys: &[(i64, usize)]) {
    let clusters = plan(keys);
    for window in clusters.windows(2) {
        assert!(
            window[0].high() < window[1].low(),
            "clusters overlap or are unsorted"
        );
    }
    let lo = keys.iter().map(|k| k.0).min().unwrap() - 3;
    let hi = keys.iter().map(|k| k.0).max().unwrap() + 3;
    for value in lo..=hi {
        let want = keys.iter().find(|k| k.0 == value).map(|k| k.1);
        assert_eq!(dispatch(&clusters, value), want, "value {value}");
    }
}

#[test]
fn the_corpus_sparse_union_match_is_four_singles() {
    // `canvas.DrawItem`'s shape (plan-191-A §2): 4 keys over 13, one arm each.
    let keys = [(1, 0), (7, 1), (8, 2), (13, 3)];
    assert_eq!(
        plan(&keys),
        vec![
            Cluster::Single { key: 1, arm: 0 },
            Cluster::Single { key: 7, arm: 1 },
            Cluster::Single { key: 8, arm: 2 },
            Cluster::Single { key: 13, arm: 3 },
        ]
    );
    assert_dispatches(&keys);
}

#[test]
fn a_dense_run_inside_sparse_keys_becomes_a_table() {
    // `yaml.simpleEscape`'s 18 keys (plan-191-A §2): 92..=102 is 6 keys over 11.
    let ks = [
        9, 32, 34, 47, 48, 76, 78, 80, 92, 95, 97, 98, 101, 102, 110, 114, 116, 118,
    ];
    let keys: Vec<(i64, usize)> = ks.iter().copied().zip(0..).collect();
    let clusters = plan(&keys);
    assert!(clusters.iter().any(|c| matches!(
        c,
        Cluster::Table {
            min: 92,
            max: 102,
            ..
        }
    )));
    assert_dispatches(&keys);
}

#[test]
fn many_keys_to_one_arm_become_one_bit_test() {
    // `CASE 1, 5, 9, 40 -> a` / `CASE 1000 -> b`: four keys, one arm, within a word.
    let keys = [(1, 0), (5, 0), (9, 0), (40, 0), (1000, 1)];
    let clusters = plan(&keys);
    assert_eq!(
        clusters[0],
        Cluster::Bits {
            base: 0,
            min: 1,
            max: 40,
            tests: vec![((1 << 1) | (1 << 5) | (1 << 9) | (1 << 40), 0)],
        }
    );
    assert_eq!(clusters[1], Cluster::Single { key: 1000, arm: 1 });
    assert_dispatches(&keys);
}

#[test]
fn a_bit_test_outside_the_first_word_rebases() {
    let keys = [(-20, 0), (-10, 1), (0, 0), (10, 1), (20, 0), (30, 1)];
    let clusters = plan(&keys);
    assert_eq!(clusters.len(), 1);
    assert!(matches!(clusters[0], Cluster::Bits { base: -20, .. }));
    assert_dispatches(&keys);
}

#[test]
fn bit_tests_stop_at_the_word_and_the_arm_limits() {
    // 65 slots: one key too wide for one word.
    assert!(!plan(&[(0, 0), (30, 0), (64, 0)])
        .iter()
        .any(|c| matches!(c, Cluster::Bits { .. })));
    // Four arms: never a bit test, however many keys.
    let keys: Vec<(i64, usize)> = (0..12).map(|i| (i * 5, (i % 4) as usize)).collect();
    assert!(!plan(&keys)
        .iter()
        .any(|c| matches!(c, Cluster::Bits { .. })));
    assert_dispatches(&keys);
}

#[test]
fn worthwhile_thresholds_follow_the_arm_count() {
    assert!(!bit_test_worthwhile(2, 1));
    assert!(bit_test_worthwhile(3, 1));
    assert!(!bit_test_worthwhile(4, 2));
    assert!(bit_test_worthwhile(5, 2));
    assert!(!bit_test_worthwhile(5, 3));
    assert!(bit_test_worthwhile(6, 3));
    assert!(!bit_test_worthwhile(64, 4));
}

#[test]
fn extreme_keys_neither_overflow_nor_cluster() {
    let keys = [(i64::MIN, 0), (-1, 1), (0, 2), (i64::MAX, 3)];
    let clusters = plan(&keys);
    assert_eq!(clusters.len(), 4);
    for (cluster, &(key, arm)) in clusters.iter().zip(&keys) {
        assert_eq!(*cluster, Cluster::Single { key, arm });
    }
}

#[test]
fn duplicate_keys_keep_the_first_arm() {
    // The caller passes distinct keys (the first arm naming a key owns it);
    // the planner's dedup keeps the first pair of equal keys after its stable sort.
    let clusters = plan(&[(3, 0), (3, 1), (10, 2), (20, 3), (30, 4)]);
    assert_eq!(clusters[0], Cluster::Single { key: 3, arm: 0 });
}
