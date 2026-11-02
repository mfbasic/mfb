# tools/x86-pool-check

plan-171-I's execution check for the x86-64 encoder's fixed-register
expansions on every register of the 11-register integer pool (`r10 r11 rcx rsi
rdi r8 r9 r12 r14 rbp r13`).

`src/arch/x86_64/encode/tests/pool_registers.rs` builds the case list (each
expansion — variable shifts, high multiplies, divides, `rbit`, `fcvtas`,
`msub`, `add_carry`/`sub_borrow`, the ALU ops (a three-operand `add` is a
`lea` since plan-171-J), loads/stores with every pool register as base, and
plan-171-J's `add_shift` (`lea`), memory-operand ALU ops and scaled-index
loads/stores — with each operand on each pool register, in the push form
and the Win64 frame-slot form) and writes it when `MFB_X86_POOL_CASES` names a
file. `check.c` runs each sequence six times on random register states under
Rosetta 2 (`run.S` loads all GPRs and xmm registers, calls the bytes, and
stores them back) and checks the result against the instruction's meaning,
every other GPR and `xmm0`–`xmm14` against their inputs, and memory.

    bash tools/x86-pool-check/run.sh      # → "599052 runs, 0 wrong", exit 0

Needs an Apple-silicon Mac with Rosetta 2 and `clang`. `run.S` is plan-169-C's
differential runner (`/tmp/169c/rosetta`), unchanged.
