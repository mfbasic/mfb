//! Linear-scan register allocator for the integer class (plan-03 Stage B).
//!
//! Colors `allocate_register` virtual registers to physical registers by
//! liveness, reusing a register as soon as its previous occupant dies, and
//! spilling to a stack slot under pressure (removing the legacy "break nested
//! expressions into LETs" hard failure). It is sound by construction:
//!
//! * a virtual register is never colored to a physical that is *busy* (live,
//!   used, or defined) anywhere in the virtual register's live interval — this
//!   covers both the hand-written lowerings' hardcoded physicals and other
//!   colored virtual registers;
//! * a virtual register whose live interval crosses a call is spilled, because no
//!   register survives an internal runtime helper (`_mfb_arena_alloc` clobbers
//!   callee-saved `x20`–`x28`; see `.ai/compiler.md`).
//!
//! Which value spills under pressure is chosen by cost at Level 1 and up
//! (bug-760; see [`SpillCosts`]): the scan may move an already-colored value to
//! memory to give its register to a hotter newcomer, and schedules every access
//! of a spilled value as a one-instruction scratch interval, so a reload finds a
//! free register instead of evicting a live one.
//!
//! Liveness is represented as over-approximating per-virtual-register intervals
//! (sound: wider intervals only forbid more), so coloring is a near-linear scan
//! with binary-search interference checks — fast even on the multi-thousand-
//! instruction generated functions (the regex engine).

// --- codegen tier imports (migration) ---
use crate::arch::ops::CodeOp;
use crate::codegen::engine::operand::*;
use crate::codegen::engine::types::*;
use crate::target::shared::regmodel::{RegClass, RegisterModel};

use super::analysis::{self, physical_busy, ClassModel, RegRef};
use crate::optimizer::opt2::plans::mark::removable_op as mark_removable;

pub(crate) struct RunResult {
    pub(crate) instructions: Vec<CodeInstruction>,
    pub(crate) spill_slot_count: usize,
    pub(crate) extra_callee_saved: Vec<String>,
    /// Set when coloring could not represent an instruction (it names more
    /// simultaneously-live registers than the target's allocatable pool holds),
    /// so no valid allocation exists. `allocate` surfaces this as a clear
    /// compile-time failure rather than the raw `.expect` ICE it replaced
    /// (bug-127.2). `None` on success.
    pub(crate) error: Option<String>,
}

/// Allocate one register class over `instructions`. Spill slots are placed at
/// `spill_base_offset + k*8` (pre-prologue `sp`-relative, shifted later by
/// `finalize_frame` like every other stack access). The two physical files never
/// interfere, so the Int and Fp classes are each allocated by a separate call.
#[allow(clippy::too_many_arguments)] // one per input the coloring reads
pub(crate) fn run(
    instructions: Vec<CodeInstruction>,
    model: &dyn RegisterModel,
    class: RegClass,
    class_model: &ClassModel,
    spill_base_offset: usize,
    slot_bytes: usize,
    reserved: &[&str],
    call_reads: Option<&super::call_reads::CallReads>,
) -> RunResult {
    let n = instructions.len();
    // plan-78-C compute-once: classify every instruction's effect a single time
    // and share it between the liveness pass and the rewrite loop below (the two
    // passes over this stream that previously each recomputed `effect`).
    let effects: Vec<analysis::Effect> = instructions
        .iter()
        .map(|instruction| analysis::effect(instruction, class_model))
        .collect();
    let live = analysis::analyze(&instructions, class_model, &effects, call_reads);
    // bug-994: read off the INPUT stream, before the rewrite renames anything.
    // plan-171-I: where argument registers are pooled, the integer class
    // counts too — a callee-saved pool register written by name (`rbp` staged
    // as the 8th argument, `r13` as a closure's environment, Win64 `rsi`/`rdi`)
    // would otherwise reach the caller changed while it holds a value there.
    let fixed_callee_saved = if class_model.is_fp || model.models_call_argument_reads() {
        fixed_callee_saved_writes(model, class, class_model, &instructions)
    } else {
        Vec::new()
    };

    // Per-physical sorted index lists where the physical is busy, for O(log)
    // "is physical p busy anywhere in [s, e]" interference checks. 32 covers
    // both x0–x30 and d0–d31.
    let mut phys_busy_indices: Vec<Vec<usize>> = vec![Vec::new(); 32];
    for (i, &mask) in live.phys_busy_at.iter().enumerate() {
        if mask == 0 {
            continue;
        }
        for p in 0..32u32 {
            if physical_busy(mask, p) {
                phys_busy_indices[p as usize].push(i);
            }
        }
    }
    let phys_busy_in = |p: u32, s: usize, e: usize| -> bool {
        let idx = &phys_busy_indices[p as usize];
        match idx.binary_search(&s) {
            Ok(_) => true,
            Err(pos) => idx.get(pos).is_some_and(|&j| j <= e),
        }
    };
    // The set of this class's physical registers clobbered by any call in the
    // inclusive span `[s, e]` (`idx > e` breaks, so `idx == e` is included) — a
    // value live across those calls must avoid them.
    let call_clobber_in = |s: usize, e: usize| -> u64 {
        let start = live.call_clobber.partition_point(|&(idx, _)| idx < s);
        let mut mask = 0u64;
        for &(idx, m) in &live.call_clobber[start..] {
            if idx > e {
                break;
            }
            mask |= m;
        }
        mask
    };

    // Allocatable physicals as (name, index), in preference order. `reserved`
    // registers are held out of allocation entirely (used neither as a value's
    // home nor as spill scratch / eviction victim), so a physical the codegen
    // pins for a fixed role (e.g. the arena-state register, the syscall
    // number/argument registers) is never handed to the allocator to color.
    let allocatable: Vec<(&'static str, u32)> = model
        .allocatable(class)
        .iter()
        .filter(|&&name| !reserved.contains(&name))
        .map(|&name| {
            (
                name,
                (class_model.physical_index)(name).expect("allocatable must be a class register"),
            )
        })
        .collect();

    // The last index `>= s` (bounded by `e`) at which `p` is still free of
    // hardcoded occupancy and of call clobbers — the largest head range a
    // split could give it. `None` when `p` is busy at `s` itself.
    let first_free_until = |p: u32, s: usize, e: usize| -> Option<usize> {
        let busy = &phys_busy_indices[p as usize];
        let next_busy = match busy.binary_search(&s) {
            Ok(_) => return None,
            Err(pos) => busy.get(pos).copied().unwrap_or(usize::MAX),
        };
        let next_clobber = live
            .call_clobber
            .iter()
            .find(|&&(idx, mask)| idx >= s && (mask & (1u64 << p)) != 0)
            .map(|&(idx, _)| idx)
            .unwrap_or(usize::MAX);
        let limit = next_busy.min(next_clobber);
        if limit <= s {
            return None;
        }
        Some((limit - 1).min(e))
    };

    // Virtual registers sorted by interval start for the linear scan. Tie-break
    // by vreg id so vregs sharing a start are colored in a deterministic order:
    // `vreg_interval` is a HashMap, so a start-only key left tied vregs in
    // per-process-random iteration order, making register/spill selection — and
    // thus the emitted bytes — nondeterministic across builds (bug-87).
    let live_across_only = crate::optimizer::level_enabled(1);
    let mut vregs: Vec<(u32, usize, usize)> = live
        .vreg_interval
        .iter()
        .map(|(&v, &(s, e))| (v, s, e))
        .collect();
    vregs.sort_by_key(|&(v, s, _)| (s, v));

    // Coalescing hints (`optimizer` catalog row "Register coalescing", Level
    // 1 since plan-161-B — stack slot promotion leaves a copy at every former
    // store and load, and this is what collapses them): for a `mov dst, src` between two vregs of this class where `src`
    // dies at the copy, giving `dst` the same physical turns the copy into
    // `mov xN, xN`, which the sweep at the end of this function deletes. The
    // hint is only ever *tried* — every interference test below still has to
    // pass, so coalescing can lose a register choice but never make an unsafe
    // one.
    let coalescing = crate::optimizer::level_enabled(1);
    let mut copy_hint: analysis::U32Map<u32> = analysis::U32Map::default();
    if coalescing {
        for (i, instruction) in instructions.iter().enumerate() {
            let is_copy = matches!(instruction.op, CodeOp::Mov | CodeOp::FMovDFromD);
            if !is_copy {
                continue;
            }
            let eff = &effects[i];
            if let (Some(RegRef::VReg(dst)), Some(RegRef::VReg(src))) =
                (eff.defs.first(), eff.uses.first())
            {
                // Only when the copy is the source's last use: then the two
                // values never coexist and may share one register.
                if live.vreg_interval.get(src).is_some_and(|&(_, e)| e == i)
                    && live.vreg_interval.get(dst).is_some_and(|&(ds, _)| ds == i)
                {
                    copy_hint.insert(*dst, *src);
                }
            }
        }
        // plan-171-J §4.4: on a two-address target, `op d, l, r` costs a
        // `mov d, l` unless `d` and `l` share a register — so `d` prefers
        // `l`'s register when `l` dies at the op, exactly like a copy.
        if model.prefers_two_address() {
            for (i, instruction) in instructions.iter().enumerate() {
                if let Some((dst, lhs)) = two_address_pair(instruction, class_model) {
                    if live.vreg_interval.get(&lhs).is_some_and(|&(_, e)| e == i)
                        && live.vreg_interval.get(&dst).is_some_and(|&(ds, _)| ds == i)
                    {
                        copy_hint.entry(dst).or_insert(lhs);
                    }
                }
            }
        }
    }

    // Spill choice (bug-760 C/D; on with the Level-1 rows that raise register
    // pressure — `vreg_live_across_clobber` above and "Stack slot promotion").
    // When no register is free for a newcomer, the cheaper of {the newcomer,
    // an active value whose register it could take} goes to memory, not
    // always the newcomer; and every use/def of a spilled value is scheduled
    // as a one-instruction scratch interval the scan must also find a register
    // for, spilling a live value to make room if needed. First-come alone let
    // long-lived (promoted) values fill the file, so each short temporary
    // spilled and its every use found no free scratch, taking the eviction arm
    // in the rewrite (a save/restore of a live register around nearly every
    // instruction of a hot loop). Off (-O0), the newcomer always spills.
    let spill_choice = crate::optimizer::level_enabled(1);
    // Lifetime holes, on with the spill choice: a value occupies its register
    // only over its busy runs (`Liveness::vreg_ranges`), not the whole hull, so
    // two values whose runs never meet may share one. The lowering reuses one
    // vreg for several separate loops (a counter, an address pair, a copy
    // temporary); as a hull that value spans everything in between, looks long
    // and cold to the spill choice, and goes to memory in the hottest loop
    // (bug-760: inline `prepend`'s shift loop, 4× slower). Off, every value is
    // its hull, and sharing reduces to the plain "register already held" test.
    let hull_ranges: analysis::U32Map<[(usize, usize); 1]> = if spill_choice {
        analysis::U32Map::default()
    } else {
        live.vreg_interval
            .iter()
            .map(|(&v, &(s, e))| (v, [(s, e)]))
            .collect()
    };
    let ranges_of = |v: u32| -> &[(usize, usize)] {
        if spill_choice {
            live.vreg_ranges.get(&v).map_or(&[], Vec::as_slice)
        } else {
            hull_ranges.get(&v).map_or(&[], |r| &r[..])
        }
    };
    let phys_busy_over = |p: u32, ranges: &[(usize, usize)]| -> bool {
        ranges.iter().any(|&(a, b)| phys_busy_in(p, a, b))
    };
    // Whether the active entry `(end, holder, _)` is busy anywhere in `ranges`.
    let entry_overlaps = |entry: &(usize, u32, u32), ranges: &[(usize, usize)]| -> bool {
        if entry.1 == SCRATCH_HOLDER {
            covers(ranges, entry.0)
        } else {
            overlaps(ranges_of(entry.1), ranges)
        }
    };
    // Whether `pi` is free over `ranges` of every active value holding it,
    // ignoring `except` (a value about to give the register up).
    let register_free = |active: &[(usize, u32, u32)],
                         pi: u32,
                         ranges: &[(usize, usize)],
                         except: Option<u32>|
     -> bool {
        active
            .iter()
            .all(|entry| entry.2 != pi || Some(entry.1) == except || !entry_overlaps(entry, ranges))
    };
    let spill_costs = if spill_choice {
        SpillCosts::new(&instructions, &effects, &live.vreg_interval)
    } else {
        SpillCosts::default()
    };
    // Scratch intervals still to place: `(instruction, spilled vreg)`, popped
    // in instruction order, interleaved with `vregs` by start.
    let mut pending_scratch: std::collections::BinaryHeap<std::cmp::Reverse<(usize, u32)>> =
        std::collections::BinaryHeap::new();
    let mut next_vreg = 0usize;

    // Active intervals: (end, vreg, phys_index), and the mask of physicals they
    // hold. Expired by start order. A scratch interval holds its register under
    // the `SCRATCH_HOLDER` id for its single instruction.
    let mut active: Vec<(usize, u32, u32)> = Vec::new();
    let mut active_mask: u64 = 0;
    // plan-82-B: a colored vreg records its physical `(name, index)` — the static
    // name (no heap box) that the rewrite writes into `Operand::Phys`, and the
    // class index. `assigned_index` keeps the bare `u32` for `colored_mask_sweep`
    // and the operand-mask (both purely numeric).
    let mut assignment: analysis::U32Map<(&'static str, u32)> = analysis::U32Map::default();
    let mut assigned_index: analysis::U32Map<u32> = analysis::U32Map::default();
    let mut spilled: Vec<u32> = Vec::new();
    let mut coalesced = 0u64;
    let splitting = crate::optimizer::level_enabled(2);
    // A split is positional: the rewrite inserts the head-to-tail copy before
    // stream index `m + 1`, and every later instruction reads the tail. That is
    // only a valid program when the copy runs on every path from the head to the
    // tail's uses — i.e. when the value's whole interval is one straight-line
    // stretch: no label after its start (nothing jumps into it) and no branch
    // before its end (nothing leaves it and comes back past the copy). Without
    // this, the head register's first clobber was often the error-builder call
    // on a raise path (`b.ne ok; …; fmov d8, d1; bl _mfb_make_error_result`),
    // so the copy ran only when raising and the normal path read a stale tail
    // register (bug-760: `math simd`'s accumulator at -O2/-O3). `flow_breaks[i]`
    // counts the labels at indices `<= i` plus the terminators at indices `< i`,
    // so `flow_breaks[e] == flow_breaks[s]` says exactly: no label in `(s, e]`
    // and no terminator in `[s, e)`.
    let flow_breaks: Vec<u32> = if splitting {
        let mut counts = Vec::with_capacity(n);
        let mut running = 0u32;
        let mut terminator_before = false;
        for instruction in &instructions {
            if terminator_before {
                running += 1;
            }
            if instruction.op == CodeOp::Label {
                running += 1;
            }
            counts.push(running);
            terminator_before = analysis::is_block_terminator(instruction.op);
        }
        counts
    } else {
        Vec::new()
    };
    let straight_line = |s: usize, e: usize| -> bool { flow_breaks[e] == flow_breaks[s] };
    // A split value's tail range: `(first instruction of the tail, physical)`.
    // The head range stays in `assignment`, so every consumer that is not
    // index-aware keeps seeing a single, valid home.
    let mut split_tail: analysis::U32Map<(usize, &'static str, u32)> = analysis::U32Map::default();
    let mut split_ranges = 0u64;

    loop {
        // The next event in start order: a pending scratch interval at `i`
        // goes before a value starting at `i`, so the value sees it held.
        let scratch_next = match (pending_scratch.peek(), vregs.get(next_vreg)) {
            (Some(std::cmp::Reverse((i, _))), Some(&(_, s, _))) => *i <= s,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        if scratch_next {
            let std::cmp::Reverse((i, _)) = pending_scratch
                .pop()
                .expect("peeked a pending scratch interval");
            expire(&mut active, &mut active_mask, i);
            let at = [(i, i)];
            let free = allocatable
                .iter()
                .find(|&&(_, pi)| register_free(&active, pi, &at, None) && !phys_busy_in(pi, i, i));
            let pi = match free {
                Some(&(_, pi)) => Some(pi),
                // Every register is held at `i`: spill the cheapest value live
                // across `i` that `i` does not itself read or write (its
                // register then serves as this scratch). With none, the
                // rewrite's eviction arm still covers `i`.
                None => active
                    .iter()
                    .filter(|&&(_, holder, _)| {
                        holder != SCRATCH_HOLDER
                            && !split_tail.contains_key(&holder)
                            && covers(ranges_of(holder), i)
                            && !spill_costs.occurs_at(holder, i)
                    })
                    .min_by(|a, b| spill_costs.cheaper_victim(a, b))
                    .copied()
                    .map(|(_, holder, pi)| {
                        spill_colored(
                            holder,
                            i,
                            &mut active,
                            &mut active_mask,
                            &mut assignment,
                            &mut assigned_index,
                            &mut spilled,
                            &mut pending_scratch,
                            &spill_costs,
                        );
                        pi
                    }),
            };
            if let Some(pi) = pi {
                active.push((i, SCRATCH_HOLDER, pi));
                active_mask |= 1u64 << pi;
            }
            continue;
        }
        let (v, s, e) = vregs[next_vreg];
        next_vreg += 1;
        // Expire intervals that ended before this one starts.
        expire(&mut active, &mut active_mask, s);
        // Registers the calls in this value's interval destroy. The value must
        // avoid them (plan-03 §4.3); e.g. across `_mfb_arena_alloc` an FP value is
        // unrestricted (it touches no FP) while an integer value avoids `x20`–`x28`.
        //
        // With the Level-1 "Stack slot promotion" row on, only the calls the
        // value is live ACROSS count (`vreg_live_across_clobber`): a call in
        // its interval at which it is dead (a raise path that calls the error
        // builders and returns) destroys nothing it needs. Off, every call in
        // `[s, e]` counts, as it always did.
        let clobbered = if live_across_only {
            live.vreg_live_across_clobber.get(&v).copied().unwrap_or(0)
        } else {
            call_clobber_in(s, e)
        };
        let own = ranges_of(v);
        let usable = |active: &[(usize, u32, u32)], pi: u32, ranges: &[(usize, usize)]| -> bool {
            (clobbered & (1u64 << pi)) == 0
                && register_free(active, pi, ranges, None)
                && !phys_busy_over(pi, ranges)
        };
        // Coalescing first: reuse the copy source's register when it is free
        // apart from the source itself, which dies at this very instruction.
        let hinted = copy_hint.get(&v).and_then(|src| {
            let &(name, pi) = assignment.get(src)?;
            let held_only_by_source = active.iter().all(|entry| {
                let &(end, holder, held) = entry;
                held != pi || (holder == *src && end <= s) || !entry_overlaps(entry, own)
            });
            (held_only_by_source && (clobbered & (1u64 << pi)) == 0 && !phys_busy_over(pi, own))
                .then_some((name, pi, *src))
        });
        if let Some((name, pi, src)) = hinted {
            // The source is dead here, so drop its claim before taking over —
            // otherwise its later expiry would clear a bit this value holds.
            active.retain(|&(_, holder, held)| !(holder == src && held == pi));
            assignment.insert(v, (name, pi));
            assigned_index.insert(v, pi);
            active.push((e, v, pi));
            active_mask |= 1u64 << pi;
            coalesced += 1;
            continue;
        }
        let choice = allocatable
            .iter()
            .find(|&&(_, pi)| usable(&active, pi, own));
        match choice {
            Some(&(name, pi)) => {
                assignment.insert(v, (name, pi));
                assigned_index.insert(v, pi);
                active.push((e, v, pi));
                active_mask |= 1u64 << pi;
            }
            None => {
                // "Live-range splitting" (Level 2): no single register is free
                // for the whole interval, but two may cover it end to end —
                // one for `[s, m]`, another for `[m + 1, e]`, joined by a copy
                // the rewrite inserts at the boundary. That keeps the value in
                // registers where the unsplit scan would have spilled it to
                // memory for its entire life.
                let split = (splitting && straight_line(s, e))
                    .then(|| {
                        allocatable.iter().find_map(|&(first_name, first)| {
                            // The head register must have no holder at all,
                            // and the tail is checked over the whole span
                            // `[m + 1, e]` (see `straight_line` for why a
                            // split is positional).
                            if (active_mask & (1u64 << first)) != 0 {
                                return None;
                            }
                            // How far this register stays free from `s`.
                            let m = first_free_until(first, s, e)?;
                            if m >= e {
                                return None; // would have been a whole-interval fit
                            }
                            let (second_name, second) = allocatable
                                .iter()
                                .find(|&&(_, pi)| pi != first && usable(&active, pi, &[(m + 1, e)]))
                                .copied()?;
                            Some((first_name, first, m, second_name, second))
                        })
                    })
                    .flatten();
                match split {
                    Some((first_name, first, m, second_name, second)) => {
                        assignment.insert(v, (first_name, first));
                        assigned_index.insert(v, first);
                        active.push((m, v, first));
                        active_mask |= 1u64 << first;
                        // The tail range holds its own register to the end.
                        split_tail.insert(v, (m + 1, second_name, second));
                        active.push((e, v, second));
                        active_mask |= 1u64 << second;
                        split_ranges += 1;
                    }
                    None if spill_choice => {
                        // The cheapest active value whose register this one
                        // could hold for its whole interval. When it is cheaper
                        // to keep in memory than the newcomer, it moves there
                        // and the newcomer takes its register.
                        let victim = active
                            .iter()
                            .filter(|entry| {
                                let &(_, holder, pi) = *entry;
                                holder != SCRATCH_HOLDER
                                    && !split_tail.contains_key(&holder)
                                    && entry_overlaps(entry, own)
                                    && (clobbered & (1u64 << pi)) == 0
                                    && !phys_busy_over(pi, own)
                                    && register_free(&active, pi, own, Some(holder))
                            })
                            .min_by(|a, b| spill_costs.cheaper_victim(a, b))
                            .copied()
                            .filter(|&(_, holder, _)| {
                                spill_costs.priority(holder) < spill_costs.priority(v)
                            });
                        match victim {
                            Some((_, holder, pi)) => {
                                spill_colored(
                                    holder,
                                    s,
                                    &mut active,
                                    &mut active_mask,
                                    &mut assignment,
                                    &mut assigned_index,
                                    &mut spilled,
                                    &mut pending_scratch,
                                    &spill_costs,
                                );
                                let name = allocatable
                                    .iter()
                                    .find(|&&(_, index)| index == pi)
                                    .expect("an active register is allocatable")
                                    .0;
                                assignment.insert(v, (name, pi));
                                assigned_index.insert(v, pi);
                                active.push((e, v, pi));
                                active_mask |= 1u64 << pi;
                            }
                            None => {
                                spilled.push(v);
                                for &i in spill_costs.occurrences(v) {
                                    pending_scratch.push(std::cmp::Reverse((i, v)));
                                }
                            }
                        }
                    }
                    None => spilled.push(v),
                }
            }
        }
    }
    // A value spilled to make room is discovered after its start; the slot
    // walk below needs start order (the order the first-come scan produced).
    spilled.sort_by_key(|v| (live.vreg_interval[v].0, *v));

    // Assign a stack slot to each spilled vreg. With the "Stack slot coloring"
    // row (Level 2) on, slots are *reused* by values whose live intervals do
    // not overlap — a linear scan over the slots exactly like the register
    // scan above, shrinking the frame. Off, every spilled value gets its own
    // slot (the original behavior).
    let slot_coloring = crate::optimizer::level_enabled(2);
    let mut spill_slot: analysis::U32Map<usize> = analysis::U32Map::default();
    // Per slot index, the end of the interval currently occupying it.
    let mut slot_end: Vec<usize> = Vec::new();
    let mut slots_reused = 0u64;
    // `spilled` is sorted by interval start (after the scan above), as this
    // walk requires.
    for &v in &spilled {
        let (s, e) = live.vreg_interval[&v];
        let reused = slot_coloring
            .then(|| slot_end.iter().position(|&end| end < s))
            .flatten();
        let k = match reused {
            Some(k) => {
                slot_end[k] = e;
                slots_reused += 1;
                k
            }
            None => {
                slot_end.push(e);
                slot_end.len() - 1
            }
        };
        spill_slot.insert(v, spill_base_offset + k * slot_bytes);
    }
    let spill_slot_count = slot_end.len();

    // "Rematerialization" (Level 2): a spilled value whose definition is a
    // self-contained constant materialization is cheaper to recompute at each
    // use than to store and reload. Only `mov_imm` qualifies — it reads no
    // register, so re-executing it anywhere yields the identical bits — and
    // only when the value has exactly one definition, so every use wants that
    // same constant. The spill store is then dead and is skipped too.
    let remat_enabled = crate::optimizer::level_enabled(2);
    let mut remat: analysis::U32Map<CodeInstruction> = analysis::U32Map::default();
    if remat_enabled && !spilled.is_empty() {
        let mut defs_of: analysis::U32Map<usize> = analysis::U32Map::default();
        let mut multi: analysis::U32Set = analysis::U32Set::default();
        for (i, eff) in effects.iter().enumerate() {
            for def in &eff.defs {
                if let RegRef::VReg(v) = def {
                    if defs_of.insert(*v, i).is_some() {
                        multi.insert(*v);
                    }
                }
            }
        }
        for &v in &spilled {
            let Some(&i) = defs_of.get(&v) else { continue };
            if multi.contains(&v) || instructions[i].op != CodeOp::MovImm {
                continue;
            }
            // A `mov_imm` with no register inputs: its value is positional-
            // independent, so it can be re-emitted at any use.
            if !effects[i].uses.is_empty() {
                continue;
            }
            remat.insert(v, instructions[i].clone());
        }
    }
    let remat_count = remat.len() as u64;

    // Per-instruction physical occupancy after coloring (hardcoded physicals plus
    // colored virtual registers live there), used to pick spill scratch. Built
    // only when there are spills.
    // A split value occupies its head register over `[s, m]` and its tail
    // register over `[m + 1, e]` — not the head over the whole interval, which is
    // all `assigned_index` records. Sweeping it that way both hid the tail
    // register (a spill scratch could be handed the register the split value
    // lives in) and falsely held the head after `m`, so split values are masked
    // range by range here.
    // Masked run by run (`ranges_of`: the busy runs with lifetime holes, the
    // hull without), matching what the scan treated as occupied.
    let colored_mask_at = if spilled.is_empty() {
        Vec::new()
    } else {
        let mut runs: Vec<(usize, usize, u32)> = Vec::new();
        for (&v, &head) in &assigned_index {
            let tail = split_tail.get(&v);
            for &(a, b) in ranges_of(v) {
                match tail {
                    None => runs.push((a, b, head)),
                    Some(&(tail_start, _, tail)) => {
                        if a < tail_start {
                            runs.push((a, b.min(tail_start - 1), head));
                        }
                        if b >= tail_start {
                            runs.push((a.max(tail_start), b, tail));
                        }
                    }
                }
            }
        }
        sweep_runs(&live.phys_busy_at, runs)
    };

    // Rewrite the stream. Evict-slot base sits just past the per-value spill
    // slots; the most evictions any single instruction needs sets how many of
    // those slots the frame must reserve.
    let evict_base = spill_base_offset + spill_slot_count * slot_bytes;
    let mut max_evictions = 0usize;
    let spilled_set: analysis::U32Set = spilled.iter().copied().collect();
    // Callee-saved registers commandeered by the *genuinely-free* scratch branch
    // below. Unlike a colored home (recorded from `assignment` later) or an
    // eviction victim (save/restored around its single use), a genuinely-free
    // callee-saved scratch is written by this function and never bracketed, so
    // the frame must save/restore it or the caller's value in it is silently
    // clobbered (bug-54). Collected here and merged into `extra_callee_saved`.
    let mut scratch_callee_saved: Vec<String> = Vec::new();
    // Split boundaries in stream order: at each one the value moves from its
    // head register to its tail register, so the rewrite emits the copy and
    // re-points `assignment` — every later instruction then substitutes the
    // tail register with no per-instruction bookkeeping.
    let mut boundaries: Vec<(usize, u32, &'static str, u32)> = split_tail
        .iter()
        .map(|(&v, &(at, name, pi))| (at, v, name, pi))
        .collect();
    boundaries.sort_by_key(|&(at, v, _, _)| (at, v));
    let mut next_boundary = 0usize;
    // Every physical this allocation hands out as a home, including a split
    // value's head register (which `assignment` stops naming once the boundary
    // re-points it) — the callee-saved sweep below must see all of them.
    let mut every_home: Vec<(&'static str, u32)> = assignment.values().copied().collect();
    every_home.extend(split_tail.values().map(|&(_, name, index)| (name, index)));
    let mut assignment = assignment;
    let mut out: Vec<CodeInstruction> = Vec::with_capacity(n);
    // Set if an instruction cannot be colored (more simultaneously-live registers
    // than the pool holds); surfaced by `allocate` (bug-127.2).
    let mut alloc_error: Option<String> = None;
    // bug-746: every label name the function already uses that an edge-split
    // label minted below for an eviction around a conditional branch could
    // collide with (labels are function-scoped). Every minted name starts with
    // `EVICT_LABEL_PREFIX`, so only those labels can collide; keeping the rest
    // cost a `String` per label of the function (bug-1035: a large function is
    // one label in about every eight instructions).
    let mut label_names: std::collections::HashSet<String> = instructions
        .iter()
        .filter(|instruction| instruction.op == CodeOp::Label)
        .filter_map(|instruction| instruction.get("name"))
        .filter(|name| name.starts_with(super::evict_edges::EVICT_LABEL_PREFIX))
        .collect();
    // Consume the input stream: each instruction is moved through `substitute`,
    // which rewrites only its this-class vreg operands in place (plan-84 Phase 3),
    // so the `fields` Vec is carried rather than re-cloned once per class pass.
    // A spilled value the previous instruction defined and stored from a scratch
    // register: `(vreg, register name, register index, instruction)`. If the
    // very next instruction reads it and that register is still free there,
    // the value is already in it and the reload is skipped. Without this the
    // scan's scratch choice often lands on the same register, and
    // `str xN,[o]; ldr xN,[o]` survives: the Level-1 store-to-load peephole only
    // rewrites a reload into a *different* register (bug-760: `evalNode`'s
    // promoted locals, 9% on `dispatch union`). With the spill choice only;
    // -O0 is unchanged.
    let mut just_stored: Option<(u32, &'static str, u32, usize)> = None;
    'rewrite: for (i, instruction) in instructions.into_iter().enumerate() {
        // Cross any split boundary starting here before the instruction is
        // substituted, so this instruction already reads the tail register.
        while next_boundary < boundaries.len() && boundaries[next_boundary].0 == i {
            let (_, v, tail_name, tail_index) = boundaries[next_boundary];
            next_boundary += 1;
            let Some(&(head_name, head_index)) = assignment.get(&v) else {
                continue;
            };
            let dst = Operand::phys(class, tail_index, tail_name);
            let src = Operand::phys(class, head_index, head_name);
            out.push(match class {
                RegClass::Int => crate::target::shared::abi::move_register(dst, src),
                RegClass::Fp => crate::target::shared::abi::float_move_d_from_d(dst, src),
            });
            assignment.insert(v, (tail_name, tail_index));
        }
        // plan-78-C: reuse the effect classified once above (no re-parse).
        let eff = &effects[i];
        let spilled_vreg = |reg: &RegRef| -> Option<u32> {
            match reg {
                RegRef::VReg(v) if spilled_set.contains(v) => Some(*v),
                _ => None,
            }
        };
        let used_spilled: Vec<u32> = eff.uses.iter().filter_map(spilled_vreg).collect();
        let def_spilled: Vec<u32> = eff.defs.iter().filter_map(spilled_vreg).collect();
        // A copy of a spilled value onto itself is a no-op. Rewritten like any
        // other instruction it would become reload / `mov xN, xN` / store, and
        // the self-move sweep below deletes only the middle — leaving a reload
        // and a store of the same slot back to back.
        if coalescing
            && matches!(instruction.op, CodeOp::Mov | CodeOp::FMovDFromD)
            && eff.defs.len() == 1
            && eff.uses.len() == 1
            && def_spilled.len() == 1
            && used_spilled == def_spilled
        {
            continue 'rewrite;
        }

        // plan-82-B: a spilled vreg's per-instruction scratch physical, as
        // `(name, index)` — the static name for `emit_spill`/`emit_reload` and the
        // `Operand::Phys` the rewrite writes, plus the class index.
        let mut scratch_for: analysis::U32Map<(&'static str, u32)> = analysis::U32Map::default();
        // Registers this instruction actually reads or writes (after coloring) —
        // a spill scratch may never reuse one of these, even by eviction.
        let mut operand_mask = 0u64;
        for reg in eff.defs.iter().chain(eff.uses.iter()) {
            match *reg {
                RegRef::Phys(p) => operand_mask |= 1u64 << p,
                RegRef::VReg(v) => {
                    // `assignment`, not `assigned_index`: past a split
                    // boundary the value is in its tail register.
                    if let Some(&(_, pi)) = assignment.get(&v) {
                        operand_mask |= 1u64 << pi;
                    }
                }
            }
        }
        // (victim physical, evict-slot index) for registers commandeered by eviction.
        let mut evictions: Vec<(String, usize)> = Vec::new();
        // Spilled uses whose value is already in their scratch (no reload).
        let mut already_loaded: Option<u32> = None;
        if !used_spilled.is_empty() || !def_spilled.is_empty() {
            // `occupied` holds a live value (no free scratch there); `reserved`
            // also tracks the operands and scratches in use at this instruction
            // (an eviction victim may not be one of those).
            let mut occupied = occupied_at(i, &colored_mask_at, &instruction, class_model);
            let mut reserved = operand_mask;
            if let Some((v, name, pi, at)) = just_stored {
                if spill_choice
                    && at + 1 == i
                    && used_spilled.contains(&v)
                    && !remat.contains_key(&v)
                    && (occupied & (1u64 << pi)) == 0
                {
                    occupied |= 1u64 << pi;
                    reserved |= 1u64 << pi;
                    scratch_for.insert(v, (name, pi));
                    already_loaded = Some(v);
                }
            }
            for &v in used_spilled.iter().chain(def_spilled.iter()) {
                if scratch_for.contains_key(&v) {
                    continue;
                }
                if let Some(&(name, pi)) = allocatable
                    .iter()
                    .find(|&&(_, pi)| (occupied & (1u64 << pi)) == 0)
                {
                    // A genuinely free register — no per-use save/restore needed
                    // (nothing live is there to preserve around this one use).
                    // But if it is callee-saved, this function still *writes* it,
                    // and the caller relies on the PCS preserving it, so it must
                    // be added to the frame's save set — exactly like a
                    // callee-saved colored home (bug-54).
                    occupied |= 1u64 << pi;
                    reserved |= 1u64 << pi;
                    if model.is_callee_saved(name)
                        && !scratch_callee_saved.iter().any(|s| s == name)
                    {
                        scratch_callee_saved.push(name.to_string());
                    }
                    scratch_for.insert(v, (name, pi));
                } else {
                    // Every register is live, so commandeer one that this instruction
                    // does not itself use, saving and restoring it around the use.
                    // One exists whenever the pool is at least as large as the
                    // instruction's distinct register-operand count. If it is not
                    // — e.g. a 5-operand `add_carry` all spilled against x86's
                    // 4-register integer pool — no valid allocation exists: distinct
                    // simultaneously-live operands need distinct homes, so scratch
                    // cannot be reused. Surface a hard error via `RunResult` instead
                    // of the raw `.expect` ICE this replaced (bug-127.2); `allocate`
                    // turns it into a clear compile-time failure.
                    let Some(&(name, pi)) = allocatable
                        .iter()
                        .find(|&&(_, pi)| (reserved & (1u64 << pi)) == 0)
                    else {
                        alloc_error = Some(format!(
                            "register allocator: instruction `{}` names more \
                             simultaneously-live registers than the {} allocatable \
                             {class:?}-class registers this target provides",
                            instruction.op.mnemonic(),
                            allocatable.len(),
                        ));
                        break 'rewrite;
                    };
                    reserved |= 1u64 << pi;
                    let slot_index = evictions.len();
                    evictions.push((name.to_string(), slot_index));
                    scratch_for.insert(v, (name, pi));
                }
            }
        }
        max_evictions = max_evictions.max(evictions.len());

        // Save evicted registers, reload used spills, run the instruction, store
        // defined spills, then restore the evicted registers.
        for (victim, slot) in &evictions {
            out.push(model.emit_spill(class, victim, evict_base + slot * slot_bytes));
        }
        for &v in &used_spilled {
            if already_loaded == Some(v) {
                continue;
            }
            match remat.get(&v) {
                // Recompute instead of reloading: the definition is a constant
                // materialization, re-targeted at this use's scratch register.
                Some(definition) => {
                    let mut copy = definition.clone();
                    for (name, operand) in copy.fields.iter_mut() {
                        if *name == "dst" {
                            *operand = Operand::phys(class, scratch_for[&v].1, scratch_for[&v].0);
                        }
                    }
                    out.push(copy);
                }
                None => out.push(model.emit_reload(class, scratch_for[&v].0, spill_slot[&v])),
            }
        }
        let mut substituted =
            substitute(instruction, class, &assignment, &scratch_for, class_model); // moves `instruction` (plan-84 Phase 3)
                                                                                    // bug-746 / plan-171-F: the restores of an eviction around a terminator.
        let edges =
            super::evict_edges::split(&mut substituted, i, !evictions.is_empty(), &mut label_names);
        let (taken_edge, table_edges) = (edges.taken, edges.table);
        // Nothing after a `br_table` runs: its scratch defs are dead (no store)
        // and its restores live on the case edges above.
        let is_table = substituted.op == CodeOp::BrTable;
        out.push(substituted);
        just_stored = None;
        for &v in &def_spilled {
            // A rematerialized value is never reloaded from its slot, so the
            // store is dead.
            if remat.contains_key(&v) || is_table {
                continue;
            }
            let (name, pi) = scratch_for[&v];
            out.push(model.emit_spill(class, name, spill_slot[&v]));
            // The eviction restores below write only victims, never a
            // scratch; a taken-edge split adds labels, so it ends the window.
            if taken_edge.is_none() && just_stored.is_none() {
                just_stored = Some((v, name, pi, i));
            }
        }
        if !is_table {
            for (victim, slot) in evictions.iter().rev() {
                out.push(model.emit_reload(class, victim, evict_base + slot * slot_bytes));
            }
        }
        for (target, edge) in table_edges {
            out.push(CodeInstruction::new("label").field("name", edge));
            for (victim, slot) in evictions.iter().rev() {
                out.push(model.emit_reload(class, victim, evict_base + slot * slot_bytes));
            }
            out.push(CodeInstruction::new("b").field("target", target));
        }
        if let Some((target, taken, join)) = taken_edge {
            // Fall-through (restored above) skips the taken-edge block.
            out.push(CodeInstruction::new("b").field("target", join.clone()));
            out.push(CodeInstruction::new("label").field("name", taken));
            for (victim, slot) in evictions.iter().rev() {
                out.push(model.emit_reload(class, victim, evict_base + slot * slot_bytes));
            }
            out.push(CodeInstruction::new("b").field("target", target));
            out.push(CodeInstruction::new("label").field("name", join));
        }
    }
    // "Spill-code optimization" (Level 2): the rewrite above emits a reload
    // before every use of a spilled value and a store after every definition,
    // independently. Two redundancies follow directly from that shape and are
    // provable from the emitted stream alone:
    //
    //   * a reload of a slot into the register that a store *just* wrote to
    //     that same slot, with nothing in between — the value is already
    //     there;
    //   * a second reload of the same slot into the same register with no
    //     intervening store to it and no redefinition of the register.
    //
    // Both delete a load whose result provably already sits in the register,
    // so nothing about values, flags, or memory changes. Only the spill and
    // evict slots this function itself owns are considered, and any
    // instruction that writes the register or the slot — or that this pass
    // does not model — ends the window.
    let mut spill_loads_removed = 0u64;
    if crate::optimizer::level_enabled(2) {
        // (slot offset, register) currently known to hold the same value.
        let mut resident: Vec<(usize, String)> = Vec::new();
        let mut keep = vec![true; out.len()];
        for (index, instruction) in out.iter().enumerate() {
            let slot = instruction
                .get("offset")
                .and_then(|text| text.parse::<usize>().ok())
                .filter(|_| {
                    instruction
                        .operand("base")
                        .is_some_and(|base| base.rendered() == "sp")
                });
            let register = instruction.get(if instruction.op == CodeOp::StrU64 {
                "src"
            } else {
                "dst"
            });
            match (instruction.op, slot, register) {
                (CodeOp::StrU64, Some(slot), Some(register)) => {
                    // The slot now holds this register's value; any other
                    // register's claim on it is stale.
                    resident.retain(|(other, _)| *other != slot);
                    resident.push((slot, register));
                }
                (CodeOp::LdrU64, Some(slot), Some(register)) => {
                    if resident
                        .iter()
                        .any(|(other, held)| *other == slot && *held == register)
                    {
                        keep[index] = false;
                        spill_loads_removed += 1;
                        continue;
                    }
                    // This register now holds the slot; it holds nothing else.
                    resident.retain(|(other, held)| *other != slot && *held != register);
                    resident.push((slot, register));
                }
                _ => {
                    // Only the provably pure, memory-free ops may leave claims
                    // standing, and even then a claim on the register they
                    // write is gone. EVERYTHING else clears the whole set.
                    //
                    // The first version keyed this on "does this instruction
                    // define a register of this class?", which is wrong in the
                    // one case that matters most: a `bl` names no `dst`, so it
                    // looked definition-free and left claims standing across a
                    // call — but a call destroys the caller-saved registers
                    // holding them, so the next reload was deleted and the
                    // callee's garbage was read instead. That segfaulted 600+
                    // fixtures' error paths at `-O2`.
                    let pure = mark_removable(instruction.op)
                        || matches!(
                            instruction.op,
                            CodeOp::Adds
                                | CodeOp::Subs
                                | CodeOp::Cmp
                                | CodeOp::CmpImm
                                | CodeOp::Cset
                                | CodeOp::Csel
                        );
                    if !pure {
                        resident.clear();
                    } else if let Some(written) = instruction.get("dst") {
                        resident.retain(|(_, held)| *held != written);
                    }
                }
            }
        }
        if spill_loads_removed != 0 {
            let mut index = 0;
            out.retain(|_| {
                let keep = keep[index];
                index += 1;
                keep
            });
        }
    }
    crate::optimizer::stats::count_spill_code_removed(spill_loads_removed);

    // Coalescing's payoff: a copy whose source and destination were colored to
    // the same register is a no-op. Deleting it is unconditionally safe — a
    // register move sets no flags and touches no memory — and it is the only
    // way the hint above turns into fewer instructions. Self-moves the input
    // already contained are removed too; they were equally dead.
    let mut copies_removed = 0u64;
    if coalescing {
        out.retain(|instruction| {
            let self_move = matches!(instruction.op, CodeOp::Mov | CodeOp::FMovDFromD)
                && match (instruction.operand("dst"), instruction.operand("src")) {
                    (Some(dst), Some(src)) => dst.rendered() == src.rendered(),
                    _ => false,
                };
            if self_move {
                copies_removed += 1;
            }
            !self_move
        });
    }
    crate::optimizer::stats::count_registers_coalesced(copies_removed);
    crate::optimizer::stats::count_spill_slots_shared(slots_reused);
    crate::optimizer::stats::count_values_rematerialized(remat_count);
    crate::optimizer::stats::count_live_ranges_split(split_ranges);
    let _ = coalesced;

    let total_slot_count = spill_slot_count + max_evictions;

    let mut extra_callee_saved: Vec<String> = Vec::new();
    for &(phys, _index) in &every_home {
        if model.is_callee_saved(phys) && !extra_callee_saved.iter().any(|s| s == phys) {
            extra_callee_saved.push(phys.to_string());
        }
    }
    // Callee-saved registers commandeered only as genuinely-free reload scratch are
    // never colored homes, so they are absent from `assignment` — merge them in
    // so `finalize_frame` saves/restores them too (bug-54). The same generic
    // `run` colors both the Int and Fp classes, so this covers `x20`–`x28` and
    // `d8`–`d15` alike.
    for phys in &scratch_callee_saved {
        if !extra_callee_saved.iter().any(|s| s == phys) {
            extra_callee_saved.push(phys.clone());
        }
    }
    // bug-994: a fixed FP register the stream itself writes — an
    // `FP_SCRATCH`/`VEC_SCRATCH` token (unrealized in a hand-built helper) or its
    // realization (in a selected builder body) — is neither a colored home nor a
    // reload scratch, so neither set above sees it. On Win64 the scratch tokens
    // 6 and 7 realize to the callee-saved `xmm6`/`xmm7`, and a callee that inlined
    // a math kernel handed its caller's `Float` back replaced. The token's
    // physical index is the one `fp_physical_index` already uses for its
    // occupancy; the target's own name for that index decides whether it is
    // callee-saved, so on AArch64 (`d6`), RISC-V (`ft6`) and SysV (`xmm6`, all
    // caller-saved) nothing is added and their frames are unchanged. FP only: the
    // integer precolors include `rbp` as Win64/SysV internal argument 8, a
    // separate convention (bug-698/bug-774) — except on a target that pools
    // its argument registers (plan-171-I, above).
    for phys in &fixed_callee_saved {
        if !extra_callee_saved.iter().any(|s| s == phys) {
            extra_callee_saved.push(phys.to_string());
        }
    }
    extra_callee_saved.sort();

    // Invariant (bug-54): every callee-saved register generated code *keeps*
    // written — a colored home or a genuinely-free reload scratch — is in the
    // frame's save set. Eviction victims are excluded: they are bracketed by a
    // save/reload around their single use, so the function does not leave them
    // modified.
    // bug-550: NOT debug-only. Every CI job builds `--release`, so this ran on no
    // platform at all; a callee-saved register written by generated code and left
    // out of the frame save set corrupts the CALLER, which is the least local
    // failure this compiler can produce. The cost is bounded by the register file
    // (a scan of the homes against `extra_callee_saved`, both ~30 entries), not by
    // program size, so it is paid per function rather than per instruction.
    {
        for phys in every_home
            .iter()
            .map(|(name, _index)| *name)
            .filter(|name| model.is_callee_saved(name))
            .chain(scratch_callee_saved.iter().map(String::as_str))
            .chain(fixed_callee_saved.iter().copied())
        {
            assert!(
                extra_callee_saved.iter().any(|s| s == phys),
                "bug-54: callee-saved register {phys} written by generated code \
                 (colored home, reload scratch or fixed register) is missing from \
                 the frame save set",
            );
        }
    }

    RunResult {
        instructions: out,
        spill_slot_count: total_slot_count,
        extra_callee_saved,
        error: alloc_error,
    }
}

/// bug-994: the callee-saved registers of `class` that the INPUT stream writes by
/// fixed name, named as the target names them.
///
/// Two spellings reach here. A selected builder body names the target's own
/// register (`xmm7`), and the target's model says directly whether that is
/// callee-saved. A hand-built helper body is allocated before selection and
/// still carries the `%fscratchN`/`%vscratchN` token; its physical index is the
/// one `physical_index` gives it for occupancy, and the target's allocatable
/// register at that index is its realization on x86-64 (`xmm7`) and AArch64
/// (`d7`). Only tokens are mapped by index: a RISC-V stream also carries
/// AArch64-numbered `vN` lane names that its scalarizer rewrites later, and an
/// index is not a register there.
fn fixed_callee_saved_writes(
    model: &dyn RegisterModel,
    class: RegClass,
    class_model: &ClassModel,
    instructions: &[CodeInstruction],
) -> Vec<&'static str> {
    let names = model.allocatable(class);
    let mut written: Vec<&'static str> = Vec::new();
    for instruction in instructions {
        for (field, value) in &instruction.fields {
            if !analysis::is_def_field(field) {
                continue;
            }
            let rendered = value.rendered();
            // An integer token (a hand-built helper's `%local0`, `%argMFB7`, …)
            // is matched by its realization's index, like the FP scratch.
            let int_token = !class_model.is_fp && rendered.starts_with('%');
            let name = if int_token
                || rendered.starts_with("%fscratch")
                || rendered.starts_with("%vscratch")
            {
                let index = (class_model.physical_index)(&rendered);
                names
                    .iter()
                    .find(|name| index.is_some() && (class_model.physical_index)(name) == index)
            } else {
                names.iter().find(|name| **name == &*rendered)
            };
            if let Some(&name) = name {
                if model.is_callee_saved(name) && !written.contains(&name) {
                    written.push(name);
                }
            }
        }
    }
    written
}

/// The `active` holder id of a one-instruction spill-scratch interval. Never a
/// real virtual register (vreg ids are minted upward from 0).
const SCRATCH_HOLDER: u32 = u32::MAX;

/// Drop every active interval that ended before instruction `at`.
/// plan-171-J §4.4: the `(dst, lhs)` vregs of a two-address-shaped ALU op
/// (`add`/`sub`/`and`/`orr`/`eor`/`mul dst, lhs, rhs`), both of this class.
fn two_address_pair(instruction: &CodeInstruction, class_model: &ClassModel) -> Option<(u32, u32)> {
    if !matches!(
        instruction.op,
        CodeOp::Add | CodeOp::Sub | CodeOp::And | CodeOp::Orr | CodeOp::Eor | CodeOp::Mul
    ) {
        return None;
    }
    let vreg = |name: &str| match analysis::classify_ref(instruction.operand(name)?, class_model) {
        Some(RegRef::VReg(id)) => Some(id),
        _ => None,
    };
    Some((vreg("dst")?, vreg("lhs")?))
}

fn expire(active: &mut Vec<(usize, u32, u32)>, active_mask: &mut u64, at: usize) {
    active.retain(|&(end, _, _)| end >= at);
    *active_mask = held_mask(active);
}

/// The registers any active entry holds. With lifetime holes several values
/// can hold one register, so a bit clears only when its last holder leaves.
fn held_mask(active: &[(usize, u32, u32)]) -> u64 {
    active
        .iter()
        .fold(0u64, |mask, &(_, _, pi)| mask | (1u64 << pi))
}

/// Whether two ascending, disjoint run lists share an instruction.
fn overlaps(a: &[(usize, usize)], b: &[(usize, usize)]) -> bool {
    let (mut x, mut y) = (0, 0);
    while x < a.len() && y < b.len() {
        let (a0, a1) = a[x];
        let (b0, b1) = b[y];
        if a0 <= b1 && b0 <= a1 {
            return true;
        }
        if a1 < b1 {
            x += 1;
        } else {
            y += 1;
        }
    }
    false
}

/// Whether an ascending, disjoint run list contains instruction `i`.
fn covers(ranges: &[(usize, usize)], i: usize) -> bool {
    let at = ranges.partition_point(|&(_, b)| b < i);
    ranges.get(at).is_some_and(|&(a, _)| a <= i)
}

/// Move the colored, unsplit value `holder` to memory at scan point `from`: it
/// gives up its register and every occurrence at or after `from` is scheduled
/// as a scratch interval. Occurrences before `from` need no scheduling — at
/// each of them the value was busy in its register, so no other value held that
/// register there (values share a register only across lifetime holes), and
/// with it gone the register is free there to serve as the reload scratch.
#[allow(clippy::too_many_arguments)]
fn spill_colored(
    holder: u32,
    from: usize,
    active: &mut Vec<(usize, u32, u32)>,
    active_mask: &mut u64,
    assignment: &mut analysis::U32Map<(&'static str, u32)>,
    assigned_index: &mut analysis::U32Map<u32>,
    spilled: &mut Vec<u32>,
    pending_scratch: &mut std::collections::BinaryHeap<std::cmp::Reverse<(usize, u32)>>,
    costs: &SpillCosts,
) {
    active.retain(|&(_, held_by, _)| held_by != holder);
    *active_mask = held_mask(active);
    assignment.remove(&holder);
    assigned_index.remove(&holder);
    spilled.push(holder);
    for &i in costs.occurrences(holder) {
        if i >= from {
            pending_scratch.push(std::cmp::Reverse((i, holder)));
        }
    }
}

/// What keeping each virtual register in memory would cost, for the spill
/// choice in [`run`].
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
struct SpillCosts {
    /// Per vreg, the distinct instruction indices naming it, ascending.
    occurrences: analysis::U32Map<Vec<usize>>,
    /// Per vreg, weighted cost / interval length.
    priority: analysis::U32Map<f64>,
    /// Per vreg, interval end (the tie-break: the furthest end spills first).
    end: analysis::U32Map<usize>,
}

impl SpillCosts {
    fn new(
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

    fn occurrences(&self, v: u32) -> &[usize] {
        self.occurrences.get(&v).map_or(&[], Vec::as_slice)
    }

    fn occurs_at(&self, v: u32, i: usize) -> bool {
        self.occurrences(v).binary_search(&i).is_ok()
    }

    fn priority(&self, v: u32) -> f64 {
        self.priority.get(&v).copied().unwrap_or(0.0)
    }

    /// Order two `active` entries so the better one to spill is `Less`: lower
    /// priority, then the later end, then the lower vreg id (determinism).
    fn cheaper_victim(&self, a: &(usize, u32, u32), b: &(usize, u32, u32)) -> std::cmp::Ordering {
        self.priority(a.1)
            .total_cmp(&self.priority(b.1))
            .then_with(|| {
                let end = |v: u32| self.end.get(&v).copied().unwrap_or(0);
                end(b.1).cmp(&end(a.1))
            })
            .then_with(|| a.1.cmp(&b.1))
    }
}

/// Per-instruction physical-occupancy mask over the colored virtual registers,
/// built by an endpoint sweep (plan-78-C Phase 1).
///
/// A colored vreg with physical index `pi` and (over-approximated) live interval
/// `[s, e]` contributes bit `pi` to every instruction in `s..=e`. The naive
/// construction ORs that bit across the whole interval for every vreg, which is
/// O(vregs × interval) — on the ~135k-vreg inlined regex body with wide
/// intervals that is the spill-path quadratic. Instead, emit `+pi` at `s` and
/// `-pi` at `e + 1`, then fold across instruction indices maintaining a running
/// mask; the result is **bit-identical** to the naive double loop (the
/// `sweep_equals_naive` property test proves it) but runs in
/// O(instructions + Σ interval endpoints).
///
/// Bits overlap — several vregs can share one physical index across nested
/// intervals — so a per-index reference count is kept, and bit `pi` clears only
/// when the *last* vreg occupying it leaves. Starts from `phys_busy_at` (the
/// hardcoded-physical occupancy), exactly like the naive form.
///
/// `run` builds its runs itself (per busy run with lifetime holes) and calls
/// [`sweep_runs`] directly; this vreg-keyed form is how the property tests
/// below drive that sweep against the naive oracle.
#[cfg(test)]
fn colored_mask_sweep(
    phys_busy_at: &[u64],
    vreg_interval: &analysis::U32Map<(usize, usize)>,
    assigned_index: &analysis::U32Map<u32>,
) -> Vec<u64> {
    sweep_runs(
        phys_busy_at,
        vreg_interval
            .iter()
            .filter_map(|(v, &(s, e))| assigned_index.get(v).map(|&pi| (s, e, pi))),
    )
}

/// [`colored_mask_sweep`] over explicit `(start, end, physical)` runs.
fn sweep_runs(
    phys_busy_at: &[u64],
    runs: impl IntoIterator<Item = (usize, usize, u32)>,
) -> Vec<u64> {
    let mut masks = phys_busy_at.to_vec();
    // `(i, physical index, +1 start / -1 end)` events, ordered by `i`. An interval
    // ending at the last instruction posts its `-1` at `e + 1 == n`, never
    // reached. One flat list sorted by position, not a list per instruction
    // (bug-1035: `n + 1` vectors were a header per instruction and a heap block
    // per instruction with an event). After all of position `i`'s events, bit
    // `pi` of `running` is "count > 0" whatever their order, so ordering only by
    // position gives the same masks.
    let mut events: Vec<(u32, u32, i32)> = Vec::new();
    for (s, e, pi) in runs {
        events.push((s as u32, pi, 1));
        events.push(((e + 1) as u32, pi, -1));
    }
    events.sort_unstable_by_key(|&(at, _, _)| at);
    // Reference count per physical index; a bit is live in `running` while its
    // count is > 0. Physical indices span 0..=63 (one machine word).
    let mut count = [0i32; 64];
    let mut running = 0u64;
    let mut next = 0usize;
    for (i, mask) in masks.iter_mut().enumerate() {
        while let Some(&(at, pi, delta)) = events.get(next) {
            if at as usize != i {
                break;
            }
            next += 1;
            let slot = &mut count[pi as usize];
            let was_zero = *slot == 0;
            *slot += delta;
            if was_zero && *slot > 0 {
                running |= 1u64 << pi;
            } else if !was_zero && *slot == 0 {
                running &= !(1u64 << pi);
            }
        }
        *mask |= running;
    }
    masks
}

/// The physical-occupancy mask at instruction `i` (colored occupancy plus the
/// instruction's own literal physical operands of this class), for spill-scratch
/// selection.
fn occupied_at(
    i: usize,
    colored_mask_at: &[u64],
    instruction: &CodeInstruction,
    class_model: &ClassModel,
) -> u64 {
    let mut mask = colored_mask_at.get(i).copied().unwrap_or(0);
    for (_field, value) in &instruction.fields {
        // A typed physical of this class carries its index inline (plan-82-B); any
        // other operand (including a `Phys` of the other class) takes the `Raw`
        // string path, byte-identical to the pre-typing behavior.
        let p = match value {
            Operand::Phys { class, index, .. } if *class == class_model.class => Some(*index),
            _ => (class_model.physical_index)(&value.rendered()),
        };
        if let Some(p) = p {
            mask |= 1u64 << p;
        }
    }
    mask
}

/// Rewrite `instruction`'s this-class virtual-register operands **in place** —
/// colored vregs to their physical, spilled vregs to their per-instruction
/// scratch — and return the moved-through instruction. plan-84 Phase 3: the
/// instruction is consumed by value and only the vreg-bearing operands are
/// mutated, so the whole `fields` Vec is carried, not `clone`d (the two regalloc
/// passes previously re-cloned every instruction's fields Vec).
fn substitute(
    mut instruction: CodeInstruction,
    class: RegClass,
    assignment: &analysis::U32Map<(&'static str, u32)>,
    scratch_for: &analysis::U32Map<(&'static str, u32)>,
    class_model: &ClassModel,
) -> CodeInstruction {
    for (_field, value) in instruction.fields.iter_mut() {
        // Detect this class's virtual register: a typed `VReg` of the matching
        // class yields its id with no string work (plan-82-B); a `Raw("%vN")`
        // (pre-plan-82-C stream) takes the parse fallback. A `VReg`/`Phys` of the
        // other class is not this class's vreg — skip it, as the old parse did.
        let vreg = match value {
            Operand::VReg { class: c, id } if *c == class => Some(*id),
            Operand::VReg { .. } | Operand::Phys { .. } => None,
            _ => (class_model.parse_vreg)(&value.rendered()),
        };
        if let Some(v) = vreg {
            // Write a typed `Operand::Phys` carrying the static name (no heap box)
            // and the class index the encoder reads directly (plan-82-D). Its
            // `rendered()` equals the old physical-name string, so downstream
            // consumers and every dump are byte-identical (plan-82-A round trip).
            if let Some(&(name, index)) = assignment.get(&v) {
                *value = Operand::phys(class, index, name);
            } else if let Some(&(name, index)) = scratch_for.get(&v) {
                *value = Operand::phys(class, index, name);
            }
        }
    }
    instruction
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arch::aarch64::regmodel::Aarch64RegisterModel;
    use crate::optimizer::{with_opt_level, OptLevel};
    use crate::target::shared::regmodel::RegClass;

    fn ci(op: &str, fields: &[(&'static str, &str)]) -> CodeInstruction {
        let mut inst = CodeInstruction::new(op);
        for (k, v) in fields {
            inst = inst.physical_field(k, v);
        }
        inst
    }

    /// Spill-code optimization deletes a reload only while the value is still
    /// resident. A call destroys the caller-saved registers holding claims, so
    /// the reload after it MUST survive — keying invalidation on "does this
    /// instruction define a register?" instead (a `bl` names no `dst`) left
    /// stale claims and segfaulted 600+ fixtures' error paths at `-O2`.
    #[test]
    fn a_call_invalidates_resident_spill_claims() {
        // Already-colored stream: store x9 to a slot, call, then reload it.
        let stream = vec![
            ci(
                "str_u64",
                &[("src", "x9"), ("base", "sp"), ("offset", "16")],
            ),
            ci("bl", &[("target", "_mfb_arena_alloc")]),
            ci(
                "ldr_u64",
                &[("dst", "x9"), ("base", "sp"), ("offset", "16")],
            ),
            ci("ret", &[]),
        ];
        let model = Aarch64RegisterModel;
        let class_model = crate::codegen::engine::regalloc::class_models(&model).0;
        let result = with_opt_level(OptLevel(2), || {
            run(stream, &model, RegClass::Int, &class_model, 0, 8, &[], None)
        });
        assert!(
            result
                .instructions
                .iter()
                .any(|instruction| instruction.op == CodeOp::LdrU64),
            "the reload after a call must survive: the call clobbered x9"
        );
    }

    /// With nothing in between, the reload of a just-stored register is
    /// genuinely redundant and goes.
    #[test]
    fn an_immediate_reload_of_a_just_stored_register_is_removed() {
        let stream = vec![
            ci(
                "str_u64",
                &[("src", "x9"), ("base", "sp"), ("offset", "16")],
            ),
            ci(
                "ldr_u64",
                &[("dst", "x9"), ("base", "sp"), ("offset", "16")],
            ),
            ci("ret", &[]),
        ];
        let model = Aarch64RegisterModel;
        let class_model = crate::codegen::engine::regalloc::class_models(&model).0;
        let result = with_opt_level(OptLevel(2), || {
            run(stream, &model, RegClass::Int, &class_model, 0, 8, &[], None)
        });
        assert!(
            !result
                .instructions
                .iter()
                .any(|instruction| instruction.op == CodeOp::LdrU64),
            "x9 already holds the slot's value"
        );
    }

    /// An instruction that redefines the holding register ends its claim.
    #[test]
    fn redefining_the_register_keeps_the_reload() {
        let stream = vec![
            ci(
                "str_u64",
                &[("src", "x9"), ("base", "sp"), ("offset", "16")],
            ),
            ci("add_imm", &[("dst", "x9"), ("src", "x9"), ("imm", "1")]),
            ci(
                "ldr_u64",
                &[("dst", "x9"), ("base", "sp"), ("offset", "16")],
            ),
            ci("ret", &[]),
        ];
        let model = Aarch64RegisterModel;
        let class_model = crate::codegen::engine::regalloc::class_models(&model).0;
        let result = with_opt_level(OptLevel(2), || {
            run(stream, &model, RegClass::Int, &class_model, 0, 8, &[], None)
        });
        assert!(
            result
                .instructions
                .iter()
                .any(|instruction| instruction.op == CodeOp::LdrU64),
            "x9 no longer holds the slot's value"
        );
    }

    /// The naive O(vregs × interval) construction the sweep replaces — the oracle
    /// for the property test: for each colored vreg, OR its physical-index bit
    /// across every instruction in its live interval, starting from the
    /// hardcoded-physical occupancy.
    fn colored_mask_naive(
        phys_busy_at: &[u64],
        vreg_interval: &analysis::U32Map<(usize, usize)>,
        assigned_index: &analysis::U32Map<u32>,
    ) -> Vec<u64> {
        let mut masks = phys_busy_at.to_vec();
        for (v, &(s, e)) in vreg_interval {
            if let Some(&pi) = assigned_index.get(v) {
                for m in masks.iter_mut().take(e + 1).skip(s) {
                    *m |= 1u64 << pi;
                }
            }
        }
        masks
    }

    /// The endpoint sweep must produce a bit-identical mask to the naive double
    /// loop over randomized intervals — dense physical indices (0..16) and many
    /// vregs over a short instruction range force heavy interval overlap, which
    /// exercises the per-index reference count (a bit stays set while any vreg
    /// still occupies it). Deterministic: a fixed-seed LCG, since `rand`/`Date`
    /// are unavailable and non-deterministic here.
    #[test]
    fn sweep_equals_naive_over_randomized_intervals() {
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u32
        };
        for trial in 0..500 {
            let n = 1 + next() as usize % 40;
            let phys_busy_at: Vec<u64> = (0..n).map(|_| (next() as u64) & 0xFF).collect();
            let mut vreg_interval: analysis::U32Map<(usize, usize)> = analysis::U32Map::default();
            let mut assigned_index: analysis::U32Map<u32> = analysis::U32Map::default();
            let vcount = next() as usize % 30;
            for v in 0..vcount as u32 {
                let a = next() as usize % n;
                let b = next() as usize % n;
                let (s, e) = if a <= b { (a, b) } else { (b, a) };
                vreg_interval.insert(v, (s, e));
                // A few vregs are left uncolored (absent from assigned_index), like
                // spilled ones; the rest share a dense 0..16 physical-index space.
                if next() % 8 != 0 {
                    assigned_index.insert(v, next() % 16);
                }
            }
            let expected = colored_mask_naive(&phys_busy_at, &vreg_interval, &assigned_index);
            let got = colored_mask_sweep(&phys_busy_at, &vreg_interval, &assigned_index);
            assert_eq!(got, expected, "trial {trial}: sweep mask != naive mask");
        }
    }

    /// A hand-built case that pins the overlap semantics: two vregs on the same
    /// physical index with nested intervals — the bit must stay set across the
    /// whole union and clear only after the outer one ends.
    #[test]
    fn overlapping_same_index_clears_only_after_last() {
        let phys_busy_at = vec![0u64; 6];
        let mut vreg_interval = analysis::U32Map::default();
        vreg_interval.insert(1u32, (0usize, 4usize)); // outer
        vreg_interval.insert(2u32, (1usize, 2usize)); // nested, same index
        let mut assigned_index = analysis::U32Map::default();
        assigned_index.insert(1u32, 3u32);
        assigned_index.insert(2u32, 3u32);
        let masks = colored_mask_sweep(&phys_busy_at, &vreg_interval, &assigned_index);
        let bit = 1u64 << 3;
        assert_eq!(masks, vec![bit, bit, bit, bit, bit, 0]);
    }
}
