# bug-901: a module-level initializer that reads stdin fails with `ErrInvalidContext` — the main thread is subscribed only after global initialization

Last updated: 2026-11-01
Effort: small (<1h)
Severity: MEDIUM
Class: Correctness

Status: Fixed (2026-11-01, bug-staging-29, bs29-agent-r)
Regression Test: `tests/runtime/rt_global_init_reads_stdin.rs` (2 tests)

`LET FIRST AS String = io::readLine()` at module level makes a single-threaded
program fail at startup. It prints `Error: 7-705-0019 Operation was invoked from a
thread that is not permitted to perform it (e.g. reading stdin from a thread that
has not called thread::openStdIn).` and exits 255. The program never calls
`thread::` at all, and nothing in the error tells the user that the cause is
reading stdin in a global initializer.

**Correct behavior:** the main thread can read stdin from the first user code that
runs, global initializers included. The repro below prints `first=[one]` and
`second=[two]`.

References:

- `src/docs/spec/threading/09_os-integration.md` § Standard Input Broadcast: "The
  compiler subscribes the **main** thread at program entry whenever the module uses
  a stdin builtin, so a single-threaded program is byte-identical to a direct
  per-byte reader with no source change."
- `src/docs/spec/memory/08_program-startup.md` § Running the Program, steps 3–4. The
  spec writes down the faulty order: "Stdin subscription. When required, subscribe the
  main thread ... after global initialization and before the entry call." That
  sentence needs to change together with the code.
- Found during spec hardening batch B09 (program startup).


## Cause (coordinator, bug-staging-29)

- Rule (`mfb spec threading os-integration` § Standard Input Broadcast): the main thread is subscribed to stdin at program entry whenever the module uses a stdin builtin, so the first user code that runs, a global initializer included, can read stdin.
- Where: program startup subscribes the main thread AFTER global initialization (`mfb spec memory program-startup` § Running the Program steps 3-4 even writes that order down; the doc says that sentence changes with the code).
- Fix: move the main-thread stdin subscription before the global initializers in the entry sequence (one move, every target), and correct the startup spec's step order. Worker instances keep their own rules.

## Failing Reproduction

```
mfb init nv
# nv/src/main.mfb
IMPORT io

LET FIRST AS String = io::readLine()

FUNC main AS Integer
  io::print("first=[" & FIRST & "]")
  LET second AS String = io::readLine()
  io::print("second=[" & second & "]")
  RETURN 0
END FUNC

mfb build nv -q && printf 'one\ntwo\n' | ./nv/build/nv.out; echo "exit=$?"
```

- Observed:
  ```
  Error: 7-705-0019
  Operation was invoked from a thread that is not permitted to perform it (e.g. reading stdin from a thread that has not called `thread::openStdIn`).
  exit=255
  ```
- Expected: `first=[one]`, `second=[two]`, `exit=0`.

Contrast: the same `io::readLine()` inside `main` works. In a worker the trampoline
also runs the global initializer, and a worker is unsubscribed until
`thread::openStdIn`, so there `ErrInvalidContext` is the documented result.

## Root Cause

`src/codegen/engine/function/entry.rs:lower_program_entry` emits the
`_mfb_rt_stdin_subscribe` call after the `LINK` init and the global initializer.
The code comment gives the reason: "Runs after the global/link initializers (so the
log's lazy setup is single-threaded)". Both initializers already run on the main
thread before `main`, so subscribing before them is just as single-threaded.

## Goal

- Subscribe the main thread before the `LINK` and global initializers (right after
  the arena is live), and update step order 2–4 in spec 08.
- The repro prints `first=[one]` / `second=[two]`.

### Non-goals (must NOT change)

- Workers stay unsubscribed until `thread::openStdIn`.
- Programs that do not use stdin builtins must not change: no subscribe call is
  emitted for them.

## Blast Radius

- Main-thread console entry: fixed here.
- The app-mode program symbol (the same `lower_program_entry` run on a worker under
  the app bootstrap) gets the same reorder.

## Fix (bs29-agent-r, bug-staging-29)

`lower_program_entry` (the one entry sequence every target and both modes share) emits the main thread's
`_mfb_rt_stdin_subscribe` call once the arena is live and BEFORE the closure-descriptor, `LINK` and global initializers,
instead of after them. Still single-threaded (no thread exists before `main`); argc/argv survive in the callee-saved
SCRATCH[17]/[18] that the args materialization reads, exactly as across the initializer calls. Gating is unchanged: no
call for a program without a stdin builtin, none in app mode, workers still subscribe only through `thread::openStdIn`.
Spec: `mfb spec memory program-startup` § Running the Program now lists the subscription as step 1;
`mfb spec threading os-integration` § Standard Input Broadcast says "before any initializer runs".

Measured:

- RED: both tests fail with `/tmp/main-dbg-target/release/mfb` (`Error: 7-705-0019`); GREEN with this tree.
- The repro prints `first=[one]` / `second=[two]`, exit 0, on macOS aarch64 (native), Linux aarch64 glibc + musl and
  Linux x86_64 glibc + musl (Docker: debian:bookworm-slim / alpine:3, `--platform linux/arm64|amd64`), and Windows
  x86_64 (box 206, `run901.bat`); the arg-accepting variant prints `first=[one] args=3` and its arguments on Windows too.
- Under the debugger, `bp _mfb_rt_stdin_subscribe` is hit before `bp __mfb_init_globals_b901`.
- `func_thread_openStdIn_valid` (worker reads with stdin closed → 77050019) is output-identical to its golden.

Expected golden moves (the coordinator regenerates): `tests/byte-identity/thread/golden/thread_codegen_cover_rt.
{linux-aarch64,linux-riscv64,linux-x86_64,macos-aarch64,windows-x86_64}.ncodesum` — `artifact-gate.sh thread`: 5 diffs.
Localized on macos-aarch64: the pre-fix ncode's sha is the golden's (51c9a6eb…), and against the post-fix ncode only
`program.entry` differs, 244 instructions and 51 relocations both sides with an identical instruction multiset (a pure
reorder). `artifact-gate.sh io`: 0 diffs (no initializer symbol there, so the call already sat at the same place). No
other native golden belongs to a fixture using a stdin builtin outside app mode (app mode never subscribes).
