# bug-2230: on a keyboard source, Backspace over an ill-formed byte leaves the line marked bad in that call, but the same line resumed after a timeout comes back clean

Last updated: 2026-11-16
Effort: small (<1h)
Severity: LOW
Class: Correctness (one keystroke sequence, two answers depending on a timeout)

Status: Open (needs a ruling: which answer is the contract)
Regression Test: (proposed) a pty test in tests/runtime/rt_readline_ill_formed_line.rs
Found by: bug-1633 fix review (bug-staging-54, agent B), by reading
`src/codegen/builtins/io/gen_read_line_family.rs:lower_read_line_family`

On a keyboard source (`readLine`/`input` on a terminal or an `--app` window) the line
reader marks a line bad (`BAD_LINE`, a per-call stack slot) when the decoder drops an
ill-formed run, and since bug-1633 also appends the run's bytes to the line buffer so a
timeout gives them back. Backspace (`{symbol}_erase`) removes the last scalar of the
buffer, which can be that raw run. Two outcomes for the same keys:

- In one call: `a`, `FF`, Backspace, Enter → `ErrEncoding` (the mark survives the erase).
- Across a timeout: `a`, `FF`, Backspace, (timeout), Enter → `"a"` with no error: the
  erase removed the bytes, the give-back holds `a`, and the mark died with the call.

Before bug-1633 the erase removed the scalar BEFORE the bad byte (the bad byte was not in
the buffer), so the in-call answer was also `ErrEncoding` and the resumed answer `""`.

## Failing Reproduction

Not run (found by reading). The probe is the pty driver of
`read_line_on_a_terminal_keeps_an_ill_formed_byte_across_a_timeout` with input
`b"a\xff\x7f\x04"`, a 1.5 s wait, then `b"\n"`. A terminal's line discipline does its own
Backspace before the reader sees the bytes, so the in-reader erase is reached only in
`--app` raw key mode or under the kitty protocol; the probe needs one of those.

## Root Cause

The mark (`BAD_LINE`) and the bytes (the buffer) can disagree: an erase edits the bytes
and not the mark, and only the bytes outlive a timeout.

## Open Decisions

- Is a line whose ill-formed run was erased by the user still bad? If yes, the erase of a
  raw run must keep the mark in the give-back (e.g. leave the bytes); if no, the erase
  must clear the mark when the line no longer holds an ill-formed byte (re-validate).
