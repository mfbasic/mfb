# bug-1907: every call's error exit inlines a drop of each earlier temporary of its statement, so one statement with M record temporaries emits O(M²) code (a 32-item `List OF canvas::DrawItem` literal: 646k instructions, 11 s)

> **Cause (coordinator, phase 49).** `emit_call_error_exit` calls `emit_pending_temp_frees_in_place`, which inlines a fresh drop (`emit_owned_value_drop`) for every pending statement temporary at every call's error exit, so a statement with M record temporaries emits O(M²) code. Fix: the error exits of one statement share one drop sequence for the temporaries pending at that point (a shared pad per pending-set prefix, like the cleanup stack's pads), so code and compile time are linear; emitted code WILL change for such statements: list the goldens that move and prove each by differential revert. STOP and report if it needs more than ~600 non-test lines.

Last updated: 2026-11-22
Effort: large (3h–1d)
Severity: MED
Class: Other (compile-time and code-size performance)

Status: Fixed (bug-staging-68, agent B) — awaiting the coordinator's review; the goldens listed under Fix are expected to move
Regression Test: `tests/codegen/codegen_statement_temp_error_exit_budget.rs` (`big`'s instruction count at M = 16 and 64 for `RETURN [f(k + 0), …]` and `RETURN g(f(k + 0)) + …`, cap x4.5: x12.4 and x14.5 before, x4.0 after) and `tests/runtime/rt_statement_temp_error_exit_frees.rs` (every temporary still freed on each of the exit's ways out; `alloc_calls = free_calls`, `live_bytes 0`; green on `main`'s compiler too)

Found by: bug hunt 2026-11-11 (d4)

Within ONE statement, each fallible call's error exit frees every pending temporary the
statement has made so far, and it does so by emitting a complete inline drop of each one.
A statement with M calls that each leave a record temporary therefore emits
1 + 2 + … + M ≈ M²/2 inline drops. bug-1035 made the cross-statement cleanup tails
shared; the per-statement temporaries were deliberately left inline ("they differ per
statement", `builder_exits.rs:emit_call_error_exit`), and that is where the quadratic
term now lives.

It is what makes `examples/canvas-demo` take ~85 s of CPU and 2.7 GB to build. Its
draw functions are long runs of
`out = collections::append(out, rect(…, gradP(linear(…, [gstop(0.0, c1), gstop(1.0, c2)]))))`,
where every nested call is a record or a `canvas::DrawItem` temporary and the drop of a
`DrawItem` is a full inline resource walk. `dawnDraw` (112 source lines) lowers to
252,163 machine instructions; the whole program to 6.77 M instructions from 8,675 NIR
statements, and `op:Assign` alone expands to 3.72 M of them (965 per assignment).

**The single correct behavior a fix produces:** the code a statement emits, and the time
to compile it, grow linearly with the number of temporaries and calls in it. Each error
exit frees the temporaries live at that point by branching into ONE shared drop chain
(the temps are freed in reverse order, so exit k can enter the chain at temp k), or by an
out-of-line per-type drop call, not by re-emitting every drop.

References:

- bugs/completed/bug-1035-emitted-code-quadratic-in-fallible-statements-and-compiler-memory-per-instruction.md
  — Goal: "code size and compile memory grow linearly with the number of fallible
  statements in a function". This is the same contract one level down: fallible calls
  within a statement.
- bugs/bug-1547-large-collection-literals-compile-superlinearly-and-set-literals-inline-an-insert-per-element.md
  — NOT this bug: its List case is regalloc coloring on constant `Integer` literals with
  linear code. Here the CODE itself is quadratic, needs no literal (the `+` chain below
  shows it), and an `Integer`, `String` or `List OF Integer` element is linear.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64, host load
average 60–100, so `user` and the instruction counts are what to compare. Numbers are the
"slowest lower_function" and "largest lower_function" rows for `big` from `mfb build -vv`.

```
IMPORT io

TYPE P
  a AS Integer
  s AS String
END TYPE

FUNC f(x AS Integer) AS P
  RETURN P[a := x, s := toString(x)]
END FUNC

FUNC big(k AS Integer) AS List OF P
  RETURN [f(k + 0), f(k + 1), f(k + 2), f(k + 3)]      ' M elements
END FUNC

FUNC main() AS Nothing
  io::print(toString(len(big(3))))
END FUNC
```

| `big` body | M | `big` instructions | `big` lower_function | `user` |
| --- | --- | --- | --- | --- |
| `RETURN [f(k+0), …]`, `List OF P` | 16 | 9,961 | 36.5 ms | 0.08 s |
| | 32 | 33,753 (×3.39) | 136.9 ms | 0.23 s |
| | 64 | 122,809 (×3.64) | 684.6 ms | 0.82 s |
| | 128 | 466,809 (×3.80) | 2714.6 ms | 3.28 s |
| | 256 | 1,818,361 (×3.90) | 11406.3 ms | 14.74 s |
| `RETURN g(f(k+0)) + g(f(k+1)) + …` (`g(p AS P) AS Integer`) | 16 | 15,969 | 39.6 ms | 0.09 s |
| | 32 | 59,649 (×3.74) | 168.6 ms | 0.28 s |
| | 64 | 229,953 (×3.86) | 753.1 ms | 1.14 s |
| `out = [f(k+0.0), …]`, `f` returns `canvas::DrawItem` (`--app`) | 8 | 52,421 | 874.0 ms | |
| | 16 | 176,649 (×3.37) | 2991.7 ms | |
| | 32 | 646,297 (×3.66) | 11012.6 ms | |

- Observed: instructions and compile time ×3.4–3.9 per doubling of M, tending to ×4
  (quadratic). The emitted `big` of the `List OF P` case holds exactly M·(M+1)
  `_mfb_arena_free` references — 20 at M = 4, 72 at M = 8, 272 at M = 16 (counted in the
  `--ncode` plan's `instructions` for `big`) — i.e. M·(M−1) at the call error exits
  (element k's exit drops each of the k−1 earlier `P` temporaries, two frees each: the
  record block and its `String`) plus 2·M at the statement's end — and the matching
  `record_size_*` stack slots (28, 88, 304).
- Expected: ×2 per doubling. The program runs correctly (`64` for M = 64); only size and
  build time are wrong.

Contrast (same generator, `RETURN [f(k + 0), …]`, M = 16 / 32 / 64), all linear:

| element type | instructions |
| --- | --- |
| `Integer` | 645 / 1,237 / 2,421 |
| `String` | 1,621 / 3,189 / 6,325 |
| `List OF Integer` | 2,034 / 4,034 / 8,034 |

Nesting the calls instead of listing them is quadratic the same way:
`t = g(f(g(f(…g(f(k), 0)…), 30), 31)` with M `g(f(…))` levels gives 2,405 / 8,245 / 30,293
instructions at M = 8 / 16 / 32 (×3.4, ×3.7).

Many fallible statements each with ONE temporary are linear too (bug-1035's fix): 10, 20,
40, 80 live `List OF String` locals followed by 50 fallible calls give 2,796 / 4,336 /
7,416 / 13,576 instructions.

The real-program size of it — `examples/canvas-demo` copied to /tmp, `mfb build -vv`:
84.17 s user, 2.71 GB max RSS, `emitting native code` 76.1 s of which `emit ops` 37.7 s
and `register allocation` 15.5 s; `dawnDraw` 2513.4 ms / 252,163 instructions,
`alchemistDraw` 2022.9 ms, `lanternDraw` 1966.6 ms.

## Root Cause

`src/codegen/engine/control/builder_exits.rs:emit_call_error_exit` calls
`src/codegen/engine/value/builder_values/pending_temps.rs:emit_pending_temp_frees_in_place`
(→ `emit_pending_temp_frees_in_place_from(0)`), which loops over every entry of
`self.pending_temp_frees` and calls `emit_pending_temp_free` → `emit_owned_value_drop`
for each — a fresh inline drop per temp per exit. With the cleanup stack live it then
branches to the shared pad (`emit_error_return_through_pad`), so only the cross-statement
part is shared.

Why `String`/`List OF Integer` elements are immune: guess — their temporaries are adopted
into the literal (or are a single `arena_free`), so the per-exit work is constant; a record
element is copied in and its temp stays pending until the statement ends.

The compile-time hot path is the same chain, and each drop is itself expensive because the
type predicates are recomputed from scratch. `sample` of the canvas-demo build (40 s,
33,177 samples in `lower_function`, inclusive):

- `emit_for_each_resource` / `emit_walk_value` / `emit_walk_composite` 15,156 / 14,951 / 14,673
  (the inline resource walk a `DrawItem` drop is)
- `type_predicates::flatness_walk` 13,287, of which 9,487 via
  `type_is_memcpy_copyable ← needs_graph_copy ← emit_owned_value_drop ← emit_pending_temp_free`
- `emit_call_error_exit` 9,769, `emit_pending_temp_free` 10,263
- leaf time in `core::hash::sip::Hasher::write`, `ParameterType::clone` / `drop_in_place` /
  `hash`, `malloc`/`free`: `type_predicates.rs:type_is_memcpy_copyable` builds a new
  `HashSet<ParameterType>` and `flatness_walk` clones every visited type into it on every
  call, uncached.

In the minimal `List OF P` case the build time is then mostly `run_register_allocation`
(5,330 of 5,949 samples at M = 256) — linear passes over a quadratic instruction stream.

## Fix

Cause note re-measured, not stale: `emit_call_error_exit` inlined `emit_pending_temp_frees_in_place`.
It now branches into a chain of pads shared by every exit of the statement
(`src/codegen/engine/control/builder_exit_temp_pads.rs`, `emit_call_error_exit_sharing_temps`).
The pad for the first `j` pending temporaries drops temporary `j` and continues into the pad for the first
`j - 1`; the chain ends in a tail pad holding what the exit did after its frees (the through-the-cleanup-pad
branch with the thread-exit mark, a bare `ret`, or the trap route with its inner cleanups). A pad is keyed by
`(successor, temporary slot, shallow, resources-closed-on-path, escaping slot)`: a temporary's slot is a fresh frame
slot, so it identifies the temporary and its registration-time state (`statement_temps.drops`/`leaf_depths`),
and the two path flags are the only other builder state a drop reads. A chain memo (validated by slot and
`shallow`, never by cloning the temporaries) makes an exit resolve only the temporaries pushed since the last one.
Pads are emitted into a side buffer on first use, like the error-return pads, and placed before them
(`append_statement_temp_pads`, deepest first, so every branch is forward); they carry the `error_return_pad` label
stem, which the cold-exit placement (`optimizer::opt2::layout`), `optimizer::order::cold_blocks` and the
owner-count helper `common::outside_inline_error_exits` all key on. `emit_pending_temp_frees_in_place` (no
depth) lost its last caller and is deleted; `_from` (EXIT/CONTINUE) and `_below` (FAIL) are unchanged: they run
once per statement, not per call.

Measured (`target/release/mfb build -vv`, host macOS aarch64, loaded machine; instruction counts are exact):

| `big` | M | before | after |
| --- | --- | --- | --- |
| `RETURN [f(k+0), …]`, `List OF P` | 16 / 64 | 9,859 / 122,419 (x12.4) | 2,976 / 11,856 (x4.0) |
| `RETURN g(f(k+0)) + …` | 16 / 64 | 15,783 / 229,191 (x14.5) | 1,686 / 6,678 (x4.0) |
| `examples/canvas-demo --app` | `dawnDraw` instructions | 252,163 | 102,730 |
| | `emit ops` | 37.7 s | 12.1 s |
| | user time / max RSS | 84.17 s / 2.71 GB | 40.4 s / 1.33 GB |

canvas-demo is not linear-and-small yet: `op:Assign` is still 1.49 M instructions (386 per assignment, 965 before)
and `emit ops` 12 s. What remains is the per-statement cost of the producers themselves (each `DrawItem` temporary
adopts its resources at registration, `adopt_statement_temp`), not the error exits.

## Goldens expected to move

Every function with a call or inline-raise error exit while at least one statement temporary is pending now ends
that exit in `b error_return_pad_N` instead of inlining the frees (and, for a function-level `TRAP`, the trap
route's three `trap_error_*` stack slots are allocated once per pad, not once per exit, so frames shrink). That is
most programs: `cmp` of `build -q` executables of `tests/byte-identity/*` (28 projects), 22 of `examples/*` and the
literal probes against `main`'s compiler, host: 45 of 50 differ, 5 are byte-identical (2 more fail on both sides); linux-x86_64,
linux-aarch64, linux-riscv64: 26 of 30 differ (the 30 are `tests/byte-identity/*` and two probes), windows-x86_64: 25 of
29 (one fails on both sides). Executable bytes over the 43 host projects that produce a `.out`: 15,634,000 -> 15,287,248,
and no project grows. So the `.ncode` goldens of `tests/byte-identity/*`, `tests/rt-behavior/*` and the
`tests/acceptance` programs with such a statement are expected to move, every target; the coordinator regenerates
them. No existing test needed an edit: `codegen_return_interior_temp_drop`, `codegen_string_return_freshness`,
`codegen_for_each_item_drop`, `codegen_stack_slot_promotion`, `rt_scope_drop_leaks` (156), `rt_fail_frees_enclosing_temps`,
`rt_domain_error_frees_locals`, `rt_resource_*`, `rt_native_resource_scope_drop`, `rt_debug_soak` pass unchanged.

## Goal

- The M = 16 → 64 step of both reproductions grows `big`'s instruction count ≤ ~4.5×
  (it is 12.3× and 14.4× today); the `List OF P` case at M = 256 builds in well under 1 s.
- `examples/canvas-demo` builds with materially lower `emit ops` time and `dawnDraw`
  instruction count (record before/after in the fix).

### Non-goals (must NOT change)

- Every temporary must still be freed on every error path (bug-1035, bug-620, bug-780,
  bug-842, bug-999 semantics); a fix that stops freeing temps on the error exit to save
  code is a leak, not a fix.
- Run-time behavior and output of every program.

## Blast Radius

- `builder_exits.rs:emit_call_error_exit` — fixed by this bug.
- Other callers of `emit_pending_temp_frees_in_place*` / `_below` (EXIT/CONTINUE exits,
  `FAIL`, inline raises via `emit_error_register_return`) — same per-exit inline pattern;
  measure each when fixing.
- `type_predicates.rs:type_is_memcpy_copyable` / `type_is_arena_transferable` — no cache;
  a memo per `(type, mode)` on the `TypeModel` would cut the per-drop compile cost
  independently of the code-size fix.
