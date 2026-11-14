# bug-1909: the `--debug` pointer script (`MFB_CANVAS_POINTER`) drops a minus sign, and a short entry shifts every later number into the wrong field (publishing `buttons=500 inside=10`)

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (test affordance)

Status: Open
Regression Test: (proposed) tests/canvas/rt_canvas_pointer.rs — `MFB_CANVAS_POINTER="0,-30,120,0,1"` must report `pointer=-30,120,0,1`; `"0,150,120;500,10,10,0,1"` must be rejected (or the short entry skipped) rather than report `pointer=150,120,500,10`

Found by: bug hunt 2026-11-11 (d4)

`MFB_CANVAS_POINTER` is how every AutoPaint and pointer test drives the graphics thread's
pointer words. Its reader, `__canvas_pointerNumbers`, collects runs of ASCII digits from the
whole variable and treats every other byte — `,`, `;`, `-`, `.`, a space — as the same
separator, then cuts the flat list into fives. So:

1. **A negative coordinate loses its sign.** `-30` is read as `30`. The real handlers
   publish signed coordinates — "a drag that leaves the surface keeps arriving with the
   button held" and a coordinate outside the window "is genuinely negative"
   (`mouse_view.rs`) — so a script cannot reproduce the off-the-left/top-edge drag the
   spec singles out; it silently tests a point inside the surface instead.
2. **An entry with too few fields is not an error.** Entries are not delimited by `;`, so
   one short entry pulls the next entry's numbers into its own fields: `0,150,120;500,10,10,0,1`
   publishes `x=150 y=120 buttons=500 inside=10`. `inside` is documented as 1 or 0 and
   `buttons` as a three-bit mask; the AutoPaint resolver takes 500 as a held button and
   shows the pressed paint (`auto=4`).

**The single correct behavior a fix produces:** each `;`-separated entry is parsed on its
own as five signed integers; an entry that is not exactly that is rejected (the script is
ignored with a message on stderr, as a malformed `--debug` variable), never re-aligned.

References:

- `mfb spec app canvas`, "The pointer, as the graphics thread sees it": "`MFB_CANVAS_POINTER`
  holds `ms,x,y,buttons,inside;…`"; `POINTER_INSIDE` "1 while the pointer is over the
  surface"; `POINTER_BUTTONS` "bit 0 left, bit 1 middle, bit 2 right"; "A point off the
  surface is published as outside, not dropped."
- `mfb spec tooling debug-report` (the `--debug` affordances).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. One `--debug`
`--app` program presenting a single `canvas::AutoPaint` over a 200×80 rectangle at
(100, 100) (hover and pressed paints in use), then `os::sleep(1500)`; run with
`MFB_HEADLESS=1 MFB_CANVAS_SYNC=1 MFB_CANVAS_STATS=stats.txt MFB_CANVAS_POINTER=…`, reading
`pointer=` and `auto=` from the stats line:

| `MFB_CANVAS_POINTER` | observed | expected |
| --- | --- | --- |
| `0,150,120,0,1` | `pointer=150,120,0,1 auto=3` | same (contrast) |
| `0,-30,120,0,1` | `pointer=30,120,0,1 auto=0` | `pointer=-30,120,0,1 auto=0` |
| `0,-5,-5,0,1` | `pointer=5,5,0,1` | `pointer=-5,-5,0,1` |
| `0,150,120;500,10,10,0,1` | `pointer=150,120,500,10 auto=4` | the script rejected |
| `0,150.5,120.7,0,1` | `pointer=150,5,120,7` | the script rejected |

## Root Cause

`src/codegen/builtins/canvas/helper_render/render_loop.rs:POINTER_SCRIPT_DEBUG`,
`__canvas_pointerNumbers`: `IF b >= 48 AND b <= 57 THEN … ELSEIF open THEN <end number>` —
no sign, no entry boundary. `__canvas_pointerScript` then indexes the flat list by
`__CANVAS_POINTER_NEXT * 5`.

## Goal

- The table's Expected column holds; every existing script in tests/canvas/rt_canvas_pointer.rs
  and rt_canvas_autopaint.rs reads as before.

### Non-goals (must NOT change)

- A normal (non-`--debug`) build still has neither the reader nor the writer call.

## Blast Radius

- `__canvas_pointerNumbers` — the only reader; fixed here.
- `MFB_CANVAS_POINTER_X` / `_Y` (GTK, Windows): separate readers; not checked.
