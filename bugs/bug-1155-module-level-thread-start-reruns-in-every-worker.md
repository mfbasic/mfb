# bug-1155: a module-level `RES … = thread::start(...)` re-runs in every worker, so each worker starts another

Last updated: 2026-11-01
Effort: unknown (localize first)
Severity: MED
Class: Correctness (threads, global initialization)

Status: Open
Regression Test: the probe below as an rt-behavior fixture (expected output: one `worker 7`, then `main 7`)

```
IMPORT io
IMPORT thread

ISOLATED FUNC work(worker AS ThreadWorker OF Integer TO Integer, n AS Integer) AS Integer
  io::print("worker " & toString(n))
  RETURN n
END FUNC

RES g AS Thread OF Integer TO Integer = thread::start(work, 7)

FUNC main AS Integer
  io::print("main " & toString(thread::waitFor(g)))
  RETURN 0
END FUNC
```

Measured on macOS (main-era compilers c6286e619 and the worktree-opts tip 5b47507ae alike;
`perl -e 'alarm 10; exec @ARGV' ./build/modthr.out`): prints `worker 7` three times before
`main 7`, exit 0. Each worker gets its own copy of the program's top-level state, and that copy
runs the module-level initializers - including `thread::start` - so every worker starts another
worker, bounded only by whatever stops the chain (thread limit, teardown timing).

Found by bug-1142's agent (its report's closing note); confirmed by the parent with the probe above.

**The correct behavior a fix produces:** a module-level thread binding starts exactly one
worker per program run (the initializer runs once, in the main thread), or the compiler refuses
a `thread::start` in a module-level initializer with a diagnostic - an owner decision. Either way
the probe prints `worker 7` once.

References: `mfb spec threading` (per-thread copy of top-level state), `bugs/completed/bug-1142-*`.


## Cause (coordinator, bug-staging-33) - owner ruling 2026-11-07: option B

- OWNER RULING: a `thread::start` in a module-level initializer is refused at compile time with a located diagnostic
  (each worker runs its own fresh copy of the module-level initializers, `mfb spec threading`, so a module-level start
  would chain workers). Start threads from `main` (or any function) instead; the diagnostic says so.
- Rule restored: module-level initializers are re-run per worker instance; anything that must happen once per program
  run does not belong there. The check is "this initializer (transitively, through the expression it evaluates) starts
  a thread", asked once where module-level bindings are verified - not a name test on one binding shape.
- Fix: refuse in the verifier's module-level-binding check (a new rule code if no existing one fits; register it and
  its spec row). The probe stops building; `worker 7` can no longer repeat. Spec (threading, language
  modules/globals) and `mfb man thread start` state it.
