# bug-1080: a defaulted record updated with `WITH` costs about 27 KB of machine code a statement

## Cause (coordinator, bug-staging-43)

**Rule (to be confirmed by measurement first):** a type's default value is built once, out of line, per type, not
expanded inline at every site. `MUT r AS T` with no initializer goes through `lower_default_value_inner`
(`src/codegen/memory/value/builder_value_semantics/default_value.rs`, from the no-value branch of
`src/codegen/engine/control/builder_control/bind_op.rs`), which recurses inline through every field. bug-1126/1021's
`omitted_field_default` (one cached function per record and field) is the precedent.
**First:** do the doc's "First steps" and measure where the bytes come from. If they don't come from the inline
default expansion, STOP and report before fixing. **Fix changes:** a record default becomes a call to one
per-type default constructor. **Deletes:** the inline record recursion. The man text recommending `MUT` + `WITH`
(`src/codegen/builtins/canvas/types_items.rs`, `func_present.rs`) may point at `T[field := ...]`.

Last updated: 2026-10-11
Effort: unknown — not root-caused
Severity: LOW — the program is right; its executable is large and slower to build
Class: Other

Status: Open
Regression Test: none

Building one `canvas::Rectangle` the way `mfb man canvas` recommends — `MUT r AS
canvas::Rectangle`, then `r = WITH r { … }`, then hand it to a scene — compiles to
about 27,000 bytes of code in the function that does it, and the cost per item GROWS
with the number of items in the function. A `main` that builds ten is 371 KB.

**The single correct behavior a fix produces:** the function sizes in the table below
grow linearly in the number of items, at a few hundred bytes each rather than tens of
thousands.

References:

- `bugs/repro/bug-1080/with_5.mfb`, `with_10.mfb` — the programs measured.
- `tests/canvas/scenes/picture_shapes_on_black.mfb` — where it was noticed: a scene of
  fifteen items written this way has a 1,144,024-byte `main`, a third of the
  executable's code.
- `mfb man canvas types`, `canvas::Rectangle` — the description that recommends the
  pattern ("`MUT box AS canvas::Rectangle`, then `WITH box { … }`").
- Found while measuring plan-172-L's code-size cost; not caused by it (the pattern is
  plan-172-E's, and the functions measured hold no picture).

## Repro

Build each program with `--debug`, which writes function names into the symbol table,
and read `main`'s size as the distance to the next symbol:

```
mfb build -app --debug <project>
nm -n <project>/build/<name>.app/Contents/MacOS/<name> | grep -A1 ' _mfb_fn_main$'
```

Each item in the program is these four lines:

```
MUT r0 AS canvas::Rectangle
r0 = WITH r0 { position := vector::Float2[x := 0.0, y := 10.0], size := canvas::Size[width := 20.0, height := 20.0], paint := canvas::fill(color::rgb(255, 255, 255)) }
LET i0 AS canvas::DrawItem = r0
scene = collections::append(scene, i0)
```

| Items in `main` | `_mfb_fn_main`, bytes | Per item |
|---|---|---|
| 1 | 26,664 | 26,664 |
| 2 | 54,480 | 27,240 |
| 5 | 152,260 | 30,452 |
| 10 | 371,080 | 37,108 |

Measured on macOS AArch64 with the compiler at `b83b09637`
(`/tmp/plan-172-A/with_size.sh`, which generates the four programs).

## What is not known

Which of the four lines the bytes belong to — the default construction of a record
that holds a `Paint` (itself two lists and a nested `Gradient`), the `WITH` copy, the
conversion to the `DrawItem` union, or the append — and why the per-item cost rises
with the count, which suggests something proportional to the number of live records in
the function (clean-up paths, most likely) rather than to the statement.

## First steps

1. Drop the lines one at a time from the one-item program and re-measure, to find
   which carries the 26 KB.
2. Compare with the full-literal form (`canvas::Rectangle[id := "", …]`), which most
   of the test scenes use: if it is small, the cost is the default-then-`WITH` pair.
3. `mfb build --ncode` on the one-item program and look at what repeats.

## Measured, then stopped (bug-staging-43, bs43-agent-a, 2026-11-11)

The cause note's First step, measured with the bug-staging-43 compiler at 675c18446b on macOS AArch64:
`mfb build -app --debug`, `_mfb_fn_main`'s size as the distance to the next symbol in `nm -n`
(`/tmp/bs43a/m1080/measure.sh <mfb> <dir>...`; every program is the doc's header, a `MUT scene`, the
lines named, and `io::print(toString(len(scene)))`).

| Program (one item unless noted) | `main`, bytes |
|---|---|
| no item | 620 |
| the doc's four lines (`MUT` + `WITH` + `DrawItem` + `append`) | 19,200 |
| `MUT r0 AS canvas::Rectangle` + `io::print(r0.id)` (the default alone) | 10,720 |
| the same x2 / x5 | 20,756 / 50,840 (about 10.1 KB each, linear) |
| `MUT canvas::Paint` alone | 6,684 |
| `MUT` + `WITH` (no `DrawItem`/`append`) | 16,260 |
| `MUT` + `DrawItem` + `append` (no `WITH`) | 13,684 |
| full literal `canvas::Rectangle[…]` + `DrawItem` + `append` | 11,312 |
| full literal alone + `io::print(r0.id)` | 8,324 |
| `with_5.mfb` / `with_10.mfb` (the doc's repros) | 92,544 / 196,444 (18.5 / 19.6 KB per item) |
| full literal x5 / x10 with `DrawItem` + `append` | 42,160 / 83,600 (8.4 KB per item) |
| a shared `LET white = canvas::fill(…)`, then x5 full literal | 31,900 (about 5.9 KB per item over a 2,192 base) |
| the same `white`, x5 `MUT` + `WITH` + `DrawItem` + `append` | 86,240 (about 16.8 KB per item) |

**Finding.** The default expansion is the largest single share and it is linear: about 10.1 KB per
`MUT r AS canvas::Rectangle` (6.7 KB of it the `Paint`), which is the whole difference between the
recommended `MUT` + `WITH` form (16.8 KB/item) and the full-literal form (5.9 KB/item). The growth with the
count the doc saw (26.6 to 37.1 KB/item at b83b09637) is mostly gone at this commit (18.5 to 19.6 KB/item).

**Why it stops.** The bytes come from the inline default expansion only in part: the full-literal form, with
no default at all, still costs 5.9-8.4 KB per item (the construction, the `DrawItem` wrap and the append).
So the cause note's fix (one per-type default constructor) removes about 10 KB/item and leaves about 6 KB/item,
while the doc's single correct behavior is "a few hundred bytes each". The doc's target and the fix disagree,
and the remaining 6 KB is not a default at all; the owner/coordinator should rule whether bug-1080 is the
default expansion (fix as the note says, and restate the target as "the `MUT` + `WITH` form costs what the
literal form costs") or the per-item construction cost (a different, unmeasured cause). Nothing changed in
code.
