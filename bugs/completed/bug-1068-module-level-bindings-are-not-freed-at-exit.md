# bug-1068: the heap values of module-level bindings are not freed at exit

Last updated: 2026-10-11
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness (memory not released at exit)

Status: Fixed
Regression Test: (proposed) a `--debug` test over the six programs below asserting `live_bytes 0` and `alloc_calls == free_calls` at exit

A module-level (global) binding holds its value until the program exits. At exit the value is
not freed: its blocks are still live when the process ends. Every kind measured does it: a
`List OF RES`, a `List OF Integer`, a `String`, a `RES fs::File`, and a `RES fs::File STATE
Cur` (the form this document was first filed for, 128 bytes).

**Owner ruling (2026-10-11):** a module-level binding holds its value until exit, and it must
still be freed during the exit cleanup, not left in use when the process ends. The free
overwrites the memory, which is a security property.

**Owner ruling on the fix (2026-10-11):** when the instance's arena is removed, the teardown
first frees what is marked with the module's own scope: the values of the module-level
bindings, and the records owned by the module (`MODULE_OWNER_TOKEN`). It must NOT free
everything that is still live. A blanket free at teardown would make every leak invisible
(`live_bytes` would always end at 0); only what the module scope owns is released, so a block
leaked by a function still shows as live at exit.

**Correct behavior:** `live_bytes 0` and `alloc_calls == free_calls` at exit in all six
programs; every descriptor a module-level resource holds is closed once (as it is today).


## Cause (coordinator, bug-staging-26)

- Fixed together with bug-1107 (same cause; see 1107's Cause note): the instance teardown frees the module-level bindings' values (user and builtin-package globals) after closing module-owned resources, per the owner rulings above. Place: `src/codegen/resource/module_owner.rs` (instance teardown).

## Failing Reproduction

Measured 2026-10-11 on macOS aarch64 with main's compiler (`/tmp/main-dbg-target/release/mfb`,
main at b6bf0327b) and the batch 22 staging compiler, the same result on both:
`mfb build -q --debug`, run, reading the `arena.0.*` counters printed to stderr at exit
(`SRC=bugs/repro/bug-1068 /tmp/bs22/bin/probe.sh <mfb> <name>`). All exit 0.

| program | module-level binding | alloc / free / live at exit |
| --- | --- | --- |
| `g1` | `MUT gKeep AS List OF RES fs::File = []`, never appended to | 2 / 1 / 48 |
| `g2` | `MUT gInts AS List OF Integer = []`, one append | 3 / 2 / 80 |
| `g3` | `MUT gS AS String = "a"`, one concatenation | 3 / 2 / 16 |
| `g4` | `MUT gKeep AS List OF RES fs::File = []`, one file appended | 8 / 6 / 352 |
| `g5` | `RES g AS fs::File STATE Cur = fs::createTempFile()` | 7 / 5 / 128 |
| `g6` | `RES g AS fs::File = fs::createTempFile()` | 5 / 4 / 112 |

A program with no module-level binding (`io::print("x")` only) ends 0 / 0 / 0.

The programs are in `bugs/repro/bug-1068/`. `g4`:

```
IMPORT io
IMPORT fs
IMPORT collections
MUT gKeep AS List OF RES fs::File = []
FUNC main AS Integer
  RES f AS fs::File = fs::createTempFile()
  gKeep = collections::append(gKeep, f)
  io::print(toString(len(gKeep)))
  RETURN 0
END FUNC
```

`g5`:

```
IMPORT io
IMPORT fs
IMPORT collections
TYPE Cur
  n AS Integer
END TYPE
RES g AS fs::File STATE Cur = fs::createTempFile()
FUNC main AS Integer
  io::print(toString(g.state.n))
  RETURN 0
END FUNC
```

## What is known

How scopes are tracked today (read from the source, not traced):

- A local's scope is compile-time only: binding a heap-owning `LET`/`MUT` pushes an
  `ActiveCleanup::OwnedValue` onto `CodeBuilder::active_cleanups`
  (`src/codegen/engine/builder/mod.rs`), a block remembers the vector's length when it
  starts, and every exit of the block emits the frees for the entries above that length.
  Nothing is stored at run time.
- A module-level binding is never lowered inside a function body, so it has no entry in any
  `active_cleanups` and no free is emitted for it.
- Only resource records carry a run-time owner word. One stored into a module-level binding
  gets `MODULE_OWNER_TOKEN` (all ones) and a node on the per-instance `$module_resources`
  list (`src/codegen/resource/module_owner.rs`). The teardown `_mfb_module_resource_drain`
  closes each listed resource and, by its own module doc, "reclaims nothing".

So the module scope's contents are known: the globals and their types statically, the
module-owned records through the list. The teardown has to free exactly those. The module-level drain at exit (`mfb_module_resource_drain`) closes the resources
a module-level binding holds; nothing frees the bindings' blocks, records or `STATE` payloads
afterwards (guess, from the counters). The constant 48 live bytes in the tables of bug-999,
bug-1043 and bug-1056 (`bugs/completed/`) is this defect: those programs declare one empty
module-level list.

Found during batch 22 (reported by bs22-agent-b for the stateful form; the other forms
measured by the coordinator after the owner's ruling).

## Fix (bs26 fix agent G, with bug-1107)

Status: Fixed. Regression Test: `tests/runtime/rt_module_teardown_frees.rs` (6 tests; red on main's
compiler `/tmp/main-dbg-target/release/mfb`, green with the fix).

The instance teardown `_mfb_module_resource_drain` (`src/codegen/resource/module_owner.rs`,
`lower_module_resource_drain`) now runs three passes, in a frame exit's order (bug-1053):

1. close every module-owned resource still owned by `MODULE_OWNER_TOKEN` (as before), moving its
   node to a reclaim list instead of freeing it;
2. free every module-level binding's value (user and built-in package globals) by the drop a store
   over the binding uses (`lower_store_global`: `emit_owned_value_drop` for a freeable flat value or an
   owned graph, the `String` capacity shadow included), then null the slot;
3. pop the reclaim list: free each node and, for a record still owned by the module token, its
   `File` buffers and `STATE` block and — for a kind whose scope drop frees the record
   (`resource_leaf_drop`) — the record.

Nothing else is freed: a block a function leaked stays live (negative control
`a_block_a_function_leaks_is_still_live_at_exit`: bug-1134's leaking loop ends with the same
`live_bytes` with and without a module-level binding, 1600 B each on this tree). The teardown now
exists whenever the module has globals (`lower_module.rs`, the same condition as the global
initializer), so worker instances (`a_workers_own_globals_are_freed_when_it_returns`: the worker
arena ends alloc == free, live 0) and the canvas graphics thread tear theirs down too.

Measured with `/tmp/g1068/probe.sh target/release/mfb <prog>` (alloc / free / live / double-free
skips): g1 2/2/0/0, g2 3/3/0/0, g3 3/3/0/0, g4 8/8/0/0, g5 7/7/0/0, g6 5/5/0/0;
`crypto::randomInt` 134/134/0/0; seal+open 378/378/0/0; `LET table AS List OF Integer = [1,2,3,4]`
2/2/0/0.

Tests whose assertions encoded this leak, corrected (proof: the owner ruling above — a module-level
value is freed at exit — contradicts each line's premise; only those lines changed):
- `rt_list_element_record_borrow.rs` `assert_no_leak`: the global programs' `(1, 48)` (the global's
  empty list live at exit) → `(0, 0)`.
- `rt_inplace_global_record.rs`: `twice == freed + 1` / `alloc == free + 1` → equal.
- `rt_reserved_result_shrinks.rs` (bug-1009/1010/1011) read the retained bytes as the exit's
  `live_bytes` of a module-level result, which became 0 == 0 (vacuous). It now builds in a helper and
  reads `peak_live_bytes` with a 64 MiB probe allocated once only the result is live; run against
  main's pre-bug-1009 compiler it still fails all four retained cases (e.g. toSet: 74,308,928 vs
  67,108,992), and passes on this tree.
- `rt_arena_grow_in_place.rs` (plan-183-D) read the final list size from the exit's `live_bytes`
  (would fail: 0). Each program now runs twice, the second with a probe of the test's own bound
  allocated after the loop; `peak(probe run) > peak(plain run)` is exactly "no growth step held more
  than the bound beyond the final size", and the final size is `peak(probe run) - bound`. Power
  against a pre-plan-183-D compiler not measured (no such build at hand).
- `rt_global_list_of_res_reassigned.rs`: doc only (its N=10 vs N=40 comparison still discriminates —
  a kept replaced block is no binding's value, so the teardown leaves it live).

### Goldens expected to move

Every program with at least one module-level binding (user globals, or a built-in package that has
module-level tables — `crypto`, and any other package with globals) now emits
`_mfb_module_resource_drain` and the entry's `bl` to it before `_mfb_shutdown` (previously only
programs whose globals reach a resource). Programs that already had it get the globals-free pass
and the reclaim loop. So: native code goldens / `.ncodesum` of every fixture or example with a
global (e.g. `tests/codegen/lowering_programs/bug-1068-g*`, `bug-999-*`, `bug-1072/1073/1074`,
`bug-1081`, `closure_module_state`, `global_string_operand_stores`), `tests/byte-identity/crypto`,
and the thread trampoline's call for worker programs with globals. Runtime stdout unchanged; the
`--debug` report's `free_calls`/`live_bytes` at exit change for those programs (more frees, live
smaller by the globals' bytes).
