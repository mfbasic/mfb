> **Cause (coordinator, phase 55).** The plain `process::spawn(args)` and `process::shell` fork without the env lock and the child's `execvp`/`posix_spawnp` PATH search reads `environ` (bug-1608 moved only the four-argument spawn's environment build into the parent). Rule: every runtime path that touches the environment holds the env lock (`mfb spec stdlib os`, Concurrency). Fix: the same lock discipline for these forms, on glibc and musl; reproduce with bug-1608's churn fixture.

# bug-2051: the plain `process::spawn(args)` and `process::shell` fork without the env lock, and the fork child's `execvp`/`posix_spawnp` reads `environ` (its PATH search)

Last updated: 2026-11-14
Effort: small (<1h)
Severity: LOW
Class: Correctness (unsynchronized `environ` read after fork)

Status: Open
Regression Test: (proposed) bug-1608's churn fixture with the one-argument `process::spawn(["true"])` (and `process::shell`), run on musl and glibc; every child must exit 0
Found by: bug-1608's fix, phase 26 (bs45 agent B); not measured

bug-1608 moved the four-argument spawn's environment build into the parent under the
runtime env lock, so its fork child makes no environment call; its exec reads only
the block the parent built. The other two spawn forms were left alone (bug-1608's
Non-goals: "they do not touch the env in the child; not observed to fail"). They do
read it, though: the fork child's `execvp` (Linux) / `posix_spawnp` (macOS) looks
`PATH` up with `getenv` in the child's copy of `environ`, and nothing stops another
thread from being inside `os::setEnv`/`os::unsetEnv` — rewriting that array — at the
instant of the fork. The rule the runtime keeps for the environment (`mfb spec
stdlib os`, Concurrency: every path that reads it holds the env lock) has no holder
here.

Not measured: guess that the window is small (glibc's `getenv` takes no lock, so no
deadlock; a torn musl `environ` in the child is the risk), which is why the Non-goal
held. A fix in the bug-1608 shape: hold the env lock across the `fork` in
`gen_unix/spawn.rs:emit_spawn_tail` for every form (the parent releases it after the
fork; the child execs), or build every child's `envp` in the parent.

References:

- bugs/completed/bug-1608-spawn-with-an-env-map-deadlocks-or-crashes-the-child-when-another-thread-calls-os-setenv.md
- `mfb spec stdlib os` — Concurrency.
