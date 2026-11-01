# bug-1151: every `bits` benchmark row reads ~23 % slower after plans 171-E..G / 188-A/D (unconfirmed on a quiet host)

Last updated: 2026-11-01
Effort: small–medium (measure first)
Severity: LOW
Class: Other (performance)

Status: Open
Regression Test: — (a benchmark row)

An interleaved A/B of the language benchmark's `-O1` binary, base `40420cc96` (plan-171-D) vs
main `fd24c3711` (plus 171-E/F/G, 188-A, 188-D, bug-1113), 3 rounds × `--run 10`, row
min-of-mins (`/tmp/regr-ab.sh`, `/tmp/regr-cmp.py`): overall geomean new/base 1.0056, but every
`bits` row moved together, 0.195–0.199 → 0.245 ms (`sl`, `sra`, `ctz`, `rr32`, …). Host load
was 31–50 during the run (other sessions' gates), so it is not yet a clean number; a uniform
shift across rows that differ only in one operation points at the shared timing loop, i.e.
code placement or a loop-form change from 171-E/G.

**The correct behavior a fix produces:** on a quiet host (1-min load < 3, no `rustc`), the
`bits` rows are within noise of `40420cc96` with every output unchanged — or, if they are
placement (prove as plan-171-D Correction 12 did), this doc records the proof and closes.

References: plan-171-E/F/G, plan-188-A/D benchmark boxes; `benchmark/language/mfb/src` (bits suite).
