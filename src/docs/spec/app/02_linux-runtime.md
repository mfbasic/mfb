# Linux App Runtime (GTK4)

The Linux counterpart of the macOS AppKit app runtime: when `mfb build --app`
targets `linux-aarch64` **or `linux-x86_64`**, the backend emits a GTK4 `_main`
bootstrap, a language
worker thread, the transcript/input widgets, a `GtkDrawingArea`+Cairo `term::`
surface, and the app-mode `io::*`/`term::*` helper bodies. Both arches share one
implementation (`target::linux_gtk`); only the callee-saved bracketing around GTK
callbacks differs, which is a SysV requirement on x86-64. `linux-riscv64` has no
app mode at all. Every GTK / GObject /
GLib / GIO / Cairo call is an ordinary imported C function reached by `bl
<symbol>` against the imports declared in `app_mode_imports` — there is no
`objc_msgSend`-style message layer. The container itself (the ELF and its library
names, one per libc world) is the linker's concern
(`./mfb spec linker static-and-dynamic-output`).
[[src/target/linux_gtk/mod.rs:emit_app_program_entry]]
[[src/target/linux_aarch64/plan.rs:app_mode_imports]]

> The Linux app backend mirrors the macOS app structure and is code-plan-valid
> and ELF-encodable. Several runtime-bound behaviors are simplified relative to
> the macOS runtime; the divergences documented below are the observable contract
> of this backend, and callers must not assume parity with the macOS runtime.
> [[src/target/linux_gtk/mod.rs:emit_app_program_entry]]

## Emitted functions

`emit_app_program_entry` returns the bootstrap/UI/worker/term set. The standard
program entry runs separately on the worker thread under
`code::MACAPP_PROGRAM_SYMBOL`.
[[src/target/linux_gtk/mod.rs:emit_app_program_entry]]

| Symbol | Role |
| --- | --- |
| `_main` | ELF `e_entry`; trampoline into `__libc_start_main` |
| `_mfb_gtkapp_main` | real C `main(argc,argv,envp)`; builds + runs the GTK app |
| `_mfb_gtkapp_activate` | `activate` handler; builds window, pipe, worker |
| `_mfb_gtkapp_worker` | pthread start routine running the language program |
| `_mfb_gtkapp_key_pressed` | window `key-pressed` handler (terminal-style input) |
| `_mfb_gtkapp_key_released` | window `key-released` handler (the release, in raw mode) |
| `_mfb_gtkapp_key_inject` | shared key translator: one GDK key event → kitty-form bytes on the pipe |
| `_mfb_gtkapp_window_closed` | `close-request`; records the request for `app::shouldClose` and stops the close while the program runs, quits the GApplication once it has finished (`./mfb spec app window`) |
| `_mfb_gtkapp_finish` | program-completion handler (`FINISH_SYMBOL`) |
| `_mfb_gtkapp_append` | main-thread `GtkTextBuffer` insert + auto-scroll |
| `_mfb_gtkapp_append_idle` | `g_idle_add` callback draining a marshaled chunk |
| `_mfb_gtkapp_term_*` | term:: grid draw / write / scroll / init / idle swaps |
| `_mfb_gtkapp_reconcile_marshal` | worker side of `app::setMode`: posts the reconcile and waits for it (`None`-default programs) |
| `_mfb_gtkapp_reconcile_idle` | `g_idle_add` callback reconciling the window to the new mode, then releasing the waiter |

[[src/target/linux_gtk/mod.rs:FINISH_SYMBOL]]
[[src/target/linux_gtk/mod.rs:MAIN_SYMBOL]]

## `_main` → `__libc_start_main` bootstrap

`_main` is the ELF entry point, reached with the stack exactly as the kernel/loader
left it (`sp → argc, argv, NULL, envp...`). The built-in linker pulls in no host
objects (no `crt1.o`), so `_main` hands off to `__libc_start_main`, passing
`_mfb_gtkapp_main` as `main`, `[sp]` as `argc`, `sp+8` as `argv`, and zeros for
`init`/`fini`/`rtld_fini`. `__libc_start_main` runs the C runtime init — including
every loaded shared library's `DT_INIT_ARRAY` constructors, which boot the
GLib/GObject type system GTK requires — then calls `main`. It never returns
(`branch_self` guards the tail). [[src/target/linux_gtk/bootstrap.rs:emit_libc_start_trampoline]]

`_mfb_gtkapp_main` then:

0. Reserves every standard descriptor the process was started without, by opening
   `/dev/null` onto it. GTK's display connection and the `activate` window pipe open
   descriptors of their own, and without this one of them would be numbered 0, 1 or
   2 and receive the program's console I/O (bug-902). The program entry the worker
   later calls skips that step (`./mfb spec memory program-startup`).
   [[src/codegen/engine/function/entry/process_setup.rs:emit_reserve_standard_fds]]
1. `setenv("GTK_A11Y","none",1)` and `setenv("GTK_IM_MODULE","none",1)` — disables
   the a11y + input-method layers before GTK initializes; their
   `g_variant_new_string` path crashes when the worker inserts transcript text.
2. `app = gtk_application_new("dev.mfbasic.<name>", G_APPLICATION_DEFAULT_FLAGS=0)`,
   stored at `ST_APPLICATION`. The id is **derived from the project name**, not a
   constant: the name is sanitized to `[A-Za-z0-9_]` with a `_` prefix ahead of a
   leading digit, so `my-app` yields `dev.mfbasic.my_app`. It must equal the
   AppDir `.desktop` entry's `StartupWMClass` exactly — GTK4 sets the window's
   `WM_CLASS` from the application id, so a mismatch makes the desktop's
   launcher-to-window association silently fail.

   **It does *not* always match the macOS `CFBundleIdentifier`.** macOS
   sanitizes the name the other way, to Apple's bundle-ID set `[A-Za-z0-9.-]`
   with every other character becoming `-` (bug-1132), so for any name
   containing `-`, `.`, or `_` the two platforms produce different identifiers:
   `my-app` is `dev.mfbasic.my_app` on Linux and `dev.mfbasic.my-app` on macOS,
   and `my_app` is `dev.mfbasic.my_app` on Linux and `dev.mfbasic.my-app` on
   macOS. Linux cannot simply follow suit —
   an invalid GTK id is fatal at runtime (below) — so a project that needs one
   identifier across both platforms must use a name that is already
   `[A-Za-z0-9]`. [[src/os/macos/link/mod.rs:bundle_identifier]] The accepted
   character set is deliberately narrower than `g_application_id_is_valid`
   accepts, because `g_application_new` emits a `g_critical` and the app dies
   before its first frame on an invalid id, with nothing at build time to catch
   it. [[src/target/linux_gtk/mod.rs:gtk_app_id]]
3. `g_signal_connect_data(app, "activate", on_activate, …)`.
4. `g_application_run(app, argc, argv)` — forwards the real `argv` so GApplication
   platform-data is valid UTF-8. The loop owns the process until the window closes.
5. returns 0 → `__libc_start_main` calls `exit(0)`.

Before step 2, `getenv("MFB_HEADLESS")` is read in every build: when it is set, the
bootstrap skips GTK and the window, spawns the program thread directly and parks
the main thread. A `--debug` build of a canvas program also reads
`MFB_CANVAS_RESIZE_W`/`_H` and `MFB_CANVAS_POINTER_X`/`_Y` on that headless path
(`./mfb spec tooling debug-report`); the build adds the `atoi` and `usleep` imports
only for `--debug`. [[src/target/linux_gtk/mod.rs:debug_app_mode_imports]]

[[src/target/linux_gtk/bootstrap.rs:emit_main_bootstrap]]

## `activate`: window, widgets, pipe, worker

`on_activate(GtkApplication *app, gpointer)` builds the off-window `term::`
surface, builds and presents the startup window (a `Console`-default program) or
holds the application windowless (a `None`-default one), wires the input pipe and
spawns the worker (frame 96: `lr@0`, `pthread_t@8`, pipe fds@16,
`pthread_attr_t@32`): [[src/target/linux_gtk/bootstrap.rs:emit_activate_handler]]

- `term_area = gtk_drawing_area_new()` + `g_object_ref_sink` → `ST_TERM_AREA`,
  draw func set to `_mfb_gtkapp_term_draw`; then `call_internal(TERM_INIT_SYMBOL)`
  derives the grid geometry on the main thread before the worker can use it, and
  `resize` → `_mfb_gtkapp_term_resize`. This step runs in **both** start modes,
  before the worker spawns. The reconcile has no ordering with the worker's first
  `term::` write, so building the area there would leave `term::on` swapping in a
  NULL child and `term_init` blanking a grid the worker had already written
  (bug-962). [[src/target/linux_gtk/bootstrap.rs:emit_term_area_setup]]
- `Console`-default: `call_internal(_mfb_gtkapp_reconcile_build)` — **the one
  window build**, the same helper the `setMode` reconcile's `Console` and `Canvas`
  arms call, so a startup window and a reconcile-built one are the same window
  (bug-985: two copies once drifted and the reconcile-built window had no mouse
  controllers) — then `gtk_window_present(window)`. `None`-default (a program that
  calls `app::setMode`): `g_application_hold` and `ST_HELD = 1` instead; the
  reconcile builds the window later. [[src/target/linux_gtk/bootstrap.rs:emit_reconcile_build_helper]]

The window build (`_mfb_gtkapp_reconcile_build`) does, in order:

- `gtk_application_window_new(ST_APPLICATION)` → `ST_WINDOW`; title is the
  **project name** (matching the `.desktop` `Name=` and the macOS
  `CFBundleName`), not a constant; default size 900×640.
- `scrolled = gtk_scrolled_window_new()` then `g_object_ref_sink` → `ST_SCROLLED`
  (an extra ref so swapping the window child to the term:: surface and back does
  not destroy it).
- `text_view = gtk_text_view_new()`, editable=FALSE, monospace=TRUE; the view is
  deliberately left **non-focusable** (focusing a `GtkTextView` activates the
  IM/a11y machinery that crashes on worker inserts). `buffer =
  gtk_text_view_get_buffer(view)` → `ST_TEXT_BUFFER`. The scrolled window's child
  is the text view; the window's child is the scrolled window.
- Input is captured terminal-style by a `GtkEventControllerKey` added to the
  **window** (not a focusable input widget), in the capture phase
  (`gtk_event_controller_set_propagation_phase`, `GTK_PHASE_CAPTURE`) so no
  child widget consumes a key first: `key-pressed` → `_mfb_gtkapp_key_pressed`,
  `key-released` → `_mfb_gtkapp_key_released`, controller added via
  `gtk_widget_add_controller` (takes ownership).
  [[src/target/linux_gtk/keys.rs:emit_connect_key_controller]]
- A program that uses the mouse members: the press/release, motion and scroll
  controllers, on the window too. [[src/target/linux_gtk/mouse.rs:emit_attach_controllers]]
- `close-request` → `_mfb_gtkapp_window_closed`; with the `app` window members,
  `notify::fullscreened` tracking.

Then, in `activate`, both start modes:

- `pipe(fds)`: read fd → `ST_PIPE_READ_FD`, write fd → `ST_PIPE_WRITE_FD`, and
  `dup2(read, 0)` so the reused console read helpers consume committed input on fd 0.
- `pthread_create(&thread, &attr, _mfb_gtkapp_worker, NULL)` then `pthread_detach`.
  `attr` gives the program thread a `THREAD_STACK_BYTES` (8 MiB) stack, the size a
  console program's main thread and every `thread::start` worker get; default
  attributes would give it the libc default (128 KiB on musl). The headless gate in
  `_mfb_gtkapp_main` spawns the worker the same way. [[src/target/linux_gtk/bootstrap.rs:emit_spawn_program_thread]]

## Worker thread

`_mfb_gtkapp_worker(void *arg)` is the pthread start routine. It calls
`code::MACAPP_PROGRAM_SYMBOL` (the standard program entry). If
`spec.worker_passes_args` (`main` takes an argument list, or the program calls
`os::args`/`os::prog` — bug-743), it loads the **real** `argc`/`argv` from
`ST_ARGC`/`ST_ARGV` — the values that reached `g_application_run`, published to
the state by `_mfb_gtkapp_main` (bug-240). The program normally ends via `FINISH_SYMBOL`,
so the function tail (`return NULL`) is only reached defensively.
[[src/target/linux_gtk/bootstrap.rs:emit_worker_shim]]

## `_mfb_gtkapp_state` writable global

One writable runtime-state global holds every widget handle, the input-pipe fds,
the input-mode/line buffer, and the entire term:: grid backing store, so every
helper reaches them without register preservation. The data object is emitted
zero-initialized with `align: 8`, layout label
`mfb.runtime.gtkapp_state.v1 { u64 handles[7]; u64 argc; u64 argv; u64 mode; u64 lineLen; u8 lineBuf[] }`,
`size = STATE_SIZE`. [[src/target/linux_gtk/mod.rs:STATE_SYMBOL]]
[[src/target/linux_gtk/mod.rs:app_mode_data_objects]]

`Asm::state_array`/`load_state`/`store_state` materialize a field address (adrp/add
of `STATE_SYMBOL` + offset). What each clobbers is the contract callers rely on:

- `load_state(dst, off)` builds the address in `dst` and loads through it, so it
  clobbers nothing but `dst` (bug-964: it used to build it in `x9`, and the
  wide-glyph edge test that held `col + 1` in `x9` across it compared the state
  address with `cols`, so every width-2 glyph wrapped/was dropped).
  [[src/target/linux_gtk/mod.rs:load_state]]
- `store_state(src, off)` cannot reuse `src`, so it builds the address in `x9`
  (`abi::SCRATCH[0]`): never hold a value there across it.
  [[src/target/linux_gtk/mod.rs:store_state]]
- `state_array(dst, off)` adds an offset ≥ 4096 via `x9`.
  [[src/target/linux_gtk/mod.rs:state_array]]

A unit test walks every emitted GTK function and fails on a value read of `x9`
after a state-address materialization overwrote it.

### Header + input fields

| Offset | Symbol | Field |
| --- | --- | --- |
| 0 | `ST_APPLICATION` | `GtkApplication*` |
| 8 | `ST_WINDOW` | `GtkWindow*` |
| 16 | `ST_SCROLLED` | `GtkScrolledWindow*` (held by ref) |
| 24 | `ST_TEXT_VIEW` | `GtkTextView*` (transcript) |
| 32 | `ST_TEXT_BUFFER` | `GtkTextBuffer*` |
| 40 | `ST_PIPE_READ_FD` | input pipe read fd (dup2'd onto 0) |
| 48 | `ST_PIPE_WRITE_FD` | input pipe write fd |
| 56 | `ST_ARGC` | process `argc`, for an arg-accepting entry |
| 64 | `ST_ARGV` | process `argv`, for an arg-accepting entry |
| 72 | `ST_INPUT_MODE` | `MODE_*` (line-noecho / line-echo / raw) |
| 80 | `ST_LINE_LEN` | pending uncommitted line length |
| 88 | `ST_LINE_BUF` | pending input bytes, `LINE_BUF_CAP = 1024` |

`_mfb_gtkapp_main` publishes `ST_ARGC`/`ST_ARGV` before `g_application_run`, and
the worker shim loads them to call an arg-accepting language entry. They live in
the state rather than riding `pthread_create`'s `arg` (as the macOS worker does)
because the GTK worker is created from the transient `activate` callback, which
cannot reach `_mfb_gtkapp_main`'s locals.

[[src/target/linux_gtk/mod.rs:ST_APPLICATION]]
[[src/target/linux_gtk/mod.rs:LINE_BUF_CAP]]

### term:: surface state and grid

The term:: section starts at `ST_TERM_AREA = ST_LINE_BUF + LINE_BUF_CAP = 1112`.
Cursor/cell/geometry fields are 8-byte slots; the parallel per-cell grids use a
fixed `TERM_MAX_COLS = 160` stride and `TERM_MAX_ROWS = 48` rows (storage is
static — active `cols`×`rows` are derived from window size + cell metrics and never
exceed the bounds). Each of the three grids is stored twice: the live copy the
worker mutates, and the draw-owned snapshot a present copies it into on the main
loop before `queue_draw`, so a draw can never observe a half-written frame
(plan-35-E). [[src/target/linux_gtk/mod.rs:ST_TERM_AREA]]
[[src/target/linux_gtk/mod.rs:TERM_MAX_COLS]]

| Offset | Symbol | Field |
| --- | --- | --- |
| 1112 | `ST_TERM_AREA` | `GtkDrawingArea*` (held by ref) |
| 1120 | `ST_TERM_ACTIVE` | 1 while term:: is on |
| 1128 | `ST_TERM_ROW` | cursor row |
| 1136 | `ST_TERM_COL` | cursor col |
| 1144 | `ST_TERM_CUR_FG` | current fg (packed `\| COLOR_SET`) |
| 1152 | `ST_TERM_CUR_BG` | current bg (packed `\| COLOR_SET`) |
| 1160 | `ST_TERM_CUR_BOLD` | current bold flag |
| 1168 | `ST_TERM_CUR_UNDERLINE` | current underline flag |
| 1176 | `ST_TERM_CURSOR_VISIBLE` | cursor visibility |
| 1184 | `ST_TERM_COLS` | active columns (derived) |
| 1192 | `ST_TERM_ROWS` | active rows (derived) |
| 1200 | `ST_TERM_CELL_W` | cell width (px) |
| 1208 | `ST_TERM_CELL_H` | cell height (px) |
| 1216 | `ST_TERM_CHARS` | live char grid, `u32[160*48]` = 30720 B |
| 31936 | `ST_TERM_FG` | live fg grid, `u32[160*48]` = 30720 B |
| 62656 | `ST_TERM_BG` | live bg grid, `u32[160*48]` = 30720 B |
| 93376 | `ST_TERM_SNAP_CHARS` | snapshot char grid, `u32[160*48]` = 30720 B |
| 124096 | `ST_TERM_SNAP_FG` | snapshot fg grid, 30720 B |
| 154816 | `ST_TERM_SNAP_BG` | snapshot bg grid, 30720 B |
| 185536 | `STATE_SIZE` | total |

Both char grids are **`u32`, one code point per cell** — not `u8`. A byte per
cell split a multi-byte glyph across cells and drew each fragment as tofu
(bug-203); four bytes covers every code point.

[[src/target/linux_gtk/mod.rs:ST_TERM_CHARS]]
[[src/target/linux_gtk/mod.rs:STATE_SIZE]]

```text
_mfb_gtkapp_state layout (185536 bytes, align 8)
     0 ..    56  handles[7]  GtkApplication,Window,Scrolled,TextView,TextBuffer,
                             pipeRead,pipeWrite
    56 ..    72  argc (u64), argv (u64)
    72 ..    88  mode (u64), lineLen (u64)
    88 ..  1112  lineBuf[1024]
  1112 ..  1216  term cursor/cell/geometry scalars (13 u64 slots)
  1216 .. 31936  chars      u32[160*48]  (row stride = 160)
 31936 .. 62656  fg         u32[160*48]
 62656 .. 93376  bg         u32[160*48]
 93376 ..124096  snapChars  u32[160*48]
124096 ..154816  snapFg     u32[160*48]
154816 ..185536  snapBg     u32[160*48]
```

### Cell color/attribute encoding

fg/bg cells pack RGB in the low 24 bits (`r | g<<8 | b<<16`, the console
convention so the arena getters agree). `COLOR_SET = 1<<24` marks an explicit
color (so 0 means "use default" and explicit black stays distinct). `BOLD_FLAG =
1<<25` and `UNDERLINE_FLAG = 1<<26` ride in the fg word.
`TERM_DEFAULT_FG = "16777215"` (0xFFFFFF white). Font is `"monospace"` at
`TERM_FONT_SIZE = "16"`. [[src/target/linux_gtk/mod.rs:COLOR_SET]]

### Input modes / special keys

`ST_INPUT_MODE` selects: `MODE_LINE_NOECHO = "0"` (default / `io::readLine`),
`MODE_LINE_ECHO = "1"` (`io::input`), `MODE_RAW = "2"` (the keystroke readers
and `term::on`). `_mfb_gtkapp_key_pressed` (main thread) handles RAW (hand the
event to `_mfb_gtkapp_key_inject`, which writes its kitty-form bytes to the pipe
immediately — `./mfb spec app console-io`), LINE modes (accumulate
into `ST_LINE_BUF`; Enter commits `line + '\n'`; Backspace drops the last
character — the trailing UTF-8 scalar, its lead byte and continuation bytes
(bug-421), and in LINE_ECHO the matching transcript character; printable keys append and
echo in LINE_ECHO). Special keyvals: `GDK_KEY_BACKSPACE = 65288`,
`GDK_KEY_RETURN = 65293`, `GDK_KEY_KP_ENTER = 65421`. Returns TRUE for consumed
keys, FALSE otherwise. [[src/target/linux_gtk/bootstrap.rs:emit_key_pressed_handler]]
[[src/target/linux_gtk/mod.rs:MODE_RAW]]

## term:: drawing surface (GtkDrawingArea + Cairo)

`_mfb_gtkapp_term_draw(area, cr, w, h, gpointer)` is the render callback (main
thread): paints black, then for each non-space cell draws an optional background
rect, then the glyph in its fg color and weight, then an optional 2px underline;
finally a 2px white cursor caret at `(ST_TERM_ROW, ST_TERM_COL)` when
`ST_TERM_CURSOR_VISIBLE`. [[src/target/linux_gtk/term_draw.rs:emit_term_draw_helper]]

- `_mfb_gtkapp_term_init` (main thread, at activate) measures the monospace cell
  from Cairo `font_extents.height` (cell H) and `text_extents("M").x_advance`
  (cell W) via a throwaway image surface, then `cols = clamp(900/cellW, 1, 160)`,
  `rows = clamp(640/cellH, 1, 48)` (`TERM_AREA_W=900`, `TERM_AREA_H=640`), and
  blanks the char grid to **0**, not `' '` — `memset` writes whole bytes, so `' '`
  over `u32` cells would pack four spaces into every cell, and the draw skips 0
  (bug-203). [[src/target/linux_gtk/term_draw.rs:emit_term_init_helper]]
- `_mfb_gtkapp_term_write(string, newline)` is the worker-side grid writer the io
  helpers call when term:: is active: pure grid mutation (safe off the main
  thread), advancing the cursor, wrapping at `cols`, scrolling via
  `_mfb_gtkapp_term_scroll` at the bottom, then `g_idle_add(redraw_idle)`.
  [[src/target/linux_gtk/term_draw.rs:emit_term_write_helper]]
- `_mfb_gtkapp_term_scroll` shifts each grid up one row (memmove) and blanks the
  last (memset). [[src/target/linux_gtk/term_draw.rs:emit_term_scroll_helper]]
- The `term_show_idle` / `term_hide_idle` / `term_redraw_idle` callbacks (each
  `G_SOURCE_REMOVE`) swap the window child to the drawing area / back to the
  scrolled transcript / queue a redraw — all on the main loop.
  [[src/target/linux_gtk/term_draw.rs:emit_term_show_idle_helper]]

`emit_app_term_helper` dispatches the `term::*` calls. `term::on`/`off` reset
attributes and toggle `ST_TERM_ACTIVE` plus the arena term-state
(`code::TERM_STATE_*_OFFSET`, so the console-backed getters agree) and schedule
the child swap; `setForeground`/`setBackground` write the arena (no flags) and the
app current-color field (with `COLOR_SET`); `setBold`/`setUnderline` mirror the
flag both places; `moveTo` clamps to the grid; `clear` blanks the backing store
and homes the cursor; and the six positioned drawing members (`drawHLine`,
`drawVLine`, `drawBox`, `fillRect`, `drawGlyph`, `drawText`) are the §4.2.1 gate
plus a call to a worker-side helper that stamps the cell arrays — they read their
row-before-column arguments straight out of the incoming ABI argument registers,
so the dispatcher neither restages nor reorders them (bug-539; see
`mfb spec app term-backend`). The pinned arena base is the arch-neutral `abi::ARENA` token (realized as `x19`
on AArch64 and `r15` on x86-64; term helpers run on the worker thread).
[[src/target/linux_gtk/app_io.rs:emit_app_term_helper]]
[[src/target/shared/abi.rs:ARENA]]

> `term::terminalSize` **is** implemented here (`OK({columns@0, rows@8})` from the
> derived grid size), unlike the `io::terminalSize` divergence below.
> [[src/target/linux_gtk/app_io.rs:emit_app_term_terminal_size]]

## io:: redirection

`emit_app_io_write` (print/write/printError/writeError) takes the MFB
string in `x0` (`[x0]`=len, `x0+8`=UTF-8 bytes). Three paths, in order:
[[src/target/linux_gtk/app_io.rs:emit_app_io_write]]

1. `ST_TERM_ACTIVE` set → `_mfb_gtkapp_term_write` (grid render); return OK.
2. else `ST_TEXT_BUFFER` non-nil → transcript path: copy the bytes (plus a
   `"[stderr] "` prefix for the error variants, plus a trailing `'\n'` for the
   newline variants) into a `malloc` chunk `[0]=len(u64), [16..]=bytes`, then
   `g_idle_add(_mfb_gtkapp_append_idle, chunk)`.
3. else (headless / pre-window, or a failed chunk `malloc`) fd fallback: the console
   write loop to fd 1/2 (`emit_fd_write_all`): every byte or `ErrWriteFailed`,
   `EINTR` retried, stdout `EPIPE` re-raising SIGPIPE.

`_mfb_gtkapp_append_idle` (main thread) calls `_mfb_gtkapp_append` (insert at the
end iter + auto-scroll via a temporary mark) and frees the chunk.
`emit_app_io_input` sets `MODE_LINE_ECHO`, writes the prompt via the io
write helper, then reads a committed line via `_mfb_rt_io_io_readLine` (which reads
fd 0). The app-mode `io` flush helper branches on TUI state: while `term::` mode
is **on** it presents the frame, posting `g_idle_add(_mfb_gtkapp_term_redraw_idle)`;
only with TUI **off** does it return OK immediately without a marshaled
drain. The three `is*Terminal` helpers return `OK(TRUE)`.
`emit_set_raw_input_mode` (inlined into the keystroke readers) sets `MODE_RAW`.
[[src/target/linux_gtk/app_io.rs:emit_app_io_input]]
[[src/target/linux_gtk/app_io.rs:emit_set_raw_input_mode]]

## `app::setMode` reconcile handshake

`setMode` returns only after the GTK main loop has reconciled the window to the
new mode, so the program's next `io::` write is routed by the new mode's
`ST_TEXT_BUFFER` (`Console` → transcript, `None`/`Canvas` → fd 1/2) — the same
contract macOS gets from `waitUntilDone:YES` and Windows from a cross-thread
`SendMessageW` (bug-965). The worker's seam loads the mode and calls
`_mfb_gtkapp_reconcile_marshal`, which:
[[src/target/linux_gtk/bootstrap.rs:emit_reconcile_seam]]

1. returns at once when `ST_APPLICATION` is `0` — headless (`MFB_HEADLESS`) never
   creates the `GtkApplication`, so no loop would run the idle and `setMode` stays
   state-only;
2. builds a request block on its own stack — the mode at `+0`, an unnamed POSIX
   semaphore (`sem_init(sem, 0, 0)`) at `+16`;
3. posts `g_idle_add(_mfb_gtkapp_reconcile_idle, &request)`;
4. `sem_wait`s, retrying while it returns non-zero (`EINTR`), then `sem_destroy`s.
[[src/target/linux_gtk/bootstrap.rs:emit_reconcile_marshal_helper]]

`_mfb_gtkapp_reconcile_idle` reads the mode from the block, builds/shows/hides the
window and re-points or clears `ST_TEXT_BUFFER`, then `sem_post`s — its last touch
of the waiter's stack — and returns `G_SOURCE_REMOVE`. Idles of one priority run in
post order, so a transcript chunk posted before the `setMode` is appended first and
concurrent `setMode` calls from several program threads reconcile in call order,
each waiting on its own semaphore. [[src/target/linux_gtk/bootstrap.rs:emit_reconcile_idle_helper]]

The wait cannot deadlock: no main-loop callback ever blocks on a program thread
(the key pipe's write end is `O_NONBLOCK`; the window-title lock is held only
around a read and a GTK call), and program code never runs on the main thread. A
close request while a `setMode` waits does not close the window or stop the main
loop (`_mfb_gtkapp_window_closed` refuses it), so the reconcile still runs. The four `sem_*` imports are
declared by the `app.setMode` call row, from the backend's pthread library.
[[src/target/linux_common/plan.rs:LinuxPlan]]

## Documented divergences from macOS

These are the observable behaviors of the Linux app backend that differ from the
macOS app runtime:
[[src/target/linux_gtk/app_io.rs:emit_app_io_write]]

- **The fd fallback** writes to stdout/stderr, and is the path taken headless or
  before the window exists. Once a `GtkTextBuffer` is attached, the transcript
  path *is* exercised and *is* marshaled: every transcript write builds a chunk
  and posts `g_idle_add(_mfb_gtkapp_append_idle, chunk)`, exactly as the write
  helper above describes. (This bullet previously claimed the opposite — that
  there was no main-thread marshal — describing the scaffold as it stood before
  bug-204, and contradicting this topic's own body twenty lines earlier.)
- **`finish` exits unless the build is `--debug`.** `_mfb_gtkapp_finish` takes
  the exit code in `x0`. A release build, and any build with no transcript
  attached, `_exit(code)`s, so the app closes when its program does. Only a
  `--debug` build (`AppEntrySpec.debug_hooks`) takes the GUI path: it appends
  `Program exited with code N` and parks the worker in `pause()`, which keeps the
  window open until the user closes it. With `MFB_TRANSCRIPT_DUMP` set in a
  windowed `--debug` run, it instead schedules `_mfb_gtkapp_transcript_dump_idle`
  with `g_idle_add`; that callback reads the buffer with `gtk_text_buffer_get_bounds`
  and `gtk_text_buffer_get_text`, writes the text as UTF-8 to fd 1 and calls
  `_exit(code)` (`./mfb spec tooling debug-report`).
  [[src/target/linux_gtk/bootstrap.rs:emit_finish_helper]]
  [[src/target/linux_gtk/bootstrap.rs:emit_transcript_dump_idle_helper]]
- **`io::printError` styling.** stderr runs *are* prefixed with `"[stderr] "`
  (`STR_STDERR_PREFIX`) in the transcript chunk; no distinct `GtkTextTag` styling
  is applied.
- **Interactive resize is implemented**: the drawing area's `resize`
  signal recomputes the active `cols`/`rows` and forces a full redraw, so
  `term::terminalSize` tracks the live window.

[[src/target/linux_gtk/mod.rs:STR_STDERR_PREFIX]]

## Libraries

App mode builds for **both** libc worlds. The toolkit sonames are
libc-independent — `libgtk-4.so.1` (gtk_* and GDK), `libgobject-2.0.so.0`,
`libglib-2.0.so.0`, `libgio-2.0.so.0`, `libcairo.so.2` — while the C library is
flavor-derived: `libc.so.6` + `libpthread.so.0` on glibc,
`libc.musl-<arch>.so.1` on musl (where pthread lives inside libc). The calling
backend's `Platform` resolves those two names and passes them in as
`AppLibcNames`. [[src/target/linux_gtk/mod.rs:app_mode_imports]]

The relocation `library` field is cosmetic — the linker binds by symbol name —
and is filled in after emission from the same import list, so it cannot disagree
with it. [[src/codegen/engine/builder/link_resolution.rs:bind_deferred_relocation_libraries]]

⚠️ A musl binary that wrongly declares the glibc sonames **runs correctly
anyway**: musl's loader absorbs `libc.so.6` and `libpthread.so.0` into itself and
supplies `__libc_start_main` as a compat symbol. No runtime signal distinguishes
the two, so the flavor correctness of an app build is observable only in the
emitted `DT_NEEDED`.

## See Also

- ./mfb spec app macos-runtime — the AppKit counterpart this backend mirrors
- ./mfb spec app console-io — the io:: window-redirection contract shared with macOS
- ./mfb spec app term-backend — the GUI term:: grid/cell model
- ./mfb spec memory program-startup — the console-mode entry/teardown sequence
- ./mfb spec linker static-and-dynamic-output — the ELF container and app-mode imports
- ./mfb spec threading os-integration — the worker pthread the window drives
- ./mfb spec architecture commands — the `--app` build flag and `buildMode`
