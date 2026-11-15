//! "Code layout / block placement" — the function-order half (Level 2, stage
//! `codegen`; plan-191-E). The block half is plan-188-C's Level-1 rows in
//! `opt2::layout`.
//!
//! Functions reach the image in lowering order (`encode_plan` lays the text out
//! in plan order): platform glue, the program entry, the user's functions, the
//! package helpers, the runtime helpers. A function sits next to its lowering
//! neighbour, not next to what it calls. After every function of a program is
//! assembled and folded, [`order`] permutes the list by a static call graph:
//!
//! 1. **Sites** ([`sites_of`]). Every instruction field naming another
//!    function's symbol — a call, or the address of a callback or thread entry
//!    — is a site, weighted by its loop depth (backward branches spanning it)
//!    and marked *cold* when its block is a cold exit (`cold_exit_N`), an
//!    error-return pad, or builds an error, or when it names an error
//!    constructor.
//! 2. **Frequencies** ([`frequencies`]). The entry runs once; callers before
//!    callees over the SCC condensation of the hot sites, each site adding
//!    `freq(caller) × 8^depth` to its callee. Recursion adds nothing.
//! 3. **Cold functions** are those the entry does not reach through a hot site.
//! 4. **C3 clustering** ([`cluster`], Ottoni & Maher, CGO 2017 — the algorithm
//!    lld's `--call-graph-profile-sort` runs on a profile): by density
//!    (frequency per instruction) each function's cluster is appended to its
//!    heaviest caller's, within a size cap and a density bound; clusters by
//!    density, then the cold functions in lowering order.
//!
//! **Why behavior is preserved.** Only whole functions move. No function falls
//! through into the next (each ends in an unconditional terminator —
//! `.ai/codegen-invariants.md`), every reference between functions is a symbol
//! relocation resolved after layout, and every branch relaxation works inside
//! one function, so no instruction changes and the image is the same size.
//! The entry is found by symbol in every container writer, and Win64 `.pdata`
//! is sorted by address when written.
//!
//! **Determinism.** The order depends only on the plan: maps are lookups,
//! every sum runs in plan order, and every tie breaks on the lowering index.
//!
//! A `--debug` build keeps lowering order (its symbol table, which the
//! debugger's `list func` prints in order, keeps the source order), and so do
//! `-O0`/`-O1` and a module with no program entry.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::arch::ops::CodeOp;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::regalloc::analysis::{branch_targets, is_block_terminator};
use crate::codegen::engine::types::CodeFunction;
use crate::optimizer::opt2::layout::{COLD_EXIT_PREFIX, ERROR_CONSTRUCTORS, ERROR_RETURN_PAD};

/// The catalog level of the row.
const LEVEL: u8 = 2;

/// The weight of one loop level: a site inside `d` loops counts `8^d` times.
const LOOP_WEIGHT: f64 = 8.0;

/// Loop levels past this count no more (a deep nest would otherwise swamp
/// every other estimate).
const MAX_LOOP_DEPTH: u32 = 3;

/// No frequency grows past this, so a deep call chain of loops stays finite.
const FREQUENCY_CAP: f64 = 1e30;

/// C3's cluster cap, in instructions: 16 KiB at 4 bytes an instruction, the
/// Apple Silicon page (plan-191-E Open Decision 1).
const MAX_CLUSTER_INSTRUCTIONS: usize = 4096;

/// C3's density bound (lld's `MAX_DENSITY_DEGRADATION`): a merge may not leave
/// the caller's cluster with less than an eighth of its density.
const MAX_DENSITY_DEGRADATION: f64 = 8.0;

/// C3's edge-likelihood bound (lld): a callee whose heaviest caller brings at
/// most a tenth of its frequency is not merged.
const MIN_EDGE_SHARE: f64 = 10.0;

/// Whether the row runs: at `-O2` and above, and never in a `--debug` build.
pub(crate) fn enabled(debug: bool) -> bool {
    !debug && crate::optimizer::level_enabled(LEVEL)
}

/// One reference from a function to another function's symbol.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Site {
    /// The referenced function's index in the plan.
    callee: usize,
    /// Backward branches spanning the reference, at most [`MAX_LOOP_DEPTH`].
    depth: u32,
    /// Whether the reference runs only when something fails.
    cold: bool,
}

impl Site {
    fn weight(self, caller_frequency: f64) -> f64 {
        (caller_frequency * LOOP_WEIGHT.powi(self.depth as i32)).min(FREQUENCY_CAP)
    }
}

/// Reorder `functions` (plan-191-E §4). Returns the number of functions placed
/// at a new index. A no-op unless [`enabled`]`(debug)` and the module has a
/// program entry that is one of its functions.
pub(crate) fn order(
    functions: &mut Vec<CodeFunction>,
    entry_symbol: Option<&str>,
    debug: bool,
) -> u64 {
    if !enabled(debug) {
        return 0;
    }
    let Some(permutation) = permutation(functions, entry_symbol) else {
        return 0;
    };
    let mut rank = vec![0usize; functions.len()];
    for (position, &index) in permutation.iter().enumerate() {
        rank[index] = position;
    }
    let moved = rank
        .iter()
        .enumerate()
        .filter(|(index, position)| index != *position)
        .count() as u64;
    let mut ranked: Vec<(usize, CodeFunction)> = functions
        .drain(..)
        .enumerate()
        .map(|(index, function)| (rank[index], function))
        .collect();
    ranked.sort_by_key(|(position, _)| *position);
    functions.extend(ranked.into_iter().map(|(_, function)| function));
    crate::optimizer::stats::count_functions_ordered(moved);
    moved
}

/// The new order as plan indices, or `None` for a module without an entry.
fn permutation(functions: &[CodeFunction], entry_symbol: Option<&str>) -> Option<Vec<usize>> {
    let index: HashMap<&str, usize> = functions
        .iter()
        .enumerate()
        .map(|(position, function)| (function.symbol.as_str(), position))
        .collect();
    let entry = *index.get(entry_symbol?)?;
    let sites: Vec<Vec<Site>> = functions
        .iter()
        .map(|function| sites_of(function, &index))
        .collect();
    let hot = reachable(entry, &sites);
    let frequency = frequencies(entry, &sites, &hot);
    let sizes: Vec<usize> = functions.iter().map(instruction_count).collect();
    Some(cluster(&sites, &hot, &frequency, &sizes))
}

/// A function's size for the cluster cap: its non-label instructions, at
/// least one.
fn instruction_count(function: &CodeFunction) -> usize {
    function
        .instructions
        .iter()
        .filter(|instruction| instruction.op != CodeOp::Label)
        .count()
        .max(1)
}

/// Every site of `function` (§4.1), in instruction order, then one depth-0
/// hot site per relocation target no instruction field named.
fn sites_of(function: &CodeFunction, index: &HashMap<&str, usize>) -> Vec<Site> {
    let instructions = &function.instructions;
    let mut label_at: HashMap<&str, usize> = HashMap::new();
    for (position, instruction) in instructions.iter().enumerate() {
        if instruction.op == CodeOp::Label {
            if let Some(Operand::Raw(name)) = instruction.operand("name") {
                label_at.insert(name, position);
            }
        }
    }
    let depth = loop_depths(function, &label_at);
    let cold = cold_blocks(function);
    let mut sites = Vec::new();
    let mut named = HashSet::new();
    for (position, instruction) in instructions.iter().enumerate() {
        if instruction.op == CodeOp::Label {
            continue;
        }
        for (_, operand) in &instruction.fields {
            let Operand::Raw(text) = operand else {
                continue;
            };
            let text: &str = text;
            if text == function.symbol || label_at.contains_key(text) {
                continue;
            }
            let Some(&callee) = index.get(text) else {
                continue;
            };
            named.insert(callee);
            sites.push(Site {
                callee,
                depth: depth[position].min(MAX_LOOP_DEPTH),
                cold: cold[position] || ERROR_CONSTRUCTORS.contains(&text),
            });
        }
    }
    for relocation in &function.relocations {
        if relocation.to == function.symbol {
            continue;
        }
        if let Some(&callee) = index.get(relocation.to.as_str()) {
            if named.insert(callee) {
                sites.push(Site {
                    callee,
                    depth: 0,
                    cold: ERROR_CONSTRUCTORS.contains(&relocation.to.as_str()),
                });
            }
        }
    }
    sites
}

/// Per instruction, the number of backward branches spanning it: a branch at
/// `j` to a label of the function defined at `k ≤ j` spans `k..=j`.
fn loop_depths(function: &CodeFunction, label_at: &HashMap<&str, usize>) -> Vec<u32> {
    let instructions = &function.instructions;
    let mut delta = vec![0i64; instructions.len() + 1];
    for (position, instruction) in instructions.iter().enumerate() {
        if !is_block_terminator(instruction.op) {
            continue;
        }
        for target in branch_targets(instruction) {
            if let Some(&start) = label_at.get(target.rendered().as_ref()) {
                if start <= position {
                    delta[start] += 1;
                    delta[position + 1] -= 1;
                }
            }
        }
    }
    let mut running = 0i64;
    delta[..instructions.len()]
        .iter()
        .map(|step| {
            running += step;
            u32::try_from(running).unwrap_or(0)
        })
        .collect()
}

/// Per instruction, whether its block — from a label to the next — is cold: it
/// begins with a `cold_exit_` or error-return-pad label, or calls an error
/// constructor.
fn cold_blocks(function: &CodeFunction) -> Vec<bool> {
    let instructions = &function.instructions;
    let mut cold = vec![false; instructions.len()];
    let mut start = 0;
    while start < instructions.len() {
        let end = instructions[start + 1..]
            .iter()
            .position(|instruction| instruction.op == CodeOp::Label)
            .map_or(instructions.len(), |offset| start + 1 + offset);
        let block = &instructions[start..end];
        let cold_label = block[0].op == CodeOp::Label
            && block[0].get("name").is_some_and(|name| {
                name.starts_with(COLD_EXIT_PREFIX) || name.starts_with(ERROR_RETURN_PAD)
            });
        let builds_error = block.iter().any(|instruction| {
            instruction.op == CodeOp::BranchLink
                && instruction
                    .get("target")
                    .is_some_and(|target| ERROR_CONSTRUCTORS.contains(&target.as_str()))
        });
        if cold_label || builds_error {
            cold[start..end].fill(true);
        }
        start = end;
    }
    cold
}

/// The functions `entry` reaches through hot sites, `entry` included.
fn reachable(entry: usize, sites: &[Vec<Site>]) -> Vec<bool> {
    let mut hot = vec![false; sites.len()];
    hot[entry] = true;
    let mut stack = vec![entry];
    while let Some(caller) = stack.pop() {
        for site in &sites[caller] {
            if !site.cold && !hot[site.callee] {
                hot[site.callee] = true;
                stack.push(site.callee);
            }
        }
    }
    hot
}

/// The static frequency estimate of §4.2: `entry` runs once; over the SCC
/// condensation of the hot sites in topological order, each hot site from
/// another SCC adds its [`Site::weight`] to its callee.
fn frequencies(entry: usize, sites: &[Vec<Site>], hot: &[bool]) -> Vec<f64> {
    let components = strongly_connected(sites, hot);
    let mut component_of = vec![usize::MAX; sites.len()];
    for (id, members) in components.iter().enumerate() {
        for &member in members {
            component_of[member] = id;
        }
    }
    let mut frequency = vec![0.0f64; sites.len()];
    frequency[entry] = 1.0;
    // Tarjan emits a component after every component it reaches, so the
    // reverse is callers first.
    for members in components.iter().rev() {
        for &caller in members {
            for site in sites[caller].iter().filter(|site| !site.cold) {
                if component_of[site.callee] != component_of[caller] {
                    let sum = frequency[site.callee] + site.weight(frequency[caller]);
                    frequency[site.callee] = sum.min(FREQUENCY_CAP);
                }
            }
        }
    }
    frequency
}

/// Tarjan's strongly connected components of the hot functions over hot
/// sites, iteratively; each component's members in plan order.
fn strongly_connected(sites: &[Vec<Site>], hot: &[bool]) -> Vec<Vec<usize>> {
    const UNSEEN: usize = usize::MAX;
    let count = sites.len();
    let mut order = vec![UNSEEN; count];
    let mut low = vec![0usize; count];
    let mut on_stack = vec![false; count];
    let mut stack = Vec::new();
    let mut components = Vec::new();
    let mut next = 0usize;
    for root in (0..count).filter(|&node| hot[node]) {
        if order[root] != UNSEEN {
            continue;
        }
        // Each frame: (node, index of the next site to visit).
        let mut frames = vec![(root, 0usize)];
        order[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(&mut (node, ref mut cursor)) = frames.last_mut() {
            let successor = sites[node][*cursor..]
                .iter()
                .position(|site| !site.cold)
                .map(|offset| *cursor + offset);
            if let Some(site_index) = successor {
                *cursor = site_index + 1;
                let callee = sites[node][site_index].callee;
                if order[callee] == UNSEEN {
                    order[callee] = next;
                    low[callee] = next;
                    next += 1;
                    stack.push(callee);
                    on_stack[callee] = true;
                    frames.push((callee, 0));
                } else if on_stack[callee] {
                    low[node] = low[node].min(order[callee]);
                }
                continue;
            }
            frames.pop();
            if let Some(&(parent, _)) = frames.last() {
                low[parent] = low[parent].min(low[node]);
            }
            if low[node] == order[node] {
                let mut members = Vec::new();
                while let Some(member) = stack.pop() {
                    on_stack[member] = false;
                    members.push(member);
                    if member == node {
                        break;
                    }
                }
                members.sort_unstable();
                components.push(members);
            }
        }
    }
    components
}

/// C3 (§4.3): the new order as plan indices — the hot clusters by density,
/// then every cold function in plan order.
fn cluster(sites: &[Vec<Site>], hot: &[bool], frequency: &[f64], sizes: &[usize]) -> Vec<usize> {
    let count = sites.len();
    // Edge weights caller → callee, summed in site order.
    let mut edges: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    for caller in (0..count).filter(|&node| hot[node]) {
        for site in sites[caller].iter().filter(|site| !site.cold) {
            let weight = edges.entry((caller, site.callee)).or_insert(0.0);
            *weight = (*weight + site.weight(frequency[caller])).min(FREQUENCY_CAP);
        }
    }
    // The heaviest caller of each callee; the BTreeMap visits callers in plan
    // order, so a tie keeps the earliest.
    let mut best_caller: Vec<Option<(usize, f64)>> = vec![None; count];
    for (&(caller, callee), &weight) in &edges {
        if caller == callee {
            continue;
        }
        if best_caller[callee].is_none_or(|(_, best)| weight > best) {
            best_caller[callee] = Some((caller, weight));
        }
    }
    let mut leader: Vec<usize> = (0..count).collect();
    let mut members: Vec<Vec<usize>> = (0..count).map(|node| vec![node]).collect();
    let mut size: Vec<usize> = sizes.to_vec();
    let mut weight: Vec<f64> = frequency.to_vec();
    let density = |weight: f64, size: usize| weight / size as f64;
    let mut visit: Vec<usize> = (0..count).filter(|&node| hot[node]).collect();
    visit.sort_by(|&a, &b| {
        density(frequency[b], sizes[b])
            .total_cmp(&density(frequency[a], sizes[a]))
            .then(a.cmp(&b))
    });
    for &callee in &visit {
        let Some((caller, edge)) = best_caller[callee] else {
            continue;
        };
        if edge * MIN_EDGE_SHARE <= frequency[callee] {
            continue;
        }
        // `callee` still leads its own cluster: it joins another only here.
        let into = leader[caller];
        if into == callee || size[into] + size[callee] > MAX_CLUSTER_INSTRUCTIONS {
            continue;
        }
        let merged = density(weight[into] + weight[callee], size[into] + size[callee]);
        if merged * MAX_DENSITY_DEGRADATION < density(weight[into], size[into]) {
            continue;
        }
        let moving = std::mem::take(&mut members[callee]);
        for &member in &moving {
            leader[member] = into;
        }
        members[into].extend(moving);
        size[into] += size[callee];
        weight[into] += weight[callee];
    }
    let mut leaders: Vec<usize> = (0..count)
        .filter(|&node| hot[node] && leader[node] == node)
        .collect();
    leaders.sort_by(|&a, &b| {
        density(weight[b], size[b])
            .total_cmp(&density(weight[a], size[a]))
            .then(a.cmp(&b))
    });
    let mut placed: Vec<usize> = leaders
        .iter()
        .flat_map(|&head| members[head].iter().copied())
        .collect();
    placed.extend((0..count).filter(|&node| !hot[node]));
    placed
}

#[cfg(test)]
mod tests;
