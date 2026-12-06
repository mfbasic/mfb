> **Cause (coordinator, phase 51).** The mouse-inject affordance in `term::enableMouse`/`canvas::enableMouse` calls `getenv` and walks the value without the env lock. Rule: bug-1608/1609/1611 (`mfb spec stdlib os`, Concurrency): every runtime path that reads the environment holds `emit_env_lock` and is listed in `env_lock_call`. Fix: route it through the shared locked read.

# bug-2050: the mouse-inject test affordance in `term::enableMouse`/`canvas::enableMouse` reads its environment variable with a bare `getenv` and walks the value outside the runtime env lock

Last updated: 2026-11-14
Effort: small (<1h)
Severity: LOW
Class: Correctness (unsynchronized `environ` read; test affordance only)

Status: Open
Regression Test: (proposed) a POSIX program that enables the mouse in one thread while two others churn `os::setEnv`/`os::unsetEnv` (bug-1609's churn shape), run on musl; must exit 0
Found by: bug-1611's Blast Radius, phase 26 (bs45 agent B); not measured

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
