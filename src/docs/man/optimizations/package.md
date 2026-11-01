# optimizations

The `-O` optimization dial and the passes it enables

## Synopsis

```
mfb build -O <level> [path]     ' 0 off, 1 default, 2-3 enable more passes
mfb test -O <level> [path]      ' the same dial for a test run
mfb build -v ...                ' verbose: how often each pass fired
mfb test -v ...                 ' the same count for a test run
mfb man optimizations
```

## Imports

`optimizations` is a documentation topic for the compiler's optimizer, not an
importable package. No `IMPORT` is needed; the dial is selected on the `mfb
build` / `mfb test` command line with `-O <level>` (also spelled `-O0`..`-O3`
or `--optimize <level>`).

## Description

The optimizer is organized as a numeric dial. Every level from `-O0` to the
maximum is **behavior-preserving by contract**: changing the level changes the
emitted code — never the program's observable results, and never *whether or
where* a runtime error such as `ErrOverflow` is raised. MFBASIC's integer
arithmetic is checked and its errors carry precise source locations, so a pass
may only rewrite or remove code when the replacement provably computes the same
values *and* raises the same errors. A transformation that cannot meet that bar
does not run at any dial level.

| Level | Flag | Character |
| --- | --- | --- |
| 0 | always on | Mandatory rewrites the language requires; not gated by the dial. |
| 1 | `-O1` (default) | Transparent local rewrites — same operations, less waste — and removal of code that can never run or provably does nothing. |
| 2 | `-O2` | Whole-function and whole-module tidying — values tracked through every path, private globals folded or dropped, data laid out without padding, smarter register and stack-slot reuse. |
| 3 | `-O3` | Loop restructuring (hoisting, unswitching, fusion, rotation), removing redundant computations and stack traffic, and dropping overflow, division and index checks only where the operands' proven ranges make the check impossible to fail; dead control structure is removed too. |

`-O0` turns every dial pass off (a correct but unoptimized build); `-O1` is the
default. Use `-O0` when you will step through the program in `mfb dbg`: at `-O1`
and above, a small helper may be merged into its caller (Leaf function inlining),
so it can no longer be stopped in by name, and locals may live in registers
rather than their own stack slots. Higher levels are cumulative: `-O3` enables everything below it.

With `-v`, `mfb build` and `mfb test` print one `<pass>: <count>` line per enabled
pass once the build finishes, reporting how many times it actually fired.

## Passes

Passes on the dial. *Stage* names the part of the build each pass works on:
*NIR* is your program's statements, before storage is planned; *MIR* is the
chosen instruction stream, before registers are assigned; *Plan1* is data
layout; *regalloc* is register assignment; *machine* is the final instructions;
*codegen* is the `String` lowering step. The `-v` phase lines group all of them
under `codegen+link`. The
rows are not in running order: every pass of an earlier stage runs before any
pass of a later one, wherever its row sits.

{{optimizer-catalog}}

Dead code (reachable but useless) is distinct from *unreachable* code (code
control flow can never arrive at); the two are separate
passes because they need different proofs — removing dead code must show it
cannot trap, while unreachable code can never trap because it never runs.

## Always-on rewrites (Level 0)

Some rewrites look like optimizations but are part of the language's meaning,
so they run at every level including `-O0`:

- **FMA contraction** — `a * b ± c` fuses to a single rounding, which is the
  specified Float behavior; gating it would make `-O0` produce different float
  results.
- **Most-negative-literal folding** — `-9223372036854775808` folds into a
  single literal; unfolded it would overflow at runtime.
- **Branch relaxation** — out-of-range conditional branches get veneers so
  large functions assemble at all.
- **Conditional set and select** — an integer comparison kept as a value, and
  `math::min`/`max`/`abs`/`clamp`, compute their result without a branch (the
  "Conditional set/select" row above); the program behaves the same either way.
- **Jump tables** — a `MATCH` whose arms are four or more distinct literal,
  enum-member or union-member keys, without `WHEN` guards, picks its arm with one
  range check and one indexed jump instead of testing each `CASE` in turn (the
  "Jump table generation" row above); the arm that runs is the same either way.
- **Choosing machine instructions and assigning registers** — the backbone every
  build needs; only their optional refinements ride the dial.

## Errors

No errors. `-O` with an unknown level is rejected on the command line with the
list of available levels; the dial never changes which runtime errors a program
raises — that is the point.

## See also

- `mfb man debug`
- `mfb build --help` — the `-O` and `-v` flags
- `mfb test --help` — the same flags for a test run
- `mfb man errors` — the runtime error model the optimizer must preserve
- `mfb spec language types` — checked arithmetic and Float observation
  boundaries (§4.1), the semantics the dial's contract is built on
