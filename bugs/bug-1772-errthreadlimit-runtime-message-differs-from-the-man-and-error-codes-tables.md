# bug-1772: `ErrThreadLimit`'s runtime `e.message` ("10 threads are already running; …") is not the message `mfb man thread` and `mfb spec diagnostics error-codes` list, and the listed one is a paragraph of doc prose

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (man/spec drift)

Status: Open
Regression Test: none (prose); the message string itself is pinned by whichever fixture asserts `ErrThreadLimit` (`tests/rt-behavior/threads/thread-start-invalid-limit-trapped` is the nearest; a `maxThreads`-exceeded fixture would pin it directly)
Found by: bug hunt 2026-11-11 (f7)

Three documents describe the error a `thread::start` past `options.maxThreads` raises,
and they do not agree on its message. The runtime formats its own one-line string; the two
reference tables print the constant's *description* paragraph as the "Message" column.
This is the `ErrThreadLimit` twin of bug-1626 item 4 (`ErrStackOverflow`): the
`errorcode` registry constant carries a multi-sentence description with backticks in the
slot every other code uses for a one-sentence message, and both tables render that slot.
Unlike `ErrStackOverflow`, the runtime here never emits the paragraph at all, so the
tables are wrong about what a program sees, not merely verbose.

**Which side is wrong:** the two tables (and the constant's message slot). The runtime
string is the deliberate one — `mfb spec threading thread-runtime-helpers` documents it
verbatim — and it carries information the paragraph lacks (the actual limit). The man
`Message` column and the error-codes table should show that string (with the limit as a
placeholder), and the constant's long text should move to the description field so the
`mfb man errorCode` constant table keeps the explanation (a constant has no page of its
own: `mfb man errorCode ErrThreadLimit` says so).

## The three texts

1. **Measured runtime** (mfb at HEAD 57f6705b0e, `/tmp/bughunt/thrlife/p5`: an eleventh
   `thread::start` with ten waiters held in a `List OF RES Thread`, default `maxThreads`):
   ```
   start #11 err 77050029 10 threads are already running; raise options.maxThreads in project.json to allow more
   ```
   Source: `src/codegen/runtime/thread/slices.rs` (the `"{max_threads} threads are already
   running; raise options.maxThreads in project.json \` format string, cited by
   `src/docs/spec/threading/06_thread-runtime-helpers.md` § `thread::start`:
   "raises `ErrThreadLimit` (message `<maxThreads> threads are already running; raise
   options.maxThreads in project.json to allow more`)").

2. **`mfb man thread`** → Errors table, row `77050029 ErrThreadLimit`, column "Message":
   "thread::start was called while options.maxThreads threads already hold their place: a
   thread holds it from its start until it has finished and its Thread value has been
   dropped. Raised before anything is created. Let a thread finish and drop its handle, or
   raise options.maxThreads in project.json (1 to 4096, default 10). Distinct from
   ErrOutOfMemory: memory may be available — the program's thread limit is reached."

3. **`mfb spec diagnostics error-codes`**, row `7-705-0029 | 77050029 | ErrThreadLimit`:
   the same paragraph as (2).

Every other row in both tables is a single short sentence that matches the runtime
(`77050008 ErrTimeout` → "Operation did not complete before its deadline.", measured as
`e.message` in `/tmp/bughunt/thrlife/p7`).

## Root Cause

`src/codegen/builtins/errorcode/mod.rs`: the `ErrThreadLimit` constant
(`constant("ErrThreadLimit", "77050029", "`thread::start` was called while …", "_mfb_str_error_thread_limit")`)
passes the explanatory paragraph in the message position, exactly as the
`ErrStackOverflow` constant does (bug-1626 item 4). The man and spec tables render that
field. The thread runtime does not use `_mfb_str_error_thread_limit` for the raise at all;
`slices.rs` builds its own formatted string, so the two can never agree while the constant
holds the paragraph.

## Goal

- `mfb man thread`'s Errors row and the `error-codes` row for `77050029` show the message
  a program's `e.message` actually carries, in the form `<N> threads are already running;
  raise options.maxThreads in project.json to allow more`.
- The explanatory paragraph survives as the constant's *description* (`mfb man errorCode`
  prose), not its message.

### Non-goals (must NOT change)

- The runtime string and the code `77050029`.
- `mfb spec threading thread-runtime-helpers`, which is already correct.

## Fix Design

Split the constant's text into message + description as bug-1626 item 4 proposes for
`ErrStackOverflow`, and fix both together so the two long-prose rows disappear in one
change. Regenerate the error-codes table and re-render `mfb man thread` /
`mfb man errorCode` to verify (the compiler never reads the prose, per
`.ai/man-content.md`).

## Validation Plan

- Render `mfb man thread`, `mfb man errorCode`, `mfb spec diagnostics
  error-codes` and compare the row to the runtime string.
- Re-run `/tmp/bughunt/thrlife/p5` to confirm the runtime string is unchanged.
- Golden sweep (`scripts/artifact-gate.sh <mfb> all`) for any fixture that prints the
  table or the constant's message string.

## Open Decisions

- Whether `e.message` should instead become the fixed string from the constant (dropping
  the live `<N>`): recommended **no** — the number is the useful part, and the spec
  helper page already commits to it.

## Summary

Doc-only beyond moving a string between two fields of one constant; the only risk is a
golden that prints either table.
