# bug-1155: a module-level `RES … = thread::start(...)` re-runs in every worker, so each worker starts another

Last updated: 2026-11-07
Effort: unknown (localize first)
Severity: MED
Class: Correctness (threads, global initialization)

Status: Fixed (bug-staging-33, owner ruling option B)
Regression Test: `tests/syntax/threads/thread-start-module-level-invalid` (both a direct and a
transitive start refused at the binding's line); `src/ir/verify/tests/module_init_thread_start.rs` (7 tests)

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

## Fix

`TYPE_MODULE_INIT_STARTS_THREAD` (`2-203-0151`, error), emitted by `ir::verify`'s module-level
binding loop. `src/ir/verify/module_init.rs:ThreadStarters` solves, once per project, which
functions can start a thread (a fixpoint over the call graph: a body that calls `thread::start`,
calls a project function that can, or hands such a function or lambda to a call); an initializer
is refused when its expression reaches a start, and the diagnostic names the function it goes
through. Storing a function value is not an edge, nor is the entry `thread::start` is given, nor a
call through a parameter/local that shares a project function's name. A start reached through an
imported package's function is refused on the merged project (`verify_semantics` in NIR lowering),
without a source line, the callee spelled `pkg::fn`.

Spec: `threading isolation`, `threading validation`, `language modules-and-packages`,
`language threads`, `diagnostics rule-codes`. Man: `mfb man thread start`.

Measured (worktree compiler vs `/tmp/main-dbg-target/release/mfb` at main 53bf0347a):

| probe | main | fixed |
| --- | --- | --- |
| the doc's probe (module-level `RES g = thread::start(work, 7)`) | builds; prints `worker 7` twice, `main 7`, exit 0; `dbg` shows each worker's `_mfb_rt_thread_trampoline` -> `__mfb_init_globals_modthr` -> `thread::start` | refused: `main.mfb:9 error[2-203-0151 TYPE_MODULE_INIT_STARTS_THREAD]` |
| same start inside `main` | - | builds; `worker 7`, `main 7`, exit 0 |
| `LET answer = startAndWait(7) + 1` (start inside a called FUNC) | builds; every worker fails `7-705-0029` (10 threads already running) | refused at line 14, "(through `startAndWait`)" |
| initializer calls an imported package's `startAndWait` | - | refused at the merged gate: "(through `spawner::startAndWait`)" |

Expected golden moves: none. All 129 committed projects that call `thread::start` (examples and
tests) were built `-ast -ir` with the fixed compiler and none reports the new rule; no golden lists
rule codes (`git grep -l 2-203-0150 -- tests` finds only a Rust test).
