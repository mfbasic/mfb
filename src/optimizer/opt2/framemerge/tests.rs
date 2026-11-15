use super::*;
use crate::optimizer::{with_opt_level, OptLevel};

fn ci(op: &str, fields: &[(&'static str, &str)]) -> CodeInstruction {
    let mut inst = CodeInstruction::new(op);
    for (k, v) in fields {
        inst = inst.physical_field(k, v);
    }
    inst
}

fn store(src: &str, offset: &str) -> CodeInstruction {
    ci(
        "str_u64",
        &[("src", src), ("base", "sp"), ("offset", offset)],
    )
}

fn load(dst: &str, offset: &str) -> CodeInstruction {
    ci(
        "ldr_u64",
        &[("dst", dst), ("base", "sp"), ("offset", offset)],
    )
}

fn label(name: &str) -> CodeInstruction {
    ci("label", &[("name", name)])
}

fn drop_call() -> CodeInstruction {
    ci(
        "bl",
        &[(
            "target",
            crate::codegen::error::constants::DROP_OWNED_STRING_SYMBOL,
        )],
    )
}

/// `n` instructions that touch no frame word: the distance a slot's next
/// occupant must keep from its last one ([`REUSE_DISTANCE`]).
fn gap(n: usize) -> Vec<CodeInstruction> {
    (0..n)
        .map(|_| ci("add_imm", &[("dst", "%v9"), ("src", "%v9"), ("imm", "1")]))
        .collect()
}

struct Facts<'a> {
    starts: &'a [usize],
    size: usize,
    zeroed: &'a [usize],
    identity: &'a [usize],
}

fn run_at(stream: &mut [CodeInstruction], facts: Facts<'_>, level: u8) -> Option<Compaction> {
    with_opt_level(OptLevel(level), || {
        merge(
            stream,
            &FrameFacts {
                object_starts: facts.starts,
                frame_size: facts.size,
                zeroed_after_allocation: facts.zeroed,
                identity_objects: facts.identity,
            },
        )
    })
}

fn run(stream: &mut [CodeInstruction], starts: &[usize], size: usize) -> Option<Compaction> {
    run_at(
        stream,
        Facts {
            starts,
            size,
            zeroed: &[],
            identity: &[],
        },
        2,
    )
}

fn offsets(stream: &[CodeInstruction]) -> Vec<Option<String>> {
    stream
        .iter()
        .map(|instruction| instruction.get("offset").or_else(|| instruction.get("imm")))
        .collect()
}

/// The row's core: two temporaries used one after the other share one word,
/// and the second one's accesses move onto it.
#[test]
fn sequential_temporaries_share_a_slot() {
    let mut stream = vec![store("%v1", "0"), load("%v2", "0")];
    stream.extend(gap(REUSE_DISTANCE));
    stream.extend([store("%v3", "8"), load("%v4", "8"), ci("ret", &[])]);
    let compaction = run(&mut stream, &[0, 8], 16).expect("merges");
    assert_eq!(compaction.frame_size, 8);
    assert_eq!(compaction.merged, 1);
    assert_eq!(compaction.relocate(8), Some(0));
    assert_eq!(compaction.relocate(4), Some(4));
    let second = 2 + REUSE_DISTANCE;
    assert_eq!(stream[second].get("offset").as_deref(), Some("0"));
    assert_eq!(stream[second + 1].get("offset").as_deref(), Some("0"));
}

/// A slot is not handed to a new object until its last occupant's range ended
/// [`REUSE_DISTANCE`] instructions before (the M2 cost of reusing a word right
/// after its last access, plan-189-G Correction 4).
#[test]
fn a_slot_is_reused_only_after_the_reuse_distance() {
    let stream_with = |distance: usize| {
        let mut stream = vec![store("%v1", "0"), load("%v2", "0")];
        stream.extend(gap(distance));
        stream.extend([store("%v3", "8"), load("%v4", "8"), ci("ret", &[])]);
        stream
    };
    assert!(run(&mut stream_with(REUSE_DISTANCE - 1), &[0, 8], 16).is_none());
    assert!(run(&mut stream_with(REUSE_DISTANCE), &[0, 8], 16).is_some());
}

/// Two objects both holding a value at one point keep apart: nothing shrinks
/// and the stream is untouched.
#[test]
fn overlapping_objects_stay_apart() {
    let mut stream = vec![
        store("%v1", "0"),
        store("%v3", "8"),
        load("%v2", "0"),
        load("%v4", "8"),
        ci("ret", &[]),
    ];
    let before = offsets(&stream);
    assert!(run(&mut stream, &[0, 8], 16).is_none());
    assert_eq!(offsets(&stream), before);
}

/// A value carried around a loop's back edge is live over the whole loop, so a
/// temporary used inside the loop cannot share its word — even though the
/// temporary's accesses come after the carried value's last one in the stream.
#[test]
fn a_value_carried_around_a_loop_is_live_over_the_loop() {
    let mut stream = vec![
        store("%v1", "0"),
        label("loop"),
        load("%v2", "0"),
        store("%v5", "8"),
        load("%v6", "8"),
        store("%v2", "0"),
        ci("cmp_imm", &[("lhs", "%v2"), ("rhs", "0")]),
        ci("b.ne", &[("target", "loop")]),
        ci("ret", &[]),
    ];
    let before = offsets(&stream);
    assert!(run(&mut stream, &[0, 8], 16).is_none());
    assert_eq!(offsets(&stream), before);
}

/// A value read on a cold error exit is live on the path to it, so the body's
/// temporary after the branch keeps its own word.
#[test]
fn a_slot_read_on_an_exit_is_live_on_the_path_to_it() {
    let mut stream = vec![
        store("%v1", "0"),
        ci("cmp_imm", &[("lhs", "%v9"), ("rhs", "0")]),
        ci("b.ne", &[("target", "cold")]),
        store("%v3", "8"),
        load("%v4", "8"),
        ci("ret", &[]),
        label("cold"),
        load("%v2", "0"),
        ci("ret", &[]),
    ];
    assert!(run(&mut stream, &[0, 8], 16).is_none());
}

/// A slot no access names any more (promotion emptied it) takes no bytes.
#[test]
fn an_unreferenced_object_takes_no_bytes() {
    let mut stream = vec![store("%v1", "16"), load("%v2", "16"), ci("ret", &[])];
    let compaction = run(&mut stream, &[0, 8, 16], 24).expect("merges");
    assert_eq!(compaction.frame_size, 8);
    assert_eq!(compaction.merged, 2);
    assert_eq!(stream[0].get("offset").as_deref(), Some("0"));
}

/// Any frame address other than the accepted shapes leaves the function as it
/// is: a builder may reach past the object through it.
#[test]
fn an_escaping_frame_address_refuses_the_function() {
    let cases: Vec<Vec<CodeInstruction>> = vec![
        vec![
            ci("add_imm", &[("dst", "x0"), ("src", "sp"), ("imm", "8")]),
            ci("bl", &[("target", "_mfb_rt_something_else")]),
        ],
        vec![ci(
            "add_imm",
            &[("dst", "%v7"), ("src", "sp"), ("imm", "8")],
        )],
        vec![ci("mov", &[("dst", "%v7"), ("src", "sp")])],
        vec![ci(
            "ldr_u64_idx",
            &[("dst", "%v7"), ("base", "sp"), ("index", "%v8")],
        )],
        vec![
            ci("sub_sp", &[("imm", "16")]),
            ci("add_sp", &[("imm", "16")]),
        ],
    ];
    for prefix in cases {
        let mut stream = prefix;
        stream.extend([
            store("%v1", "0"),
            load("%v2", "0"),
            store("%v3", "16"),
            load("%v4", "16"),
            ci("ret", &[]),
        ]);
        let before = offsets(&stream);
        assert!(run(&mut stream, &[0, 8, 16], 24).is_none());
        assert_eq!(offsets(&stream), before);
    }
}

/// An access outside every object, or across two, refuses the function.
#[test]
fn an_access_outside_or_across_objects_refuses_the_function() {
    for access in [
        ci("ldr_q", &[("dst", "%f1"), ("base", "sp"), ("offset", "0")]),
        load("%v9", "24"),
    ] {
        let mut stream = vec![
            access,
            store("%v1", "0"),
            load("%v2", "0"),
            store("%v3", "8"),
            load("%v4", "8"),
            ci("ret", &[]),
        ];
        assert!(run(&mut stream, &[0, 8], 16).is_none());
    }
}

/// An owned-value drop reads and zeroes its word at the call: the slot is live
/// up to the drop, and free after it.
#[test]
fn a_drop_helper_call_is_an_access_of_its_word() {
    // The temporary between the store and the drop overlaps it.
    let mut stream = vec![
        store("%v1", "0"),
        store("%v3", "8"),
        load("%v4", "8"),
        ci("add_imm", &[("dst", "x0"), ("src", "sp"), ("imm", "0")]),
        drop_call(),
        ci("ret", &[]),
    ];
    assert!(run(&mut stream, &[0, 8], 16).is_none());
    // After the drop, a temporary takes the dropped word.
    let mut stream = vec![
        store("%v1", "8"),
        ci("add_imm", &[("dst", "x0"), ("src", "sp"), ("imm", "8")]),
        drop_call(),
    ];
    stream.extend(gap(REUSE_DISTANCE));
    stream.extend([store("%v3", "0"), load("%v4", "0"), ci("ret", &[])]);
    let compaction = run(&mut stream, &[0, 8], 16).expect("merges");
    assert_eq!(compaction.frame_size, 8);
    assert_eq!(stream[0].get("offset").as_deref(), Some("0"));
    assert_eq!(stream[1].get("imm").as_deref(), Some("0"));
}

/// The scope-token slot's address is a value: it keeps a word of its own for
/// the whole function, and its address moves with it.
#[test]
fn an_identity_object_keeps_its_own_word() {
    let mut stream = vec![
        store("%v1", "8"),
        load("%v2", "8"),
        ci("add_imm", &[("dst", "%v5"), ("src", "sp"), ("imm", "16")]),
        ci("lsl_imm", &[("dst", "%v6"), ("src", "%v5"), ("imm", "12")]),
    ];
    stream.extend(gap(REUSE_DISTANCE));
    stream.extend([store("%v3", "24"), load("%v4", "24"), ci("ret", &[])]);
    let later = 4 + REUSE_DISTANCE;
    let compaction = run_at(
        &mut stream,
        Facts {
            starts: &[0, 8, 16, 24],
            size: 32,
            zeroed: &[],
            identity: &[16],
        },
        2,
    )
    .expect("merges");
    // The two temporaries share; the token has its own word.
    assert_eq!(compaction.frame_size, 16);
    let token = stream[2].get("imm").unwrap();
    let temp = stream[0].get("offset").unwrap();
    assert_ne!(token, temp);
    assert_eq!(stream[later].get("offset").unwrap(), temp);
}

/// A slot the prologue zeroes holds a value from the entry.
#[test]
fn a_zeroed_slot_is_live_from_the_entry() {
    let mut stream = vec![
        store("%v3", "8"),
        load("%v4", "8"),
        load("%v1", "0"),
        ci("ret", &[]),
    ];
    assert!(run_at(
        &mut stream,
        Facts {
            starts: &[0, 8],
            size: 16,
            zeroed: &[0],
            identity: &[],
        },
        2,
    )
    .is_none());
}

/// A narrow store does not end a word's previous value: the word is live
/// through it, back to the entry here.
#[test]
fn a_partial_store_does_not_kill_the_word() {
    let mut stream = vec![
        store("%v3", "8"),
        load("%v4", "8"),
        ci(
            "str_u32",
            &[("src", "%v1"), ("base", "sp"), ("offset", "0")],
        ),
        load("%v2", "0"),
        ci("ret", &[]),
    ];
    assert!(run(&mut stream, &[0, 8], 16).is_none());
}

/// An object accessed 16 bytes at a time keeps its offset modulo 16.
#[test]
fn a_wide_object_keeps_its_alignment() {
    let quad = |op: &str, register: &'static str, offset: &str| {
        let name = if op == "ldr_q" { "dst" } else { "src" };
        let mut inst = CodeInstruction::new(op);
        inst = inst.physical_field(name, register);
        inst.physical_field("base", "sp")
            .physical_field("offset", offset)
    };
    let mut stream = vec![
        store("%v1", "8"),
        load("%v2", "8"),
        quad("str_q", "%f1", "32"),
        quad("ldr_q", "%f2", "32"),
        ci("ret", &[]),
    ];
    let compaction = run(&mut stream, &[0, 8, 16, 32], 48).expect("merges");
    let wide = stream[2].get("offset").unwrap().parse::<usize>().unwrap();
    assert_eq!(wide % 16, 0);
    assert!(compaction.frame_size < 48);
}

/// Below Level 2 the row does nothing.
#[test]
fn the_row_is_off_below_level_two() {
    for level in [0, 1] {
        let mut stream = vec![
            store("%v1", "0"),
            load("%v2", "0"),
            store("%v3", "8"),
            load("%v4", "8"),
            ci("ret", &[]),
        ];
        let before = offsets(&stream);
        assert!(run_at(
            &mut stream,
            Facts {
                starts: &[0, 8],
                size: 16,
                zeroed: &[],
                identity: &[],
            },
            level,
        )
        .is_none());
        assert_eq!(offsets(&stream), before);
    }
}

/// A listed zero-size object at the old end moves to the new end.
#[test]
fn a_listed_end_offset_moves_to_the_new_end() {
    let mut stream = vec![store("%v1", "0"), load("%v2", "0")];
    stream.extend(gap(REUSE_DISTANCE));
    stream.extend([store("%v3", "8"), load("%v4", "8"), ci("ret", &[])]);
    let compaction = run(&mut stream, &[0, 8, 16], 16).expect("merges");
    assert_eq!(compaction.relocate_listed(16), Some(8));
}
