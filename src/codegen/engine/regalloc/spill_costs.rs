//! The spill-cost model behind the linear-scan allocator's choice of which
//! value to spill under pressure ([`super::linear_scan`], bug-760).

use crate::codegen::engine::types::*;

use super::analysis::{self, RegRef};

/// What keeping each virtual register in memory would cost, for the spill
/// choice in [`run`](super::linear_scan::run).
///
/// A spilled value pays one memory access per instruction that names it, so
/// its cost is its occurrence count, each weighted by `8^loop depth` (capped
/// at depth 3) — the loop depth of an instruction is the number of CFG back
/// edges (a branch to a block at or before its own) whose span covers it. The
/// spill *priority* divides that by the interval length (first to last busy
/// instruction): a value touched rarely over a long range frees the most
/// register-time for the least memory traffic, and goes first. The hull, not
/// the busy runs: dividing by live length instead (measured) kept more
/// read-mostly loop values in registers at the price of reloads on the hot
/// path — `nbody` at -O2 went 8.6 -> 9.4 ms.
#[derive(Default)]
pub(super) struct SpillCosts {
    /// Per vreg, the distinct instruction indices naming it, ascending.
    occurrences: analysis::U32Map<Vec<usize>>,
    /// Per vreg, weighted cost / interval length.
    priority: analysis::U32Map<f64>,
    /// Per vreg, interval end (the tie-break: the furthest end spills first).
    end: analysis::U32Map<usize>,
}

impl SpillCosts {
    pub(super) fn new(
        instructions: &[CodeInstruction],
        effects: &[analysis::Effect],
        intervals: &analysis::U32Map<(usize, usize)>,
    ) -> Self {
        let n = instructions.len();
        let mut depth_delta = vec![0i32; n + 1];
        let blocks = analysis::build_cfg(instructions);
        for block in &blocks {
            for &successor in &block.succ {
                let head = blocks[successor].start;
                if head <= block.start {
                    depth_delta[head] += 1;
                    depth_delta[block.end] -= 1;
                }
            }
        }
        let mut weight = Vec::with_capacity(n);
        let mut depth = 0i32;
        for delta in depth_delta.iter().take(n) {
            depth += delta;
            weight.push(8f64.powi(depth.clamp(0, 3)));
        }
        let mut occurrences: analysis::U32Map<Vec<usize>> = analysis::U32Map::default();
        let mut cost: analysis::U32Map<f64> = analysis::U32Map::default();
        for (i, eff) in effects.iter().enumerate() {
            for reg in eff.defs.iter().chain(eff.uses.iter()) {
                if let RegRef::VReg(v) = *reg {
                    let at = occurrences.entry(v).or_default();
                    if at.last() != Some(&i) {
                        at.push(i);
                        *cost.entry(v).or_insert(0.0) += weight[i];
                    }
                }
            }
        }
        let priority = cost
            .iter()
            .map(|(&v, &c)| {
                let length = intervals.get(&v).map_or(1, |&(s, e)| e - s + 1);
                (v, c / length as f64)
            })
            .collect();
        let end = intervals.iter().map(|(&v, &(_, e))| (v, e)).collect();
        SpillCosts {
            occurrences,
            priority,
            end,
        }
    }

    pub(super) fn occurrences(&self, v: u32) -> &[usize] {
        self.occurrences.get(&v).map_or(&[], Vec::as_slice)
    }

    pub(super) fn occurs_at(&self, v: u32, i: usize) -> bool {
        self.occurrences(v).binary_search(&i).is_ok()
    }

    pub(super) fn priority(&self, v: u32) -> f64 {
        self.priority.get(&v).copied().unwrap_or(0.0)
    }

    /// Order two `active` entries so the better one to spill is `Less`: lower
    /// priority, then the later end, then the lower vreg id (determinism).
    pub(super) fn cheaper_victim(
        &self,
        a: &(usize, u32, u32),
        b: &(usize, u32, u32),
    ) -> std::cmp::Ordering {
        self.priority(a.1)
            .total_cmp(&self.priority(b.1))
            .then_with(|| {
                let end = |v: u32| self.end.get(&v).copied().unwrap_or(0);
                end(b.1).cmp(&end(a.1))
            })
            .then_with(|| a.1.cmp(&b.1))
    }
}
