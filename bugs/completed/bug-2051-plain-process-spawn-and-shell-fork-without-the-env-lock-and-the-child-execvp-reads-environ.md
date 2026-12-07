> **Cause (coordinator, phase 55).** The plain `process::spawn(args)` and `process::shell` fork without the env lock and the child's `execvp`/`posix_spawnp` PATH search reads `environ` (bug-1608 moved only the four-argument spawn's environment build into the parent). Rule: every runtime path that touches the environment holds the env lock (`mfb spec stdlib os`, Concurrency). Fix: the same lock discipline for these forms, on glibc and musl; reproduce with bug-1608's churn fixture.

# bug-2051: the plain `process::spawn(args)` and `process::shell` fork without the env lock, and the fork child's `execvp`/`posix_spawnp` reads `environ` (its PATH search)

Last updated: 2026-11-14
Effort: small (<1h)
Severity: LOW
Class: Correctness (unsynchronized `environ` read after fork)

Status: Fixed (phase 55, bug-staging-74 agent A)
Regression Test: `src/codegen/builtins/process/spawn_env_lock_tests.rs` (`every_posix_spawn_form_holds_the_env_lock_across_the_fork`: the order lock -> fork -> parent unlock, no lock call in the child, on macOS and Linux aarch64 glibc/musl, x86_64, riscv64, for `spawn`, `spawnEnv` and `shell`); `tests/rt-behavior/process/spawn-plain-while-setenv-churns-rt` pins the end-to-end behavior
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

## Resolution

Measured first (the doc said "not measured"): `tests/rt-behavior/process/spawn-plain-while-setenv-churns-rt` (bug-1608's churn
shape with `process::spawn(["true"])` and `process::shell("true")`, 300 each, two churn threads) built by this tree's compiler
BEFORE the fix passed 3/3 on box 2224 (Alpine, musl, aarch64) and 3/3 on box 2226 (Debian 12, glibc, aarch64): `spawn=300
shell=300 c=200000 d=200000`, exit 0. So the window is too narrow for the end-to-end test to be RED, as the doc guessed; the RED
test is structural (`spawn_env_lock_tests`): before the fix it failed on the first row, `macOS aarch64 process.spawn: the last
mutex call before fork must be the env lock being taken` (the call sequence `... posix_spawnattr_setflags, pthread_sigmask, fork,
pthread_sigmask ...` has no `pthread_mutex_*` at all).

The Cause note held. `emit_spawn_tail` (`gen_unix/spawn.rs`) now takes the runtime env lock before the fork and the parent releases
it right after, for every form (the four-argument form's parent-built block does not need it, but one rule is simpler than a rule
with an exception). The child never touches the lock. `process.shell` joins `process.spawn` in `POSIX_ENV_LOCK_CALLS`, so a program
that only shells out still carries the mutex global and its `pthread_mutex_lock`/`unlock` imports. GREEN: the structural test on
all five POSIX backends x three forms; the same fixture 1/1 on box 2224 and 1/1 on box 2226 after the fix (`spawn=300 shell=300
c=200000 d=200000`). Spec `os` (Concurrency) and the `process::spawn` man say so.

Goldens expected to move (not regenerated): every POSIX native dump of a program that calls `process::spawn` (any overload) or
`process::shell`: `spawn`/`spawnEnv`/`shell` helper bodies gain the lock and unlock calls, and a module that only calls
`process::shell` gains the env mutex global and the `pthread_mutex_lock`/`unlock` imports (`tests/byte-identity/process`
linux-aarch64/x86_64/riscv64 and macos-aarch64 `.ncode`; Windows dumps and `.ir`/`.ast` do not move). The `os` goldens must NOT move.
