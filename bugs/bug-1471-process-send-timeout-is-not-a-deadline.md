# bug-1471: `process::send`/`sendBytes`'s `timeoutMs` bounds each write chunk on Unix and nothing on Windows, not the call

Last updated: 2026-11-09
Effort: small (≤1h Unix; Windows needs an overlapped or polling write)
Severity: LOW
Class: Runtime (timeout convention, platform parity)

Status: Open
Regression Test: — (proposed: a child that drains slowly, a payload several pipe buffers long, and a `timeoutMs`
shorter than the total drain time but longer than one chunk's: the call must raise `ErrTimeout` near the bound)

Found by the bug-1306 sweep (bug-staging-41, agent b). Not fixed: filed for a later phase.

Spec §18.4: a `> 0` `timeoutMs` makes a producing call "wait up to that many ms", `ErrTimeout` on the deadline.
`mfb man process send`: "`timeoutMs` bounds how long the call may wait for pipe space".

- **Unix** (`src/codegen/builtins/process/gen_unix/mod.rs:lower_process_send_helper`): `emit_poll_wait` is called
  before every `write(2)` in the loop with the full `timeoutMs` each time, so a payload written in N chunks can wait
  up to N × `timeoutMs`. Read, not run.
- **Windows** (`src/codegen/builtins/process/gen_windows/mod.rs:lower_process_send_helper`): the value is now
  validated (`< 0` → `ErrInvalidArgument`, bug-1306) but otherwise unused: `WriteFile` blocks on a full pipe with no
  deadline. The page documents this as "best-effort on Windows", which contradicts the principle that runtime logic
  is the same on every target. Read, not run (box 206 unreachable).

## Goal

One deadline per call, computed once (`now + timeoutMs`, clamped like every other wait), and each wait for pipe
space bounded by what is left of it, on both hosts.
