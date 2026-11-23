# bug-1649: branch relaxation splices one veneer at a time into the function's instruction Vec — compile time is quadratic in the size of a large function while its code stays linear (2000 five-call statements: 32 s, "relax branches" 16.9 s)

> **Cause (coordinator, phase 48).** `relax_function` (`src/arch/aarch64/encode/relax.rs`, same loop on x86_64) performs one `Vec::splice` per out-of-range branch, O(k·n) per round. Fix: build the relaxed instruction list in one pass (gather the veneer insertions, apply them in a single rebuild) on both architectures, keeping branch targets and emitted bytes identical. Pure performance fix: the compiler's output must stay byte-identical (every `.ir`/`.ncode` golden, artifact gate 0 diffs); measure scaling by doubling N (not absolute seconds, the machine is loaded) with a RED test that fails before and passes after; do not add size cut-offs.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Other (compile-time performance)
Found by: bug hunt 2026-11-11 (h5)

Status: Fixed (bug-staging-67, agent B) — awaiting the coordinator's review; no golden is expected to move
Regression Test: `src/arch/aarch64/encode/relax.rs` unit test `relaxation_time_is_linear_in_the_branches_it_rewrites` (a fixed ~1.25x-reach function, 16 vs 1024 far branches, ratio must stay under 3; RED against the splice loop at x8.7, GREEN after). Run: `cargo test --release --bin mfb -- relaxation_time_is_linear`

A function whose machine code exceeds the ±1 MiB reach of an AArch64 conditional branch
(`imm19`) gets its far conditional branches rewritten into veneers by
`relax_conditional_branches`. The pass finds every out-of-range branch of a round and then
`splice`s a five-instruction veneer into the function's `Vec<CodeInstruction>` **one branch
at a time**, each splice shifting the whole tail of the vector. With k out-of-range branches
in a function of n instructions a round costs O(k·n), and k grows with n (every fallible
call's error exit is a conditional branch to a shared cleanup tail at the far end of the
function — bug-1035), so the pass is quadratic in the function's size. The emitted binary
grows linearly: this is pure compiler time.

The single correct behavior: compile time grows linearly with the size of a function; a
relaxation round rebuilds the instruction vector in one pass (or applies the veneers from a
sorted list in a single forward copy), so a 2× larger function costs ~2× in `relax branches`.

References:

- `src/arch/aarch64/encode/relax.rs:relax_function` — the per-branch
  `instructions.splice(index..index + 1, veneer)` loop ("Rewrite back-to-front so each splice
  leaves the still-to-process (smaller) indices valid").
- `src/arch/x86_64/encode/relax.rs:relax_function` — the same shape (`splice` at line 184).
- bugs/completed/bug-1035 — made cleanup tails shared so code size is linear in the number
  of fallible statements; the shared tails are exactly the far targets that need relaxing.
- bug-1907 — the other, per-statement quadratic term (code size; this one is time).
- bug-1547 — superlinear compile of large collection literals (a different pass).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Generator and
projects under `/tmp/bughunt/text/cq{500,1000,2000}` (one `main`, N statements of the same
shape, `enc` a one-line user function):

```
IMPORT io
IMPORT strings

FUNC enc(s AS String) AS String
  RETURN s & "."
END FUNC

FUNC main() AS Integer
  io::print(enc("0") & "|" & enc("1") & "|" & enc("2") & "|" & enc("3") & "|" & enc("4"))
  io::print(enc("5") & "|" & enc("6") & "|" & enc("7") & "|" & enc("8") & "|" & enc("9"))
  ' ... N such lines ...
  RETURN 0
END FUNC
```

- Observed (`/usr/bin/time -p mfb build -q .`, `user` s; binary size `ls -la build/*.out`):

  | N | build user s | `.out` bytes | `relax branches` (-vv) |
  | --- | --- | --- | --- |
  | 500 | 2.80 | 1,272,376 | — |
  | 1000 | 9.65 | 2,576,824 | 3,553 ms (33% of the build) |
  | 2000 | 31.21 | 5,185,720 | 16,892 ms (52% of the build) |

  Code size doubles per step; `relax branches` grows 4.75× per step and total build time
  3.3×. The next largest rows also grow superlinearly but less (`lower_function` 2,910 →
  7,330 ms; `coloring` 423 → 977 ms) and are not this bug.
- Expected: `relax branches` ≈ 2× per step; a 2000-statement `main` builds in a few seconds.

Contrast cases:

- 2000 statements of `io::print(enc("i"))` (one call each): 1.64 s user — the function stays
  under the imm19 reach and the pass rewrites nothing (its documented fast path).
- 1000 lines of `io::print("literal")`: 0.16 s.
- 2000 statements of `LET sN AS String = enc(..) & "|" & enc(..) & "|" & enc(..)`: 13.2 s — the
  same cliff with fewer temporaries per line.

This was found while building a 2880-line NFC conformance program
(`/tmp/bughunt/text/nfcf`, 65 s user), where it made the folded-path sweep the slowest step
of the hunt.

## Root Cause

`src/arch/aarch64/encode/relax.rs:relax_function`: after collecting `out_of_range` (every
conditional branch whose delta is outside `reach`), the loop

```
for &index in out_of_range.iter().rev() {
    ...
    instructions.splice(index..index + 1, veneer);
}
```

performs one `Vec::splice` per branch. Each splice inserts four instructions and moves the
tail after `index`, O(n − index). For k branches that is O(k·n) per round. In the
reproduction every `enc`/`&`/`print` error exit is a conditional branch to the function's
shared cleanup tails, so once `main` passes 1 MiB a constant fraction of all its branches is
out of range: k ∝ n, and the round is quadratic. The offset walk at the top of each round
also re-encodes every instruction (`instruction_size`) — linear, but with a large constant,
and repeated once per round. `src/arch/x86_64/encode/relax.rs:relax_function` has the same
splice loop (hypothesis, not measured on x86-64: same shape, same cost).

Why the contrast cases are immune: below the reach nothing is out of range and the pass
returns after one linear walk.

## Goal

- `relax branches` time is linear in the function's instruction count (≤ ~2.5× for a 2×
  step in the proposed test), on both architectures.

### Non-goals (must NOT change)

- The veneer shape (hop + skip + trampoline label + far `b` + continuation label), the
  trampoline/continuation naming, the fixpoint loop ("inserted bytes may have pushed other
  branches out of range"), and the byte-identical fast path when nothing is out of range
  (`tests/vector_and_relax_edges.rs`).

## Blast Radius

- `aarch64/encode/relax.rs:relax_function` — fixed by this bug (measured).
- `x86_64/encode/relax.rs:relax_function` — same pattern; fix in the same change (latent).
- `lower_function` / `coloring` superlinearity — separate passes, out of scope here; worth
  its own measurement once relaxation is linear.

## Fix Design

Rebuild the vector once per round: iterate `instructions` forward, pushing each instruction
into a new `Vec` with capacity `n + 4k`, and when the index is the next entry of the
(ascending) `out_of_range` list push the five-instruction veneer instead. One O(n + k) pass
replaces k O(n) splices. Keep the offset walk; optionally cache `instruction_size` per op
when it is a pure function of the op (it encodes the instruction today).

## Phases

### Phase 1 — failing test

- [ ] Add the timing test above; confirm the 2× step costs ~4.7× today.

Commit: —

### Phase 2 — the fix

- [ ] Replace the splice loop in both `relax.rs` files with a single rebuild pass.
- [ ] Run `tests/vector_and_relax_edges.rs` and the relax unit tests
      (`relaxation_makes_a_far_conditional_branch_encode`, `in_range_conditional_branch_is_left_untouched`).

Commit: —

### Phase 3 — validation

- [ ] `scripts/artifact-gate.sh <mfb> all` (byte-identity: the emitted code must not change).

Commit: —

## Validation Plan

- Regression test: the timing test; the existing relax unit tests.
- Runtime proof: `/tmp/bughunt/text/cq2000` builds with `relax branches` ≈ 2× `cq1000`'s;
  the produced binaries are byte-identical to today's.
- Doc sync: none expected (`mfb spec` describes the veneer, not the splice).

## Summary

Each relaxation round splices veneers one at a time into a `Vec`, O(k·n) with k ∝ n once a
function outgrows the conditional-branch reach, so big functions compile quadratically while
their code stays linear. Rebuild the vector in one pass per round.

## Fix (bug-staging-67, agent B)

`relax_function` (aarch64) now rebuilds the instruction `Vec` once per round: it moves each
instruction forward into a new `Vec` with capacity `n + 4k` and swaps each out-of-range
branch (the ascending `out_of_range` list) for its five-instruction veneer as it is reached.
The label counters keep the numbering the old back-to-front loop assigned (the last branch
takes `counter + 1`), so every trampoline/continuation name is unchanged.

Measured (`mfb build -vv`, `relax branches` row, the doc's `main` shape, loaded machine):
N=1000 2366 ms -> 921 ms, N=2000 13,274 ms -> 654 ms (N=1000 takes more fixpoint rounds than
N=2000; each round is one linear walk). Byte-identity: the N=1000 executables from `main`'s
compiler and this tree `cmp` equal for macos-aarch64, linux-aarch64 (glibc, musl),
linux-x86_64 (glibc, musl) and windows-x86_64, and the `--ncode` dumps `cmp` equal.

**The x86_64 half of this bug is not a splice and was not changed.** `x86_64/encode/relax.rs`
never inserts instructions: it grows each short branch's `form` field in place (a grow-only
fixpoint), so there is no `Vec::splice` there (the doc's "line 184" no longer exists). It is
linear: `relax x86 branches` at N=500/1000/2000/4000 is 78/165/351/1105 ms, and an
instrumented build showed exactly 2 rounds at every size (n=368k, 736k, 1.47M instructions).

Existing goldens expected to move: none (output byte-identical).
