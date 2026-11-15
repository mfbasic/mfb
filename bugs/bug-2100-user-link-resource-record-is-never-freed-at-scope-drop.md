# bug-2100: a user `RESOURCE … CLOSE BY` binding's record is never freed when its scope drops it (112 B per binding, `live_bytes` grows without bound)

> **Cause (coordinator, phase 31; guess in the doc, NOT traced).** Rule: every `RES` binding's scope drop closes the resource AND frees its record (the reclaim step `emit_resource_block_reclaim`); a user `RESOURCE ... CLOSE BY` is a resource like `fs::File`.
> Place (hypothesis): the bind-site cleanup registration in `src/codegen/engine/control/builder_control/bind_op.rs` and `src/codegen/resource/cleanup/builder_resource_cleanup.rs:emit_resource_block_reclaim` (`OwnedListDrop::Concrete { frees_record, .. }` answers false for a LINK leaf, so no reclaim slot).
> Fix: confirm by the `--debug` arena report (50 `RES db = sql::open(..)` ends at `live_bytes 6400`, the `fs::open` twin at 0); then give the user-resource scope drop the same reclaim as the builtin one: the leaf's answer to "does it free its record" must come from what the close helper actually does, not from the leaf kind. Close still runs once per binding.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: MED
Class: Memory-safety (leak; unbounded in a loop)

Status: Open
Regression Test: (proposed) a runtime test that opens a user `LINK` resource N times in a loop under `--debug` and asserts `arena.0.live_bytes 0`
Found by: bs48 agent A while measuring bug-1582 (2026-11-15)

A `RES h = p::open(i)` of a project `RESOURCE H CLOSE BY p::close` is closed exactly once
when its scope ends (the close op runs), but its 112-byte resource record is never freed.
The leak is one record per binding, so a loop that opens and drops a native handle grows
`arena.0.live_bytes` linearly. The same loop over `fs::open` ends at 0.

**Correct behavior:** the scope that closes the record frees it (`.ai/resources-packages.md`
"The scope that closes a resource frees its record"; "LINK close thunks never reclaim the
record": the scope-exit `ActiveCleanup::Resource` reclaim is the only thing that frees a
LINK resource's record). `arena.0.live_bytes` is 0 at exit for the program below.

References:

- `mfb spec language resource-management` §15 (closed by lexical drop on every exit path; the
  scope that closes a record frees it).
- `.ai/resources-packages.md` "LINK close thunks never reclaim the record" (claims the reclaim
  half frees it; "verified flat over 40k iterations" was an RSS measurement).

## Failing Reproduction

Worktree compiler at 1f2a9c1f97 + bug-1582 (`mfb build -q --debug .`, macOS aarch64), and the
pre-bug-1515 `/tmp/bughunt-target/release/mfb` alike. The `sqlite3` project of
`tests/rt-behavior/native/native-resource-scope-drop-rt` (its `project.json`), `src/main.mfb`:

```
IMPORT io
RESOURCE Db CLOSE BY sql::close
LINK "sqlite3" AS sql
  FUNC open(path AS String) AS RES Db
    SYMBOL "sqlite3_open"
    ABI (path CString, db OUT CPtr) AS status CInt32
    RETURN db
    SUCCESS_ON status = 0
  END FUNC
  FUNC close(db AS Db) AS Nothing
    SYMBOL "sqlite3_close"
    ABI (db CPtr) AS status CInt32
    SUCCESS_ON status = 0
  END FUNC
END LINK
FUNC main() AS Nothing
  FOR i = 1 TO 50
    RES db AS Db = sql::open(":memory:")
  NEXT
  io::print("done")
END FUNC
```

- Observed: prints `done`; `./build/*.out 2>err; grep arena.0.live_bytes err` → `arena.0.live_bytes 6400` (128 B per binding)
  (both compilers).
- Expected: `arena.0.live_bytes 0`.

With a `cc`-built probe library (`h_open(id, OUT ptr)` mallocs, `h_close` prints and frees; the
probe in `tests/runtime/rt_inline_handler_res_binding.rs`): one `RES h = p::open(1)` in an `IF`
block → `live_bytes 112`; 50 in a `FOR` loop → `5600` (= 50 × 112); the program with no `open`
→ `0`. The close runs once per binding in every case (the probe prints `close <id>` once).
The same 112 B per record shows for a LINK resource returned from a function (`RETURN p::open(1)`,
`RETURN Holder["x", p::open(1)]`, `RETURN [p::open(2)]`), so it is the drop, not the return.

## Root Cause

Not traced (guess): the scope drop of a user `RESOURCE` registers no reclaim slot, the way a
leaf with "nothing to reclaim" (a `canvas` image/font) does not — `setup_owned_list_at`'s
`reclaimable` and the `RES` binding's reclaim slot both ask whether the leaf frees its record
(`OwnedListDrop::Concrete { frees_record, .. }`), and a LINK leaf's answer is likely false.
Start at `src/codegen/resource/cleanup/builder_resource_cleanup.rs:emit_resource_block_reclaim`
and the bind-site cleanup registration in `src/codegen/engine/control/builder_control/bind_op.rs`.

## Goal

- The program above ends with `arena.0.live_bytes 0`; the close still runs exactly once per
  binding.

### Non-goals (must NOT change)

- An explicit `sql::close(db)` before the scope end keeps closing once (the second close is the
  closed-flag no-op) and the record is still freed once.
