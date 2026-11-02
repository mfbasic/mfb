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
