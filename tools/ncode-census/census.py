#!/usr/bin/env python3
"""Instruction-form census over `mfb build -ncode` dumps (plan-171-A).

Reads `.ncode` dumps (the `mfb-native-code-plan` JSON: one object per
instruction, `{ "op": ..., <fields> }`, after register allocation and frame
finalization) and counts instruction-shape patterns that the plan-171 family
turns into denser instruction forms, plus every op's occurrence count.

Modes:
  census.py [--label NAME] DUMP...            TSV of project + total counts
  census.py --pairs DUMP...                   "path instrs str_pairs ldr_pairs"
  census.py --top METRIC [N] DUMP...          the N functions highest in METRIC
  census.py --diff BEFORE.tsv AFTER.tsv [--all-scopes]
                                              per-metric before/after/delta
  census.py --writeback-fold IN OUT           IN rewritten by the plan-190-A fold

Python 3, stdlib only. See README.md for the metric definitions.
"""

import json
import sys
from collections import Counter

PAIR_OPS = ("str_u64", "ldr_u64")
# The signed, scaled imm7 window of a 64-bit LDP/STP: -64*8 ..= 63*8.
PAIR_MIN, PAIR_MAX = -512, 504
BRANCH_OPS = {
    "b.eq", "b.ne", "b.ge", "b.lt", "b.gt", "b.le", "b.vc", "b.vs", "b.hi",
    "b.lo", "b.mi", "b.ls", "b.hs", "b.pl",
}
# plan-188-C: the conditional branches the layout rows invert (`rv.br` by its
# `cond`: eq/ne, lt/ge, ltu/geu).
INVERTIBLE = BRANCH_OPS | {
    "x86.jae", "x86.jb", "x86.ja", "x86.jbe", "x86.je", "x86.jne", "x86.jp", "x86.jnp",
}
RV_INVERTIBLE = {"eq", "ne", "lt", "ge", "ltu", "geu"}
ERROR_CONSTRUCTORS = {"_mfb_make_error_result", "_mfb_rt_park_error", "_mfb_build_error_loc"}
COLD_CONTINUATIONS = {
    "call_ok", "call_value_ok", "transform_call_ok", "reduce_call_ok", "trap_route_error",
}


def load(path):
    """The dump's functions as (name, [instruction dict]) pairs."""
    return load_with_arch(path)[1]


def load_with_arch(path):
    """The dump's `arch` (`aarch64`, `x86_64`, `riscv64`) and its functions."""
    with open(path, encoding="utf-8") as handle:
        plan = json.load(handle)
    return plan.get("arch"), [(f.get("symbol") or f.get("name"), f.get("instructions", []))
                              for f in plan.get("functions", [])]


def numeric(value):
    try:
        return int(value)
    except (TypeError, ValueError):
        return None


def pair_candidate(a, b):
    """Two adjacent 8-byte accesses of one kind through one base, 8 bytes apart:
    the lower offset, or None when the two are not a candidate at all."""
    if a["op"] != b["op"] or a["op"] not in PAIR_OPS:
        return None
    if a.get("base") is None or a.get("base") != b.get("base"):
        return None
    oa, ob = numeric(a.get("offset")), numeric(b.get("offset"))
    if oa is None or ob is None or abs(oa - ob) != 8:
        return None
    return min(oa, ob)


def pair_rejections(a, b, lower):
    """Why a candidate cannot become one LDP/STP (the rules of
    `optimizer::opt2::pairing`); empty when it can."""
    reasons = []
    if lower < PAIR_MIN or lower > PAIR_MAX:
        reasons.append("range")
    if lower % 8 != 0:
        reasons.append("align")
    if a["op"] == "ldr_u64":
        if a.get("dst") == a.get("base"):
            reasons.append("dst_is_base")
        if a.get("dst") == b.get("dst"):
            reasons.append("same_dst")
    return reasons


def is_zero(value):
    return value in ("0", "false")


def is_one(value):
    return value in ("1", "true")


def power_of_two(value):
    number = numeric(value)
    return number is not None and number > 0 and number & (number - 1) == 0


MASK64 = (1 << 64) - 1


def bits64(value):
    """A `mov_imm`/`*_imm` value's 64-bit pattern (`true`/`false` are 1/0, a
    negative decimal is its two's complement), or None."""
    if value == "true":
        return 1
    if value == "false":
        return 0
    number = numeric(value)
    return None if number is None else number & MASK64


def signed64(value):
    return value - (1 << 64) if value >> 63 else value


def aarch64_bitmask(value):
    """Whether a 64-bit `and`/`orr`/`eor` immediate (`N:immr:imms`) encodes
    `value`: some element size e in 2..64 repeats to it, and that element is a
    rotated run of ones (never all zeros or all ones)."""
    if value in (0, MASK64):
        return False
    size = 64
    while size > 2:
        half = size // 2
        mask = (1 << half) - 1
        if (value & mask) != ((value >> half) & mask):
            break
        size = half
    mask = (1 << size) - 1
    element = value & mask
    # A rotated run of ones has exactly one 0 -> 1 transition going upwards,
    # counted cyclically over the element.
    rotated = ((element << 1) | (element >> (size - 1))) & mask
    return bin(element & ~rotated & mask).count("1") == 1


def logical_immediate_encodable(arch, value):
    """plan-171-C's `Backend::logical_immediate_encodable`, per dump `arch`."""
    if arch == "aarch64":
        return aarch64_bitmask(value)
    if arch == "x86_64":
        return -(1 << 31) <= signed64(value) < (1 << 31)
    if arch == "riscv64":
        return -2048 <= signed64(value) <= 2047
    return False


def movz_words(value):
    """AArch64 `mov_imm` before plan-171-C: `movz` of halfword 0, then a `movk`
    for every other non-zero halfword."""
    return 1 + sum(1 for shift in (16, 32, 48) if (value >> shift) & 0xFFFF)


def mov_imm_words(value):
    """AArch64 `mov_imm` under plan-171-C: the shortest of a `movz` chain (one
    word per non-zero halfword), a `movn` chain (one per halfword that is not
    0xffff) and a single `orr xd, xzr, #bitmask`."""
    halves = [(value >> shift) & 0xFFFF for shift in (0, 16, 32, 48)]
    movz = max(1, sum(1 for half in halves if half))
    movn = max(1, sum(1 for half in halves if half != 0xFFFF))
    return min(movz, movn, 1 if aarch64_bitmask(value) else 4)


FLAG_SETTERS = {"cmp", "cmp_imm", "adds", "subs", "fcmp_d", "fcmp_zero_d"}
TERMINATORS = BRANCH_OPS | {
    "b", "ret", "branch_self", "rv.br", "cbz", "cbnz", "tbz", "tbnz", "x86.jae", "x86.jp",
    "x86.jnp", "x86.ja", "x86.jb", "x86.jbe", "x86.je", "x86.jne",
}
FLAG_READERS = BRANCH_OPS | {
    "x86.jae", "x86.jp", "x86.jnp", "x86.ja", "x86.jb", "x86.jbe", "x86.je", "x86.jne",
}


def flags_dead_after(instructions):
    """Per instruction, whether the condition flags are dead after it on every
    path (the plan-171-B `flagslive` rule): a branch reads them, a compare /
    flag-setting add or subtract writes them, everything else (calls included)
    keeps them; `ret` and `branch_self` end dead; a branch to a label outside
    the function counts as live."""
    n = len(instructions)
    leader = [False] * n
    for k, ins in enumerate(instructions):
        if ins["op"] == "label":
            leader[k] = True
        if ins["op"] in TERMINATORS and k + 1 < n:
            leader[k + 1] = True
    if n:
        leader[0] = True
    starts = [k for k in range(n) if leader[k]]
    block_of, label_block = [0] * n, {}
    for b, start in enumerate(starts):
        end = starts[b + 1] if b + 1 < len(starts) else n
        for k in range(start, end):
            block_of[k] = b
        if instructions[start]["op"] == "label":
            label_block[instructions[start].get("name")] = b
    blocks = []
    for b, start in enumerate(starts):
        end = starts[b + 1] if b + 1 < len(starts) else n
        last = instructions[end - 1]["op"]
        succ, unknown = [], False
        if last in TERMINATORS and last not in ("ret", "branch_self"):
            target = instructions[end - 1].get("target")
            if target in label_block:
                succ.append(label_block[target])
            else:
                unknown = True
        if (last not in ("b", "ret", "branch_self")) and b + 1 < len(starts):
            succ.append(b + 1)
        blocks.append((start, end, succ, unknown))

    def step(live, op):
        if op in FLAG_READERS:
            return True
        if op in FLAG_SETTERS:
            return False
        return live

    live_in = [False] * len(blocks)
    changed = True
    while changed:
        changed = False
        for b in range(len(blocks) - 1, -1, -1):
            start, end, succ, unknown = blocks[b]
            live = unknown or any(live_in[s] for s in succ)
            for k in range(end - 1, start - 1, -1):
                live = step(live, instructions[k]["op"])
            if live != live_in[b]:
                live_in[b], changed = live, True
    dead = [False] * n
    for start, end, succ, unknown in blocks:
        live = unknown or any(live_in[s] for s in succ)
        for k in range(end - 1, start - 1, -1):
            dead[k] = not live
            live = step(live, instructions[k]["op"])
    return dead


def zero_tests_register(instructions, k, register):
    """Whether instructions[k:] begins with a zero test of `register` that
    branches: `cbz`/`cbnz`/`tbz`/`tbnz register`, `cmp_imm register, 0` then
    `b.eq`/`b.ne`, or riscv64 `rv.br eq/ne register, zero`."""
    if k >= len(instructions):
        return False
    a = instructions[k]
    if a["op"] in ("cbz", "cbnz", "tbz", "tbnz") and a.get("register") == register:
        return True
    if a["op"] == "rv.br" and a.get("cond") in ("eq", "ne") and {a.get("lhs"), a.get("rhs")} == {register, "zero"}:
        return True
    return (a["op"] == "cmp_imm" and a.get("lhs") == register and is_zero(a.get("rhs"))
            and k + 1 < len(instructions) and instructions[k + 1]["op"] in ("b.eq", "b.ne"))


def read_later_in_block(instructions, k, register):
    """Whether `register` is read after instruction k before the block ends or it
    is written again (a label or terminator ends the block)."""
    for i in instructions[k + 1:]:
        if i["op"] == "label":
            return False
        if any(v == register for key, v in i.items() if key not in ("op", "dst")):
            return True
        if i.get("dst") == register:
            return False
        if i["op"] in BRANCH_OPS or i["op"] in ("b", "ret", "rv.br", "cbz", "cbnz", "tbz", "tbnz"):
            return False
    return False


def set_then_branch(instructions, counts):
    """`set_then_branch` (plan-171-D): a 0/1 set (`cset R`; on riscv64 the
    `slt`/`sltu` sequence ending in `R`, an `xori R, R, 1` included) whose next
    instruction tests R with zero and branches — the shape a branch emitter should
    have fused into `cmp; b.cc`. `set_then_branch_dead` are those whose R is not
    read again in the block (the zero test is R's only reader)."""
    for k, a in enumerate(instructions):
        register = a.get("dst")
        is_set = a["op"] == "cset" or a["op"] in ("rv.slt", "rv.sltu") or (
            a["op"] == "eor_imm" and a.get("imm") == "1" and a.get("src") == register
            and k > 0 and instructions[k - 1]["op"] in ("rv.slt", "rv.sltu")
            and instructions[k - 1].get("dst") == register)
        if not is_set or register is None:
            continue
        # The riscv64 sequence is matched at its last instruction only.
        if a["op"] in ("rv.slt", "rv.sltu") and k + 1 < len(instructions) and \
                instructions[k + 1]["op"] == "eor_imm" and instructions[k + 1].get("dst") == register:
            continue
        if zero_tests_register(instructions, k + 1, register):
            counts["set_then_branch"] += 1
            test_end = k + 2 if instructions[k + 1]["op"] == "cmp_imm" else k + 1
            if not read_later_in_block(instructions, test_end, register):
                counts["set_then_branch_dead"] += 1


# plan-190-B: Boolean joins on the final stream — a block that starts (after its
# label) with a zero test of R that branches, R dead after the test, whose
# predecessors' last write of R is a 0/1 constant or a 0/1 set. Ported from the
# plan's planning probe so the metric reproduces its §2.1 numbers exactly; the
# register liveness is a whole-function dataflow over physical names.
JOIN_NONREG = {"target", "name", "type", "value", "imm", "cc", "cond", "reason",
               "symbol", "kind", "shift", "lsb", "width", "addressing", "offset",
               "bit", "index", "scaled", "case", "cmp"}
JOIN_DEFS = {"dst", "dst2", "carry_out"}
JOIN_READS_DST = {"bfi", "bfxil", "fmla_v", "fmls_v", "bit_v", "bsl_v"}
JOIN_COND_BRANCHES = BRANCH_OPS | {"cbz", "cbnz", "tbz", "tbnz", "rv.br"}
JOIN_ARGS = {
    "aarch64": [f"x{i}" for i in range(8)],
    "x86_64": ["rdi", "rsi", "rdx", "rcx", "r8", "r9", "rax"],
    "riscv64": [f"a{i}" for i in range(8)],
}
JOIN_FLAG_WRITERS = {"cmp", "cmp_imm", "adds", "subs", "adds_imm", "subs_imm", "fcmp_d",
                     "fcmp_zero_d", "add_carry", "sub_borrow", "bl", "blr", "svc"}


def join_is_reg(value):
    return isinstance(value, str) and value != "" and not (
        value in ("true", "false") or value.lstrip("-").isdigit())


def join_uses_defs(ins, arch):
    op = ins["op"]
    if op in ("bl", "blr", "call", "call_indirect"):
        uses = set(JOIN_ARGS.get(arch, []))
        if ins.get("register"):
            uses.add(ins["register"])
        return uses, {"*call*"}
    if op == "ret":
        return set(JOIN_ARGS.get(arch, [])), set()
    uses, defs = set(), set()
    for key, value in ins.items():
        if key == "op" or key in JOIN_NONREG or not join_is_reg(value):
            continue
        if key in JOIN_DEFS:
            defs.add(value)
            if op in JOIN_READS_DST:
                uses.add(value)
        else:
            uses.add(value)
    return uses, defs


def join_is_branch(op):
    return op in JOIN_COND_BRANCHES or op.startswith("x86.j")


def join_blocks(ins):
    starts = {0}
    for k, i in enumerate(ins):
        if i["op"] == "label":
            starts.add(k)
        if join_is_branch(i["op"]) or i["op"] in ("b", "ret", "branch_self", "br_table"):
            starts.add(k + 1)
    starts = sorted(s for s in starts if s < len(ins))
    blocks = [(s, starts[n + 1] if n + 1 < len(starts) else len(ins))
              for n, s in enumerate(starts)]
    label_block = {ins[s]["name"]: n for n, (s, _) in enumerate(blocks) if ins[s]["op"] == "label"}
    return blocks, label_block


def join_successors(ins, blocks, label_block, n):
    last = ins[blocks[n][1] - 1]
    op = last["op"]
    succ, exits, targets = [], False, []
    if op == "br_table":
        # The dump's JSON object keeps one `case`; the edge set is unknown.
        targets, exits = [last.get("case")], True
    elif join_is_branch(op) or op == "b":
        targets = [last.get("target")]
    for target in targets:
        if target in label_block:
            succ.append(label_block[target])
        else:
            exits = True
    if op not in ("b", "ret", "branch_self", "br_table") and n + 1 < len(blocks):
        succ.append(n + 1)
    return succ, exits


def join_caller_saved(reg, arch):
    if arch == "aarch64":
        return reg.startswith("x") and reg[1:].isdigit() and int(reg[1:]) <= 17
    if arch == "x86_64":
        return reg in {"rax", "rcx", "rdx", "rsi", "rdi", "r8", "r9", "r10", "r11"}
    return len(reg) > 1 and reg[0] in "at" and reg[1:].isdigit()


class JoinLiveness:
    def __init__(self, ins, arch):
        self.ins, self.arch = ins, arch
        self.blocks, self.label_block = join_blocks(ins)
        self.succ, self.exits, gen, kill = [], [], [], []
        for n, (s, e) in enumerate(self.blocks):
            succ, exits = join_successors(ins, self.blocks, self.label_block, n)
            self.succ.append(succ)
            self.exits.append(exits)
            g, kl = set(), set()
            for i in ins[s:e]:
                u, d = join_uses_defs(i, arch)
                g |= u - kl
                kl |= d
            gen.append(g)
            kill.append(kl)
        self.block_of = [0] * len(ins)
        for n, (s, e) in enumerate(self.blocks):
            for k in range(s, e):
                self.block_of[k] = n
        self.live_in = [set() for _ in self.blocks]
        changed = True
        while changed:
            changed = False
            for n in reversed(range(len(self.blocks))):
                out = set()
                for m in self.succ[n]:
                    out |= self.live_in[m]
                if self.exits[n]:
                    out.add("*all*")
                new = gen[n] | (out - kill[n])
                if new != self.live_in[n]:
                    self.live_in[n] = new
                    changed = True

    def live_after(self, k, reg):
        """Whether `reg` is read on some path after instruction k before a write."""
        n = self.block_of[k]
        for i in self.ins[k + 1:self.blocks[n][1]]:
            u, d = join_uses_defs(i, self.arch)
            if reg in u or "*all*" in u:
                return True
            if reg in d or ("*call*" in d and join_caller_saved(reg, self.arch)):
                return False
        if self.exits[n]:
            return True
        return any(reg in self.live_in[m] or "*all*" in self.live_in[m] for m in self.succ[n])


def join_set_at(ins, k, arch):
    """The register a 0/1 set ending at k writes (`cset`; riscv64 `slt`/`sltu`
    [+ `xori R, R, 1`], `xor; sltu R, zero, R`), or None."""
    i = ins[k]
    if i["op"] == "cset":
        return i.get("dst")
    if arch != "riscv64":
        return None
    d = i.get("dst")
    if (i["op"] == "eor_imm" and i.get("imm") == "1" and i.get("src") == d and k > 0
            and ins[k - 1]["op"] in ("rv.slt", "rv.sltu") and ins[k - 1].get("dst") == d):
        return join_set_at(ins, k - 1, arch)
    if i["op"] in ("rv.slt", "rv.sltu"):
        if (k + 1 < len(ins) and ins[k + 1]["op"] == "eor_imm" and ins[k + 1].get("dst") == d
                and ins[k + 1].get("src") == d):
            return None
        return d
    return None


def bool_joins(instructions, arch, counts):
    """`bool_join` / `bool_join_partial_preds` (plan-190-B §2.1) over one function."""
    ins = instructions
    if not any(i["op"] in ("cbz", "cbnz", "cmp_imm", "rv.br") for i in ins):
        return
    live = JoinLiveness(ins, arch)
    preds = [[] for _ in live.blocks]
    for n, succ in enumerate(live.succ):
        for m in succ:
            preds[m].append(n)
    for n, (s, e) in enumerate(live.blocks):
        k = s + 1
        if ins[s]["op"] != "label" or k >= len(ins) or not preds[n]:
            continue
        i = ins[k]
        cand = None
        if i["op"] in ("cbz", "cbnz"):
            cand = i.get("register")
        elif (i["op"] == "cmp_imm" and i.get("rhs") == "0" and k + 1 < len(ins)
              and ins[k + 1]["op"] in ("b.eq", "b.ne")):
            cand = i.get("lhs")
        elif i["op"] == "rv.br" and i.get("cond") in ("eq", "ne") and i.get("rhs") == "zero":
            cand = i.get("lhs")
        if cand is None:
            continue
        kinds = []
        for p in preds[n]:
            ps, pe = live.blocks[p]
            kind = "other"
            for q in range(pe - 1, ps - 1, -1):
                _, d = join_uses_defs(ins[q], arch)
                if cand not in d:
                    continue
                if ins[q]["op"] == "mov_imm" and ins[q].get("value") in ("0", "1", "true", "false"):
                    kind = "const"
                elif join_set_at(ins, q, arch):
                    kind = "set"
                elif (ins[q]["op"] == "mov" and q > ps and join_set_at(ins, q - 1, arch)
                      == ins[q].get("src")):
                    kind = "set"
                if kind == "set" and any(x["op"] not in ("mov", "b", "label")
                                         for x in ins[q + 1:pe]):
                    kind = "set_dirty"
                if kind in ("const", "set") and join_is_branch(ins[pe - 1]["op"]):
                    kind = "condpred"
                break
            kinds.append(kind)
        good = [x for x in kinds if x in ("const", "set")]
        if good and len(good) < len(kinds):
            counts["bool_join_partial_preds"] += len(good)
        if len(good) == len(kinds):
            test_end = k + 1 if i["op"] == "cmp_imm" else k
            if not live.live_after(test_end, cand):
                counts["bool_join"] += 1


# plan-171-E: the if-conversion row's shapes as they survive allocation. A
# compare-fed branch (the `cbz`/`tbz` family included: the final-stream row
# forms them from `cmp_imm #0` + `b.cc`, after if-conversion has run) whose arms
# are one `mov`/`mov_imm` of the same register. The allocator may coalesce one
# diamond arm away (`mov R, R`), so an empty first arm still counts.
SELECT_BRANCH_OPS = (BRANCH_OPS - {"b.vc", "b.vs", "b.mi"}) | {"cbz", "cbnz", "tbz", "tbnz"}


def is_select_arm(instruction):
    return instruction["op"] in ("mov", "mov_imm") and instruction.get("dst") is not None


def select_shapes(instructions, counts):
    n = len(instructions)
    for k in range(n - 2):
        bc = instructions[k]
        if bc["op"] not in SELECT_BRANCH_OPS:
            continue
        target = bc.get("target")
        arm, after = instructions[k + 1], instructions[k + 2]
        # triangle: bc Lj; mov|mov_imm R; Lj:
        if is_select_arm(arm) and after["op"] == "label" and after.get("name") == target:
            counts["select_triangle"] += 1
            continue
        # diamond: bc Lt; [mov|mov_imm R]; b Lj; Lt: mov|mov_imm R; Lj:
        j = k + 1
        first = None
        if is_select_arm(instructions[j]):
            first = instructions[j]
            j += 1
        if j + 4 > n:
            continue
        b, lt, second, lj = instructions[j:j + 4]
        if (b["op"] == "b" and lt["op"] == "label" and lt.get("name") == target
                and is_select_arm(second) and lj["op"] == "label"
                and lj.get("name") == b.get("target")
                and (first is None or first.get("dst") == second.get("dst"))):
            counts["select_diamond"] += 1


# plan-171-G: the combine row's shapes. A register-role field of the dump is any
# field but these (the prototype's rule); `temp_dead_after` treats anything it
# cannot see through as a read.
COMBINE_NONREG = ("op", "dst", "target", "name", "offset", "imm", "shift", "value", "symbol",
                  "cc", "type", "case")
COMBINE_LOADS = {"ldr_u64": 8, "ldr_u32": 4, "ldr_u16": 2, "ldr_u8": 1, "ldr_d": 8}
COMBINE_STORES = {"str_u64": 8, "str_u32": 4, "str_u16": 2, "str_u8": 1, "str_d": 8}
CALLER_SAVED_AARCH64 = {"x%d" % i for i in range(0, 19)}
COMBINE_CONDS = {"eq", "ne", "lt", "ge", "gt", "le", "lo", "hs", "hi", "ls"}


def reads_register(ins, register):
    return any(v == register for k, v in ins.items() if k not in COMBINE_NONREG)


def temp_dead_after(instructions, k, register):
    """Whether `register` is dead after instruction k by a straight-line scan:
    a read before a write is live; a call kills only the caller-saved set (and
    reads everything else); `ret`, a label or any branch counts as live."""
    for ins in instructions[k + 1:k + 41]:
        if reads_register(ins, register):
            return False
        if ins.get("dst") == register:
            return True
        op = ins["op"]
        if op in ("bl", "blr"):
            return False
        if op in ("ret", "label", "b", "br_table") or op in TERMINATORS:
            return False
    return False


def low_mask_width(value):
    v = bits64(value)
    if v is None or v == 0 or v & (v + 1):
        return None
    return v.bit_length()


def combine_candidates(instructions, counts):
    """`combine_*` (plan-171-G section 4.2): adjacent pairs the AArch64 combine
    row may rewrite into one instruction, each with its temporary dead after."""
    n = len(instructions)
    sp = ("sp", "raw_sp")
    references = Counter()
    for ins in instructions:
        for key, value in ins.items():
            if key in ("target", "case"):
                references[value] += 1
    for k in range(n - 1):
        a, b = instructions[k], instructions[k + 1]
        op, t = a["op"], a.get("dst")
        access = b["op"] in COMBINE_LOADS or b["op"] in COMBINE_STORES
        size = COMBINE_LOADS.get(b["op"]) or COMBINE_STORES.get(b["op"])
        is_load = b["op"] in COMBINE_LOADS
        if access and b.get("base") == t and t not in sp:
            dead = (is_load and b.get("dst") == t) or temp_dead_after(instructions, k + 1, t)
            stored_temp = not is_load and b.get("src") == t
            offset = numeric(b.get("offset"))
            if dead and not stored_temp and offset is not None:
                if op in ("add_imm", "sub_imm"):
                    imm = numeric(a.get("imm"))
                    new = offset + imm if op == "add_imm" else offset - imm
                    if imm is not None and 0 <= new < 4096 * size and new % size == 0:
                        counts["combine_offset_fold"] += 1
                if op == "add" and offset == 0 and (a.get("lhs") not in sp + ("xzr",)
                                                    or a.get("rhs") not in sp + ("xzr",)):
                    shift = instructions[k - 1] if k > 0 else {}
                    scaled = (shift.get("op") == "lsl_imm"
                              and numeric(shift.get("shift")) == size.bit_length() - 1
                              and size > 1 and shift.get("dst") in (a.get("lhs"), a.get("rhs"))
                              and shift.get("dst") != t
                              and temp_dead_after(instructions, k + 1, shift.get("dst")))
                    counts["combine_register_offset_scaled" if scaled
                           else "combine_register_offset"] += 1
        if op in ("lsl_imm", "lsr_imm", "asr_imm") and b["op"] in ("add", "sub"):
            other = b.get("lhs") if b.get("rhs") == t else (b.get("rhs") if b["op"] == "add" and b.get("lhs") == t else None)
            if other is not None and other != t and not ({b.get("dst"), other, a.get("src")} & set(sp)) \
                    and (b.get("dst") == t or temp_dead_after(instructions, k + 1, t)):
                counts["combine_shifted_operand"] += 1
        if op == "mul" and b["op"] in ("add", "sub"):
            other = b.get("lhs") if b.get("rhs") == t else (b.get("rhs") if b["op"] == "add" and b.get("lhs") == t else None)
            if other is not None and other != t and other not in sp \
                    and (b.get("dst") == t or temp_dead_after(instructions, k + 1, t)):
                counts["combine_multiply_add"] += 1
        if op in ("lsr_imm", "asr_imm") and b["op"] == "and_imm" and b.get("src") == t:
            width, shift = low_mask_width(b.get("imm")), numeric(a.get("shift"))
            if width is not None and shift is not None and shift + width <= 64 \
                    and (b.get("dst") == t or temp_dead_after(instructions, k + 1, t)):
                counts["combine_bitfield_extract"] += 1
        if op == "lsl_imm" and b["op"] in ("lsr_imm", "asr_imm") and b.get("src") == t \
                and (b.get("dst") == t or temp_dead_after(instructions, k + 1, t)):
            counts["combine_bitfield_shift_pair"] += 1
        if op.startswith("b.") and op[2:] in COMBINE_CONDS and k + 2 < n \
                and instructions[k + 2]["op"] == "label" \
                and instructions[k + 2].get("name") == a.get("target") \
                and references[a.get("target")] == 1:
            if b["op"] == "add_imm" and b.get("dst") == b.get("src") and b.get("imm") == "1":
                counts["combine_increment_triangle"] += 1
            if b["op"] == "sub" and b.get("lhs") == "xzr" and b.get("rhs") == b.get("dst"):
                counts["combine_negate_triangle"] += 1
        if op == "cset" and b["op"] == "add" and t in (b.get("lhs"), b.get("rhs")) \
                and b.get("lhs") != b.get("rhs") \
                and (b.get("dst") == t or temp_dead_after(instructions, k + 1, t)):
            counts["combine_set_add"] += 1
        if b["op"] == "csel" and b.get("cc") in COMBINE_CONDS:
            for p, q in ((b.get("lhs"), b.get("rhs")), (b.get("rhs"), b.get("lhs"))):
                found = False
                for j in range(k, max(-1, k - 41), -1):
                    d = instructions[j]
                    if d["op"] == "label" or d["op"] in TERMINATORS:
                        break
                    if d.get("dst") == p:
                        found = ((d["op"] == "add_imm" and d.get("src") == q and d.get("imm") == "1")
                                 or (d["op"] == "sub" and d.get("lhs") == "xzr" and d.get("rhs") == q))
                        if found and any(instructions[m].get("dst") == q for m in range(j + 1, k + 1)):
                            found = False
                        break
                if found and (b.get("dst") == p or temp_dead_after(instructions, k + 1, p)):
                    counts["combine_select_increment_negate"] += 1
                    break


def low_field(value):
    """(k, w) when `value` is one run of w ones starting at bit k (w 1-63)."""
    v = bits64(value)
    if v is None or v == 0 or v == (1 << 64) - 1:
        return None
    k = (v & -v).bit_length() - 1
    run = v >> k
    return None if run & (run + 1) else (k, run.bit_length())


def bitfield_insert_shapes(instructions, counts):
    """`bitfield_insert_shape` (plan-189-D): an `orr`/`add`/`eor` (or an
    `add_shift ..., lsl`) of `and_imm h, D, #~F` and a value with no bit
    outside the field `F` (`lsl_imm`, `and_imm`+`lsl_imm`, `ubfiz`, `lsr_imm`,
    `lsr_imm`+`and_imm`, `and_imm` of a low mask, `ubfx`), each operand's
    definition the last write in the block within 16 instructions. Shape only:
    no deadness, so it bounds what `opt2::bitinsert` may form."""
    def last_def(register, before):
        for q in range(before - 1, max(-1, before - 17), -1):
            ins = instructions[q]
            if ins["op"] == "label" or ins["op"] in TERMINATORS or ins["op"] in ("bl", "blr"):
                return None
            if ins.get("dst") == register:
                return q
        return None

    def field_of(register, before):
        q = last_def(register, before)
        if q is None:
            return None
        ins = instructions[q]
        op = ins["op"]
        if op == "lsl_imm":
            k = numeric(ins.get("shift")) or 0
            m = last_def(ins.get("src"), q)
            if m is not None and instructions[m]["op"] == "and_imm":
                low = low_field(instructions[m].get("imm"))
                if low and low[0] == 0:
                    return k, min(low[1], 64 - k)
            return (k, 64 - k) if 0 < k < 64 else None
        if op in ("ubfiz", "ubfx"):
            lsb, width = numeric(ins.get("lsb")), numeric(ins.get("width"))
            return (lsb, width) if op == "ubfiz" else (0, width)
        if op == "lsr_imm":
            s = numeric(ins.get("shift")) or 0
            return (0, 64 - s) if 0 < s < 64 else None
        if op == "and_imm":
            low = low_field(ins.get("imm"))
            if not low or low[0]:
                return None
            m = last_def(ins.get("src"), q)
            if m is not None and instructions[m]["op"] == "lsr_imm":
                return 0, min(low[1], 64 - (numeric(instructions[m].get("shift")) or 0))
            return low
        return None

    for j, ins in enumerate(instructions):
        op = ins["op"]
        if op in ("orr", "add", "eor"):
            sides = ((ins.get("lhs"), ins.get("rhs")), (ins.get("rhs"), ins.get("lhs")))
        elif op == "add_shift" and ins.get("kind") == "lsl":
            k = numeric(ins.get("shift")) or 0
            sides = ((ins.get("lhs"), None),)
        else:
            continue
        for hole, value in sides:
            q = last_def(hole, j)
            if q is None or instructions[q]["op"] != "and_imm":
                continue
            mask = bits64(instructions[q].get("imm"))
            field = (k, 64 - k) if value is None else field_of(value, j)
            if mask is None or not field or field[1] <= 0 or sum(field) > 64:
                continue
            if (~mask) & ((1 << 64) - 1) == ((1 << field[1]) - 1) << field[0]:
                counts["bitfield_insert_shape"] += 1
                break


X86_ALU = ("add", "sub", "and", "orr", "eor", "mul")
I32_MAX = (1 << 31) - 1


def x86_candidates(instructions, counts):
    """`x86_*` (plan-171-J section 2): the x86-64 frame and memory-operand
    shapes, each temporary dead by `temp_dead_after` (or overwritten by the
    instruction that consumes it). `rsp_disp_*` buckets every `rsp`-based
    access by displacement; `x86_alu3_mov:<op>` counts three-operand ALU ops
    whose `dst` is neither input (an extra `mov`, `lea` for `add`)."""
    n = len(instructions)
    for k, ins in enumerate(instructions):
        op = ins["op"]
        if ins.get("base") == "rsp" and (op in COMBINE_LOADS or op in COMBINE_STORES):
            d = numeric(ins.get("offset"))
            if d is not None:
                bucket = ("le127" if d <= 127 else "128_255" if d <= 255
                          else "256_1023" if d <= 1023 else "gt1023")
                counts["rsp_disp_" + bucket] += 1
        if op in X86_ALU[:5] and "rhs" in ins and ins.get("dst") not in (ins.get("lhs"), ins.get("rhs")) \
                and "xzr" not in (ins.get("lhs"), ins.get("rhs")):
            counts["x86_alu3_mov"] += 1
            counts["x86_alu3_mov:" + op] += 1
        if k + 1 >= n:
            continue
        b = instructions[k + 1]
        t = ins.get("dst")
        dead = lambda: b.get("dst") == t or temp_dead_after(instructions, k + 1, t)
        if op == "ldr_u64" and b["op"] in X86_ALU and t not in (None, "rsp"):
            lhs, rhs = b.get("lhs"), b.get("rhs")
            other = lhs if rhs == t and lhs != t else (rhs if b["op"] != "sub" and lhs == t and rhs != t else None)
            off = numeric(ins.get("offset"))
            if other not in (None, "xzr") and off is not None and 0 <= off <= I32_MAX \
                    and not (b.get("dst") == ins.get("base") and b.get("dst") != other) and dead():
                counts["x86_load_fold"] += 1
                counts["x86_load_fold:" + b["op"]] += 1
        access = b["op"] in COMBINE_LOADS or b["op"] in COMBINE_STORES
        if access and b.get("base") == t and t != "rsp":
            is_load = b["op"] in COMBINE_LOADS
            size = COMBINE_LOADS.get(b["op"]) or COMBINE_STORES.get(b["op"])
            stored = not is_load and b.get("src") in (t, "xzr")
            off = numeric(b.get("offset"))
            if off is not None and not stored and ((is_load and b.get("dst") == t)
                                                   or temp_dead_after(instructions, k + 1, t)):
                if op in ("add_imm", "sub_imm"):
                    imm = numeric(ins.get("imm"))
                    new = None if imm is None else (off + imm if op == "add_imm" else off - imm)
                    if new is not None and 0 <= new <= I32_MAX:
                        counts["x86_offset_fold"] += 1
                if op == "add" and off == 0 and "rsp" not in (ins.get("lhs"), ins.get("rhs")) \
                        and "xzr" not in (ins.get("lhs"), ins.get("rhs")):
                    counts["x86_sib_index"] += 1
        if op == "lsl_imm" and b["op"] == "add" and 1 <= (numeric(ins.get("shift")) or 0) <= 3:
            lhs, rhs = b.get("lhs"), b.get("rhs")
            if (rhs == t) != (lhs == t) and "rsp" not in (lhs, rhs, b.get("dst"), ins.get("src")) \
                    and dead():
                counts["x86_lea_shift_add"] += 1


TAIL_STOPS = {"label", "b", "ret", "br_table", "branch_self", "sub_sp"}


def exit_tails(instructions, counts, minimum):
    """plan-171-H `exits`: the function's exit tails (a `ret` or `b` and the
    run before it holding no label, block end, `sub_sp`, pre-index access or
    unwind annotation), and the machine instructions `opt2::shared_exit` would
    save in its first round: each tail that ends like another for at least
    `minimum` instructions (2 on AArch64, 3 on x86-64) keeps one copy per
    shared trie node and branches there (`exit_tails_saved`)."""
    def key(ins):
        return tuple(sorted((k, v) for k, v in ins.items() if k != "source"))
    tails = []
    for end, ins in enumerate(instructions):
        if ins.get("op") not in ("ret", "b"):
            continue
        if ins.get("op") == "ret":
            counts["exit_rets"] += 1
        path, k = [], end
        while True:
            path.append(key(instructions[k]))
            prev = instructions[k - 1] if k > 0 else None
            if (prev is None or prev.get("op") in TAIL_STOPS or "unwind" in prev
                    or prev.get("addressing") == "pre"):
                break
            k -= 1
        tails.append(path)
    trie = Counter()
    for path in tails:
        for d in range(1, len(path) + 1):
            trie[tuple(path[:d])] += 1
    deepest = {}
    for path in tails:
        depth = 0
        for d in range(1, len(path) + 1):
            if trie[tuple(path[:d])] < 2:
                break
            depth = d
        if depth >= minimum:
            node = tuple(path[:depth])
            deepest[node] = deepest.get(node, 0) + 1
            counts["exit_tails_shared"] += 1
            counts["exit_tails_saved"] += depth - 1
    # Each deepest node keeps one copy (a lower bound when nodes nest).
    for node in deepest:
        counts["exit_tails_shared"] -= 1
        counts["exit_tails_saved"] -= len(node) - 1


def invertible(ins):
    if ins["op"] == "rv.br":
        return ins.get("cond") in RV_INVERTIBLE
    return ins["op"] in INVERTIBLE


def label_stem(name):
    stem, _, counter = (name or "").rpartition("_")
    return stem if stem and counter.isdigit() else name


def layout_shapes(instructions, counts):
    """plan-188-C: `fallthrough_over_jump` (`br L1; b L2; label L1`) and
    `cold_exit_inline:<class>` (a conditional branch to `L`, a label-free run
    ending in `ret` or `b error_return_pad_*`, then `label L`), classified as
    the Hot/cold splitting row does: (a) the run calls an error constructor,
    else (b) it ends in a branch to an error-return pad, else (c) `L` is a
    fallible call's success continuation, else `other`."""
    n = len(instructions)
    for k in range(n - 2):
        br, jump, label = instructions[k:k + 3]
        if (invertible(br) and jump["op"] == "b" and label["op"] == "label"
                and br.get("target") is not None and br.get("target") == label.get("name")):
            counts["fallthrough_over_jump"] += 1
    k = 0
    while k < n:
        br = instructions[k]
        if not invertible(br):
            k += 1
            continue
        end = k + 1
        while end < n and instructions[end]["op"] != "label":
            end += 1
        if end >= n or end < k + 2 or instructions[end].get("name") != br.get("target"):
            k += 1
            continue
        last = instructions[end - 1]
        to_pad = last["op"] == "b" and (last.get("target") or "").startswith("error_return_pad")
        if last["op"] != "ret" and not to_pad:
            k += 1
            continue
        block = instructions[k + 1:end]
        counts["cold_exit_inline"] += 1
        if any(i["op"] == "bl" and i.get("target") in ERROR_CONSTRUCTORS for i in block):
            cls = "a"
        elif to_pad:
            cls = "b"
        elif label_stem(br.get("target")) in COLD_CONTINUATIONS:
            cls = "c"
        else:
            cls = "other"
        counts["cold_exit_inline:" + cls] += 1
        counts["cold_exit_inline_instructions:" + cls] += len(block)
        k = end


# plan-190-D: the tests a value ladder's rung may end in on the final stream.
LADDER_TESTS = (BRANCH_OPS - {"b.vc", "b.vs", "b.mi", "b.pl"}) | {
    "cbz", "cbnz", "tbz", "tbnz",
    "x86.jae", "x86.jb", "x86.ja", "x86.jbe", "x86.je", "x86.jne",
}


def ladder_labels(instructions, i):
    names = []
    while i < len(instructions) and instructions[i]["op"] == "label":
        names.append(instructions[i].get("name"))
        i += 1
    return names, i


def ladder_rung(instructions, i):
    """The branch index of a rung starting at `i` (`[mov_imm…] [cmp|cmp_imm]
    test`) and whether it owns a compare, or None."""
    j = i
    while j < len(instructions) and instructions[j]["op"] == "mov_imm":
        j += 1
    compare = j < len(instructions) and instructions[j]["op"] in ("cmp", "cmp_imm")
    if compare:
        j += 1
    if j < len(instructions) and instructions[j]["op"] in LADDER_TESTS:
        return j, compare or instructions[j]["op"] in ("cbz", "cbnz", "tbz", "tbnz")
    return None


def ladder_at(instructions, i):
    """The ways and last index of a one-move value ladder whose first rung
    starts at `i`, or None (README: `select_ladder`)."""
    n = len(instructions)
    arm = lambda ins: ins["op"] in ("mov", "mov_imm") and ins.get("dst") is not None
    rungs, join, dst, k = 0, None, None, i
    while True:
        rung = ladder_rung(instructions, k)
        if rung is None or (rungs == 0 and not rung[1]):
            return None
        b = rung[0]
        target, nxt = instructions[b].get("target"), b + 1
        if nxt >= n:
            return None
        here = instructions[nxt]
        if arm(here) and nxt + 2 < n and instructions[nxt + 1]["op"] == "b":
            names, after = ladder_labels(instructions, nxt + 2)
            j = instructions[nxt + 1].get("target")
            if target not in names or (join is not None and j != join) \
                    or (dst is not None and here.get("dst") != dst):
                return None
            join, dst, k = j, here.get("dst"), after
        elif (arm(here) and nxt + 1 < n and instructions[nxt + 1]["op"] == "label"
              and target in ladder_labels(instructions, nxt + 1)[0]
              and (join is None or target == join)
              and (dst is None or here.get("dst") == dst)):
            return rungs + 2, nxt  # no ELSE: the last rung keeps the old value
        elif here["op"] == "label":
            names, after = ladder_labels(instructions, nxt)
            if target in names or (join is not None and target != join):
                return None
            join, k = target, after  # an empty arm (coalesced or inverted)
        else:
            return None
        rungs += 1
        if k < n and arm(instructions[k]) and k + 1 < n \
                and instructions[k + 1]["op"] == "label" \
                and join in ladder_labels(instructions, k + 1)[0] \
                and (dst is None or instructions[k].get("dst") == dst):
            return rungs + 1, k
        if k < n and instructions[k]["op"] == "label" and join in ladder_labels(instructions, k)[0]:
            return rungs + 1, k  # the ELSE arm coalesced away


def select_ladders(instructions, counts):
    """plan-190-D: one-move value ladders of three or more ways left on the
    final stream (what `opt2::selchain` turns into select chains)."""
    i = 0
    while i < len(instructions):
        ladder = ladder_at(instructions, i)
        if ladder is not None and ladder[0] >= 3:
            counts["select_ladder"] += 1
            counts[f"select_ladder:{ladder[0]}"] += 1
            i = ladder[1] + 1
            continue
        i += 1


# plan-190-A: the pre/post-index (writeback) fold of `optimizer::opt2::writeback`,
# exactly: the same candidates, barriers, window and greedy order, so a moved
# AArch64 golden can be checked as the fold of its base dump.
# Loads only: a post-indexed store loop measured slower on Apple M2 (plan-190-A
# Correction 4), so the row never folds a store or a store pair.
WB_SINGLE = {
    "ldr_u64": "dst", "ldr_u32": "dst", "ldr_u16": "dst", "ldr_u8": "dst",
    "ldr_d": "dst", "ldr_q": "dst",
}
WB_PAIR = {"ldp": ("dst", "dst2")}
WB_WINDOW = 8
# `regalloc::analysis` DEF_FIELDS + USE_FIELDS: the fields `reglive::field_masks` reads.
WB_REGISTER_FIELDS = ("dst", "dst2", "carry_out", "borrow_out", "scratch", "src", "idx",
                      "gpr", "src2", "lhs", "rhs", "minuend", "base", "register", "addend",
                      "carry_in", "borrow_in")
WB_BARRIER_OPS = {"label", "b", "bl", "blr", "svc", "ret", "branch_self", "br_table", "cbz",
                  "cbnz", "tbz", "tbnz", "sub_sp", "add_sp"}
WB_FRAME_REGISTERS = {"x29", "x30", "fp", "lr"}


def wb_known_spelling(name):
    """`reglive::names_unknown_register`'s complement on an AArch64 stream."""
    if name in ("sp", "raw_sp", "rsp", "xzr", "wzr", "x31", "lr"):
        return True
    for prefix, top in (("x", 30), ("d", 31), ("v", 31)):
        if name.startswith(prefix) and name[1:].isdigit() and int(name[1:]) <= top:
            return True
    return name.startswith(("%fscratch", "%vscratch"))


def wb_register_fields(ins):
    return [(name, value) for name, value in ins.items()
            if name in WB_REGISTER_FIELDS and not (ins["op"] == "cmp_imm" and name == "rhs")]


def wb_barrier(ins):
    op = ins.get("op", "")
    if op in WB_BARRIER_OPS or op.startswith(("b.", "x86.j")):
        return True
    return any(not wb_known_spelling(str(value)) for _, value in wb_register_fields(ins))


def wb_names(ins, base):
    return any(value == base or (base == "x30" and value == "lr")
               for _, value in wb_register_fields(ins))


def wb_legal_base(name):
    if not (name.startswith("x") and name[1:].isdigit()):
        return False
    n = int(name[1:])
    return n <= 28 and not 15 <= n <= 18


def wb_access(ins):
    """(base, offset, pair width or None) of a candidate access, else None."""
    op = ins.get("op")
    if op in WB_SINGLE:
        data = WB_SINGLE[op]
        if set(ins) != {"op", data, "base", "offset"}:
            return None
        datas, width = [ins[data]], None
    elif op in WB_PAIR:
        a, b = WB_PAIR[op]
        if set(ins) != {"op", a, b, "base", "offset", "addressing", "width"}:
            return None
        if ins["addressing"] != "offset":
            return None
        datas, width = [ins[a], ins[b]], numeric(ins["width"])
        if width not in (8, 16):
            return None
    else:
        return None
    base, offset = ins["base"], numeric(ins["offset"])
    if offset is None or not wb_legal_base(base):
        return None
    if any(d == base or d in WB_FRAME_REGISTERS for d in datas):
        return None
    return base, offset, width


def wb_step(ins, base):
    """k of an in-place `add_imm b, b, #k` (`-k` for `sub_imm`), else None."""
    if ins.get("op") not in ("add_imm", "sub_imm") or set(ins) != {"op", "dst", "src", "imm"}:
        return None
    if ins["dst"] != base or ins["src"] != base:
        return None
    k = numeric(ins["imm"])
    if not k:
        return None
    return k if ins["op"] == "add_imm" else -k


def wb_in_range(width, k):
    if width is None:
        return -256 <= k <= 255
    return k % width == 0 and -64 * width <= k <= 63 * width


def writeback_folds(instructions):
    """{access index: (step index, mode, k)}, the row's decisions on one stream."""
    used, folds, n = set(), {}, len(instructions)
    for i, ins in enumerate(instructions):
        if i in used:
            continue
        access = wb_access(ins)
        if access is None:
            continue
        base, offset, width = access
        chosen = None
        for direction, span in ((1, range(i + 1, min(n, i + 1 + WB_WINDOW))),
                                (-1, range(i - 1, max(-1, i - 1 - WB_WINDOW), -1))):
            for j in span:
                other = instructions[j]
                if wb_barrier(other):
                    break
                if not wb_names(other, base):
                    continue
                k = wb_step(other, base)
                if k is not None and j not in used:
                    if offset == 0:
                        chosen = (j, "post" if direction == 1 else "pre", k)
                    elif direction == 1 and offset == k:
                        chosen = (j, "pre", k)
                    elif direction == -1 and offset == -k:
                        chosen = (j, "post", k)
                break
            if chosen is not None:
                break
        if chosen is None or not wb_in_range(width, chosen[2]):
            continue
        used.update((i, chosen[0]))
        folds[i] = chosen
    return folds


def writeback_rewrite(ins, mode, k):
    if ins["op"] in WB_PAIR:
        out = dict(ins)
        out["offset"], out["addressing"] = str(k), mode
        return out
    data = WB_SINGLE[ins["op"]]
    return {"op": ins["op"] + "_wb", data: ins[data], "base": ins["base"],
            "offset": str(k), "addressing": mode}


def writeback_fold(source, target):
    """`--writeback-fold`: rewrite a base AArch64 dump as the row would."""
    with open(source, encoding="utf-8") as handle:
        plan = json.load(handle)
    if plan.get("arch") == "aarch64":
        for function in plan.get("functions", []):
            body = function.get("instructions", [])
            folds = writeback_folds(body)
            steps = {j for j, _, _ in folds.values()}
            function["instructions"] = [
                writeback_rewrite(ins, *folds[i][1:]) if i in folds else ins
                for i, ins in enumerate(body) if i not in steps]
    with open(target, "w", encoding="utf-8") as handle:
        json.dump(plan, handle, indent=2)
        handle.write("\n")


def census_function(instructions, arch=None, symbol=""):
    """Pattern counts for one function's instruction stream (`arch` from the
    dump selects the logical-immediate rule and the AArch64 `mov_imm` counts;
    the Boolean-join metrics count compiled MFBASIC functions, by `symbol`)."""
    counts = Counter()
    counts["instructions"] = len(instructions)
    ops = [i.get("op") for i in instructions]
    for op in ops:
        counts["op:" + op] += 1
    # plan-190-C: an add_carry/sub_borrow the carry-chain row linked through the flag.
    for ins in instructions:
        if ins.get("op") in ("add_carry", "sub_borrow") and ins.get("carry_flag"):
            counts["carry_flag:" + ins["carry_flag"]] += 1
    n = len(instructions)
    dead = flags_dead_after(instructions) if "cmp_imm" in ops or "cmp" in ops else [False] * n
    for k in range(n - 1):
        a, b = instructions[k], instructions[k + 1]
        lower = pair_candidate(a, b)
        if lower is not None:
            kind = "str" if a["op"] == "str_u64" else "ldr"
            counts[kind + "_pair_candidates"] += 1
            reasons = pair_rejections(a, b, lower)
            if reasons:
                for reason in reasons:
                    counts["pair_reject:" + reason] += 1
            else:
                counts[kind + "_pair_legal"] += 1
        if a["op"] == "cmp_imm" and is_zero(a.get("rhs")):
            if b["op"] in ("b.eq", "b.ne"):
                counts["cmp0_eq_branch"] += 1
                counts["cmp0_eq_branch_flags_dead"] += dead[k + 1]
            elif b["op"] in ("b.lt", "b.ge"):
                counts["cmp0_sign_branch"] += 1
                counts["cmp0_sign_branch_flags_dead"] += dead[k + 1]
        if (a["op"] == "mov_imm" and b["op"] in ("and", "orr", "eor")
                and a.get("dst") in (b.get("lhs"), b.get("rhs"))):
            counts["movimm_feeds_logical"] += 1
            value = bits64(a.get("value"))
            if value is not None and logical_immediate_encodable(arch, value):
                counts["movimm_feeds_logical_encodable"] += 1
            else:
                counts["movimm_feeds_logical_unencodable"] += 1
    if arch == "aarch64":
        for ins in instructions:
            if ins["op"] != "mov_imm":
                continue
            value = bits64(ins.get("value"))
            if value is None:
                continue
            old, new = movz_words(value), mov_imm_words(value)
            counts["movimm_words_movz_chain:%d" % old] += 1
            counts["movimm_words_shortest:%d" % new] += 1
            counts["movimm_words_movz_chain"] += old
            counts["movimm_words_shortest"] += new
            if value == MASK64:
                counts["movimm_minus_one_words"] += new
    for k in range(n - 1):
        # A multi-bit mask test (Open Decision 1's `tst #imm` shape): a logical
        # AND with a constant that is not a single bit, whose result only feeds
        # a zero test. `mov_imm m, K; and t, x, m` or `and_imm t, x, #K`, then
        # `cmp_imm t, 0; b.eq/ne`, `cbz/cbnz t`, or riscv64 `rv.br eq/ne t, zero`.
        a, b = instructions[k], instructions[k + 1]
        mask = None
        if a["op"] == "and_imm":
            mask = bits64(a.get("imm"))
        elif (a["op"] == "and" and k > 0 and instructions[k - 1]["op"] == "mov_imm"
              and instructions[k - 1].get("dst") in (a.get("lhs"), a.get("rhs"))):
            mask = bits64(instructions[k - 1].get("value"))
        if mask is None or mask & (mask - 1) == 0:
            continue
        t = a.get("dst")
        if b["op"] in ("cbz", "cbnz") and b.get("register", b.get("src")) == t:
            counts["multi_bit_test"] += 1
        elif (b["op"] == "cmp_imm" and b.get("lhs") == t and is_zero(b.get("rhs"))
              and k + 2 < n and instructions[k + 2]["op"] in ("b.eq", "b.ne")):
            counts["multi_bit_test"] += 1
        elif (b["op"] == "rv.br" and b.get("cond") in ("eq", "ne")
              and t in (b.get("lhs"), b.get("rhs")) and "zero" in (b.get("lhs"), b.get("rhs"))):
            counts["multi_bit_test"] += 1
    for k in range(n - 2):
        # plan-188-B: the unsigned-wrap check `add|add_imm d; cmp d, X; b.lo`
        # with X the add's other operand (not d), and its fused form.
        a, c, br = instructions[k:k + 3]
        if (a["op"] in ("add", "add_imm") and c["op"] == "cmp" and br["op"] == "b.lo"
                and c.get("lhs") == a.get("dst") and c.get("rhs") != a.get("dst")
                and c.get("rhs") in (a.get("lhs"), a.get("rhs"), a.get("src"))):
            counts["wrap_check"] += 1
    for k in range(n - 1):
        if (instructions[k]["op"] in ("adds", "adds_imm")
                and instructions[k + 1]["op"] == ("b.lo" if arch == "x86_64" else "b.hs")):
            counts["wrap_check_fused"] += 1
    for k in range(n - 2):
        z, c, br = instructions[k:k + 3]
        if (z["op"] == "mov_imm" and is_zero(z.get("value"))
                and br["op"] in ("b.eq", "b.ne") and c["op"] == "cmp"
                and z.get("dst") in (c.get("lhs"), c.get("rhs"))):
            counts["cmpz_eq_branch"] += 1
        if (z["op"] == "mov_imm" and is_zero(z.get("value")) and c["op"] == "rv.br"
                and c.get("cond") in ("eq", "ne")
                and z.get("dst") in (c.get("lhs"), c.get("rhs"))):
            counts["rv_zero_reg_branch"] += 1
    for k in range(n - 4):
        m, l, z, c, br = instructions[k:k + 5]
        if (m["op"] == "mov_imm" and power_of_two(m.get("value"))
                and l["op"] == "and" and m.get("dst") in (l.get("lhs"), l.get("rhs"))
                and z["op"] == "mov_imm" and is_zero(z.get("value"))
                and c["op"] == "cmp" and l.get("dst") in (c.get("lhs"), c.get("rhs"))
                and z.get("dst") in (c.get("lhs"), c.get("rhs"))
                and br["op"] in ("b.eq", "b.ne")):
            counts["single_bit_test_reg"] += 1
    for k in range(n - 2):
        m, l, br = instructions[k:k + 3]
        if (m["op"] == "mov_imm" and power_of_two(m.get("value"))
                and l["op"] == "and" and m.get("dst") in (l.get("lhs"), l.get("rhs"))):
            if (br["op"] == "rv.br" and br.get("cond") in ("eq", "ne")
                    and l.get("dst") in (br.get("lhs"), br.get("rhs"))
                    and "zero" in (br.get("lhs"), br.get("rhs"))):
                counts["rv_single_bit_test"] += 1
            elif (k + 3 < n and br["op"] == "mov_imm" and is_zero(br.get("value"))
                  and instructions[k + 3]["op"] == "rv.br"
                  and instructions[k + 3].get("cond") in ("eq", "ne")
                  and l.get("dst") in (instructions[k + 3].get("lhs"), instructions[k + 3].get("rhs"))
                  and br.get("dst") in (instructions[k + 3].get("lhs"), instructions[k + 3].get("rhs"))):
                counts["rv_single_bit_test"] += 1
    for k in range(n - 3):
        m, l, c, br = instructions[k:k + 4]
        if (m["op"] == "mov_imm" and power_of_two(m.get("value"))
                and l["op"] == "and" and m.get("dst") in (l.get("lhs"), l.get("rhs"))
                and c["op"] == "cmp_imm" and c.get("lhs") == l.get("dst")
                and is_zero(c.get("rhs")) and br["op"] in ("b.eq", "b.ne")):
            counts["single_bit_test"] += 1
    for k in range(n - 5):
        bc, m0, b, l1, m1, l2 = instructions[k:k + 6]
        # riscv64's conditional branch is the flagless `rv.br` (plan-171-D).
        if not ((bc["op"] in BRANCH_OPS or bc["op"] == "rv.br") and b["op"] == "b"
                and l1["op"] == "label" and l1.get("name") == bc.get("target")
                and l2["op"] == "label" and l2.get("name") == b.get("target")
                and m0["op"] == m1["op"] and m1.get("dst") == m0.get("dst")):
            continue
        if (m0["op"] == "mov_imm"
                and ((is_zero(m0.get("value")) and is_one(m1.get("value")))
                     or (is_one(m0.get("value")) and is_zero(m1.get("value"))))):
            counts["bool_diamond"] += 1
        elif m0["op"] == "mov":
            counts["move_diamond"] += 1
    set_then_branch(instructions, counts)
    if symbol.startswith("_mfb_fn_") or symbol.startswith("_mfb_ifn_"):
        bool_joins(instructions, arch, counts)
    layout_shapes(instructions, counts)
    select_shapes(instructions, counts)
    select_ladders(instructions, counts)
    if arch == "aarch64":
        combine_candidates(instructions, counts)
        bitfield_insert_shapes(instructions, counts)
        counts["writeback_fold_sites"] += len(writeback_folds(instructions))
    if arch == "x86_64":
        x86_candidates(instructions, counts)
    exit_tails(instructions, counts, 3 if arch == "x86_64" else 2)
    k = 0
    while k < n - 1:
        run, register = 0, None
        while (k + 1 < n and instructions[k]["op"] == "cmp_imm"
               and instructions[k + 1]["op"] == "b.eq"
               and (register is None or instructions[k].get("lhs") == register)):
            register = instructions[k].get("lhs")
            run += 1
            k += 2
        if run >= 3:
            counts["match_chains"] += 1
            counts["match_chain_compares"] += run
        if run == 0:
            k += 1
    return counts


def write_tsv(rows, out):
    out.write("project\tfunction\tmetric\tvalue\n")
    for project, function, metric, value in rows:
        out.write(f"{project}\t{function}\t{metric}\t{value}\n")


def frame_counts(function):
    """plan-189-G: the frame a function's dump records — its `frame.stackSize`
    (locals, spills, save area and outgoing area, before the call-alignment
    padding), split out for the compiled MFBASIC functions, whose locals the
    frame object merging row compacts."""
    counts = Counter()
    size = (function.get("frame") or {}).get("stackSize") or 0
    symbol = function.get("symbol") or function.get("name") or ""
    counts["frame_bytes"] = size
    if symbol.startswith("_mfb_fn_") or symbol.startswith("_mfb_ifn_"):
        counts["frame_bytes_compiled"] = size
        # plan-190-D: the ladders the MIR seam sees (helpers never pass it).
        ladders = Counter()
        select_ladders(function.get("instructions", []), ladders)
        counts["select_ladder_compiled"] = ladders["select_ladder"]
    return counts


def census(paths, labels):
    rows, total = [], Counter()
    for path, label in zip(paths, labels):
        project = Counter()
        with open(path, encoding="utf-8") as handle:
            plan = json.load(handle)
        arch = plan.get("arch")
        for function in plan.get("functions", []):
            project += census_function(function.get("instructions", []), arch,
                                       function.get("symbol") or function.get("name") or "")
            project += frame_counts(function)
            project["functions"] += 1
        total += project
        rows.extend((label, "*", metric, project[metric]) for metric in sorted(project))
    rows.extend(("*", "*", metric, total[metric]) for metric in sorted(total))
    return rows


def pairs_table(paths):
    """The prototype's table (plan-171-A section 2.2): whole-dump instruction count
    (labels included), store pairs, and load pairs whose first destination is
    neither the base nor the second destination. No offset-range filter."""
    for path in paths:
        instructions = [i for _, body in load(path) for i in body]
        stores = loads = 0
        for a, b in zip(instructions, instructions[1:]):
            if pair_candidate(a, b) is None:
                continue
            if a["op"] == "str_u64":
                stores += 1
            elif a.get("dst") not in (a.get("base"), b.get("dst")):
                loads += 1
        print(path, len(instructions), stores, loads)


def top(metric, limit, paths):
    scored = []
    for path in paths:
        arch, functions = load_with_arch(path)
        for name, instructions in functions:
            value = census_function(instructions, arch, name or "")[metric]
            if value:
                scored.append((value, path, name))
    scored.sort(key=lambda row: (-row[0], row[1], row[2]))
    for value, path, name in scored[:limit]:
        print(f"{value}\t{path}\t{name}")


def read_tsv(path):
    table = {}
    with open(path, encoding="utf-8") as handle:
        next(handle)
        for line in handle:
            project, function, metric, value = line.rstrip("\n").split("\t")
            table[(project, function, metric)] = int(value)
    return table


def diff(before_path, after_path, all_scopes):
    before, after = read_tsv(before_path), read_tsv(after_path)
    keys = sorted(set(before) | set(after),
                  key=lambda key: (key[0] != "*", key[0], key[1], key[2]))
    print("project\tmetric\tbefore\tafter\tdelta")
    for key in keys:
        if key[0] != "*" and not all_scopes:
            continue
        old, new = before.get(key, 0), after.get(key, 0)
        if old == new and not key[2].startswith(
                ("str_pair", "ldr_pair", "op:stp", "op:ldp", "op:cbz", "op:cbnz", "op:tbz",
                 "op:tbnz")):
            continue
        print(f"{key[0]}\t{key[2]}\t{old}\t{new}\t{new - old:+d}")


def main(argv):
    if not argv or argv[0] in ("-h", "--help"):
        print(__doc__)
        return 0 if argv else 2
    if argv[0] == "--pairs":
        pairs_table(argv[1:])
        return 0
    if argv[0] == "--top":
        metric = argv[1]
        rest = argv[2:]
        limit = 20
        if rest and rest[0].isdigit():
            limit, rest = int(rest[0]), rest[1:]
        top(metric, limit, rest)
        return 0
    if argv[0] == "--writeback-fold":
        writeback_fold(argv[1], argv[2])
        return 0
    if argv[0] == "--diff":
        diff(argv[1], argv[2], "--all-scopes" in argv[3:])
        return 0
    labels, paths = [], []
    args = iter(argv)
    pending_label = None
    for arg in args:
        if arg == "--label":
            pending_label = next(args)
            continue
        paths.append(arg)
        labels.append(pending_label or arg)
        pending_label = None
    write_tsv(census(paths, labels), sys.stdout)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
