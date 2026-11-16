# bug-2100: a user `RESOURCE … CLOSE BY` binding's record is never freed when its scope drops it (112 B per binding, `live_bytes` grows without bound)

> **Cause (coordinator, phase 31; guess in the doc, NOT traced).** Rule: every `RES` binding's scope drop closes the resource AND frees its record (the reclaim step `emit_resource_block_reclaim`); a user `RESOURCE ... CLOSE BY` is a resource like `fs::File`.
> Place (hypothesis): the bind-site cleanup registration in `src/codegen/engine/control/builder_control/bind_op.rs` and `src/codegen/resource/cleanup/builder_resource_cleanup.rs:emit_resource_block_reclaim` (`OwnedListDrop::Concrete { frees_record, .. }` answers false for a LINK leaf, so no reclaim slot).
> Fix: confirm by the `--debug` arena report (50 `RES db = sql::open(..)` ends at `live_bytes 6400`, the `fs::open` twin at 0); then give the user-resource scope drop the same reclaim as the builtin one: the leaf's answer to "does it free its record" must come from what the close helper actually does, not from the leaf kind. Close still runs once per binding.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: MED
Class: Memory-safety (leak; unbounded in a loop)

Status: Fixed (bug-staging-50, agent A)
Regression Test: tests/runtime/rt_link_resource_record_free.rs (a probe-library `RESOURCE H CLOSE BY p::close`, `--debug` at N = 10 and 20: a binding per pass, an explicit close, a returned record and a listed one; balanced arena, no skipped double free, and each `close <id>` printed once)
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

## Fix

**Mechanism confirmed** (the Cause note's guess). Under the signed debugger the sqlite repro at
N = 1 allocates two blocks in `_mfb_linker_sql_open` and frees neither: the 16-byte `CString`
copy of the path (+0x24) and the 112-byte resource record (+0xcc). The record is the one this
bug names; the `CString` copy is a separate leak of every `LINK` call with a `CString`
argument (filed as bug-2141: 50 `sql::complete("select 1;")` calls, no resource at all, end at
`alloc_calls 51 free_calls 1 live_bytes 800`). The record is never freed because
`resource_record_freed_at_drop` answered `false` for every kind outside its built-in list, so
the bind registered no reclaim slot and the drop's `emit_resource_block_reclaim` ran with
`free_record = false` (buffers and `STATE` only).

**Fix.** `resource_record_freed_at_drop` (now a method) answers a resource with no built-in close
helper from its registered close op: a `RESOURCE … CLOSE BY` op is always a `LINK` function
(`RESOURCE_CLOSE_NOT_NATIVE`), whose close thunk sets the closed bit and frees nothing, and
every producer hands the binding a record in the current arena (the thunk's `AS RES T` wrap of
`RESOURCE_RECORD_SIZE`, the closed default, a transfer's copy). So the drop frees the record,
through the same reclaim split every built-in record-freeing kind uses (bind's reclaim slot,
the owned-list's `frees_record`, a union's `record_free_tags`). The built-in list is unchanged.
Close still runs once per binding (the explicit close keeps the drop registered, whose re-close
is the closed-flag no-op; `deactivate_moved_resource_arguments` only retires built-in closes).

Spec: `mfb spec memory arenas` (the record-freeing kinds now include user resources).
`.ai/resources-packages.md` "LINK close thunks never reclaim the record" corrected: its "verified
flat" was RSS and hid that the reclaim did not free the record.

Measured after:

- The doc's sqlite program (50 bindings, `--debug -O0`): `live_bytes` 6400 -> 800,
  `alloc_calls 100 free_calls 50`; the 800 left is the 50 `CString` path copies (bug-2141), so
  the doc's `live_bytes 0` for THIS program waits for bug-2141. The probe-library twin (no
  `CString`) ends at 0: RED with main's compiler (`MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb
  cargo test --release --test rt_link_resource_record_free`: 3 failed, `alloc_calls 11
  free_calls 1 live_bytes 1120` at N = 10), GREEN with the fix (3 passed).
- Every `tests/rt-behavior/native/*` fixture, built `--debug` with main's compiler and with the
  fix: identical exit code and stdout (md5) on all 28 that build here, `double_free_skips 0`,
  and `live_bytes` down or equal on each (e.g. `native-resource-scope-drop-rt` 2304000 ->
  288000, `native-resource-thread-accept-rt` 320000 -> 96000, `native-declared-resource-union-rt`
  496 -> 160).

Tests: `cargo test --release --test rt_link_resource_record_free` (RED 3 failed with main's
compiler via `MFB_TEST_EXE`; GREEN 3 passed); `bash scripts/test-fast.sh --test
rt_link_resource_record_free --test file_size_budget` (all steps ok; the first run failed the
`no_type_strings` guard — one more `ParameterType::declared(` site — fixed by sharing
`resource_cleanup_symbol`'s closer lookup, `registered_closer`, before the green run).

Goldens expected to move: none. AST/IR are unchanged (codegen only); no fixture with a native
golden (`.ncode`/`.nir`/…, 72 fixture dirs) declares a `RESOURCE`. The `.run` outputs of the
native fixtures are unchanged (measured above).
