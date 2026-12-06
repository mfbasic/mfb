# App-Mode Terminal Backend

The GUI rendering of the `term::` TUI: a fixed character grid painted on a native
drawing surface that is swapped in as the window content view while TUI mode is
active. This documents the cell model, the grid-state memory layout, the
content-view swap, and how the GUI `term::` helpers keep the **same** term-state
global that the console backend uses, so `term::isOn` and auto-restore read the
same flag everywhere. **The inactive no-op gate is uniform, and it is the shared
`active` slot that every backend tests** — never a surface handle. The
distinction is normative because the two are not the same lifetime: `term::off`
clears the `active` slot but deliberately leaves the Windows surfaces live
(a program may leave `Console` for `Canvas` and come back), so a body gated on
the handle still runs after `term::off`. That was the Windows shape until
bug-541; the memDC test remains, but as the "was a surface ever built" guard it
always was, with the mode gate in front of it. `term::off` is itself gated on
every backend, so a redundant `term::off` schedules nothing.
[[src/codegen/term/core/term/mod.rs:emit_gate_inactive]]
[[src/target/macos_aarch64/app/app_io.rs:emit_term_active_gate]]
[[src/target/linux_gtk/app_io.rs:emit_gtk_term_active_gate]]
[[src/target/win_x86_64/app/mod.rs:emit_win_term_active_gate]] Per-function semantics (`term::on`,
`term::moveTo`, …) are owned by `mfb man`; this topic is the rendering/cell-model
contract a reimplementer rebuilds against.

Three independent app backends exist: AppKit `TermView : NSView` (macOS), a GTK4
`GtkDrawingArea` + Cairo surface (Linux), and a pair of GDI off-screen memory DCs
(Windows). All three share the *console* term-state global and the packed-RGB
colour convention, but their per-surface storage differs: a heap `TermCell[]` on
macOS, parallel static arrays on Linux, and **no cell grid at all** on Windows,
which draws pixels. All three keep the same ownership: the drawing calls change a
back surface, the paint reads a front surface, and the present (`term::sync`,
`io::flush`) is the one point where the back is copied to the front. All three are
described below; divergences are flagged.

**Positioned-drawing coverage is not uniform across the three**, and the gaps are
normative, not incidental — a reimplementer must know which member each backend
actually serves:

| Member | console (all platforms) | macOS app | Linux GTK app | Windows app |
|--------|-------------------------|-----------|---------------|-------------|
| `moveTo`, `clear`, `sync`, colour/attr/cursor | yes | yes | yes | yes |
| `terminalSize` | live terminal size | live view size | live view size | live client size (`WM_SIZE`) |
| `didResize` | latches a terminal resize | latches a view resize | latches a view resize | reports a client resize (counter pair) |
| `drawHLine`, `drawVLine` | yes, per `LineStyle` | yes, per `LineStyle` | yes, per `LineStyle` | yes, per `LineStyle` |
| `drawBox` | yes, per `LineStyle` | yes, per `LineStyle` | yes, per `LineStyle` | yes, per `LineStyle` |
| `fillRect` | yes, per `FillStyle` | yes, per `FillStyle` | yes, per `FillStyle` | yes, per `FillStyle` |
| `drawText`, `drawGlyph` | yes | yes | yes | yes |

The Linux column read "**no**" until bug-539. Returning `None` from the app
dispatcher means "keep this call on the console emitter", which is right for the
pure readers and a **trap for a writer**: every console drawing emitter opens by
loading the console shadow-grid header out of term-state slot 48, and the only
writer of that slot is the *console* `term::on`, which a GTK app build never runs.
All six therefore took their inactive branch on the first instruction and returned
`OK` having drawn nothing. Each now has its own GTK arm calling a worker-side
helper that stamps the cell arrays directly.
[[src/target/linux_gtk/app_io.rs:emit_app_term_helper]]
[[src/target/linux_gtk/term_draw.rs:emit_term_stamp_helper]]
[[src/target/win_x86_64/app/mod.rs:emit_term_draw_box]]

The Windows column read "**fixed 80x25**" and "**always `FALSE`**" on the
`terminalSize`/`didResize` rows until bug-540 WIN-02/WIN-03: the size was two
compile-time constants and `didResize` fell through to the console body, whose
arena flag nothing on Windows latches. See "Windows: GDI memDC (back and front)" below.

The Windows column read "draws, **style ignored**" on those three rows until
bug-540: the bodies wrote the glyph as a literal (`9472`, `9474`, the four Light
corners, and a space for every fill), so the `LineStyle`/`FillStyle` ordinal
arrived in `ARG[0]` and was never read. All four backends now index the same
`TERM_*_CODEPOINTS` tables by that ordinal — which is also where the dash/dot
corner fallback lives, since Unicode has no dashed corner glyph.
[[src/target/win_x86_64/app/mod.rs:emit_win_select_codepoint]]
[[src/codegen/error/constants/error_constants.rs:TERM_CORNER_TL_CODEPOINTS]]

**`term::on` resets the shared term-state on every backend** — `active`,
`fg`, `bg`, `bold`, `underline`, `cursorVisible` and the pending-resize flag —
so entering TUI mode always starts from the documented defaults. The Windows body
reset only the first three until bug-540, which made bold, underline and a hidden
cursor survive a `term::off` + `term::on` there and nowhere else.

**Every backend draws the cursor while `term::showCursor` is in effect.** The
console emits `ESC[?25h`/`ESC[?25l` from the flag on present; Linux GTK
(`emit_term_cell_rect`), macOS (`drawRect:`) and Windows (`WM_PAINT`) paint a
2-pixel white bar along the bottom of the cursor cell, over the presented grid and
never into it. Windows cannot read term-state from its WndProc (a C callback with
no arena-state register), so `term::on` and the two setters mirror the flag into
the `_mfb_winapp_tui_cursor_vis` global the paint reads. Before bug-730 the macOS
and Windows backends stored the flag and drew nothing.
[[src/target/macos_aarch64/app/term_view.rs:emit_fill_cursor_bar]]
[[src/target/win_x86_64/app/mod.rs:emit_term_cursor_visible]]

**The console's saved cooked termios is NOT reset by a re-entered `term::on`.**
The first `term::on` saves the tty's line discipline into the term-state region and
sets the raw-active flag; a later `term::on` finds the flag set and skips the save
and the raw configuration, so `term::off` always restores the discipline from
before the *first* `term::on`. Before bug-728 the second call saved the raw
discipline over the cooked one, and the program exited with the user's terminal in
single-key, no-echo mode. [[src/codegen/term/core/term/screen_mode.rs:emit_on]]

### Stop and continue (console, bug-1786)

A console POSIX program with `term::` state gives the terminal back around a job
stop. Its entry catches `SIGTSTP` (unless inherited ignored) and `SIGCONT`
(`./mfb spec memory program-startup`); app mode and Windows have neither.
`SIGHUP`, `SIGINT`, `SIGQUIT` and `SIGTERM` need nothing here: they end the
program through `_mfb_shutdown`, which runs `term::off`.

The stop handler, on the interrupted thread:

1. suspends the terminal half of `term::on`, in `term::off`'s order, without
   presenting or freeing anything: mouse reporting off if on; and while TUI mode is
   active, the current `termios` read into the job-control block and the saved
   cooked one restored (if the raw-active flag is set), the keyboard-protocol flags
   popped if pushed, and the leave-screen sequence written;
2. sets `SIGTSTP` to `SIG_DFL`, unblocks it (`pthread_sigmask`) and raises it, so
   the process stops there and the shell sees an ordinary `SIGTSTP` stop (a stop
   the kernel discards, in an orphaned process group, falls straight through);
3. reinstalls itself and resumes: the `termios` read at the suspend put back
   first (a program continued in the background stops there with `SIGTTOU`,
   before writing on the shell's screen), the enter-screen sequence (and
   `ESC[?25l` if the cursor was hidden), the grid's `dirty` word set so the next
   `term::sync` repaints every cell, the keyboard flags pushed if the suspend popped
   them, and mouse reporting on if the mode word asks for it.

The `SIGCONT` handler returns at once when it ends a stop the stop handler is
running; otherwise (`SIGSTOP`, which nothing catches) it re-establishes the modes
the term state asks for: the raw `termios` if the raw-active flag is set, the
enter-screen sequence, the repaint mark and mouse reporting — never the keyboard
flags, which were never popped.

`io::readLine`/`io::input` under TUI mode mark their line-mode window in the
job-control block; inside it neither handler pops, pushes or writes what the window
has withdrawn, and the resume after a suspend restores the line-mode `termios` the
suspend read. Both handlers save and restore `errno`; the blocking calls they can
interrupt (`poll`, `nanosleep`) already retry `EINTR`. The block is the
process-global `_mfb_term_job_control`; the term state is reached through the main
arena's global. [[src/codegen/term/core/term/job_control.rs:lower_term_stop_handler]]
[[src/codegen/term/core/term/job_control.rs:lower_term_continue_handler]]
[[src/codegen/term/core/term/job_control.rs:emit_line_window_mark]]

`term::setForeground`/`setBackground` take a `color::Color` and
`term::getForeground`/`getBackground` return one. **The term-state slot itself is
unchanged**: it stays the packed `0xBBGGRR` the emitters have always written, which
is deliberately the *opposite* byte order from `color::toPacked`'s `0xAARRGGBB`.
The slot is private to these emitters and never observed by a program, so unifying
the two orders would churn the ANSI path for no visible gain. **A terminal cell has
no alpha channel**: the setters read only the colour channels and ignore
`alpha`, and the getters always report `alpha` `255`.

## Coordinate convention (row before column)

The `term::` surface is addressed **only** in whole character cells. There are no
pixel coordinates and no `x`/`y` axes anywhere in the package: a position is a
**row** and a **column**, both zero-based from the top-left, so `(0, 0)` is the
home cell, the last valid row is `rows-1`, and the last valid column is
`columns-1` (`term::terminalSize` reports both).

**Every `term::` position is written row first, then column**, without exception.
Members that name a run give its start point row-first and then the far end of the
run; members that name a region give two opposite corners, each row-first. Because
the `abi_function` wrapper binds parameters to the incoming ABI argument registers
in declaration order, this table is also the normative register contract every
backend emitter reads:

| Member | `ARG[0]` | `ARG[1]` | `ARG[2]` | `ARG[3]` | `ARG[4]` |
|--------|----------|----------|----------|----------|----------|
| `term::moveTo` | row | column | — | — | — |
| `term::drawText` | row | column | text (`String`) | — | — |
| `term::drawGlyph` | row | column | code point | — | — |
| `term::drawHLine` | `LineStyle` ordinal | row | columnA | columnB | — |
| `term::drawVLine` | `LineStyle` ordinal | rowA | column | rowB | — |
| `term::drawBox` | `LineStyle` ordinal | rowA | columnA | rowB | columnB |
| `term::fillRect` | `FillStyle` ordinal | rowA | columnA | rowB | columnB |

The two line members share one emitter parameterised by orientation, so each
backend selects the fixed coordinate's register from that flag: `ARG[1]` for the
horizontal form, `ARG[2]` for the vertical one. Span endpoints and corner points
may be given in either order — the emitters normalise them.
[[src/codegen/term/core/term/draw.rs:emit_draw_line]] [[src/target/macos_aarch64/app/app_io.rs:emit_app_draw_line]] [[src/target/win_x86_64/app/mod.rs:emit_term_draw_line]]

Out-of-range coordinates never raise: `term::moveTo` **clamps** both coordinates
at both ends; `drawHLine`/`drawVLine`/`drawBox`/`fillRect` **clamp the span or
region** and draw whatever part is on the grid; `drawText` clips a run at the left
and right edges and draws nothing when its row is off the grid; `drawGlyph` is
bounds-checked, not clamped, and draws nothing for an off-grid cell.

The per-backend scratch slots that carry these coordinates to a main-thread
worker keep their historical `X`/`Y` spellings (`TV_BOX_X1`, `TV_TEXT_Y`, …): `X`
is always a **column** and `Y` always a **row**. They are private to the emitters
and never observed by a program.

## Shared term-state global (console-uniform)

The GUI setters write the same per-program TUI slots the console backend reads.
These live in the program-entry frame just past the program globals/`LINK` slots,
reached off the pinned arena-state register — `ARENA_STATE_REGISTER`, which is
`x19` on AArch64, `r15` on x86-64 and `s11` on riscv64 — at
`term_state_offset + field`.
Eight `u64` slots, zero-initialized (the inert TUI-off default). [[src/codegen/error/constants/error_constants.rs:TERM_STATE_ACTIVE_OFFSET]]

| Field | Offset | Meaning |
|-------|--------|---------|
| active | 0 | 1 while `term::on`; gates no-ops and auto-restore |
| fg | 8 | packed `r \| g<<8 \| b<<16` foreground (default 16777215 = white) |
| bg | 16 | packed background (default 0 = black) |
| bold | 24 | bold flag |
| underline | 32 | underline flag |
| cursorVisible | 40 | cursor-visible flag |
| gridHeader | 48 | console shadow-grid header pointer (0 while off) |
| didResize | 56 | cached "terminal was resized" flag; latched on a genuine size change (CLI reflow), read-and-cleared by `term::didResize` |

The GUI `term::on`/`off`/`setForeground`/`setBackground`/`setBold`/
`setUnderline`/`showCursor`/`hideCursor`/`moveTo`/`clear`/`drawHLine`/`drawVLine`/
`drawBox`/`fillRect`/`drawText`/`drawGlyph` helpers update these
exactly as the console backend would, then additionally drive the surface (below).
Pure readers — `term::isOn` and the attribute getters — keep the shared console
implementation; the app dispatcher returns `None` for them so they read the global
the setters maintain. [[src/target/macos_aarch64/app/app_io.rs:emit_app_term_helper]]
`term::didResize` is the exception among readers: because the app resize event is
recorded on the surface's own geometry (the macOS `TVSTATE` struct, the GTK state
global) rather than the arena term-state, each app backend implements its own
`didResize` arm reading that surface flag, while the console/CLI backend reads the
slot-56 flag above. In every case the read clears the flag so it latches until
observed. On Windows, where the resize is recorded on the UI thread and read on
the worker, the "flag" is a counter pair with one writer each (below), and the
read records what it reported. [[src/codegen/term/core/term/mod.rs:emit_did_resize]]
[[src/target/win_x86_64/app/mod.rs:emit_term_did_resize]]

`store_term_state` is the one-line writer; on macOS AArch64 it renders as
`mov x9, #value; str x9, [x19, term_state_offset+field]`, with the pinned register
substituted per architecture. [[src/target/macos_aarch64/app/app_io.rs:store_term_state]]

## Mouse state: one arena region, one process-global word

plan-94-A adds the opt-in mouse surface — `term::enableMouse`/`term::pollMouse`
and their `canvas::` mirrors — whose state is split across two places for two
different reasons.

**The per-arena mouse region** holds the decoded-event ring, its head/tail cursors
and the stdin decoder's partial-sequence buffer. It is a **third**
conditionally-reserved region in the arena-state chain, appended *past* the
`app::` presentation-mode word, and reserved only when the program references
`enableMouse`/`pollMouse`:

```
globals | term state (uses_term) | presentation mode (uses_app) | mouse state (uses_mouse)
```

Appending is load-bearing rather than tidy: every program that does not use mouse
keeps `term_state_offset` and `presentation_mode_offset` at exactly the byte
offsets it had before, so no existing emitter is renumbered. Growing the
`term::` state region instead would have shifted the presentation-mode word for
every program using both packages, and would have left a canvas-only program —
which reserves no `term::` state at all — with nowhere to put its ring. The region
is per-arena (per-thread) because the ring is **worker-local**: only the stdin
decoder running on the owning thread writes it, which is what lets
overwrite-on-full need no atomics.
[[src/codegen/error/constants/error_constants.rs:MOUSE_STATE_RING_PTR_OFFSET]]

**The process-global mouse-mode word** `_mfb_rt_mouse_mode` is the one piece of
mouse state that is *not* per-arena, and it is the exception for a concrete
reason: an app backend's mouse handler runs on the **UI thread**, which has no
arena state at all, so it cannot read the region above. It needs two answers
before it acts — should I emit, and in which unit — and one word carries both:
`0` = off, `1` = cells (`term::` asked), `2` = pixels (`canvas::` asked). Written
by `enableMouse` on the worker, read by every UI-thread handler on every backend.
A full word rather than a byte so a plain 8-byte load/store works everywhere with
no sub-word addressing; no atomics, because there is one writer and the readers
tolerate a one-event-stale answer.
[[src/codegen/error/constants/error_constants.rs:MOUSE_MODE_SYMBOL]]

## The mouse decoder and the read path

plan-94-B decodes mouse input in **console mode**. `term::enableMouse(TRUE)`
writes `\x1b[?1000h\x1b[?1002h\x1b[?1006h`, allocates the ring and sets the mode
word to *cells*; `enableMouse(FALSE)` and `term::off` write the matching reset,
clear the word and free the ring. All three modes are set because they answer
three different questions: 1000 turns reporting on, 1002 adds motion while a
button is held (without it a drag reports only its press and release), and
**1006 is required** — the default encoding biases each coordinate by 32 into one
byte and so cannot express a column past 223, let alone a pixel.
[[src/codegen/term/core/term/mouse.rs:emit_enable_mouse]]

The decoder sits at `emit_stdin_byte_read`, the single function every `io::` read
helper takes its bytes through, and *above* the app-vs-console split — so one
implementation serves the console broadcast log and the window input pipe alike,
which is what lets the app backends inject bytes rather than carry their own
event queues. It is emitted only for a program that uses the mouse members, so a
program that does not keeps its exact prior instruction stream.
[[src/codegen/builtins/io/gen_read_family.rs:emit_stdin_byte_read]]

**Bytes that are not a recognised report reach the program unchanged**, in order
— including a bare `ESC` and sequences like `ESC [ Z`. Deciding that an escape is
*not* a mouse report takes several bytes, and by then the decoder holds bytes the
program is owed but can only return one at a time, so the buffer doubles as a
replay queue with its own cursor. The drain resets the queue the moment it
hands over the last owed byte, so a zero cursor always means "nothing owed".
[[src/codegen/error/constants/error_constants.rs:MOUSE_STATE_DRAIN_POS_OFFSET]]
[[src/codegen/io/mouse/decode.rs:emit_drain_pending]]
A sequence of the report's shape that cannot be read as one is not a recognised
report either, and takes the same path (bug-971): exactly three decimal fields
`b;x;y` are required, each with at least one digit and no larger than the CSI
parameter clamp (1 000 000 000), and both coordinates are 1-based, so a `0` is no
cell or pixel. `ESC [ < 0 ; 5 M`, `ESC [ < 0 ; 0 ; 0 M` and a report with a fourth
field reach the program byte for byte, never as an event at row or column `-1`.
[[src/codegen/io/mouse/decode.rs:emit_parse_decimal]]
[[src/codegen/io/input/mod.rs:CSI_PARAM_MAX]]

**The button code `b` carries four things in one number**: the button in its low two
bits (3: none), Shift 4, Alt 8 and Ctrl 16, motion 32, and the wheel flag 64. The
modifiers are taken out first, into the event's `shift`/`alt`/`ctrl`; the wheel
decision is then made on `b` with the modifier and motion bits cleared, so 64 is
`ScrollUp` and 65 `ScrollDown` whatever was held — a Ctrl+wheel (80), a Shift+wheel
(68), an Alt+wheel down (73) — with `button` None (bug-1908). Only after that is the
low pair read as a button, and motion and the terminator decide Move, Drag, Down or Up.
`term::pollMouse` and `canvas::pollMouse` share this decoder.
[[src/codegen/io/mouse/decode.rs:emit_parse_and_enqueue]]

**A held prefix is settled by silence or by end of input** (bug-669). Only the
*next* byte can show that an `ESC` is not a report, and the Esc key sends no next
byte. So while a prefix is held with nothing owed, the read path waits at most
`ESCAPE_DELAY_MS` (25 ms) for more input. The wait checks the broadcast log first
in console mode, then `poll(fd 0)`, and retries on `EINTR`. If nothing arrives,
the prefix is released: its bytes become owed and are handed back in order. A
read that reaches EOF with a prefix held releases it the same way, and the EOF is
returned by the next read. Terminals write a report in one burst, so its tail is
never 25 ms behind its `ESC`. This is the same trade curses makes with
`ESCDELAY`, and the only place a mouse program's read waits longer than it
asked. On macOS and Linux every mouse member therefore imports `poll`; Windows
`io::` reads already import the wait's primitives.
[[src/codegen/io/mouse/decode.rs:ESCAPE_DELAY_MS]]
[[src/codegen/io/input/mod.rs:INPUT_DELAY_MS]]
[[src/codegen/builtins/io/gen_read_family.rs:emit_pump_escape_wait]]

**`pollMouse` decodes the input already waiting itself** (bug-1015). The decoder
runs only on the source read, so before it dequeues, every `pollMouse`
(`term::pollMouse` and `canvas::pollMouseRaw`, both through the ring's
`emit_dequeue`) runs that same read — the same pump, the same wait — with a
deadline of "now", until nothing more is ready. Reports are decoded into the
ring; every other byte the pump delivers is appended to the input buffer, in
order, so the next `io` read takes it unchanged (room is checked before each
read, so a full buffer stops the drain without dropping a byte). A program that
polls the mouse is a stdin reader for the decision that subscribes the main
thread and reserves the input buffer (`program_reads_mouse`, bug-1099), so a
console program with no `io` reader still decodes its reports and holds its
keystrokes in the buffer. It is skipped while mouse reporting is off. End of input, a read error or an unsubscribed thread just end the
drain; the next `io` read meets them itself. Without this, a program that polled
the mouse and never read keys decoded nothing on every backend: the window's
reports sat unread in its input pipe.
[[src/codegen/builtins/io/gen_read_family.rs:emit_decode_pending_input]]
[[src/codegen/io/mouse/ring.rs:emit_dequeue]]
[[src/codegen/io/input/mod.rs:program_reads_mouse]]

Decoded events go into a 64-slot per-thread ring, each stamped with a monotonic
reading. It **overwrites oldest-first when full**, and `pollMouse` **skips
anything older than 100 ms**. Both rules say the same thing from opposite ends: a
program that stalls gets what the user is doing now, not a replay of what they
did while it was busy.
[[src/codegen/error/constants/error_constants.rs:MOUSE_EVENT_TTL_NANOS]]

### Broadcast (per-subscriber) semantics

Console stdin is a broadcast log: every subscribed thread sees the same bytes
(`thread::openStdIn`; main subscribes at entry). Mouse decoding rides that per
thread, so **each subscribed, mouse-enabled thread decodes the same reports
independently and gets its own copy of the events** — polling on one thread does
not consume them from another.

The ring lives in the thread's own arena, which is what makes this true by
construction rather than by policy, and it has a corollary worth stating plainly:
a thread that never called `thread::openStdIn` reads no stdin bytes, so it
decodes nothing and its `pollMouse` reports `MouseKind.None` forever. The
existing `ErrInvalidContext` trap on an unsubscribed read is unchanged.

### Read-path interactions

- **A timed read stays honest.** A read with a timeout (`timeoutMs = 0` to
  ask "is a key there?") returns a key only when there is one, and with mouse on
  "bytes are ready" no longer implies "a key is ready" — the pending bytes may be
  a report the decoder swallows whole. The pump wraps the reader's one source
  read: bytes the decoder already owes are handed over before the deadline wait
  (neither the log nor the OS can see them), and a swallowed report sends the
  read back to wait again, still bounded by the same deadline.
  [[src/codegen/io/input/reader.rs:emit_engine]]
  [[src/codegen/builtins/io/gen_read_family.rs:emit_stdin_byte_read]]
- **The read loops back above the drain.** A reader returns to its source read
  for every byte it needs, and that loop head sits above the pump's owed-byte
  drain, so each byte takes owed bytes before a new one. With the head below the
  drain (before bug-699) a flushed `ESC x` was overtaken by the next fresh byte,
  which re-entered the decoder mid-flush and came back as another `ESC`:
  `a ESC x b` read as `a ESC ESC ESC`.
  [[src/codegen/builtins/io/gen_read_family.rs:emit_stdin_byte_read]]
- **`io::input`/`io::readLine` suspend tracking.** They restore the saved cooked
  line discipline for their read, which re-enables echo; a report arriving in that
  window would be echoed onto the screen as visible garbage. Tracking is therefore
  withdrawn before the restore and re-established after the raw termios returns.
  Mouse events are lost for the duration, which is correct: a program asking for a
  typed line is not tracking the mouse.
  [[src/codegen/term/core/term/mouse.rs:emit_mouse_tracking_window]]
- **The frame around a cooked read** (bug-1784). Under TUI mode `io::input`'s prompt
  takes `io::write`'s gate (`TERM_STATE_ACTIVE`): it is stamped into the grid at the
  term cursor (`emit_grid_write`) and presented through the `term::sync` helper
  `_mfb_rt_term_term_sync` before the read, so it is on screen at the term cursor and
  the terminal's cursor sits after it for the echo; a failed present is the read's
  result. After the read (either reader, every exit) the grid's `dirty` word is set
  (`emit_grid_mark_dirty`, the word `term::on` and a resize set), because the echo and
  its Return reached the screen without the grid: the next present repaints every
  cell instead of diffing against a baseline that no longer describes the screen.
  [[src/codegen/builtins/io/gen_read_line_family.rs:lower_read_line_family]]
  [[src/codegen/term/grid/term_grid/mod.rs:emit_grid_mark_dirty]]

### App mode

In an `--app` build `term::enableMouse` writes **no** terminal escapes — stdout is
the window's transcript, where they would be displayed rather than interpreted —
but still sets the mode word, which is what each backend's UI-thread handler
reads. Both `term::` mouse members carry the `Console` presentation-mode gate, so
`term::pollMouse` in `Mode.Canvas` raises the trappable `ErrWrongMode` rather than
reporting cell coordinates for a surface that has no cells; `canvas::pollMouse` is
`Canvas`-gated for the mirror-image reason. The per-backend handlers that feed the
decoder are plan-94-C (macOS), D (GTK) and E (Windows).
[[src/codegen/builtins/term/gen_shared.rs:lower_term_helper]]

Each handler is entered by the toolkit through the platform C ABI — an
Objective-C IMP called from `-[NSWindow sendEvent:]`, a GTK signal callback
called from GLib's closure marshaller, the Win32 window procedure — so it hands
every callee-saved register back exactly as it found it, on every exit: an event
dropped at the mode gate, a point off the surface, a wheel event with no vertical
delta, and a delivered report alike. The macOS IMPs park `x19` (the one they
write) and the GTK handlers park `x19`–`x22` (`rbp` on x86-64, which the x86 wrap
bracket does not cover) in their frames and reload them at the single exit label.
The callers keep their own state there across the call: GLib holds a pointer in
`x19`, and AppKit releases what it kept in `x19` after the dispatch, so a changed
register crashes the app on the first such event (bug-982, bug-993).
`tests/runtime/rt_foreign_entry_callee_saved.rs` checks this for every
OS-entered function in each target's `-ncode` dump.
[[src/target/macos_aarch64/app/mouse_view.rs:emit_mouse_imp]]
[[src/target/linux_gtk/mouse.rs:emit_mouse_handler]]

The GTK cell surface converts the window point by dividing by the cell metrics,
which the term area stores as integer pixels; the handler converts them to
doubles before dividing.
[[src/target/linux_gtk/mouse.rs:emit_translate_and_convert]]

### Testing without a mouse

`MFB_MOUSE_INJECT` carries raw SGR bytes that `enableMouse(TRUE)` feeds through
the decoder. It is a test affordance, in the same spirit as `MFB_WINAPP_INPUT`, read
by every build on a POSIX target (`./mfb spec tooling debug-report`):
it exercises the real parser rather than bypassing it, which is what makes the
decoder and the ring provable on a machine with no mouse and over ssh.
[[src/codegen/error/constants/error_constants.rs:MOUSE_INJECT_ENV]]

## Retained double-buffered surface + mandatory present

While TUI mode is on, `term::` is a **retained, double-buffered** surface with one
programming model across the console and app backends. Drawing calls —
`io::print`/`io::write` and `term::moveTo`/`setForeground`/`setBackground`/
`setBold`/`setUnderline`/`clear`/`showCursor`/`hideCursor`/`drawHLine`/`drawVLine`/
`drawBox`/`fillRect` — do **not** touch the
terminal; each mutates an in-memory **cell grid** plus a **shadow cursor** and a
**current-attribute set**. `term::drawHLine`/`drawVLine` stamp a box-drawing glyph
(chosen by the `LineStyle` enum) across a clamped run of cells with the current
attributes without moving the shadow cursor; `term::drawBox` draws the four edges
(each a run) then overwrites the four corner cells, dash/dot styles reusing the
Light or Heavy corners; `term::fillRect` fills every cell of a clamped rectangle
with a block/shade glyph (the `FillStyle` enum) — one run per row.
`term::drawText` stamps a string at an absolute cell (one grid position per
grapheme cluster, a double-width cluster taking two columns and being dropped
rather than split when only one column remains, clipped to the row, cursor
unmoved) and `term::drawGlyph` stamps a single scalar by code
point. `term::drawText` also has an `AttributedString` overload (a source companion,
`term_astrings_bridge.mfb`, injected only when a program imports both `term` and
`astrings`): it draws maximal same-style runs through the `String` helper above,
applying the per-scalar **bold**, **underline**, **foreground** and **background**
the value carries (the four the cell model can represent) and ignoring every other
attribute (italic/strike/overline/font/size). The ambient bold/underline/fg/bg is
the base of every run: a flag is drawn when the pen **or** a covering span carries
it (there is no span that turns one off), a colour is the span's when one sets it
and the pen's otherwise. It restores the ambient four afterwards, and it needs no
new backend code.

`term::measureText` is the query counterpart to `drawText`: it returns the
number of grid columns the text occupies without changing any cell, cursor,
attribute, or presented frame. It accepts `String`, or `AttributedString` when
`astrings` is imported; attributes do not affect the answer. It sums the widths
the shared cell-cluster function (below, "Cell clusters") gives each cluster in
turn — the function every grid placement uses, so the two cannot disagree. The public ABI function first enforces `app::Mode.Console`, then
requires an active terminal, raising `ErrWrongMode` before `ErrUnsupported` when
both conditions are false. Compiler-internal ungated measurement and raw scalar
width operations serve string padding without granting user source a way around
those gates. [[src/codegen/builtins/term/func_measure_text.rs:measure_text_of]]
[[src/codegen/builtins/term/func_measure_text.rs:lower_measure_text]]
[[src/codegen/builtins/term/helper_astrings_bridge.rs:BODY]]
[[src/resolver/resolution/types.rs:resolve_package_qualified_name]]

A single builtin, **`term::sync()`**, is the *only*
operation that presents a frame: on the console it diffs the just-drawn back buffer
against the last-presented front buffer and writes only the changed cells (minimal
cursor moves + coalesced SGR runs + glyphs); in app mode it coalesces the frame
into one surface redraw. `term::off` performs a final `term::sync` before restoring
the user's screen, so the last drawn frame is always shown. **A program that draws
without a following `term::sync()` displays nothing** — the mandatory-present
contract. `term::sync` is a clean no-op while TUI mode is off.

### Shared cell model

A **cell** is the union of what both backends store: `glyph` (u32 unichar; 0 or
32/space = blank), `fg` and `bg` (packed `r | g<<8 | b<<16`), `bold`, and
`underline`. The **shadow cursor** `(row, col)` is zero-based from the top-left;
the **current-attribute set** is exactly the existing fg/bg/bold/underline term-
state slots (offsets 8/16/24/32) — reused, not duplicated. `moveTo` sets the
cursor (clamped at BOTH ends on every backend — `0 ..= rows-1` and
`0 ..= columns-1` — so it can never leave the grid); writing a glyph
stamps the cell at the cursor with the current attributes, advances the cursor,
wraps at the right edge, and scrolls at the bottom. Writing never emits — it only
mutates cells. The macOS `TermCell` (16 B) already has this shape; GTK packs the
same fields into its parallel arrays. Byte layout is per-backend; the *semantics*
are shared.

Plan-70 added a **display width** to every cell: 0/1/2, stored at the pad byte
(macOS `TermCell` offset 14, `CELL_WIDTH_OFFSET`; GTK packs it into the fg word's
free bits 27–28; Windows draws pixels with no cell, so it recomputes width
per glyph). A **wide (width-2) grapheme** occupies its primary cell plus a
**`WIDE_TRAIL` sentinel** in the next cell (`0xFFFFFFFF` in the glyph/char word),
and **wraps** to the next row rather than straddling the right edge. A
**multi-scalar grapheme cluster** — combining marks, ZWJ emoji — that exceeds the
inline glyph field is stored in a per-cell **EGC pool** (a fixed 64-byte slot per
cell, lifecycle-free; the cell's glyph field holds a pooled tag); the renderer
rebuilds the whole cluster from the pool so it composes as one glyph. Width comes
from the utf8proc `charwidth` field (`(flags>>4)&3`, see
`01_tables-and-algorithms.md`).

### Cell clusters (bug-1117)

Which bytes make one cell and how many columns it takes is decided in **one
place** for every target: `_mfb_rt_cell_cluster(ptr, bytesLeft)`, a pure runtime
function (no I/O, no allocation, no arena state, so an app's UI thread may call it).
`term::measureText` (and the string padding built on it), the console grid writer
behind `io::write`/`io::print`, the console `drawText`/`drawGlyph`, and the macOS,
GTK and Windows writers and positioned draws all call it; none keeps a width table
read or a cluster rule of its own. It returns, packed in the MFB result register,
the cluster's UTF-8 byte length (bits 0–15), its column width (bits 16–23) and its
UTF-16 unit count (bits 32–47, what the macOS and Windows walks advance their
UTF-16 index by).

- **The cluster** is a base scalar plus each following scalar with no UAX #29
  grapheme boundary before it (the shared segmentation, `01_tables-and-algorithms.md`),
  except that a byte below U+0020 never joins one — every surface draws a control
  character as its own column, so CR LF are two cells — and a cluster stops before
  the scalar that would take it past 64 bytes (`CLUSTER_MAX_BYTES`, the console
  pool slot); the rest starts the next cell.
- **The width** is that of the first scalar with a non-zero `charwidth`, or 1 when
  every scalar is zero-width. A pair of regional indicators joined by GB12/GB13 (a
  flag) is one two-column glyph in a terminal though each indicator's own
  `charwidth` is 1, so the pair is 2; a lone indicator keeps 1. An **emoji
  presentation sequence** — a base scalar with the Unicode `Emoji` property (the
  property table's `EMOJI` flag) whose first following scalar in the cluster is
  U+FE0F — is drawn as an emoji, so it is 2 although the base's own `charwidth` is
  1 (`U+2764 U+FE0F`, `U+263A U+FE0F`, and `1 U+FE0F`, which starts a keycap
  `1 U+FE0F U+20E3`). The selector must follow the base immediately: a base alone,
  U+FE0E, a base then a mark then U+FE0F, and a base without the `Emoji` property
  (`e U+FE0F`) keep the first-scalar rule. No scalar is listed in the emitter; the
  rule reads the flag.
  [[src/codegen/string/unicode_props/free_mirrors.rs:emit_read_emoji_flag_free]]

A surface whose own storage is smaller than the cluster keeps what fits and still
gives the cell the cluster's width: GTK's 32-byte pool slot keeps the longest
whole-scalar prefix of a longer cluster. Because the function reads the property
trie, every build that calls it embeds the base trie (`stage1`/`stage2`/`properties`),
Windows `--app` builds included.
[[src/codegen/term/cluster.rs:lower_cell_cluster_helper]]
[[src/codegen/term/cluster.rs:CLUSTER_MAX_BYTES]]
[[src/codegen/engine/builder/module_finish.rs:lower_relocation_gated_helpers]]

### Console shadow-grid header block

The console has no view to hold a grid, so `term::on` allocates one arena block
(`ARENA_ALLOC_SYMBOL`) sized to `term::terminalSize()` and stores its base pointer
in term-state slot **48** (0 while TUI mode is off). Layout:

```text
offset            field
  0   rows       u64
  8   cols       u64
 16   cursorRow  u64
 24   cursorCol  u64
 32   dirty      u64   (1 forces a full repaint: first present after on/resize,
                       a line read, a stop; the present takes it as it starts)
 40   back cells   rows*cols * 16   (the frame being drawn)
 ...  front cells  rows*cols * 16   (the last presented frame)
 ...  out buffer   rows*cols * 72 + 64   (escape-stream scratch + trailer slack)
 ...  pool         rows*cols * 64   (multi-scalar clusters of the back cells)
 ...  front pool   rows*cols * 64   (the clusters the front cells last presented)
```

A **cell is 16 bytes**, and the **out buffer dominates the block**: at 72 bytes
per cell it is larger than back and front combined, so an allocation sized from
back+front alone undershoots by more than half. The 72 is the worst-case escape
byte count for one changed cell, counted from the sequences this backend actually
emits (bug-313 raised it from 64, which was the exact worst case with zero margin
and only for coordinates below 1000). The trailing 64 bytes are reserved past the
exact `rows*cols*72` so the fixed trailing reset/CUP/cursor sequence still has
headroom on a near-saturating repaint.
[[src/codegen/term/grid/term_grid/mod.rs:OUTBUF_PER_CELL]] [[src/codegen/term/grid/term_grid/mod.rs:TRAILER_SLACK]]

Plan-70-B added a per-cell **EGC pool** (`POOL_BYTES_PER_CELL` = 64) as an
additional region in the arena block (past back/front/out-buffer; slot =
`pool_base + cellidx*POOL_BYTES_PER_CELL`), holding the multi-scalar cluster of a
pooled cell. The out buffer grew to `OUTBUF_PER_CELL` = 136 bytes/cell (was 72)
to carry the multi-byte UTF-8 of wide/pooled clusters in the escape stream. The
cell stays 16 bytes with a width byte at offset 14 (`C_WIDTH`).
[[src/codegen/term/grid/term_grid/mod.rs:POOL_BYTES_PER_CELL]]

The pool slot is outside the 16 bytes the present diffs, so the block carries a
second copy of the pool, the **front pool**, holding the cluster bytes each pooled
cell was last presented with (`GRID_BYTES_PER_CELL` is the whole per-cell size;
bug-1801). The diff writes a pooled cell exactly when its 16 bytes differ from the
front cell's, or — they being equal, and so the same cluster length — its cluster
bytes differ from the front pool's; writing it copies the cluster into the front
pool. A repaint that puts the same cluster back, in whatever order the writers,
a `term::clear` or a scroll got there, writes nothing; a changed cluster is
written whatever tag and attributes it has. No pool writer has to know about the
presenter.
[[src/codegen/term/grid/term_grid/mod.rs:GRID_BYTES_PER_CELL]]
[[src/codegen/term/grid/term_grid/present.rs:emit_grid_present]]

`term::off` runs the final present, frees the block, and zeroes slot 48;
`_mfb_shutdown` frees it if `off` was skipped. A `term::on` while TUI mode is
already on allocates the new block (sized to the terminal as it is now) first and
then frees the one slot 48 held, so a failed allocation leaves the running grid in
place and N `on` calls followed by one `off` leave no grid behind.
[[src/codegen/term/grid/term_grid/mod.rs:emit_grid_free_previous]] On a terminal resize between frames
the present reallocs the block, latches the slot-56 `didResize` flag (for
`term::didResize`), and forces a full repaint (`life` re-queries the
size each loop). Slot 56 stays reserved. The console grid writer + diff presenter
are emitted as neutral `abi::` codegen, so one implementation is
shared across aarch64/x86/riscv and stays byte-deterministic.

## macOS: `TermView : NSView`

### Class synthesis

The `_main` bootstrap synthesizes `TermView` at runtime via
`objc_allocateClassPair(NSView, "TermView", 0)` (zero extra instance bytes — the
grid state is a separate `calloc`'d buffer, attached as an associated object,
because `object_getIndexedIvars` storage is not reliably backed for
runtime-synthesized classes). Twelve methods are added, then
`objc_registerClassPair`. [[src/target/macos_aarch64/app/bootstrap.rs:emit_main_bootstrap]]

| Selector | Type encoding | IMP symbol |
|----------|---------------|------------|
| `drawRect:` | `v@:{CGRect=dddd}` | `_mfb_macapp_term_drawRect` |
| `isFlipped` | `c@:` | `_mfb_macapp_term_isFlipped` |
| `mfbWriteString:` | `v@:@` | `_mfb_macapp_term_writeString` |
| `mfbDrawLine:` | `v@:@` | `_mfb_macapp_term_drawLine` |
| `mfbDrawBox:` | `v@:@` | `_mfb_macapp_term_drawBox` |
| `mfbFillRect:` | `v@:@` | `_mfb_macapp_term_fillRect` |
| `mfbDrawGlyph:` | `v@:@` | `_mfb_macapp_term_drawGlyph` |
| `mfbDrawText:` | `v@:@` | `_mfb_macapp_term_drawText` |
| `acceptsFirstResponder` | `c@:` | `_mfb_macapp_term_acceptsFR` |
| `keyDown:` | `v@:@` | `_mfb_macapp_term_keyDown` |
| `keyUp:` | `v@:@` | `_mfb_macapp_key_up` |
| `mfbClear:` | `v@:@` | `_mfb_macapp_term_clear` |
| `mfbPresent:` | `v@:@` | `_mfb_macapp_term_present` |
| `setFrameSize:` | `v@:{CGSize=dd}` | `_mfb_macapp_term_setFrameSize` |

`isFlipped` returns YES so row 0 is at the top and cell `(row, col)` maps to
`(col*cellW, row*cellH)` in the flipped space. `acceptsFirstResponder` returns
YES so the surface can take keyboard focus while TUI mode is active. Both are
constant `mov x0, #1; ret` stubs. [[src/target/macos_aarch64/app/term_view.rs:emit_term_view_is_flipped]] [[src/target/macos_aarch64/app/term_view.rs:emit_term_accepts_first_responder]]

After registration the bootstrap allocates one instance
(`initWithFrame:NSMakeRect(0,0,900,640)`), sets
`autoresizingMask = NSViewWidthSizable|NSViewHeightSizable`, runs
`_mfb_macapp_term_init` to size + allocate the grid, then stashes the instance on
NSApp under `_mfb_macapp_termview_key` (OBJC_ASSOCIATION_ASSIGN; the alloc +1
keeps it alive). The window, the transcript scroll view, and the transcript text
view are likewise stashed under `_mfb_macapp_window_key`,
`_mfb_macapp_scrollview_key`, and `_mfb_macapp_textview_key`. [[src/target/macos_aarch64/app/bootstrap.rs:emit_main_bootstrap]]

### Grid-state struct (`TVSTATE` associated object)

A `calloc`'d buffer attached to the view via `objc_setAssociatedObject(view,
&TVSTATE_KEY, state, OBJC_ASSOCIATION_ASSIGN)` — a plain C buffer the runtime
never messages. Forty-three 8-byte fields = 344 bytes (`TV_STATE_SIZE`). [[src/target/macos_aarch64/app/term_view.rs:emit_term_init_helper]]

| Field | Offset | Type | Meaning |
|-------|--------|------|---------|
| `TV_CELLS` | 0 | `TermCell*` | heap grid, `rows*cols` cells |
| `TV_ROWS` | 8 | i64 | row count |
| `TV_COLS` | 16 | i64 | column count |
| `TV_CURSOR_ROW` | 24 | i64 | cursor row (0-based) |
| `TV_CURSOR_COL` | 32 | i64 | cursor column (0-based) |
| `TV_CELL_W` | 40 | f64 | cell width in points |
| `TV_CELL_H` | 48 | f64 | cell height in points |
| `TV_CURSOR_VISIBLE` | 56 | i64 | cursor-visible flag — `drawRect:` paints a 2-point white bar at the bottom of the cursor cell after both passes while it is set (bug-730) |
| `TV_CUR_FG` | 64 | u32 | current packed fg applied to written cells (default white) |
| `TV_CUR_BG` | 72 | u32 | current packed bg (default 0 = black) |
| `TV_CUR_BOLD` | 80 | i64 | current bold flag |
| `TV_CUR_UNDERLINE` | 88 | i64 | current underline flag |
| `TV_DRAW_GLYPH` | 96 | u32 | `drawHLine`/`drawVLine` glyph (unichar, resolved by the worker) |
| `TV_DRAW_FIXED` | 104 | i64 | fixed line coordinate, raw (row for `drawHLine`, column for `drawVLine`) |
| `TV_DRAW_LO` | 112 | i64 | span endpoint A (raw, either order) |
| `TV_DRAW_HI` | 120 | i64 | span endpoint B (raw, either order) |
| `TV_DRAW_HORIZ` | 128 | i64 | 1 = horizontal, 0 = vertical |
| `TV_BOX_HG` | 136 | u32 | `drawBox` horizontal edge glyph (unichar) |
| `TV_BOX_VG` | 144 | u32 | `drawBox` vertical edge glyph |
| `TV_BOX_CTL`/`CTR`/`CBL`/`CBR` | 152/160/168/176 | u32 | the four corner glyphs |
| `TV_BOX_X1`/`Y1`/`X2`/`Y2` | 184/192/200/208 | i64 | the two corner points, raw (`X` = column, `Y` = row) |
| `TV_FILL_GLYPH` | 216 | u32 | `fillRect` block/shade glyph (unichar) |
| `TV_FILL_X1`/`Y1`/`X2`/`Y2` | 224/232/240/248 | i64 | `fillRect` corner points, raw (`X` = column, `Y` = row) |
| `TV_GLYPH_G`/`X`/`Y` | 256/264/272 | u32,i64,i64 | `drawGlyph` code point + cell (`X` = column, `Y` = row) |
| `TV_TEXT_X`/`Y` | 280/288 | i64 | `drawText` start cell, `X` = column, `Y` = row (text is the object arg) |
| `TV_POOL` | 296 | `u8*` | TermCell-parallel EGC pool base (heap) |
| `TV_DID_RESIZE` | 304 | i64 | cached "was resized" flag; set by `setFrameSize:` on a genuine change, read-and-cleared by `term::didResize` |
| `TV_FRONT_CELLS` | 312 | `TermCell*` | the last presented grid — the only one `drawRect:` paints (0 until the first present) |
| `TV_FRONT_POOL` | 320 | `u8*` | EGC pool of the last presented grid |
| `TV_FRONT_ROWS` | 328 | i64 | rows of the front grid |
| `TV_FRONT_COLS` | 336 | i64 | columns of the front grid |

The `TV_CUR_*` attribute fields (64..96) are the app-mode mirror of the
term-state global: the GUI setters write **both** the global (for readers) and
this view-local copy (readable from the main-thread write/draw path without
touching the worker's `x19`). f64 fields store the raw IEEE bits via
`str`/`ldr`. The `TV_DRAW_*` fields (96..136) are the scratch the worker parks
`drawHLine`/`drawVLine` parameters in before marshaling `mfbDrawLine:` (below);
only scalars are written from the worker, never the realloc-able `TV_CELLS`
pointer.

### `TermCell` layout (16 bytes, `CELL_SIZE`)

```text
offset  size  field
  0      4    glyph     u32 unichar (0 or 32/space = blank)
  4      4    fg        u32 packed r|g<<8|b<<16
  8      4    bg        u32 packed r|g<<8|b<<16
 12      1    bold      u8
 13      1    underline u8
 14      1    width     u8   display width 0/1/2 (`CELL_WIDTH_OFFSET`, plan-70)
 15      1    (padding)
```

Cell address: `cells + (row*cols + col) * 16` (`lsl #4`). [[src/target/macos_aarch64/app/term_view.rs:emit_term_view_draw_rect]]

### `term_init` — grid sizing

`void _mfb_macapp_term_init(id termView)`, called once from the bootstrap:

1. `state = calloc(1, 96)`.
2. `font = [NSFont userFixedPitchFontOfSize:N]` (the transcript font size).
3. `cellW = [font maximumAdvancement].width`.
4. `cellH = [[[NSLayoutManager alloc] init] defaultLineHeightForFont:font]`.
5. `cols = floor(900 / cellW)`, `rows = floor(640 / cellH)` (900×640 =
   `TERM_VIEW_WIDTH`×`TERM_VIEW_HEIGHT`, the initial frame). cellW/cellH are
   persisted as f64.
6. `cells = calloc(rows*cols, 16)` — zero = a cleared grid (blank glyphs, black
   bg).
7. cursor `(0,0)` (already zero), `TV_CURSOR_VISIBLE = 1`, `TV_CUR_FG = white`;
   bg/bold/underline default to 0.
8. attach `state` via `TVSTATE_KEY`.

The initial size comes from the 900×640 frame; the grid **reflows** on live
window resize via the `setFrameSize:` hook below. [[src/target/macos_aarch64/app/term_view.rs:emit_term_init_helper]]

### `setFrameSize:` — grid resize on window resize

`void setFrameSize:(NSSize newSize)` overrides `NSView`'s so a live window resize
reflows the grid instead of clipping at the init dimensions. It calls
`super setFrameSize:` (via `objc_msgSendSuper`, `struct objc_super{receiver=self,
super_class=NSView}`) to actually resize the view, then recomputes
`cols = floor(w/cellW)`, `rows = floor(h/cellH)` (each clamped `>= 1`) from the
cached `TV_CELL_W`/`TV_CELL_H`. When the geometry is unchanged it returns; otherwise
it `calloc`s a new `TermCell[]`, copies the top-left overlap
(`min(oldRows,newRows) × min(oldCols,newCols)` cells, row-by-row since strides
differ), publishes `TV_CELLS`/`TV_ROWS`/`TV_COLS`, `free`s the old buffer, clamps
the cursor into the new extent, and forces a full `setNeedsDisplay:`.
`term::terminalSize` reads `TV_ROWS`/`TV_COLS`, so a program re-querying its size
(as `life` does) sees the new extent. On a genuine geometry change it also latches
the `TV_DID_RESIZE` flag on `TVSTATE`, which `term::didResize` read-and-clears.
`setFrameSize:` runs on the main thread — the
same thread as `drawRect:` and the marshaled grid writes — so the realloc cannot
tear a concurrent draw. [[src/target/macos_aarch64/app/term_view.rs:emit_term_set_frame_size_helper]]

### `mfbPresent:` — publishing a frame

The surface is double-buffered in app mode as on the console. Every drawing call
edits `TV_CELLS`/`TV_POOL` (the back grid) through its own marshaled main-thread
call, and AppKit may run a display pass between any two of them. So `drawRect:`
never reads that grid. `term::sync` and `io::flush` marshal `mfbPresent:`
(`waitUntilDone:YES`), which runs on the main thread:

1. It copies the back grid into `TV_FRONT_CELLS`, and the pool into
   `TV_FRONT_POOL` when both exist.
2. It reallocates the front pair first if the grid's dimensions changed since the
   last present, and records them in `TV_FRONT_ROWS`/`TV_FRONT_COLS`.
3. It sends `[self setNeedsDisplay:YES]`.

`term::on` presents its cleared grid, so a second TUI session never shows the
last frame of the first. `setFrameSize:` resizes only the back grid; the front
keeps its own dimensions, and `drawRect:` paints the old frame until the next
present. Before the front buffer, `drawRect:` painted the live grid, so a
display pass that landed between a frame's `term::clear` and its redraw could
show it blank or half-drawn.
[[src/target/macos_aarch64/app/term_view.rs:emit_term_present_helper]]

### `drawRect:` — the renderer

`void drawRect:(NSRect dirty)` (self x0, _cmd x1, rect d0..d3). Spills the dirty
rect immediately (the FP arg regs are clobbered by the first call). [[src/target/macos_aarch64/app/term_view.rs:emit_term_view_draw_rect]]

1. Fill the dirty rect black: `[[NSColor blackColor] set]; NSRectFill(rect)`.
2. If no state or no front grid (`TV_FRONT_CELLS`, nothing presented yet), stop
   (clean black surface). Everything below reads the front grid, its dimensions
   and its pool, never the back grid. Then clip to the grid:
   `NSRectClip(0, 0, round(cols*cellW), round(rows*cellH))`, the far edge of the
   last cell as the cell fills round it. Nothing below paints outside the grid, so
   a wide glyph's clipped half in the last column never reaches the slack between
   the grid and the view's edge, which keeps step 1's black (bug-1332).
3. `font = [NSFont fontWithName:@"Menlo-Regular" size:N]`, falling back to
   `userFixedPitchFontOfSize:N` only when Menlo is missing — the same font
   `_mfb_macapp_term_init` sized the cells with. (Drawing in the user fixed-pitch
   font, Monaco, left box-drawing rules dashed: its box and block glyphs are
   shorter than a Menlo row.) Build `attrs = [NSMutableDictionary dictionary]`
   with `NSFontAttributeName = font`.
4. Pre-resolve every selector and attribute key once
   (`colorWithCalibratedRed:green:blue:alpha:`, `set`, `setObject:forKey:`,
   `removeObjectForKey:`, `drawAtPoint:withAttributes:`,
   `stringWithCharacters:length:`, the fg/stroke-width/underline-style keys,
   bold `NSNumber(-3.0)`, underline `NSNumber(1)`), spilling them to the stack —
   so the per-cell loop never calls `sel_registerName` (which would clobber the
   d0..d3 colour-component args).
5. Two passes over every cell `(row, col)`, as a terminal paints: all the fills
   first, then all the glyphs. In a single per-cell sweep, the next row's
   background painted over any glyph that overhangs its cell (a `q` in a
   coloured panel lost its descender). A cell rectangle is filled with its edges
   rounded to whole points, each from its own index (`round(col*cellW)` to
   `round((col+1)*cellW)`), so neighbours share an exact edge. With raw
   fractional edges, a run of fills showed a seam at every column.
   [[src/target/macos_aarch64/app/term_view.rs:emit_fill_current_cell]]
   - pass 0, background: if `cell.bg != 0`, `[bgColor set]` and fill the cell.
   - pass 0, full block: a `U+2588` glyph is filled as the cell rectangle in
     `cell.fg`, not drawn from the font. The font's glyph sits lower than the
     cell and is a hair narrower, so `term::fillRect` panels were striped.
   - pass 1, glyph: skip if glyph is 0 or 32 (space), a wide trail, or a full
     block. Set the fg colour attribute from
     `cell.fg`; set/remove the faux-bold stroke-width attribute
     (`NSStrokeWidthAttributeName = -3.0`, negative = fill-stroke bold) per
     `cell.bold`; set/remove `NSUnderlineStyleAttributeName = 1` per
     `cell.underline`; build `s = [NSString stringWithCharacters:&glyph
     length:1]`; `[s drawAtPoint:(col*cellW, row*cellH) withAttributes:attrs]`.

Colour decode (`emit_color_from_packed`): `r = (p & 255)/255`, `g = ((p>>8) &
255)/255`, `b = ((p>>16) & 255)/255`, alpha 1.0; NSColor class is held in x26 and
the `colorWith…` selector spilled, so no selector lookup clobbers the components. [[src/target/macos_aarch64/app/term_view.rs:emit_color_from_packed]]

### `mfbWriteString:` — grid writer

`void mfbWriteString:(id self, SEL, NSString *str)`. Invoked on the main thread
via `performSelectorOnMainThread:withObject:waitUntilDone:`, so grid mutation is
serialized in program order with the other surface ops. Iterates
`[str characterAtIndex:i]`: [[src/target/macos_aarch64/app/term_view.rs:emit_term_write_string_helper]]

- `\n` (10) → newline, `\r` (13) → carriage return, `\t` (9) → tab handling.
- printable: wrap to col 0 / next row when `cursor_col >= cols`; scroll up when
  `cursor_row >= rows` (then clamp to `rows-1`); write the cell at
  `cells + (row*cols+col)*16` — glyph (u32), fg/bg from `TV_CUR_FG`/`TV_CUR_BG`
  (u32), bold/underline from `TV_CUR_BOLD`/`TV_CUR_UNDERLINE` (u8); advance the
  cursor.
- the writer does **not** request a redraw. Redraw is **present-driven**:
  the surface repaints only on the next `term::sync`/`io::flush`, so a
  program that draws without a following present shows nothing new (mandatory
  present).

### `mfbDrawLine:` — grid line draw

`void mfbDrawLine:(id self, SEL, id)`. The worker side of `term::drawHLine`/
`drawVLine` resolves the `LineStyle` ordinal to a unichar (choosing the
horizontal or vertical glyph at emit time), parks it plus the fixed line and the
two span endpoints in `TV_DRAW_GLYPH`/`TV_DRAW_FIXED`/`TV_DRAW_LO`/`TV_DRAW_HI`/
`TV_DRAW_HORIZ`, then marshals `mfbDrawLine:` on the main thread
(`waitUntilDone:YES`, like `mfbClear:`) so the cell buffer is mutated there. The
IMP reads those fields, picks `fixed`/`span` bounds by `TV_DRAW_HORIZ` (horizontal
spans columns on a fixed row, vertical spans rows on a fixed column), normalises
the endpoints (`lo <= hi`), clamps the span to the grid, and — for a fixed
coordinate on the grid and a non-empty span — stamps each cell at
`cells + (idx)*16` (idx = `fixed*cols+pos` horizontally, `pos*cols+fixed`
vertically) with the glyph and the `TV_CUR_*` attributes. A fixed coordinate off
the grid, or a span with no on-grid cell, draws nothing. Present-driven like the
writer — it requests no redraw. [[src/target/macos_aarch64/app/term_view.rs:emit_term_draw_line_helper]] [[src/target/macos_aarch64/app/app_io.rs:emit_app_draw_line]]

### `mfbDrawBox:` — grid box draw

`void mfbDrawBox:(id self, SEL, id)`. The worker side of `term::drawBox` resolves
the `LineStyle` ordinal to the six box glyphs — the horizontal edge, the vertical
edge, and the four corners (dash/dot styles reusing the Light/Heavy corners) — as
unichars, parks them plus the two raw corner points in `TV_BOX_HG`…`TV_BOX_Y2`,
and marshals `mfbDrawBox:` on the main thread (`waitUntilDone:YES`). The IMP
normalises the points (`xlo`/`xhi` over columns, `ylo`/`yhi` over rows), stamps
the four edges as clamped runs (top/bottom with the H glyph, left/right with the V
glyph — the same clamp/loop the line drawer uses), then overwrites the four corner
cells with the corner glyphs. Each edge and corner is clamped independently, so a
box partly off the grid draws its visible part. Present-driven — no redraw
request. [[src/target/macos_aarch64/app/term_view.rs:emit_term_draw_box_helper]] [[src/target/macos_aarch64/app/app_io.rs:emit_app_draw_box]]

### `mfbFillRect:` — grid rectangle fill

`void mfbFillRect:(id self, SEL, id)`. The worker side of `term::fillRect`
resolves the `FillStyle` ordinal to a block/shade unichar, parks it plus the two
raw corner points in `TV_FILL_GLYPH`…`TV_FILL_Y2`, and marshals `mfbFillRect:` on
the main thread (`waitUntilDone:YES`). The IMP normalises the points, clamps the
row range to the grid, and stamps one clamped horizontal run per row with the fill
glyph (reusing the same run stamper as the line/box drawers). A rectangle partly
off the grid fills its visible part. Present-driven — no redraw request. [[src/target/macos_aarch64/app/term_view.rs:emit_term_fill_rect_helper]] [[src/target/macos_aarch64/app/app_io.rs:emit_app_fill_rect]]

### `mfbDrawGlyph:` and `mfbDrawText:` — positioned glyph / text

`term::drawGlyph` parks the code point (as a unichar) and its cell in
`TV_GLYPH_G`/`X`/`Y`; the IMP stamps that one cell (clamped) with the current
attributes. `term::drawText` parks the start cell in `TV_TEXT_X`/`Y` and passes the
text as an NSString `withObject:` argument (built like `mfbWriteString:`); the IMP
walks the string one cell cluster at a time (the shared function, over the
NSString's `UTF8String`), stamping each cluster at the running column and
advancing it by the cluster's display width, clipping at the right edge; a control character takes one column and stamps nothing — without
moving the cursor. Both
are marshaled (`waitUntilDone:YES`) and present-driven. Control code points are
skipped so they cannot corrupt the surface. [[src/target/macos_aarch64/app/term_view.rs:emit_term_draw_glyph_helper]] [[src/target/macos_aarch64/app/term_view.rs:emit_term_draw_text_helper]] [[src/target/macos_aarch64/app/app_io.rs:emit_app_draw_text]]

### Unicode-wide clusters (plan-70-D)

`drawRect:` decodes an astral scalar's surrogate pair as one glyph and rebuilds a
pooled cluster via `stringWithCharacters:length:` from the cell's EGC pool slot
(`TV_POOL_OFFSET`, 64 B/cell). `mfbWriteString:` and `mfbDrawText:` read the
NSString's UTF-8 (`UTF8String`, `lengthOfBytesUsingEncoding:`) and ask the shared
cell-cluster function for each cluster's bytes, width and UTF-16 unit count,
advancing a byte cursor and the UTF-16 index in step; `mfbWriteString:` writes the
primary cell plus a `WIDE_TRAIL` for a wide glyph (wrapping rather than straddling
the right edge), advances `col += width`, and pools a multi-scalar cluster
(`getCharacters:range:` into the pool slot). `mfbDrawGlyph:` asks the same
function for its one scalar's width. The draw helpers
`mfbDrawGlyph:`/`mfbDrawText:` are width/cluster-aware, and box/line/fill clear the
orphaned half of an overwritten wide glyph. At the right edge the two differ, as on
the console and GTK: the shared stamp clips a wide cluster in the last column to its
first cell (the primary is stamped width 2, the `WIDE_TRAIL` has no cell and is not
written), which is what `drawGlyph` shows; `drawText`'s walk drops a wide cluster
with one column left and ends the run before it reaches the stamp (bug-1118).
`drawRect:` clips its painting to the grid (step 2 above), so only the first cell of
such a glyph shows, as on GTK and Windows (bug-1332).
[[src/target/macos_aarch64/app/term_view.rs:app_stamp_cluster]] `setFrameSize:` (resize) and
`term_scroll` carry the pool slots in lockstep with the cells. The
cell-cluster calls are gated on `uses_term`, so a non-term app never embeds the
property trie.

### `term_scroll` and `term_clear`

`_mfb_macapp_term_scroll(void *state)`: `memmove(cells, cells+rowBytes,
(rows-1)*rowBytes)` then `bzero` the new bottom row, where `rowBytes =
cols*16`. Main-thread only. [[src/target/macos_aarch64/app/term_view.rs:emit_term_scroll_helper]]

`_mfb_macapp_term_clear(id termView)`: resolve state via `TVSTATE_KEY`, `bzero`
the whole grid (`rows*cols*16`) and home the cursor `(0,0)`. Pure heap mutation,
safe from the worker thread. [[src/target/macos_aarch64/app/term_view.rs:emit_term_clear_helper]]

### Content-view swap (`term::on` / `term::off`)

`term::on` (`emit_app_term_on_helper`): [[src/target/macos_aarch64/app/app_io.rs:emit_app_term_on_helper]]

1. Reset the term-state global to defaults (active=1, fg=white, bg=black,
   bold=0, underline=0, cursorVisible=1).
2. `app = [NSApplication sharedApplication]`;
   `window = objc_getAssociatedObject(app, &WINDOW_KEY)`. If nil → headless: only
   the global is updated (so `isOn`/auto-restore stay correct) and the helper
   returns.
3. `termview = objc_getAssociatedObject(app, &TERMVIEW_KEY)`; clear its grid +
   home the cursor (`term_clear`).
4. `[window performSelectorOnMainThread:@selector(setContentView:)
   withObject:termview waitUntilDone:YES]` — AppKit is main-thread only.
5. `[window performSelectorOnMainThread:@selector(makeFirstResponder:)
   withObject:termview waitUntilDone:YES]` — route keys to the surface.

Returns `RESULT_OK_TAG` (0).

`term::off` (`emit_app_term_off_helper`): no-op when already off (the gate
reads `active` off `x19`). Otherwise, with a window attached: [[src/target/macos_aarch64/app/app_io.rs:emit_app_term_off_helper]]

1. Final present: `[termview performSelectorOnMainThread:@selector(display)
   waitUntilDone:YES]` — force the TermView to draw its last frame synchronously
   *before* the content-view swap, so a program that drew then `term::off`d
   without a trailing `term::sync` still shows its final frame (the mandatory
   present). `display` marks the whole view dirty and repaints it now.
2. `scroll = objc_getAssociatedObject(app, &SCROLLVIEW_KEY)`;
   `setContentView:scroll` on the main thread — restores the transcript.
3. `transcript = objc_getAssociatedObject(app, &TEXTVIEW_KEY)`;
   `makeFirstResponder:transcript` — window input returns to the transcript.
4. Set the global `active = 0`.

Headless `term::off` skips the AppKit work and only clears `active`.

### `keyDown:` / `keyUp:` (input)

`void keyDown:(id self, SEL, NSEvent *event)` — the TUI-surface analogue of the
transcript's `keyDown:`. Input remains an `io::` concern: raw mode (which
`term::on` sets) writes the key event to the window input pipe immediately, in
the kitty keyboard-protocol form (`./mfb spec app console-io`); line mode buffers
until Return, echoing typed characters into the surface. `keyUp:` writes the
release, in raw mode only. Both run on the main thread. The cell/render model
itself does not interpret keys. [[src/target/macos_aarch64/app/term_view.rs:emit_term_key_down_helper]]
[[src/target/macos_aarch64/app/keys.rs:emit_key_up_helper]]

## Linux: `GtkDrawingArea` + Cairo

The Linux backend is the analog of the macOS `TermView` but structurally
different. The drawing area is created up front, held off-window by a ref, and
swapped in as the window child on `term::on`. Redraw is **present-driven**:
`term::sync` / `io::flush` / `term::off` schedule the single
coalesced repaint; a program that draws without a following present shows nothing
new. `io::terminalSize` and interactive resize are implemented — the drawing
area's `resize` signal reflows the active `cols`/`rows`. Cursor rendering is
implemented (a caret is drawn when the cursor is visible).
[[src/target/linux_gtk/bootstrap.rs:emit_main_bootstrap]]

### Grid storage — one `_mfb_gtkapp_state` global, parallel static arrays

Unlike macOS's per-view `calloc`'d `TermCell[]`, Linux stores the grid inline in
the single process-wide `_mfb_gtkapp_state` struct as **three parallel arrays**
with a fixed stride, so storage is static (no per-resize realloc). [[src/target/linux_gtk/mod.rs:ST_TERM_CHARS]]

| Field (relative offsets, after the io/input state) | Meaning |
|------|---------|
| `ST_TERM_AREA` | `GtkDrawingArea*` |
| `ST_TERM_ACTIVE` | 1 while `term::` is on |
| `ST_TERM_ROW` / `ST_TERM_COL` | cursor position |
| `ST_TERM_CUR_FG` / `ST_TERM_CUR_BG` | current fg/bg (packed \| flags) |
| `ST_TERM_CUR_BOLD` / `ST_TERM_CUR_UNDERLINE` | current attrs |
| `ST_TERM_CURSOR_VISIBLE` | cursor visibility |
| `ST_TERM_COLS` / `ST_TERM_ROWS` | active extent (derived from window size) |
| `ST_TERM_CELL_W` / `ST_TERM_CELL_H` | cell px metrics |
| `ST_TERM_CHARS` | `u32[160*48]` glyph code points (live/back) |
| `ST_TERM_FG` | `u32[160*48]` fg (live/back) |
| `ST_TERM_BG` | `u32[160*48]` bg (live/back) |
| `ST_TERM_SNAP_CHARS` / `ST_TERM_SNAP_FG` / `ST_TERM_SNAP_BG` | draw-owned snapshot (front) copy of the three arrays |

Backing stride is `TERM_MAX_COLS=160 × TERM_MAX_ROWS=48`; only the top-left
`cols × rows` (derived from the content area / monospace cell metrics — recomputed
on window resize) are active. The char array is `u32`, one code point per cell,
matching the macOS glyph and the shared cell model above: a byte per cell split a
multi-byte glyph across cells and drew each fragment as tofu (bug-203). The worker
mutates the **live** arrays;
a present copies them into the **snapshot** arrays on the GTK main loop before
`queue_draw`, and the draw callback reads the snapshot (see Renderer + ops below).

### Cell colour/flag encoding

Linux packs flags into the fg/bg words rather than separate cell bytes: low 24
bits = packed RGB (`r|g<<8|b<<16`, the console convention so the arena getters
agree); **bit 24 = COLOR_SET** (explicit colour, so 0 means "use default" and
black is still distinguishable); **bit 25 (fg) = bold**; **bit 26 (fg) =
underline**. macOS instead carries bold/underline as dedicated `TermCell` bytes
and treats `bg == 0` as "no background fill". [[src/target/linux_gtk/mod.rs:COLOR_SET]]

### Renderer + ops

`_mfb_gtkapp_term_draw(area, cr, w, h, user)` is the `gtk_drawing_area_set_draw_func`
callback: paint the whole area black (`cairo_paint`), clip to the grid
(`cairo_rectangle(cr, 0, 0, cols*cellW, rows*cellH); cairo_clip(cr)`, so nothing,
in particular the second half of a wide glyph in the last column, paints into the
slack past it; bug-1332), then per active cell fill
the bg rect (when COLOR_SET) and `cairo_show_text` the glyph using
`cairo_select_font_face("monospace", …, weight)` at `TERM_FONT_SIZE=16`, in the
cell's fg colour. It reads the **snapshot** arrays (never the worker's live arrays),
using the live `cols`/`rows` extent + cursor. `emit_cairo_color` divides each packed
channel by 255 into `cairo_set_source_rgb`. [[src/target/linux_gtk/term_draw.rs:emit_term_draw_helper]] [[src/target/linux_gtk/term_draw.rs:emit_cairo_color]]

The surface swap and present run as main-loop idle callbacks (GTK calls must run on
the main loop): `_mfb_gtkapp_term_show_idle` / `_hide_idle` / `_redraw_idle`. The
present (`_redraw_idle`, scheduled by `term::sync` / `io::flush` / `term::off`;
`term::clear` and the cursor-visibility calls only change the live state, which the
next `term::sync` presents, as on macOS and Windows; bug-1128) marshals a consistent snapshot — three `memcpy`s of the
live arrays into the snapshot arrays (preserving the COLOR_SET/bold/underline
bit-packing) — then `queue_draw`. Because the draw only ever reads the snapshot and
the snapshot is written solely on the main loop, a draw can **never** observe a
half-written frame: the former worker/draw **tearing race is closed** (there is no
per-write redraw). The worker-side writer `_mfb_gtkapp_term_write` mutates only the
live grid arrays (no redraw), and `_mfb_gtkapp_term_scroll` shifts chars/fg/bg up one
row at the bottom edge; `_mfb_gtkapp_term_init` derives the geometry at activate and
`_mfb_gtkapp_term_resize` (the drawing area's `resize` signal) recomputes `cols`/`rows`
from the new allocation and forces a full redraw, so `term::terminalSize` tracks the
live window. [[src/target/linux_gtk/term_draw.rs:emit_term_show_idle_helper]] [[src/target/linux_gtk/term_draw.rs:emit_term_write_helper]]

### Unicode-wide clusters (plan-70-E)

Plan-70-E moved the TUI grid to **Pango**: `_mfb_gtkapp_term_draw` builds a layout
via `pango_cairo_create_layout` / `pango_layout_set_text` / `pango_cairo_show_layout`
against a cached "monospace 16" `PangoFontDescription`, replacing the Cairo toy
font API — so CJK/emoji cascade across fonts (no tofu). The cell **width** rides in
the fg word's free bits 27–28 (`WIDTH_SHIFT`); a wide glyph reserves a
`GTK_WIDE_TRAIL` (`0xFFFFFFFF`) char sentinel and wraps rather than straddling the
edge. The writer asks the shared cell-cluster function for each cluster's bytes and
width; a cluster longer than its base scalar goes to a per-cell length-prefixed
**EGC pool** slot (`ST_TERM_POOL`, 32 B/cell, its whole-scalar prefix when longer)
rebuilt via `pango_layout_set_text`.
Cell metrics come from `pango_layout_get_pixel_extents`; scroll shifts the pool
with the char/fg/bg arrays and resize is free (fixed stride).

**All six** GTK positioned draw helpers stamp these same arrays (bug-539).
`_mfb_gtkapp_term_stamp` is the leaf: bounds-checked against the ACTIVE extent,
clearing the surviving half of any wide pair it breaks, then writing char / fg
(`cur_fg | bold | underline | width<<27`) / bg. `_mfb_gtkapp_term_run` normalises
and clamps a span and is what every line, box edge and fill row is built from;
`_mfb_gtkapp_term_hline`/`_vline`/`_box`/`_fill` resolve their glyphs from the
shared `TERM_*_CODEPOINTS` tables at EMIT time (converted to the packed-UTF-8 cell
form by `pack_codepoint`, so a style can never drift from the console or macOS
backend), and `_mfb_gtkapp_term_glyph` encodes one scalar and asks the same
cell-cluster function for its width. `term::drawText` is
`_mfb_gtkapp_term_draw_text` — **the write helper's own cluster walk, emitted a
second time** under `TermWriteMode::DrawText`: absolute start cell, clipped at both
edges instead of wrapping, control bytes taking a column without stamping, no
scroll, and no cursor commit. One emitter, two specializations, so `io::write` and
`term::drawText` cannot disagree about the same string.
[[src/target/linux_gtk/app_io.rs:emit_app_term_helper]]
[[src/target/linux_gtk/term_draw.rs:TermWriteMode]]

Like macOS, the Linux helpers update the shared console term-state global off the
pinned arena register (the arch-neutral `abi::ARENA`, `x19` on AArch64) so `isOn`
and the attribute getters agree across backends. [[src/target/shared/abi.rs:ARENA]]

## Windows: GDI memDC (back and front)

Plan-70-F gave Windows app mode a `term::` renderer. Unlike macOS/Linux there is
**no cell grid**: `term::` draws pixels. The font is `CreateFontW` for **Consolas**
at `DEFAULT_CHARSET`, so GDI font-linking supplies CJK from the system fallback
(replacing the glyph-less `SYSTEM_FIXED_FONT`).

**Two surfaces, one owner each, one present between them** — the macOS and GTK
shape (bug-1360). The surface is double-buffered in app mode as on the console:

* **The back** is the worker's: a memory DC (`TUI_MEMDC`, `CreateCompatibleDC(NULL)`)
  with a 32-bit top-down DIB section (`CreateDIBSection`, its pixels in
  `BACK_BITS_SYM`), built by `term::on`. Every drawing call — the write path and the
  six positioned draws below, `term::clear`, the colour setters' `SetTextColor`/
  `SetBkColor`, the scroll — touches this DC and nothing else, and nothing else
  touches this DC. A drawing call requests no repaint.
* **The front** is the UI thread's: a second memory DC (`FRONT_DC_SYM`) with a DIB
  section of the same shape, built by the first present. `WM_PAINT` `BitBlt`s it to
  the client at the size it was presented at (`FRONT_COLS_SYM`/`FRONT_ROWS_SYM`),
  and nothing else reads it. Before the first present `WM_PAINT` takes the default
  path.
* **The present** — `term::sync`, `io::flush` while TUI mode is on, and the end of
  `term::on`, which presents its cleared surface as macOS does — is
  `_mfb_winapp_term_present` on the worker: it brings the back to the window's size
  (below), calls `GdiFlush` so every stamp of this thread's GDI batch has reached the
  back's pixels, and `SendMessageW`s `WM_APP_TERM_PRESENT` (`WM_APP + 5`) to the
  main window. `SendMessageW` from the worker blocks until the UI thread has handled
  it — the Win32 form of macOS's `mfbPresent:` marshalled with `waitUntilDone:YES`,
  and the handshake the mode reconcile and the window sync already use. The UI
  thread's handler, `_mfb_winapp_term_present_ui`, builds the front if it is not
  built, copies the back's pixels into the front's **as memory** — `rows * 16` pixel
  rows of `cols * 8` pixels at the back's size, eight bytes at a time — records that
  size as the front's, and invalidates the window without erasing. The worker is
  blocked in the send for the whole copy, so the back's pixels hold still, and the
  copy never uses the worker's DC. Headless there is no window and no pump
  (`MAIN_HWND_SYM` is 0), so the send is skipped.

**No GDI DC is used by two threads.** GDI admits a DC to one thread at a time; a
call made while another thread holds the DC fails. Until bug-1360 there was one
memory DC: `WM_PAINT` `BitBlt`ed from it while the worker drew into it, the resize
handler blanked it on the UI thread, and every draw requested its own repaint, so
the next draw's stamps ran while the UI thread painted the last one's request. Those
`TextOutW`s returned FALSE with no last error and their stamps never reached the
bitmap (measured on box 206: 22 of 23 draws right after `term::on()` lost, 0 of 23
with a pause after every draw), so a frame showed only some of what was drawn
before its `term::sync`.
[[src/target/win_x86_64/app/term_surface.rs:emit_term_present]]
[[src/target/win_x86_64/app/term_surface.rs:emit_term_present_ui]]
[[src/target/win_x86_64/app/term_surface.rs:emit_wndproc_arm]]
[[src/target/win_x86_64/app/term_surface.rs:WM_APP_TERM_PRESENT]]
[[src/target/win_x86_64/app/term_surface.rs:emit_back_bitmap]]
[[src/target/win_x86_64/app/mod.rs:emit_term_sync]]
[[src/target/win_x86_64/app/mod.rs:emit_app_io_flush]]

The write path (`emit_app_io_write`) converts UTF-8→UTF-16 once
(`MultiByteToWideChar`), then walks the string one cell cluster at a time: the
shared cell-cluster function, called on the UTF-8 at a byte cursor, gives the
cluster's bytes, width and UTF-16 unit count, and one `TextOutW` of those units
draws it so GDI composes it (bug-1117 replaced this backend's own East-Asian-Wide
range check and its combining-mark/ZWJ fold, so a Windows app now embeds the base
property trie like the other targets). Cursor movement follows the console grid writer's order exactly:
a cursor left past the right edge wraps when the **next** cluster arrives (not
when the last one is stamped), a width-2 cluster that would straddle the edge
wraps first, and a cursor below the last row scrolls the surface one row; `\n`
and `io::print`'s trailing newline are `col = 0; row += 1` with the same scroll.
There are no cells to shift, so the scroll is the back DC's own —
`BitBlt(memDC, 0, 0, W, (rows-1)*16, memDC, 0, 16, SRCCOPY)` then a `PatBlt`
`BLACKNESS` of the freed last row, in an out-of-line helper so the walk's frame —
and so its finalized slot offsets, which `term::drawText` must share — does not
grow by `BitBlt`'s five stack arguments. Until bug-540 this path wrapped eagerly, never
scrolled (text past the bottom was stamped below the surface) and `io::print`
did not end its line on the grid.
[[src/target/win_x86_64/app/mod.rs:emit_app_io_write]]
[[src/target/win_x86_64/app/mod.rs:emit_term_scroll]]
[[src/target/win_x86_64/app/mod.rs:emit_win_grid_newline]]
[[src/codegen/term/grid/term_grid/mod.rs:emit_scroll_back]]

The six positioned draw helpers (`drawHLine`/`drawVLine`/`drawBox`/`fillRect`/
`drawText`/`drawGlyph`) — previously `ErrUnsupported` stubs — stamp the
style-selected box-drawing glyphs / positioned text directly into the back. The cell is a fixed
8×16 px grid (Consolas at height 16); a font-linked CJK glyph spans two cells.
**The surface follows the client area** (bug-540 WIN-02), through three size
pairs, one writer each. The window's size in cells, `GRID_COLS_SYM`/`GRID_ROWS_SYM`,
is written only by `emit_term_resize` on the UI thread and read there by the mouse
cell range check. The back's size, `BACK_COLS_SYM`/`BACK_ROWS_SYM`, is written only
by the worker's adoption of the window's size and read by every worker bound — the
line/box/fill clips, the `drawText`/`drawGlyph` guards, `moveTo`'s clamp, the write
path's wrap and scroll and `term::terminalSize` itself. The front's,
`FRONT_COLS_SYM`/`FRONT_ROWS_SYM`, is written only by the present and read only by
`WM_PAINT`. There is no compile-time grid size left to clamp against; `GridAxis`
names the axis (`symbol` is the back's pair, `window_symbol` the window's) and each
bound is `size - 1` read at the point of use.
[[src/target/win_x86_64/app/mod.rs:GRID_COLS_SYM]]
[[src/target/win_x86_64/app/mod.rs:GridAxis]]
[[src/target/win_x86_64/app/mod.rs:emit_win_grid_last]]
[[src/target/win_x86_64/app/term_surface.rs:BACK_COLS_SYM]]
[[src/target/win_x86_64/app/term_surface.rs:FRONT_COLS_SYM]]

**The back takes the window's size where the console's surface does**: at the
present, and when the program asks for the size. The console's `term::sync`
re-reads the terminal size on entry and resizes its surface, and `terminalSize`
reports the new extent; here `_mfb_winapp_term_adopt`, on the worker, runs at the
start of the present and of `term::terminalSize`. When the window's size differs
from the back's it records the new size in the back's pair and blanks the back right
of and below the overlap of the old and new sizes (`PatBlt BLACKNESS` on the back
DC), so cells a grow exposes start blank — the console's "keep the top-left overlap"
rule. A program therefore draws at the size it was told, and a draw made between a
resize and those points stays inside the old surface instead of landing where the
blank will go.
[[src/target/win_x86_64/app/term_surface.rs:emit_term_adopt]]
[[src/target/win_x86_64/app/mod.rs:emit_term_size]]

Each **bitmap is allocated once at a maximum** — `TUI_MAX_COLS` × `TUI_MAX_ROWS`
cells (480 × 135, a 3840×2160 client, described by the one `BITMAPINFO` both are
made from) — and the size pairs are the *logical* surface inside it; the size is
clamped to `1 ..= max` on each axis. Neither bitmap is ever recreated, so the present
copies between two buffers of one fixed stride. `term::on` and `term::clear` blank
the whole back. The bitmap past the logical surface is not guaranteed black: a wide
glyph stamped in the last column leaves its second half there. So `WM_PAINT`
`BitBlt`s only the front's logical surface (`cols*8` × `rows*16` at the presented
size) and `PatBlt`s `BLACKNESS` over the client right of and below it: nothing
paints outside the grid, and the partial cell at the right and bottom edges is black
rather than whatever the window held (bug-1332, bug-540).
[[src/target/win_x86_64/app/mod.rs:TUI_MAX_COLS]]
[[src/target/win_x86_64/app/mod.rs:emit_term_on]]

`emit_term_resize` (`_mfb_winapp_term_resize(widthPx, heightPx)`) is the one
place the window's size changes: `columns = width / 8`, `rows = height / 16`, each at
least 1 (the macOS `setFrameSize:` rule) and at most the maximum; a 0×0
(minimised) client is ignored and an unchanged size is not a resize. It is
called by `WndProc`'s `WM_SIZE` arm in every presentation mode — the size is the
window's, not TUI mode's — including the `WM_SIZE` `CreateWindowExW` sends
before the worker exists, which is what seeds a windowed run. It publishes the
size and counts the resize, and touches no surface: the back takes the size from
the worker's side (above), and the front keeps the size it was presented at, so
`WM_PAINT` paints the old frame until the next present — as macOS's `drawRect:`
paints its front grid at the front's dimensions after `setFrameSize:`. It is a
hand-built frame (`0x48 ≡ 8 mod 16`) that touches only volatile registers.
[[src/target/win_x86_64/app/mod.rs:emit_term_resize]]
[[src/target/win_x86_64/app/mod.rs:emit_wndproc]]

**The window opens with a 900×640 client area**, the content size the macOS
(`NSMakeRect(100, 100, 900, 640)`) and GTK (`gtk_window_set_default_size`) windows
open with, so a windowed run seeds a 112×40 grid here too (bug-997). The pixels are
the client pixels `GetClientRect` reports, which are what the canvas size reports;
the process declares no DPI awareness, so at a display scaling above 100% Windows
scales the window as a whole. The bootstrap passes `CreateWindowExW` the outer size
`AdjustWindowRectEx(&{0, 0, 900, 640}, WS_OVERLAPPEDWINDOW, FALSE, 0)` gives for
this theme, each dimension clamped to the primary monitor's work area
(`SystemParametersInfoW(SPI_GETWORKAREA)`), so on a smaller screen the window fits
it and the client is smaller; the position stays `CW_USEDEFAULT`.
[[src/target/win_x86_64/app/mod.rs:emit_window_outer_size]]
[[src/target/win_x86_64/app/mod.rs:WINDOW_CLIENT_WIDTH]]

**`term::didResize` is a counter pair**, the `canvas::didResize` shape: the
handler bumps `TUI_RESIZES_SYM` on a genuine change — only once `term::on` has
built a back (`TUI_MEMDC` non-zero), so nothing is reported before the first
`term::on` — and the worker's `didResize` arm compares it with
`TUI_RESIZES_SEEN_SYM`, recording what it reported. One writer per word, so no
lock; a read-and-clear flag shared by two threads would lose a resize landing
between the load and the store. `term::on` acknowledges every resize counted so
far (its pending-resize reset) as its **first** act, before it publishes the
memDC: the handler counts only once the memDC exists, so every countable resize
then follows the acknowledgement and is reported. Acknowledging last swallowed a
resize landing in between (measured on box 2230). `term::on` does not reset the
size.
[[src/target/win_x86_64/app/mod.rs:TUI_RESIZES_SYM]]
[[src/target/win_x86_64/app/mod.rs:emit_term_did_resize]]

**A headless run has no window**, so its surface starts at `TUI_HEADLESS_COLS` ×
`TUI_HEADLESS_ROWS` (80×25, the globals' initial data), and the only resize it can
see is the scripted one: `MFB_WINAPP_TERM_RESIZE_W`/`_H` (read only by a `--debug` build; the twin of
`MFB_CANVAS_RESIZE_W`/`_H`) give a client size in pixels,
and `_main` hands them to the same `emit_term_resize` once `term::on` has built
the surface — polling with `WaitForSingleObject(worker, 20)` so a program that
never enters TUI mode ends the wait by exiting. This is what
`scripts/test-winapp.sh` drives on box 2230.
[[src/target/win_x86_64/app/mod.rs:TUI_HEADLESS_COLS]]
[[src/target/win_x86_64/app/mod.rs:emit_main]]

Because there is no grid to index, coordinate normalisation is explicit here
rather than a consequence of the cell walk, and it is **required for termination,
not just for fidelity**: every one of these bodies loops one `TextOutW` per cell
from the low endpoint to the high one, so an unclamped span is an unbounded loop.
Four shared helpers supply what the console emitter gets from `emit_stamp_run`:

| helper | rule it enforces |
|--------|------------------|
| `win_normalize_pair` | the two endpoints of a span, and the two corners of a region, may be written in either order — run it FIRST, the clip below assumes a normalised pair |
| `win_clip_span` | **the ordered rule that matters**: reject the empty intersection (`hi < 0`, or `lo > max`) BEFORE saturating either endpoint, then clamp both to `0 ..= columns-1` / `0 ..= rows-1` of the live surface. Saturating independently is not a substitute — a span wholly off the grid (`-2 ..= -1`) saturates to `0 ..= 0` and stamps a cell the program never asked for. The clamp is also what bounds the loop |
| `win_clamp_slot` | the saturation step `win_clip_span` calls once the intersection is known non-empty; not correct on its own |
| `win_guard_on_grid` | a line whose fixed coordinate is off the grid draws nothing, a `drawBox` corner off the grid is skipped rather than slid onto the rim (so the unclamped corners are kept alongside the clamped loop bounds), and `drawGlyph`'s single cell is bounds-checked |

`term::moveTo` clamps its two incoming registers directly (`win_clamp_register`)
because it is a leaf that never parks them.
[[src/target/win_x86_64/app/mod.rs:win_normalize_pair]]
[[src/target/win_x86_64/app/mod.rs:win_clip_span]]
[[src/target/win_x86_64/app/mod.rs:win_clamp_slot]]
[[src/target/win_x86_64/app/mod.rs:win_guard_on_grid]]

`emit_term_draw_glyph_at` additionally skips control code points (`< U+0020`), as
the console and macOS bodies do.

**`term::drawText` is `io::write`'s cluster walk, emitted a second time** (bug-540
WIN-04), exactly as on Linux: `emit_win_term_cluster_walk` is specialized at emit
time by `WinTermWriteMode`. `Write` starts at the `TUI_ROW`/`TUI_COL` globals,
wraps a wide cluster to the next row rather than split it, scrolls at the bottom,
handles `\n`/`\r`, and leaves the new cursor in the globals. `DrawText` starts at its `(row, column)`
arguments (a row off the surface draws nothing), ends the run at the right edge and
when a width-2 cluster has only one column left, advances a negative start column
without stamping, gives a control unit one column and no stamp, and never touches
the cursor. The UTF-16 conversion, the cell-cluster call and `TextOutW` of the
whole cluster are the same instructions — down to the
stack slots (`WALK_*`) — in both bodies. The emitted `rsp` offsets of those slots
differ by one constant per body: the frame finalizer shifts each function's scratch
above its own outgoing-argument and callee-save area, and `io::write`'s headless
write loop keeps two values in callee-saved registers. [[src/codegen/engine/util/vreg_frame.rs:finalize_frame]] Every label the walk emits carries its
specialization's prefix (`term_*` for `Write`, the spelling that walk always had,
and `dt_*` for `DrawText`); labels are function-scoped, and each
member emits the walk once. Until bug-540 `emit_term_draw_text_at` carried its own
walk over UTF-16 units, so `io::write` and `term::drawText` disagreed about the same
string on this one backend.
[[src/target/win_x86_64/app/mod.rs:emit_win_term_cluster_walk]]
[[src/target/win_x86_64/app/mod.rs:WinTermWriteMode]]

The walk's clusters are the shared function's (UAX #29, above), the same on
`io::write`, `term::drawText` and every other target.

## See Also

* ./mfb spec app macos-runtime — the AppKit `_main` bootstrap, transcript view, and associated-object state scheme
* ./mfb spec app linux-runtime — the GTK4 bootstrap, `_mfb_gtkapp_state` global, and divergences
* ./mfb spec app console-io — `io::write`/`input`/`terminalSize` over the window, and line vs raw key handling
* ./mfb spec memory program-startup — where the term-state global lives in the program-entry frame
* ./mfb spec unicode strings-model — the packed-RGB colour and glyph conventions shared with the console backend
* ./mfb spec threading os-integration — the worker pthread that drives the surface via `performSelectorOnMainThread:` / idle callbacks
