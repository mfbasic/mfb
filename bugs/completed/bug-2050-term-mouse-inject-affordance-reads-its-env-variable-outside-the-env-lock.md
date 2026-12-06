> **Cause (coordinator, phase 51).** The mouse-inject affordance in `term::enableMouse`/`canvas::enableMouse` calls `getenv` and walks the value without the env lock. Rule: bug-1608/1609/1611 (`mfb spec stdlib os`, Concurrency): every runtime path that reads the environment holds `emit_env_lock` and is listed in `env_lock_call`. Fix: route it through the shared locked read.

# bug-2050: the mouse-inject test affordance in `term::enableMouse`/`canvas::enableMouse` reads its environment variable with a bare `getenv` and walks the value outside the runtime env lock

Last updated: 2026-12-05
Effort: small (<1h)
Severity: LOW
Class: Correctness (unsynchronized `environ` read; test affordance only)

Status: Fixed (2026-12-05, bug-staging-70)
Regression Test: `tests/codegen/codegen_mouse_inject_env_lock.rs` (the emitted `runtime.term.enableMouse` / `runtime.canvas.enableMouse` take the lock once, before `getenv`, and release it after the walk's last clock call, on every POSIX target); the churn run on musl below
Found by: bug-1611's Blast Radius, phase 26 (bs45 agent B); measured 2026-12-05 (below)

The runtime's one rule for the process environment (bug-1608/1609/1611, `mfb spec
stdlib os`, Concurrency) is that every runtime path that reads or mutates it holds
the env lock (`src/codegen/builtins/os/gen_env.rs:emit_env_lock`), listed per target
by `src/codegen/builtins/os/gen_shared.rs:env_lock_calls`.
`src/codegen/term/core/term/mouse.rs` (the POSIX mouse-inject affordance emitted
into `term::enableMouse` and `canvas::enableMouse`) calls `getenv` on its variable
(`MOUSE_INJECT_ENV_SYMBOL`) and then walks the returned bytes into the mouse
decoder, with no lock. Under musl a concurrent `os::setEnv`/`os::unsetEnv` frees
the value string or the `environ` array that walk reads (bug-1611 measured exactly
that for `fs::tempDirectory`: wrong bytes and SIGSEGV).

It is a test affordance (the variable is set by the mouse fixtures), so a program
only reaches the walk when the variable is set; but the `getenv` itself runs on
every `enableMouse`. Not measured: guess that it faults the same way under churn
when the variable is set.

**Correct behavior:** the read and the walk (or a copy of the value taken under the
lock) hold the env lock, and the enabling members join `env_lock_calls` so the
mutex global and its imports are emitted.

References:

- bugs/completed/bug-1611-linux-fs-tempdirectory-reads-tmpdir-outside-the-env-lock-and-crashes-or-returns-garbage-under-setenv.md (its Blast Radius names this site; its Cause note scoped the fix to `emit_temp_directory`).
- `mfb spec stdlib os` — Concurrency.

## Resolution (2026-12-05)

`term/core/term/mouse.rs:emit_mouse_inject` takes the env lock (`os::emit_env_lock`)
before the `getenv` and releases it (`emit_env_unlock`) after the walk, and
`term.enableMouse` and `canvas.enableMouse` joined `POSIX_ENV_LOCK_CALLS`, which is what
emits the mutex global and attributes its `pthread_mutex_lock`/`unlock` imports to the two
helpers. Windows has no affordance and takes no lock. Spec: `stdlib os` Concurrency.

**Measured** (one box run, ssh -p 2224, Alpine aarch64 musl, 8 cores): a program with two
threads looping `term::enableMouse(TRUE); term::enableMouse(FALSE)` 100,000 times each
while two others loop `os::setEnv("MFB_MOUSE_INJECT", <100 or 200 bytes>)`, `os::setEnv`
of one of 500 other names and `os::unsetEnv` of another 300,000 times each, stdout and
stderr to files. Built with `mfb build --target linux-aarch64` from this tree before and
after the change: before, 3 of 3 runs exit 139 (SIGSEGV); after, 5 of 5 runs exit 0 and
print `done 800000`. The program is a probe, kept out of the tree (its output is a million
escape bytes); the shape test pins the fix on every POSIX target.

Goldens expected to move (not regenerated): `tests/syntax/app/app-mouse-surface`'s
`app_mouse_surface.{linux-aarch64,linux-x86_64,macos-aarch64}.app.ncodesum` (the Windows
one is unchanged) and `app_mouse_surface.macos-aarch64.app.nplan` (four new imports:
`_pthread_mutex_lock`/`_unlock` required by `_mfb_rt_term_term_enableMouse` and
`_mfb_rt_canvas_canvas_enableMouse`). The sums were measured by building `-ncode --app` per
target and comparing sha256; the plan by `scripts/test-accept.sh`. No other fixture with
native goldens names `enableMouse` or `pollMouse`.
