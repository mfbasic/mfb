# bug-1029: a call through a function value that returns a resource union leaks the 16-byte union box

Last updated: 2026-10-10
Effort: medium (1h–2h)
Severity: LOW-MEDIUM
Class: Correctness (memory leak)

Status: Fixed (bs35-agent-a)
Regression Test: `rt_resource_union_box_owner::bug_1029_a_call_frees_the_box_it_returns_whatever_the_callee`

`LET f = mkH` takes `mkH` (`FUNC mkH AS RES Handle`) as a function value, and `f()` is passed straight to a
parameter. The union box that `f()` returns is never freed, and neither is the 112-byte tombstone of the closed file.
A direct call `which("x", mkH())` does not leak.

**Correct behavior:** the box is registered as a statement-scope temporary and freed at the end of the statement;
`alloc_calls == free_calls`, `live_bytes 0`.


## Cause (coordinator, bug-staging-35)

- Rule: a call whose result is a freshly boxed resource union hands that box to the statement, which frees it at statement end, whatever the callee is (a named program function, a function value, or a builtin).
- Where: `src/codegen/engine/value/builder_values/pending_temps.rs:value_yields_fresh_union_box` registers the statement-scope temporary only for a call to a named program function (fail-closed for every other callee kind).
- Fix: decide from the call's result (its type and whether the call produces a new box), not from the callee kind; delete the named-function special case. Measure the builtin case too (the doc never ran it); `--debug` `live_bytes 0` and `alloc_calls == free_calls` on every callee kind.

## Failing Reproduction

Measured on 2026-10-10 with main's compiler (`/tmp/main-dbg-target/release/mfb`, main at 3fa35d543, macOS aarch64):
`N=<n> /tmp/bs19b/bin/probe.sh /tmp/main-dbg-target/release/mfb z_fnval`. N=10: `alloc_calls 42`, `free_calls 22`,
`live_bytes 1280`. N=20: `alloc_calls 82`, `free_calls 42`, `live_bytes 2560`. That is 128 B per call (16 B box plus
the 112 B tombstone). `/tmp/g933/data.txt` is a 6-byte file (`hello` and a newline).

```
IMPORT io
IMPORT os
IMPORT fs
IMPORT tcp
IMPORT collections

UNION Handle
  fs::File
  tcp::Socket
END UNION

TYPE HB
  h AS RES Handle
END TYPE

FUNC openOne AS RES fs::File
  RETURN fs::openFile("/tmp/g933/data.txt")
END FUNC

FUNC which(label AS String, h AS Handle) AS Integer
  MATCH h
    CASE fs::File(f)
      LET text AS String = fs::readAll(f)
      RETURN 1
    CASE tcp::Socket(s)
      RETURN 2
  END MATCH
  RETURN 0
END FUNC

FUNC main AS Integer
  MUT t AS Integer = 0
  FOR i = 1 TO toInt(os::getEnvOr("N", "10"))
    t = t + once()
  NEXT
  io::print(toString(t))
  RETURN 0
END FUNC

FUNC mkH AS RES Handle
  RETURN openOne()
END FUNC
FUNC once() AS Integer
  LET f = mkH
  RETURN which("x", f())
END FUNC
```

## What is known

The bug-1012 fix registers the statement-scope box temporary only for a call to a named function of the program:
`value_yields_fresh_union_box` in `src/codegen/engine/value/builder_values.rs` is fail-closed for every other kind of
call, so a call through a function value gets no temporary. A builtin that returns a resource union goes through the
same fail-closed path by that reading, but the builtin case was NOT measured; no repro was run for it.

Found by the bug-1012 agent while fixing bug-1012 (batch 19).

## Resolution (bs35-agent-a, 2026-11-07)

- `pending_temps.rs:value_yields_fresh_union_box` decides a call from its result: every call node (`Call`,
  `CallResult`, `RuntimeCall`) whose result type is a resource union yields a fresh box unless the result aliases a
  live resource (`value_aliases_live_resource`: a borrowed `get`/`getOr`/`poll` element) or is another arena's
  (`value_is_runtime_managed`). The named-function special case (`self.functions.get(target)`) is deleted.
- The builtin case, measured (`--debug`, N=10, macOS aarch64, main = `/tmp/main-dbg-target/release/mfb`):
  `which("x", collections::get(hs, 0))` and `getOr` were already balanced on main (alloc 52/52, 82/82);
  `collections::reduce(hs, mkH(), pick)` over a one-element list leaked 16 B per call on main (alloc 112, free 102,
  live 160). With the rule above alone, `reduce(empty, seed, f)` double-freed (`double_free_skips 10`): the native
  fold returned the caller's seed box as its result. So `gen_memory.rs:lower_collection_reduce_impl` now keeps the
  rule for a resource-union accumulator, as it already did for a block one: a superseded accumulator box it owns is
  freed (box only), and a result still equal to the seed is a copy of the seed's box
  (`emit_copy_resource_union_box`).
- After: fnval N=10 alloc 42 free 42 live 0, N=20 82/82 live 0; get 52/52; getOr 82/82; reduce one-element
  112/112, N=20 222/222; reduce over an empty list with a call seed 222/222 and a bound seed 192/192,
  `double_free_skips 0`; reduce over three elements with `RETURN acc` 212/212 (main 212/182). A thread
  resource-plane union fixture (`thread-transfer-union-stateless-rt`, `--debug`) reports identical counters on
  both compilers.
- Remaining, filed as bug-1331: a fold over more than one element whose reducer returns a new resource never closes
  the superseded accumulators' resources (fd leak; same on main).
- Spec `memory heap-values` ("Union", the statement bullet) states the call rule and the `reduce` rule.

Expected golden moves: none. Only native code moves (a function-value/`RuntimeCall`/builtin call with a resource-
union result now registers its box; `reduce`/`reduceRight` with a resource-union accumulator gains the box
free/copy); `.ast`/`.ir`/`.run` goldens do not carry native code, and `--artifact collections` passed.
