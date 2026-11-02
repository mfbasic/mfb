//! plan-171-J §4.1: lay a function's stack objects out by use density, on a
//! backend that `orders_frame_by_use` (x86-64), at Level 1.
//!
//! The builder bump-allocates objects in creation order and the allocator's
//! spill slots — the most-used words of a function — land after all of them,
//! far from `rsp`. Here, before `finalize_frame`'s uniform shift, the objects
//! are re-placed from the first one's offset in descending order of
//! `(accesses + address-ofs) / size`, each at its original alignment (at most
//! 16), and every `sp` reference into one is moved with it. In a function that
//! forms no address from `sp`, an object is one `stack_slots` entry (it runs
//! to the next; the last to the locals' end). In one that does, an object is
//! one allocator spill slot, or one run of consecutive builder objects (to the
//! next spill slot or the locals' end), which moves as a block: a builder may
//! treat several of its objects as one through a pointer, which no `sp`
//! reference shows.
//!
//! **Why it is exact.** Each object is moved whole: an access at `o` inside
//! `X` becomes `o − old(X) + new(X)`, and an address-of `X`'s first byte
//! becomes `new(X)`, so every byte keeps its neighbours inside its object and
//! every pointer into the frame is formed from a moved address. The function
//! is left as it is unless that covers every reference: any instruction naming
//! `sp` other than as a memory base with a numeric offset, as the source of an
//! `add_imm`/`sub_imm`, or in `add_sp`/`sub_sp`; an address-of that lands
//! inside a spill slot but not on its first byte; an access that spans two
//! objects or reaches past the locals. A `sub_sp`…`add_sp` region's own
//! accesses are relative to it, not the frame (as in the shift), and stay.
//! The region below the first object, the outgoing area, the save area and
//! plan-169-C's scratch slot (above the locals) do not move.

use super::*;

/// The `sp` spellings a frame stream carries before and after x86 selection.
fn is_sp(value: &Operand) -> bool {
    let text = value.rendered();
    abi::is_stack_pointer(&text) || text.as_ref() == crate::arch::x86_64::regmodel::STACK_POINTER
}

/// The bytes an access at `offset` touches (the drift guard's widths).
fn width(op: CodeOp) -> usize {
    match op {
        CodeOp::LdrU8 | CodeOp::StrU8 => 1,
        CodeOp::LdrU16 | CodeOp::StrU16 => 2,
        CodeOp::LdrU32 | CodeOp::StrU32 => 4,
        CodeOp::LdrQ | CodeOp::StrQ => 16,
        _ => 8,
    }
}

/// One frame reference: instruction `at`'s numeric field `field` holds a
/// frame offset (`offset` of an access, `imm` of an address-of).
struct Reference {
    at: usize,
    field: &'static str,
    offset: usize,
    bytes: usize,
}

/// Every depth-0 frame reference, and whether any instruction forms an
/// address from `sp` (so a pointer into the frame may exist); `None` when
/// some depth-0 `sp` use is not a reference.
fn references(instructions: &[CodeInstruction]) -> Option<(Vec<Reference>, bool)> {
    let mut found = Vec::new();
    let mut escapes = false;
    let mut depth = 0usize;
    for (at, instruction) in instructions.iter().enumerate() {
        match instruction.op {
            CodeOp::SubSp => {
                depth += 1;
                continue;
            }
            CodeOp::AddSp => {
                depth = depth.saturating_sub(1);
                continue;
            }
            _ => {}
        }
        let sp_fields: Vec<&str> = instruction
            .fields
            .iter()
            .filter(|(_, value)| is_sp(value))
            .map(|(name, _)| *name)
            .collect();
        if sp_fields.is_empty() {
            continue;
        }
        if sp_fields.as_slice() != ["base"] {
            escapes = true;
        }
        if depth > 0 {
            continue;
        }
        let (field, bytes) = match (instruction.op, sp_fields.as_slice()) {
            (CodeOp::AddImm, ["src"]) => ("imm", 0),
            // Below `sp`: never an object.
            (CodeOp::SubImm, ["src"]) => continue,
            (op, ["base"]) => ("offset", width(op)),
            _ => return None,
        };
        let offset = instruction.get(field)?.parse::<usize>().ok()?;
        found.push(Reference {
            at,
            field,
            offset,
            bytes,
        });
    }
    Some((found, escapes))
}

/// Re-lay the objects of one function out by use density, rewriting
/// `instructions` and `stack_slots` in place. Returns the new end of the
/// locals (`local_stack_size` when nothing moved or the function is refused).
pub(super) fn order_by_use(
    instructions: &mut [CodeInstruction],
    stack_slots: &mut [CodeStackSlot],
    local_stack_size: usize,
) -> usize {
    let Some(layout) = plan(instructions, stack_slots, local_stack_size) else {
        return local_stack_size;
    };
    crate::optimizer::stats::count_frames_ordered(1);
    layout.apply(instructions, stack_slots)
}

/// A new layout: each object's `(old, new, size)` and the references to move.
struct Layout {
    objects: Vec<(usize, usize, usize)>,
    references: Vec<Reference>,
    end: usize,
}

impl Layout {
    fn object_of(&self, offset: usize) -> Option<&(usize, usize, usize)> {
        let index = self.objects.partition_point(|&(old, _, _)| old <= offset);
        self.objects[..index].last()
    }

    fn apply(
        self,
        instructions: &mut [CodeInstruction],
        stack_slots: &mut [CodeStackSlot],
    ) -> usize {
        for reference in &self.references {
            if let Some(&(old, new, _)) = self.object_of(reference.offset) {
                let moved = reference.offset - old + new;
                let instruction = &mut instructions[reference.at];
                for (name, value) in &mut instruction.fields {
                    if *name == reference.field {
                        *value = Operand::imm(moved as i64);
                    }
                }
            }
        }
        for slot in stack_slots {
            if let Some(&(old, new, _)) = usize::try_from(slot.offset)
                .ok()
                .and_then(|offset| self.object_of(offset))
            {
                slot.offset = (slot.offset as usize - old + new) as i32;
            }
        }
        self.end
    }
}

fn plan(
    instructions: &[CodeInstruction],
    stack_slots: &[CodeStackSlot],
    local_stack_size: usize,
) -> Option<Layout> {
    let (references, escapes) = references(instructions)?;
    // With no address formed from `sp`, every access names its slot directly
    // and each slot is an object. Otherwise each allocator spill slot is an
    // object and each run of consecutive builder objects is ONE object, moved
    // rigidly: a builder may address a run of its objects as one block through
    // a pointer (an address-of, then `[t, #k]` past the first object, or a
    // callee writing through it) — invisible here, and kept intact by never
    // separating them. Spill slots are reached only through `sp`. (Box 206
    // and 2227, `memory/closure-capture-resource-append-rt`: splitting
    // address-taken builder objects broke it.)
    let mut slots: Vec<(usize, bool)> = stack_slots
        .iter()
        .map(|slot| Some((usize::try_from(slot.offset).ok()?, slot.type_ == "spill")))
        .collect::<Option<_>>()?;
    slots.sort_unstable();
    let mut starts: Vec<usize> = Vec::new();
    let mut spill: Vec<bool> = Vec::new();
    for (offset, is_spill) in slots {
        match (starts.last(), spill.last_mut()) {
            // A second slot at one offset: a spill only if both are.
            (Some(&last), Some(previous)) if last == offset => *previous &= is_spill,
            // A builder object right after a builder object joins its run.
            (Some(_), Some(false)) if !is_spill && escapes => {}
            _ => {
                starts.push(offset);
                spill.push(is_spill);
            }
        }
    }
    if starts.len() < 2 || *starts.last()? >= local_stack_size {
        return None;
    }
    let base = starts[0];
    let sizes: Vec<usize> = starts
        .iter()
        .zip(
            starts
                .iter()
                .skip(1)
                .chain(std::iter::once(&local_stack_size)),
        )
        .map(|(start, next)| next - start)
        .collect();
    let mut uses = vec![0u64; starts.len()];
    for reference in &references {
        if reference.offset < base {
            // The fixed region below the objects; an access may not reach in.
            if reference.offset + reference.bytes > base {
                return None;
            }
            continue;
        }
        let index = starts.partition_point(|&start| start <= reference.offset) - 1;
        let end = starts[index] + sizes[index];
        let inside = if reference.bytes == 0 {
            // An address-of: anywhere in a builder run, a spill slot's start.
            !spill[index] || reference.offset == starts[index]
        } else {
            reference.offset + reference.bytes <= end
        };
        if !inside {
            return None;
        }
        uses[index] += 1;
    }
    // Descending density, ties in original order (a stable sort):
    // `uses[a] / sizes[a] > uses[b] / sizes[b]`, compared cross-multiplied.
    let mut order: Vec<usize> = (0..starts.len()).collect();
    order.sort_by(|&a, &b| {
        (u128::from(uses[b]) * sizes[a] as u128).cmp(&(u128::from(uses[a]) * sizes[b] as u128))
    });
    let mut placed = vec![0usize; starts.len()];
    let mut cursor = base;
    for &index in &order {
        let alignment = 1usize << starts[index].trailing_zeros().min(4);
        cursor = cursor.div_ceil(alignment) * alignment;
        placed[index] = cursor;
        cursor += sizes[index];
    }
    if placed == starts {
        return None;
    }
    Some(Layout {
        objects: (0..starts.len())
            .map(|index| (starts[index], placed[index], sizes[index]))
            .collect(),
        references,
        end: cursor,
    })
}
