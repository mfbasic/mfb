# bug-1149: `rt_tls_listen_host_validation`'s 6-allocation budget per `tls::listen` fails since bug-864's key helper (no leak)

Last updated: 2026-11-01
Effort: small (<1h)
Severity: MEDIUM (a red test on main)
Class: Test (regression from bug-864, bug-staging-27)

Status: Fixed
Regression Test: `tests/net/rt_tls_listen_host_validation.rs:resolve_path_leaks_nothing_beyond_the_numeric_path`

Found by the full-suite record of main c6286e619 (`~/.cache/mfb-full-suite/runs/c6286e6191be.result`).

## STATUS: FIXED (bs28-agent-n)

Measured with this branch's compiler (`--debug -O0`, macOS, /tmp/bs28n/b1149): `127.0.0.1` 660 allocs / 660 frees
over 10 cycles, 1320 / 1320 over 20; `localhost` 670 / 670 and 1340 / 1340; every arena `live_bytes 0`. So a NAME
host costs exactly one more allocation per cycle (the resolve path's RESOLVEDCSTR), and bug-984 has balanced the
close. The test now asserts, for both hosts, linear scaling and allocs == frees with 0 live bytes, and for bug-885's
property `numeric per-cycle allocs < localhost per-cycle allocs` (no number). The old gap-equality assertion is
subsumed by allocs == frees. Ran by name 3x: ok (87 s, 82 s, 96 s).

## Failing Reproduction

- The test fails: "127.0.0.1 must not cost more than the pre-bug-885 baseline (measured: 6 allocs per
  tls::listen+tls::close); got 66 allocs per iteration". Its linear-scaling assertions pass.
- Measured by the coordinator with main's compiler at c6286e619, `--debug`, 10 `tls::listen` + `tls::close` cycles on
  127.0.0.1 (/tmp/p28/tl): `alloc_calls 660`, `free_calls 660`, `live_bytes 0`. No leak: each listen now also runs
  bug-864's MFBASIC key classifier (read the key file, PEM decode, DER walk), about 60 freed allocations.

## Cause (coordinator)

- Rule: bug-885's test protects "a numeric host never takes the resolver path" (no `getaddrinfo` cost leaking into
  `127.0.0.1`). The absolute cap of 6 measured the whole of `tls::listen` before bug-864 added the owner-ruled key
  helper (owner 2026-10-31: maintainability over speed for that helper), so it now also counts the helper.
- Fix: keep the property, not the old total: assert the numeric host costs no more than the same listen minus
  resolution (e.g. numeric per-iteration allocs < the `localhost` per-iteration allocs, or the numeric cost equals the
  key-helper cost measured separately), plus allocs == frees and live 0. AGENTS.md 4-question proof in the commit
  (bug-864's owner ruling is the proof the old total is obsolete). Do not raise the cap to a new magic number.
