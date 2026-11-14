Every one of the open bug documents in `bugs/` is in exactly one table below, grouped
by what the bug affects (check below; it must print the count and an empty list).

Priority is SECURITY, HIGH, MED or LOW: SECURITY when the bug document's `Class:` is
Security, otherwise its `Severity:` line. Rows are ordered by priority, then number;
ordering constraints between bugs, owner decisions and open owner questions are in the
description.

Rules: a bug found while working is filed and gets a row in the table of the area it
affects, in the same commit. A fixed bug's row is removed when its document moves to
`bugs/completed/` (git history keeps the record). A bug in no table does not get done.

Check that every open bug has exactly one row:

```
python3 -c "import re,glob;a=[re.search(r'bug-(\d+)',f).group(1) for f in glob.glob('bugs/bug-*.md')];b=re.findall(r'^\|\s*\[.\]\s*\|\s*(\d+)\s',open('bugs/status.md').read(),re.M);print(len(a),sorted(set(a)^set(b))+[n for n in set(b) if b.count(n)>1])"
```

## Phases (bug-staging-44)

The list of a running phase is fixed when its first agent starts; nothing joins it.
Bugs found during a phase are filed into a later phase. Order is High to Low, top to bottom.

* HIGH 688 and 765: ON HOLD (owner, 2026-10-17). Not scheduled.
* SECURITY rows (980, 1017, 1042, 952, 954+947, 955, 918): not scheduled; they wait for the owner.
* MED 1082: blocked on hardware and a design decision (its doc). Not scheduled.
* Phase 1 (MED): 966, 965, 1015, 985, 964 - on main (0dc51751f).
* Phase 2 (MED): 1085, 1088, 1089 - on main (7bb985ed8). 1087 and 1091
  merged to staging (batch 3).
* Phase 3 (MED): 1098, 1099, 832, 846, 847 (constant keys), 1007 + 1008 - on main (c60f81037).
  847's run-time collision (owner 2026-10-18: raise ErrInvalidArgument) and 1009/1010/1011 -> phase 6.
* **Phase 4 (MED, table order):** 1036, 1104, 905, 831, 845, 931, 932, 827, 863 merged to staging;
  864: owner ruled 2026-10-18 (Ed25519 refused everywhere, ErrInvalidArgument; EC everywhere) -> phase 6.
* Phase 5 (MED): 876, 886, 891, 874, 1021, 945, 833, 913, 914 - on main.
  1022: owner ruled 2026-10-18 (templates follow the builtin rules; the final destination is the bucket) -> phase 6.
* **Phase 6 (bug-staging-25, list fixed 2026-10-31):** 1112 (HIGH), 864, 1108, 1009 + 1010 + 1011 (one fix; owner 2026-10-18:
  reserve then shrink), 847's run-time half, 1022. Nothing else joins it.
  864 left the phase (2026-10-31): its fix (branch `bs25-agent-b`, unmerged) is ~1,500 non-test lines
  and refused P-521 etc. Owner ruled 2026-10-31 (doc): MFBASIC helper, supported set = what every target
  serves (measured). Redo in phase 7, together with 1137 (same Windows key import: use an ephemeral key).
* Phase 6: 1112, 1108, 1009 + 1010 + 1011, 847, 1022 - on main (bf664e651).
* Phase 7: 1138, 1107 + 1068, 1114, 1119 - on main (edd13ef4e).
* Phase 8: 1131, 1120, 1121, 864 + 1137, 1147, 1124 - on main (c6286e619).
* Phase 9: 1038 + 1039, 1060 + 1061, 1115, 1136, 1146, 1149 - on main (796b01e13).
* Phase 10: 1200, 848 + 849, 875, 901, 920 - on main (ac6d9c019).
* Phase 11: 1201, 1134, 1135, 1150, 1148 - on main (84c561eaa).
* Phase 12: 1153, 1100, 1220, 915 + 1260 - on main (8ab1469b3).
* Phase 13: 1035, 1280, 1250, 1270, 1240, 1271 - on main (53bf0347a).
* Phase 14: 1106, 1110, 948, 949, 1281, 1155 - on main (b80bc2cf4).
* Phase 15: 1300, 1094, 850 + 919, 941, 958 - on main (860b6db9f). 1059 traced, not reproduced, stays open (display sleep tested 2026-11-07 with owner consent: not the cause).
* Phase 16: 1310, 1029, 1031, 1086, 1090, 1103, 960, 972, 997, 1118 - on main (85edcf481; full suite green at c0ef47f59 after 997's test model and bug-1303).
* **Phase 17 (bug-staging-36, list fixed 2026-11-07):** LOW in table order: 1330, 1331, 1132, 1332, 971, 973, 1117, 1128, 1002,
  1111. Nothing else joins it. All but 1117 on main (6b2f8c6640; gate green: artifact-gate all 0 diffs, test-accept 1794 passed).
  1117 landed after its own gate (one cell-cluster function and width table on every target).
  Full suite at fbaaa75928: 415 binaries, one failure (rt_http_async_stream, a fixed test port), fixed on main
  by giving that test an ephemeral port.
* **Phase 18 (bug-staging-37, list fixed 2026-11-08):** MED 1360 (filed in phase 17), then LOW in table order:
  1350, 1351, 887, 888, 906, 1005, 837, 934, 828. Nothing else joins it. 839 and 878 wait for 977 and 978
  (their docs), and 879's exact `Fixed` rendering needs 878, so those five are phase 19.
  All but 1360 on main (1d97c5ff09; gate: artifact-gate all 0 diffs, man 1145 passed, test-accept 1801 ran with
  only bug-1304's live-remote fixtures failing, which main's compiler fails too). 1360 (ruled option (b)) landed
  after its own gate (5 proven Windows app goldens; the only other failures were bug-1304's live-remote fixtures).
  Full suite at 1a7ea6ee6d: 415 binaries, one failure (the Windows term gate test still expected sync to
  invalidate; corrected to the present at 2d585466a7).
* **Phase 19 (bug-staging-38, list fixed 2026-11-08):** 977 -> 878 -> 879, 978 + 839, then LOW in table order 829,
  869, 871. Nothing else joins it. On main (gate: artifact-gate all 0 diffs, test-accept 1814 ran with all
  passing after the acceptance program's last two Byte literals, man 1145 passed; 409 proven goldens).
* **Phase 20 (bug-staging-39, list fixed 2026-11-08):** 1305 first and alone (the size-budget splits move code
  many fixes touch), then LOW in table order after 871. Phase 19's full suite (e6d14d7633) failed 5 tests in 3
  binaries that still wrote bare Byte literals or the old csv blank line; fixed at 55c7b35a57.
  1305 on main (4911a7af0c; artifact-gate all 0 diffs, test-accept 1814 passed, no file over budget; full suite
  green there, 416 binaries). Then, list
  fixed 2026-11-08: 1109 (alone: the toInteger rename), and 1390, 865, 866, 867, 872. Nothing else joins it.
  On main (gate: artifact-gate all 0 diffs, test-accept 1817 passed, man 1145 passed; 452 proven goldens; the
  package .mfp copies rebuilt from their migrated sources, libsnd from its pinned 1.5.0 manifest). Full suite at 97e384886d failed 23 tests in rt_resource_model
  (bugs/repro programs still called toInt); fixed at a3bb4b742c, full suite green there (416 binaries).
* **Phase 21 (bug-staging-40, list fixed 2026-11-09):** LOW in table order after 872. A: 986, 1003, 1304, 1130, 855
  (http framing, live-remote fixtures, poll guard, union self-narrowing). B: 892, 1123, 893, 1122, 1127 (fs readers,
  canonical path, isWithin aliases, Windows process poll). Nothing else joins it. Agent numbers: A 1440-1449, B 1450-1459.
  On main (gate: artifact-gate all 0 diffs, test-accept 1817 passed, man 1145 passed; 52 proven goldens). 1127's
  negative-timeout fix landed, but its doc stays open: the `timeoutMs` rename waits on an owner ruling (spec §18.4).
  Windows halves of 1123/893/1127 are unmeasured, because box 206 is unreachable; 893 and 1123 stay open for them
  (owner, 2026-11-09), along with 1127 and 1450's Windows half. They run when the box is back.
  Full suite at 99517e0d13 failed 2 pins in codegen_helper_scratch_release (1130's two new error exits free the
  poll array; fixed at 08bd70ec82). At 08bd70ec82 one cli_dbg timing flake (fixed sleep before attach; fixed at
  9dfe3bef7b). Full suite green at 9dfe3bef7b (421 binaries).
* **Phase 22 (bug-staging-41, list fixed 2026-11-09):** HIGH 1440 first, then LOW. A: 1440, 1126, 870, 1032, 836
  (borrowed MATCH view, constructor form, TRAP expected type, STATE placement, overload no-match). B: 1127, 1306, 1450,
  924, 1040 (spec §18.4 timeouts everywhere, owner ruling; declared vs mangled names). 893 and 1123 (Windows halves)
  wait for box 206. Nothing else joins it. Agent numbers: A 1460-1469, B 1470-1479.
  On main (gate: artifact-gate all 0 diffs, test-accept 1830 passed, man 1146 passed; 22 proven goldens). 1126
  reversed the bug-1021 review per the owner (`T[]` defaults every field). 1127/1450 stay open for their Windows halves.
  1470's inventory is planning/timeout.md (57 members).
  Full suite at 6545068b68 failed 2 syntax-corpus tests (a new fixture's leaf name collided; renamed at
  3151f99849). At 3151f99849 one rt_http_async_stream flake, filed as bug-1308 (15/15 alone).
* **Phase 23 (bug-staging-42, list fixed 2026-11-11):** 1308 first (the only full-suite failure on main), then LOW
  in table order after 1040. A: 1308, 903, 838, 877, 880 (closed-before-answer is ErrConnectionClosed; internal
  names; unlocated error takes the call site; captured LET; wrapper stack args). B: 882, 936, 937, 1058, 1062
  (inferred type fully known; source callee names; one error one report; located merged-package diagnostics).
  1041 waits for its owner decision. Nothing else joins it. Agent numbers: A 1480-1489, B 1490-1499.
  On main (gate: artifact-gate all 0 diffs, test-accept 1840 passed, man 1146 passed; 170 proven goldens: 107 bug-838
  only, 47 838+903, 12 1308, 4 build.logs). 937 stopped: a clean Unknown reaches a builtin (bug-1491 first). 877's
  top-level target is a located error under `mfb man lambda`'s contract (coordinator ruling). Filed: 1480, 1481,
  1490, 1491. Full suite at 330d3ed748: one stale pin (rt_codegen_forms fib, a shared_exit_ proxy bug-838's cold exits
  moved; fixed with proof at 1c9ad0cfab). Full suite green at 1c9ad0cfab (4661 s).
* **Phase 24 (bug-staging-43, list fixed 2026-11-11):** LOW in table order after 1062. A: 1491, 937, 1391, 1400, 1080
  (fields only on field-bearing types; one error one report; one table for accepted forms and messages; a literal's
  own precision; one default constructor per type). B: 1301, 1302, 856, 907, 908 (immediates by bits; the harness
  makes its scratch dir; the format carries only what is read; a package's views agree). 1490 waits for an owner
  ruling (`pkg::member` vs the dotted form in ~1016 golden lines). 930/946/1151 skipped (946 after the behaviour
  fixes, 1151 needs a quiet host). Nothing else joins it. Agent numbers: A 2000-2009, B 2010-2019.
  Gate green (artifact-gate all 0 diffs, test-accept 1840 passed, man 1146 passed; 196 proven goldens, 6 obsolete
  removed). Fixed: 1491, 1391, 1400, 1301 (+2011 from its review: a fold leaves nothing it made dead), 1302, 856,
  907, 908. Stopped: 937 (two more clean Unknowns, bug-2000 and bug-2001; the full fix moves 331 build.logs; owner
  ruling), 1080 (the default is ~10 KB of ~17 KB a statement; the literal form alone is 6-8 KB; owner ruling).
  Filed: 2000, 2001, 2002, 2010, 2011.
* **Phase 25 (bug-staging-44, list fixed 2026-11-12):** HIGH in table order. A: 1583, 1960, 1540, 1545, 1720
  (a trapped discard closes like a plain one; ownership per declaration; stores by register class; one type identity
  for the template binder; fmod propagates non-finite). B: 1660, 1620, 1621, 1625, 1568 (an incomplete frame raises;
  no signal to a reaped pid; spawn setup failures raise; reads drain pending writes; INCLUDES of an imported union).
  Nothing else joins it. Agent numbers: A 2020-2029, B 2030-2039.
  Round 1 done 2026-11-12; not yet reviewed, merged or gated (the run stopped there at the owner's request).
  Fixed on agent branches: A `bs44-agent-a` 1583, 1540, 1545, 1720; B `bs44-agent-b` 1660, 1620, 1621, 1625, 1568
  (1621's Windows half read, not measured: box 206 unreachable). Stopped: 1960 (no declaration identity exists in
  IR/NIR or the `.mfp` owner table; the fix changes the package format: owner ruling; finding in its doc on
  `bs44-agent-a`). Filed: 2030 (on `bs44-agent-b`). Golden moves predicted by B (http, process, fs, tls, thread
  byte-identity; six http build_replay `.ir`) wait for step E. Full suite on main 57f6705b0e: no record (two runs
  stopped before finishing).
* Review 2026-11-14 (HEAD 090201c9df, release build): all 431 open docs re-run or source-checked, one agent per area
  (results in /tmp/bugreview, not committed). 411 reproduce as filed; 18 cannot be measured on macOS (Windows or Linux
  halves, box 2226/206, a slow resolver, load-only timing, owner rulings); 1946's behaviour is fixed (its row says what
  is owed); 1033's row text corrected. Partly fixed, still open: 857, 884, 910, 974. Duplicates/overlaps to fold when
  worked: 2001 = 1921; 857 item 2 = 1985; 1772 = 1626 item 4. Stale doc titles: 688, 765 (their Status lines are current).
* Later phases: the rest of HIGH (1560, 1584, ...), then MED, then LOW, in table order.

## Resources and STATE

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1515   | HIGH     | a resource produced straight into a container inside an inline TRAP handler is never closed, so buffered writes are lost on a clean exit (`ir/resource_hoist.rs:hoist_block` skips handler bodies; the handler gap of bug-695, pairs with bug-1580) |
| [ ]  | 1583   | HIGH     | a resource produced by a bare expression statement under an inline `TRAP` (`fs::open(p, "read") TRAP … END TRAP`) is never closed (fds run out at the 62nd pass under `ulimit -n 64`); `expectTrap`/`expectNTrap` on a producer leak the same way |
| [ ]  | 1960   | HIGH     | a `RES` binding named like a sibling-scope `RES` that floats into a `List OF RES` takes over that float: it is never closed at its scope (unflushed write, fd exhaustion in a loop), or the build fails with an internal "has no owned-list" error (`resource_escape.rs` keys owners by name) |
| [ ]  | 1968   | HIGH     | `x.state = v` on a non-resource binding (Integer, record, String, List, parameter) has no diagnostic and builds; an Integer target segfaults at run time and heap targets are written silently |
| [ ]  | 1511   | MED      | reading a closed resource in a WHEN guard, a CASE value or a LOOP UNTIL condition is not `TYPE_USE_AFTER_MOVE`; it builds and fails at run time with 7-703-0004 (`ir/verify/mod.rs:collect_local_reads_op`) |
| [ ]  | 1529   | MED      | `thread::transfer` of a resource-union binding (`RES s AS Stream`) or a `List OF RES` element leaks the sender's 112-byte tombstone record per transfer (`live_bytes 22400` after 200): `emit_resource_block_reclaim` skips a `moved` record and only the bare-binding path compensates |
| [ ]  | 1580   | MED      | a `RES` binding inside an inline `TRAP` handler is rejected as `TYPE_RESOURCE_REQUIRES_RES` ("bind it with `RES`"): `resource_escape::walk_statement` never walks `Trapped` handlers |
| [ ]  | 1581   | MED      | a function-level `TRAP` handler runs before the function's own `RES` are closed, while §8.6 rule 3 and the `TYPE_USE_AFTER_MOVE` check say they close first; the handler sees an unflushed buffered file (owner: pick which side is right) |
| [ ]  | 1582   | MED      | `LET hd = Holder["x", fs::open(...)]` / `LET xs = [fs::open(...)]` then `RETURN` is rejected as `TYPE_RESOURCE_RETURN_ORDER` naming the internal `$res_tmp0` (bug-695 hoist vs bug-291 order check); the suggested fix cannot be written |
| [ ]  | 1762   | MED      | `WITH` over a resource has no diagnostic: through a record's RES field it reaches native lowering as "WITH target … is not a record"; on a bare RES only the Unknown cascade; the MFB_PARSE_RECORD_FIELD_ASSIGNMENT hint recommends exactly that WITH |
| [ ]  | 1781   | MED      | a `RES f` anywhere in a function makes every other binding named `f` in it (sibling block, before or after) fail with `TYPE_RES_REQUIRES_RESOURCE`: `ir/verify/ops.rs` decides "declared RES" by name in `current_owners` |
| [ ]  | 1802   | MED      | `canvas::setGroup` does not take over an image that reaches it through a helper function's returned `DrawItem`; the caller's scope closes the image, the group draws nothing, and later use is not flagged as use-after-move |
| [ ]  | 1922   | MED      | `collections::append`/`insert`/`prepend`/`set` of a resource whose `STATE` disagrees with the element `STATE` passes every check and dies in native lowering; list literals and constructors already refuse it |
| [ ]  | 1963   | MED      | closing a resource in an IF arm that ends with `CONTINUE`/`EXIT` gives a false `TYPE_USE_AFTER_MOVE` on every later read in the loop body: `check_resource_moves`'s `diverges` counts only RETURN/FAIL/os::exit (as spec §14.9 does) |
| [ ]  | 1964   | MED      | a closure that captures a resource and outlives its scope (returned, or appended to an outer list) leaks one 112-byte block per captured resource (`live_bytes 11200` after 100 closures); returning the resource in a list leaks nothing |
| [ ]  | 1920   | LOW      | a `Map OF K TO RES R STATE T { … }` literal does not parse (the literal's value type takes `RES` but not `STATE`), so not even an empty map of stateful resources can be written as a literal; five parse errors for one clause |

## Canvas and graphics

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [*]  | 688    | HIGH     | Vulkan canvas parity with Metal: V1 to V4 fixed and Windows presents through a swapchain. The 10,000-item render on the Intel GPU (box 206) is down from 106 to 58 ms a frame for squares and circles and from 108 to 92 for the sweep's polygon quads (bug-staging-23: the coverage shader's centre sample is straight-line code), still as large as the program's own 94 ms a present, so not closed; what is left is the size of the one live shader and the polygon edge walk. The cold pipeline compile went from 35 s to 67 s (bug-996 takes it off the first frame). Linux present is bug-1082 |
| [*]  | 765    | HIGH     | Canvas renders 100,000 color-changing dots under 30 PPS / 30 FPS. The frame cap is gone (2026-10-12: a frame past one frame buffer is drawn in passes, every frame a GPU frame on Metal and Vulkan): plan-175 (A to D) made a paint-only change a refresh in place and an unchanged `present` copy-free: 34 PPS / 35 FPS on Metal and 11 / 12 on box 206, both headless. Left: confirm 30 / 30 on Metal in a real window, the worker's compare and per-frame block upload (57 ms a `present` at 100,000 on box 206), and the Intel GPU's own draw time |
| [ ]  | 1082   | MED      | on Linux a windowed Vulkan canvas frame is read back and blitted, never presented through a swapchain (split from 688; blocked on a real-GPU Linux box and the GTK4 surface decision) |
| [ ]  | 1729   | MED      | a two-line canvas app (`setMode`, `present([])`) lowers 483 functions / 483,836 instructions in 9.45 s / 465 MB: the whole `canvas` package and its reach (pngDecode, inflate, color tables, glyph cache) are kept as DCE roots |
| [ ]  | 1800   | MED      | a `canvas::Arc` with a large angle hangs the renderer: `__canvas_wrapAngle` steps one turn per iteration (1e10 rad: 17 s CPU; above ~1e16 it never finishes), software and Metal |
| [ ]  | 1805   | MED      | a Round- or Square-capped Arc with `endAngle < startAngle` draws a notched reflex arc instead of only its two end caps as the spec requires (bug-1088 fixed only Butt) |
| [ ]  | 1804   | LOW      | `canvas::loadImage` outside `Mode.Canvas` reads and decodes the whole file before its mode check, so it reports `ErrPathNotFound`/`ErrBadImageFile` instead of `ErrWrongMode` |

* Partial fix landed: 10,000 squares 110 → 58 ms on box 206. Render is still about 93 ms at 10,000 moving quads.
* 765: after plan-175 (`planning/completed/plan-175-A-canvas-geometry-identity-split.md`), 100,000 changing dots run at 34 / 35 on Metal and 11 / 12 on box 206, headless (bug-765, "Re-measured after plan-175-A and plan-175-D"). Box 206's goal is set from the Intel draw cost, not 30 (owner ruling 2026-10-12).

## App windows and GTK

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1803   | MED      | in a spawned thread `app::getMode()` reports `Console` (a zeroed per-arena mode word), so every Canvas-gated `canvas::` call there raises `ErrWrongMode` |

## Terminal and input

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1783   | MED      | single-key mode clears only `ECHO`/`ICANON` (`emit_apply_raw_mode`): with `ISIG`/`IXON`/`IEXTEN` on, Ctrl+S/Q/V/O are eaten by the tty, Ctrl+Z/Ctrl+Y stop the process and Ctrl+\ kills it, none reaching `io::readKey`, and Ctrl+Z/Ctrl+\ leave the tty raw |
| [ ]  | 1784   | MED      | `io::input` under `term::on` writes its prompt straight to the terminal at the physical cursor and the tty echoes there, bypassing the shadow grid: the prompt lands on the wrong row after `moveTo` without `sync`, and the text survives `term::clear()`+`sync()` |
| [ ]  | 1865   | MED      | windows-x86_64: a timed stdin read (`io::readKey(t)`) on a pipe whose writer closed raises ErrTimeout on every call instead of ErrEndOfFile: `emit_poll_input` never checks whether `PeekNamedPipe` failed (read from generated code, not run) |
| [ ]  | 1908   | MED      | a wheel turn with Shift, Ctrl or Alt held is reported as a button press (`Down Left`/`Down Middle`) by `canvas::pollMouse` and `term::pollMouse`: the decoder treats only codes 64/65 as the wheel, while the canvas handlers add modifier bits |
| [ ]  | 1923   | MED      | an untrapped error while TUI mode is on writes its banner to the alternate screen before exit's automatic `term::off` leaves it, so the user sees no message (exit 255, blank screen) |
| [ ]  | 1785   | LOW      | the `AttributedString` overload of `term::drawText` draws runs with the span's bold/underline only, while fg/bg fall back to the pen: with `setBold(TRUE)` in effect an attribute-free AttributedString is not bold but the same String is |
| [ ]  | 1786   | LOW      | only SIGINT/SIGTERM run the term teardown: SIGHUP, SIGQUIT (Ctrl+\) and SIGTSTP (Ctrl+Z) leave the tty in single-key no-echo mode on the alternate screen (no restore on CONT), against `mfb man term off`'s exception list |
| [ ]  | 1787   | LOW      | the 25 ms `INPUT_DELAY_MS` escape timer also finalises a half-arrived UTF-8 key: `\xe6` then `\x97\xa5` 20–60 ms later is skipped as ill-formed by `readKey`/`readGrapheme`/`readScalar`; the same bytes from a pipe decode `日` |
| [ ]  | 1788   | LOW      | `term::measureText`/`drawText` give an emoji presentation sequence (`U+2764 U+FE0F`) and a keycap (`1 U+FE0F U+20E3`) one cell (`lower_cell_cluster_helper` takes the first non-zero `charwidth`) where terminals give two, so the next cluster lands in the emoji's second cell |
| [ ]  | 1801   | LOW      | `term::sync` re-emits every multi-scalar grapheme cell (é, flags, ZWJ emoji) every frame even when nothing changed (`present.rs` force-emits pooled cells), against "only the cells that changed" |

## Collections

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1540   | HIGH     | `collections::replace` on a `List OF Float` with a Float variable `old`/`new` fails the build with an internal encoder error (`str_u64` given `d0`): the spill uses `store_u64` where it needs `store_value_at` |
| [ ]  | 1545   | HIGH     | a template call rejects a function argument whose parameter type is a template instantiation, so `sortBy`/`any`/`groupBy`/… over `zip` results (`Pair OF (…)`) or `Box OF T` lists cannot be written; the message spells `Pair$Integer$String` (bug-697) |
| [ ]  | 1542   | MED      | a String `reduce`/`reduceRight` result leaks one block per call when the call is itself an argument and has a temporary argument (list literal, `take(...)` result, computed seed) |
| [ ]  | 1880   | MED      | a bare `[]` at a generic parameter nothing else binds passes shape as `List OF Unknown` and then dies unlocated in native lowering (`sort/take/drop/chunks/window/toSet/zip`), is reported at the wrong later call, or silently instantiates a user template over `Unknown` (`Box$Unknown`) |
| [ ]  | 1974   | MED      | a map loop's `MapEntry` cannot be a List element or Map value (`[kv]`, `append([kv], kv)`): native lowering fails unlocated ("packed payload does not support type 'MapEntry OF …'") |
| [ ]  | 1543   | LOW      | `collections::repeat` failing with ErrOutOfMemory (oversized count) leaks a list-sized block per call, in both the copying and self-update forms |

## Strings and Unicode

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1650   | HIGH     | `io::print`/`io::write` and every `astrings::` member accept a `Scalar`, record, union, enum, `List` or `Error` for their `AttributedString` parameter with no diagnostic; the program segfaults or prints raw arena memory (`registry/unify.rs:leaf_matches` stays coarse for the two nominals bug-638 left) |
| [ ]  | 1502   | MED      | `strings::lineBreaks` is quadratic (80,000 scalars about 30 s; 600,000 did not finish): `__strings_lbPush` appends to a list parameter and copies the table per unit |
| [ ]  | 1503   | MED      | `encoding::htmlEscape`/`htmlUnescape` (and `net::percentDecode`) are quadratic: one `strings::mid(text, i, 1)` per scalar rescans from the start (256,000 characters about 70 s) |
| [ ]  | 1504   | MED      | `regex::replace`/`split`/`findAllMatches` cost match count times text length: each match re-slices the subject with `strings::mid` (240,000 scalars: `replace` 7.3 s, `count` 0.07 s) |
| [ ]  | 1505   | MED      | `astrings::toMarkdown` (attribute lookup per scalar) and `strings::replace` on an AttributedString (`mid` at every position) are quadratic: 160,000 scalars take 81 s and 54 s |
| [ ]  | 1605   | MED      | on Linux `fs::listDirectory`, `canonicalPath`, `currentDirectory` and `os::executablePath` copy non-UTF-8 file-name bytes into a String unchecked (the fs side of bug-1623) |
| [ ]  | 1623   | MED      | `os::getEnv`/`getEnvOr`/`environ` copy non-UTF-8 env bytes into a String unchecked, so the String is invalid; `os::args`/`prog` raise ErrEncoding for the same bytes |
| [ ]  | 1646   | MED      | `astrings::removeAttribute` over part of a losing span gives its right flank a new higher `start`, so the flank outranks the winning span (removing size 10 at scalar 0 under a later size-20 span flips scalars 1..9 to size 10) (`__astrings_splitSpan` + `helper_is_winner.rs`) |
| [ ]  | 1500   | LOW      | `strings::upper`/`lower` use Unicode 17 case mappings (Rust `char`) while `caseFold`, the classifiers and regex use 16.0: for 28 scalars (U+A7CE/D2/D4, Beria Erfe U+16EA0..) `lower(a)=b` but `caseFold(a)<>caseFold(b)`, and regex `(?i)` misses the pair |
| [ ]  | 1501   | LOW      | regex `(?i)` character classes test only the subject's lower/upper form and never fold the class members: `[ς]` misses `Σ` but `[Σ]` matches `ς`; `(?i)[K]`/`(?i)[ſ]` disagree with the same letter outside brackets |
| [ ]  | 1648   | LOW      | `strings::normalizeNfc`'s run-time canonical ordering is a bubble sort: a run of alternating-ccc marks is quadratic (16k→32k scalars: 0.10→0.43 s user); the result stays correct |
| [ ]  | 1898   | LOW      | a UTF-8 BOM at the start of a `.mfb` file is `MFB_LEX_UNEXPECTED_CHARACTER \u{feff}`, so a BOM'd hello-world does not build, yet `mfb fmt --check` calls the same file formatted |

## Numbers (Float, Fixed, Byte, Money)

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1720   | HIGH     | `Float MOD` with an inf/NaN dividend or a NaN divisor returns a finite garbage remainder (`(67.0 / 0.0) MOD 10.0` = 6.00) instead of NaN, so ErrFloatNaN is never raised: `gen_fmod.rs:emit_float_fmod` dropped musl's non-finite prologue |
| [ ]  | 1520   | MED      | `toString` of an Integer/Byte literal with leading zeros prints the source spelling (`toString(007)` is `007`, `toString(0_7b)` is `07`): the `toString` constant folds copy the lexer's un-canonicalized text |
| [ ]  | 1524   | MED      | `Fixed` multiply rounds toward negative infinity while divide truncates toward zero: `(-0.1F)*0.1F <> -(0.1F*0.1F)` (`emit_fixed_multiply_or_branch` arithmetic-shifts the 128-bit product) |
| [ ]  | 1687   | MED      | an out-of-range literal used as an operator operand is never range-checked: `1 + 9223372036854775808` prints `-9223372036854775807`; `1F + 4294967296F` and `1m + 99999999999999999m` fail unlocated ("constant … is out of range while lowering"); `1.0 + 1e999` traps at run time |
| [ ]  | 1891   | MED      | a numeric literal passed straight to an overloaded builtin skips the range check: `toString(9223372036854775808)` prints the spelling, `toString(-9223372036854775809)` prints `9223372036854775807`, `toString(1e400)` prints `f64::MAX` |
| [ ]  | 1932   | MED      | `Fixed` `^` (and `math::pow` with a whole exponent) multiplies n times flooring each step, so the result drifts (`1.0001F ^ 100000F` = `22015.569…` for `22015.594…`) and a large exponent runs 2^31 multiplies (3.7 s); the spec calls the loop "exact" (`emit_fixed_pow`) |

## Data formats (datetime, JSON, CSV, base64)

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1600   | MED      | `datetime::parse` `h`/`hh` accepts hour 0 and 13..23 on the 12-hour clock (`"13 PM"`, `"13 AM"` → 13:00, `"0 PM"` → 12:00, no error): the bound runs only on the folded 24-hour value |
| [ ]  | 1601   | LOW      | `addDays`/`addMonths`'s fixed-offset fast path returns a `DateTime` whose second count is outside the `Integer` range instead of the documented `ErrOverflow`; the error surfaces later from `resolve` |
| [ ]  | 1602   | LOW      | `civil` (unconditional ±86400 `resolveLocal` probe), `resolve` (`days*86400`) and `toMillis`/`toNanos` raise `ErrOverflow` for results that fit, within one day/second of the `Integer` edges |
| [ ]  | 1607   | LOW      | on linux glibc builds a `TZ` change made with `os::setEnv` after the first local-time query is ignored (`localtime_r` without `tzset`); musl and macOS builds follow it |
| [ ]  | 1782   | LOW      | `datetime::format`, `parse` and `parseIso` are quadratic in pattern/value length via per-scalar `strings::mid` (4x per doubling), the bug-1503 idiom |

## Crypto and TLS

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1606   | HIGH     | on Linux (OpenSSL) `tls::poll` reports an idle TLS 1.3 socket readable once the server's NewSessionTicket arrives, and the read that follows blocks; the committed fixture `tls-poll-list-rt` hangs on all 5 Linux flavors |
| [ ]  | 1747   | HIGH     | on macOS `tls::listen`/`http::serverSSL` segfault (SIGSEGV in `CFRetain`, exit 139) when `certPath` is a PEM holding a private key (swapped cert/key arguments); Linux raises ErrTlsFailed as documented |
| [ ]  | 1748   | HIGH     | on macOS a TLS listener strands every connection past 16 pending: the `LCTX_RING_CAP` ring-full path drops the `nw_connection` without cancelling it, so 17 of N concurrent clients are served and the rest hang in their handshake; HTTPS `handleRequest` stalls under 30 parallel GETs |
| [ ]  | 1749   | MED      | on Linux `tls::poll` never reports readiness after the peer's `close_notify` while TCP stays open (`poll(sock, 1000)` waits and returns FALSE) although the next `tls::read` raises ErrConnectionClosed at once |
| [ ]  | 1760   | MED      | macOS `crypto::sign` accepts a NIST private key of another curve's length (P384/P521 given a P256 key, …) and signs with the requested curve's digest, so the signature verifies under no key; d = 0 or d ≥ n raises ErrUnknown, not ErrInvalidArgument |
| [ ]  | 1820   | MED      | macOS `tls::poll(sock, 0)` returns FALSE for bytes the peer sent hundreds of ms earlier and for a peer close (`poll(1)` TRUE, `tcp::poll(0)` TRUE); `http::ready` inherits it over HTTPS |
| [ ]  | 1752   | LOW      | the Linux TLS server resumes TLS 1.3 sessions (python `session_reused=True`) while `mfb man tls` says there is no session resumption and macOS does not resume (no `SSL_CTX_set_num_tickets`/`SSL_OP_NO_TICKET`) |
| [ ]  | 1753   | LOW      | on macOS `tls::read` reports a forged or corrupt record (bad MAC) as ErrConnectionClosed where Linux reports ErrTlsFailed: every receive-side protocol failure on macOS is classified as a peer close |

## Networking and HTTP

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 980    | SECURITY | the HTTP chunked decoder accepts framing llhttp (and RFC 9112) rejects (builds on 859's rule) |
| [ ]  | 1017   | SECURITY | on Windows, `http::respondPath` still answers 403 vs 404 by existence for a `..\` traversal (bug-862's oracle, through a backslash) |
| [ ]  | 1042   | SECURITY | `net::toUrl` does no IDNA (UTS #46) host processing: a non-ASCII or `xn--` host is stored as written (what bug-979 left; owner decided: a documented difference for now) |
| [ ]  | 1663   | SECURITY | one idle TCP connection blocks an HTTPS `http::handleRequest` loop indefinitely: the TLS handshake inside `tls::accept` has no deadline (bug-507 deferred this; its reason is gone since bug-736) |
| [ ]  | 1665   | SECURITY | `Transfer-Encoding` is not a reserved header: a caller header gives `http::write` both CL and TE, and a handler header gives the server CL plus TE; header names and methods are never checked to be tokens |
| [ ]  | 1674   | SECURITY | the server's strict header parse still accepts header names that are not tokens (`Transfer-Encoding\x0b`, `X Transfer-Encoding`) and NUL / bare CR / control bytes in values |
| [ ]  | 1660   | HIGH     | the http client returns a truncated response as complete: a body shorter than its `Content-Length`, a reset mid-body, or a head with no blank line comes back `200 ok=TRUE` |
| [ ]  | 1661   | MED      | the http client returns a `1xx` interim response (`103 Early Hints`, `100 Continue`) as the final response and drops the real `200` (RFC 9110 §15.2; the man page documents the wrong behavior) |
| [ ]  | 1662   | MED      | the client's response buffering is O(n²) (32 MiB on loopback about 13 s): bug-986 put `PendingState.method` after `raw`, which turns off bug-430's in-place append; chunked responses rescan from the start on every read |
| [ ]  | 1664   | MED      | the http server sends a body and `Content-Length` on replies to `HEAD` and on `1xx`/`204`/`304`, and lets a handler's `1xx` go out as the final response |
| [ ]  | 1666   | MED      | a response header holding a non-UTF-8 byte (Latin-1 `é`) fails `http::read` with "malformed status line" instead of parsing |
| [ ]  | 1669   | MED      | multipart parsing: a `;` inside a quoted filename truncates it, `boundary=` is matched inside `xboundary=`, and parameter names are case-sensitive |
| [ ]  | 1750   | MED      | over TLS `http::handleRequest` never delivers the documented `400 Bad Request` to a peer that closes mid-request: the response `tls::write` raises after the read-side close, so the client gets a bare close or a `decode_error` alert; TCP delivers the 400 |
| [ ]  | 1821   | MED      | `tcp::write(s, [])`, `udp::send(s, a, [])`, `tls::write(s, [])` raise ErrInvalidArgument for a bare `[]` literal while an empty bound `List OF Byte` is sent (bug-497's header check sees `List OF Unknown`); udp man says a zero-length datagram is valid |
| [ ]  | 1822   | MED      | `http::handleRequest` never writes `100 Continue` for `Expect: 100-continue`: curl POST goes from 0.7 ms to 1.004 s, and a client without a fallback timer gets 408 after 10 s (RFC 9110 §10.1.1) |
| [ ]  | 1667   | LOW      | the client accepts status `99999`/`0`/`20`/`0200` and an empty version, and a bare-LF response ends up inside `reason` with empty headers |
| [ ]  | 1668   | LOW      | the server accepts and routes a malformed request line: empty target (`GET  /x` hits the `/` route with path `""`), non-`/` target, any version, extra tokens, `#fragment` |
| [ ]  | 1949   | LOW      | `tls::connect` to a port with no listener raises `ErrTlsFailed` ("TLS handshake … failed") on macOS; the man page lists `ErrNetworkFailed` for exactly this, and the transports spec reserves `ErrTlsFailed` for handshake, certificate and protocol failures |
| [ ]  | 1981   | LOW      | `net::lookup`/`ping`, `tcp::listen`/`connect` and `udp::bind` silently truncate `host` at an embedded NUL (`"127.0.0.1\0garbage"` is used as 127.0.0.1) where `fs` raises ErrInvalidArgument (sibling of bug-1622) |

## File system, I/O and OS

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1603   | SECURITY | on linux-x86_64 and linux-riscv64, `fs::openFileNoFollow`/`openWithin` fall back to a plain open when `openat2` is ENOSYS and then follow every symlink: the fallback's `O_NOFOLLOW` is the AArch64 bit `0x8000` (`O_LARGEFILE` there) (`gen_open.rs:open_flag_set`); fixture `fs-nofollow-symlink-rt` fails under Rosetta |
| [ ]  | 1608   | HIGH     | four-argument `process::spawn` calls `setenv`/`unsetenv` in the fork child: if another thread is in `os::setEnv` then, glibc hangs forever on the inherited env lock and on musl the child dies of a fault signal |
| [ ]  | 1609   | HIGH     | on musl `datetime::localOffset` segfaults while another thread calls `os::setEnv`/`unsetEnv`: libc's internal `getenv("TZ")` is not covered by the runtime env lock |
| [ ]  | 1611   | HIGH     | linux `fs::tempDirectory` reads `TMPDIR` with a bare `getenv` outside the env lock; while another thread runs `os::setEnv` it segfaults (musl: 3/3 aarch64, 2/2 x86_64) or returns freed, ill-formed UTF-8 paths |
| [ ]  | 1620   | HIGH     | `process::signal` after `waitFor` reaped the child still calls `kill(pid)`, so a recycled pid gets the signal; the scope-drop path checks `PROC_REAPED`, signal does not |
| [ ]  | 1621   | HIGH     | `process::spawn` with a `cwd` it cannot enter (missing, a file, mode 000) runs the child in the parent's directory with no error; env names `setenv` rejects (`""`, `A=B`) are silently dropped |
| [ ]  | 1625   | HIGH     | on a buffered `"rw"` File (disk or `openData`), `readLine`/`readAll`/`readAllBytes`/`eof` do not flush pending writes first: the read returns stale bytes and the held write later lands at the wrong offset |
| [ ]  | 1604   | MED      | on Linux `fs::readText`/`readBytes`/`readAll` size the read with `lseek(SEEK_END)`, so `/proc` and `/sys` files raise ErrReadFailed and `/proc/self/cmdline` comes back `""` with no error |
| [ ]  | 1610   | MED      | a program ended by SIGTERM or SIGINT leaves its non-detached spawned children running (the handler's `_mfb_shutdown` never kills them); every other exit path kills them as documented |
| [ ]  | 1612   | MED      | a SIGINT/SIGTERM landing right after a buffered-stdout drain's `write` makes the handler drain the same 4 KiB again, so the output ends with a duplicated block (macOS 3/12, musl 5/12, glibc 8/12) |
| [ ]  | 1613   | MED      | a process-group SIGINT reaching a `process::spawn` child between fork and exec runs MFBASIC's handler in the child, which prints the parent's buffered stdout a second time (musl 9/12, glibc 8/12, macOS 3/30) |
| [ ]  | 1617   | MED      | a program stopped by SIGINT/SIGTERM drops a buffered `fs::File`'s pending bytes while still draining buffered stdout; `os::exit` keeps them (same mechanism as bug-1610) |
| [ ]  | 1622   | MED      | `process::spawn`/`shell` cut an argv entry, the shell command, `cwd` or an env value at an embedded NUL (`"echo kept\0; echo dropped"` runs only `echo kept`) instead of raising ErrInvalidArgument |
| [ ]  | 1624   | MED      | a worker reading stdin hangs forever after `stdinLogCap` (4 MiB) when `main` never reads, because `main`'s automatic stdin subscription never advances |
| [ ]  | 1627   | MED      | `thread::transfer` of an `fs::File` after `fs::readLine` loses the read-ahead, so the receiver gets ErrEndOfFile instead of the next line (the read-side twin of bug-1121) |
| [ ]  | 1629   | MED      | `process::receive`'s 1 MiB line cap cuts inside a multi-byte character, so valid UTF-8 output raises ErrEncoding and the whole line is lost |
| [ ]  | 1631   | MED      | on macOS one `io::print`/`write`/`writeError`/`fs::writeText` of 2^31 bytes or more raises ErrWriteFailed with 0 bytes written, and `fs::readText`/`readBytes` of such a file raise ErrReadFailed: one `write(2)`/`read(2)` gets the whole length, which macOS rejects above INT_MAX |
| [ ]  | 1633   | MED      | `io::readLine`/`io::input` silently drop an ill-formed UTF-8 byte that arrived before an ErrTimeout: `ba\xFFd\n` completed by a later call returns `"bad"` instead of ErrEncoding (the `BAD_LINE` flag dies with the frame) |
| [ ]  | 1680   | MED      | `os::version` returns `10.16` on macOS 15.8.1: the Mach-O `LC_BUILD_VERSION` is written with SDK 0 (`build_version` in `os/macos/link/commands.rs`), so macOS answers with its old-SDK compatibility value |
| [ ]  | 1770   | MED      | `thread::transfer` of an already-moved (via an untracked alias) or already-closed handle succeeds and enqueues the dead record, so the receiver's `accept` returns a handle whose first use fails; the sender should fail first, as every other handle operation does since bug-702 |
| [ ]  | 1771   | MED      | `thread::waitFor`/`receive`/`accept`/`send` whose handle is a Map `collections::get(...)` or a `FUNC … AS RES Thread` call die in native lowering unlocated ("native runtime call 'thread.waitFor' has no return type"): `static_type_name` types only `ListOf` gets (after bug-630) |
| [ ]  | 1866   | MED      | windows-x86_64: `fs::writeTextAtomic`/`writeBytesAtomic` are not crash-durable as documented: the directory-flush open gets access 0 and disposition 0 so it never succeeds, and `MoveFileExW` lacks `MOVEFILE_WRITE_THROUGH` (not run) |
| [ ]  | 893    | LOW      | Windows half: fs::canonicalPath / fs::isWithin on `file\`, `file\.`, `file\..` unmeasured (POSIX fixed in phase 21; box 206 unreachable) |
| [ ]  | 1123   | LOW      | Windows half: `fs::readAll`/`fs::readAllBytes` on a write-only `File` unmeasured (POSIX fixed in phase 21; box 206 unreachable) |
| [ ]  | 1127   | LOW      | Windows half: `process::poll` follows the timeout convention (optional trailing `timeoutMs`, omitted = unbounded, `< 0` rejected) unmeasured (macOS fixed in phase 22; box 206 unreachable) |
| [ ]  | 1450   | LOW      | Windows half: `process::poll` clamps a `timeoutMs` above 2,147,483,647 instead of overflowing the deadline, unmeasured (macOS fixed in phase 22; box 206 unreachable) |
| [ ]  | 1470   | LOW      | built-ins that wait with no `timeoutMs` at all: 57 public members listed in `planning/timeout.md` (spec §18.4 says every waiting built-in takes one; needs an owner ruling) |
| [ ]  | 1471   | LOW      | `process::send`/`sendBytes`'s `timeoutMs` bounds each write chunk on Unix and nothing on Windows, not the whole call |
| [ ]  | 1472   | LOW      | `tcp::connect`/`tls::connect`/`net::ping`'s `timeoutMs` does not bound the DNS lookup that runs before the deadline |
| [ ]  | 1615   | LOW      | `io::print`/`printError` write the text and its newline as two `write` calls, so output from several threads tears lines (2427 of 12000 torn on a pipe) |
| [ ]  | 1630   | LOW      | on macOS, thread waits (`receive`/`poll`, `os::sleep` in a worker) with timeouts beyond about 584 years return at once; the thread side never got bug-1450's clamp |
| [ ]  | 1632   | LOW      | `io::readLine`/`io::input` strip a trailing CR from an unterminated final line (`printf 'abc\r'` → `abc`): `finish` tests "last byte is CR" instead of "ended at LF"; `fs::readLine` keeps the CR |

## Types, records and unions

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1307   | MED      | not every type is defaultable: unions, functions, resources and threads have no default, so `Rec[]`/`MUT r AS Rec` with such a field is refused (owner direction: "everything should be defaultable"; NEEDS A DESIGN) |
| [ ]  | 1562   | MED      | a user `TYPE Err` union member: `CASE Err(e)` leaves `e` unbound (an `Unknown` cascade; `Err` still reserved after bug-945); an undeclared `Err[…]` is not `SYMBOL_UNKNOWN_TYPE` |
| [ ]  | 1564   | MED      | a user TYPE/UNION/ENUM named `Integer`/`String`/`Boolean`/`Float`/`List`/`Map`/`Error` is accepted silently and unusable; a `TYPE Pair` collision is located at `<builtin prelude>:1` |
| [ ]  | 1651   | MED      | a user `ENUM` whose bare name matches a builtin package record (`ENUM Color` + `color`, `Url` + `net`, `Rate`, `Float3`) makes `toString(<package record>)` an unlocated native error or a `%%vecnative` compiler panic (`ShapeKinds::is_enum` falls back to the bare leaf) |
| [ ]  | 1703   | MED      | through `IMPORT pkg AS alias`, a bare payload-less arm `CASE alias::Point` does not count as covering `pkg::Point` (`TYPE_MATCH_NOT_EXHAUSTIVE`); `CASE pkg::Point` and `CASE alias::Point(p)` are accepted |
| [ ]  | 1940   | MED      | over a UNION scrutinee, a record-value arm (`CASE Sq[1.0]`, `CASE lit`, template `CASE Some[1]`) is accepted, ignored by exhaustiveness, and never matches at run time (`lower_match_compare` compares block pointers), so control silently falls to the next arm |
| [ ]  | 1982   | MED      | an `INCLUDES` cycle between memberless unions passes every front-end cycle guard and aborts the compiler with a native stack overflow in `expanded_nir_union_variants` (regression of bug-194); a cycle with a local member is misreported as `TYPE_DUPLICATE_VARIANT` |
| [ ]  | 1983   | MED      | a List/Set/Map literal arm over a collection scrutinee is accepted and never matches (`CASE [1]` over `[1]` takes `CASE ELSE`); a record arm whose record has a union or List field fails the build unlocated (sibling of bug-1940) |

## Templates and overloads

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1514   | MED      | a generic function called in a parameter default is rejected with "Callable `firstOf` is not a top-level function": `monomorph/lower/instantiate.rs:lower_function_inner` never lowers `param.default` |
| [ ]  | 1561   | MED      | a bare constructor of a template record whose field is a nested instantiation (`kid AS Wrap OF T`, `List OF Tree OF T`) cannot bind `T` and is misreported as `SYMBOL_UNKNOWN_TYPE` |
| [ ]  | 1563   | MED      | a template-union member constructor under an expected template union (`LET g AS Opt OF Shape = Some[Circle[1.0]]`) infers `Some OF Circle` instead of the union's instantiation and is rejected |
| [ ]  | 1644   | MED      | a user template's type-argument count is never checked: `Box OF (Integer, String)` for `TYPE Box OF T` builds (extra argument dropped); too many via nested `OF` / too few report `SYMBOL_UNKNOWN_TYPE` inside the template body |
| [ ]  | 1727   | MED      | compile time is about quartic in nested generic instantiation depth: `type_reaches_cycle`/`type_participates_in_cycle` and `flatness_walk` clone and hash deep `List OF List OF …` trees per query (depth 100: 5.8 s, 200: 78 s) |
| [ ]  | 1761   | MED      | a thread entry declared `AS Nothing` (`ThreadWorker OF Msg TO Nothing`) is rejected by `thread::start`/`waitFor` with a `TYPE_CALL_ARGUMENT_MISMATCH` whose printed signature matches (`unify.rs` refuses `Nothing` at the result slots; owner decision: templates spec vs threads spec) |
| [ ]  | 1767   | MED      | a lambda whose body calls a FUNC-typed value (`LAMBDA(x AS Float) -> k(x)`) has no inferable type, so `collections::sortBy` and user templates with a return-type parameter reject it ("cannot infer template argument(s) U"); `transform` accepts it |
| [ ]  | 1881   | MED      | `LET s AS List OF Integer = collections::sort([])` (and `take/drop/chunks/window/distinct/toSet`, MUT, `RETURN`, RECOVER) fails to build although type-inference rule 3 says the declared type seeds `T`: `Body::Mfb` members instantiate from unseeded arguments (bug-989) |
| [ ]  | 1882   | MED      | a bare `[]` at a parameter-overloaded builtin (`math::abs/sqrt/…/clamp/max/min/pow`, `collections::sum`, `append`'s item-vs-list forms) matches every overload, is never `TYPE_OVERLOAD_AMBIGUOUS`, and dies with an unlocated native error; user overload sets get a mislabeled `TYPE_OVERLOAD_NO_MATCH` |
| [ ]  | 1460   | LOW      | a template's `AS RES T` return gets `TYPE_RES_REQUIRES_RESOURCE` once per instantiation, naming each concrete type, never `T` |
| [ ]  | 1461   | LOW      | a call no member of a template-plus-plain overload set accepts reports `TYPE_CALL_ARGUMENT_MISMATCH` against the plain member only, never the set |
| [ ]  | 1492   | LOW      | a call no member of an IMPORTED overload set accepts reports only `TYPE_UNKNOWN_VALUE` (or an `Unknown` argument mismatch), never the spec'd call-rule `TYPE_CALL_ARGUMENT_MISMATCH` naming the members (found by plan-170) |
| [ ]  | 1493   | LOW      | a package's lone exported template instantiation (`identity$Integer`) is not callable: `pkg::identity(3)` types `Unknown` with no root diagnostic, while two instantiations form a working set (found by plan-170) |
| [ ]  | 1566   | LOW      | two template FUNCs differing only by return type are accepted as an overload set but every call is `TYPE_OVERLOAD_AMBIGUOUS`, even with an expected type |
| [ ]  | 1763   | LOW      | naming a template FUNC as a value (a `thread::start` entry `ISOLATED FUNC first OF T`, a `transform` callback) reports `SYMBOL_UNKNOWN_IDENTIFIER` "is not declared in this scope" |
| [ ]  | 1924   | LOW      | a template record as a `STATE` type (`STATE Box OF String`) is `SYMBOL_UNKNOWN_TYPE` at a parameter, return, worker view, element and record field; it works only at a local `RES` binding (`monomorph::concrete_type` has no `Stateful` arm) |
| [ ]  | 1970   | LOW      | `typeName` of a template instance returns the mangled symbol (`Box$Integer`, `List OF Pair$String$List$OF$Integer`) instead of the source spelling the man page promises |

## Modules, visibility and entry point

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1568   | HIGH     | `UNION Extra INCLUDES pkg::Shape`: bare members are `SYMBOL_UNKNOWN_TYPE` (the spec example is rejected), `CASE pkg::Circle(c)` binds `c` as `Unknown`, and matching an included member at run time segfaults / "Allocation failed" |
| [ ]  | 1841   | MED      | with only `IMPORT zoo AS z`, the un-imported spelling `zoo::Point` is accepted in every type position, constructor, `WITH`, enum read and `CASE` arm (also `json::Json` under `IMPORT json AS j`), while `zoo::double(2)` is refused (`resolve_leaf` tests the already-canonical name) |
| [ ]  | 1842   | MED      | under `IMPORT json AS j`, the bare arm `CASE j::JsonNull` is refused with a false `SYMBOL_UNKNOWN_IMPORT` (`normalize_qualified_builtin_type` rewrites it and `resolve_identifier` re-checks the rewritten root); builtin twin of bug-1703 |
| [ ]  | 1846   | MED      | a `DOC` block for a PRIVATE FUNC/TYPE/ENUM is `DOC_UNRESOLVED` in its own file, and with a same-named PUBLIC declaration in another file it binds that one: `scope_privates::rewrite_item` skips `Item::Doc` |
| [ ]  | 1847   | MED      | a lambda parameter annotated with the file's PRIVATE TYPE/ENUM is `SYMBOL_UNKNOWN_TYPE`, or binds a same-named PUBLIC type from another file: `scope_privates::rewrite_expr`'s Lambda arm never rewrites `param.type_name` |
| [ ]  | 1850   | MED      | a PRIVATE TYPE on a thread's message plane (`ThreadWorker OF Hid TO Integer`) is `SYMBOL_UNKNOWN_TYPE` for the whole thread spelling: `types::type_prefix_len` rejects the `#<hash>$` mangled shape so `split_thread_types` yields `None` |
| [ ]  | 1971   | MED      | a `PRIVATE TYPE` cannot be a UNION member even in its own file (`SYMBOL_UNKNOWN_TYPE`); if another file has a PUBLIC type of that name the union silently binds that one (the PRIVATE rename skips union members) |
| [ ]  | 1481   | LOW      | the `TESTING` desugar's generated names (`__mfb_test_case_<n>`, `__mfb_test_main`, `__mfb_cov_*`) are typeable, so a user `FUNC __mfb_test_case_0` collides with a test case (`TYPE_OVERLOAD_AMBIGUOUS`; bug-903 class, found by bs42-agent-a) |
| [ ]  | 1569   | LOW      | `EXPORT FUNC/TYPE … OF T` in a package builds silently and is absent from the exports; the importer sees "Package does not export" |
| [ ]  | 1849   | LOW      | `IMPORT io` beside a same-file `PRIVATE LET io` / `PRIVATE FUNC io()` builds and runs, while a PUBLIC `io` in another file is `SYMBOL_DUPLICATE_IMPORT`: the conflict check looks the plain spelling up in post-rename tables |

## Globals and initializers

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1560   | HIGH     | a top-level initializer reading a later-declared binding (same or later file) compiles clean and reads the zeroed slot: segfault for String/List, silent 0 for scalars; an inferred forward read types `Unknown` with no root diagnostic |
| [ ]  | 1588   | MED      | a failing top-level initializer reports the first global binding's file (`src/main.mfb:1:9` for `src/other.mfb`; `builtins/json.mfb` under `mfb test`): `lower_global_initializer` uses one file for all bindings |
| [ ]  | 1764   | MED      | `TYPE_MODULE_INIT_STARTS_THREAD` misses a start reached through a lambda bound to a local (or a FUNC in a list); the initializer runs a 10-deep worker chain into ErrThreadLimit and `main` never runs |

## Inline TRAP and runtime errors

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1509   | HIGH     | a function whose only failure is in a CASE value is judged total, so an inline TRAP around a nested call to it never runs and the program dies uncaught (`ir/fallible.rs:statement_escapes` skips patterns) |
| [ ]  | 1584   | HIGH     | `math::sqrt` of a `Float` anywhere inside an inline-`TRAP` expression fails the build with "instruction 'mov' field 'src' names the floating-point register" on all 5 targets (bug-1540 class, different emitter) |
| [ ]  | 1973   | HIGH     | `RECOVER v` inside a FOR/FOR EACH/WHILE/DO loop in an inline TRAP handler does not leave the handler: the loop keeps running and the handler's trailing RECOVER overwrites the value (silent wrong result at -O0 and -O1) |
| [ ]  | 1517   | MED      | an inline TRAP handler that reads `e` only in a CASE value has its binding removed as unused, and the build fails unlocated with "NIR local reference 'e' does not resolve" (`ir/lower/inline_trap.rs:ops_read_local` skips patterns) |
| [ ]  | 1721   | MED      | every `general` predicate (`isPositive`/`isNegative`/`isZero`/`isEven`/`isOdd`/`isEmpty`/`isNotEmpty`/`isNumeric`) under an inline `TRAP` is an unlocated internal error "native runtime call 'X' has no return type" (`lower_call_result_value` lacks `lower_call`'s predicate dispatch) |
| [ ]  | 1722   | MED      | a `vector::*` record constructor as an inline-`TRAP` value panics the compiler ("`%%vecnative:N` is not a register operand"): `lower_checked_value` uses `move_register` instead of `vector_value_as_block` first |
| [ ]  | 1967   | MED      | a bare `TRAP` whose handler uses `PROPAGATE`, nested inside another bare handler (inline or function-level), fails with the unlocated "NIR local '#err' is declared more than once" (every bare handler gets the same synthetic name) |
| [ ]  | 1528   | LOW      | an inline `TRAP` around a String call that codegen folds to a constant (`toString(7)`, `strings::upper` of a literal, …) leaks one 16-byte block per evaluation at -O0..-O3; without the TRAP, or with a run-time argument, it does not leak |
| [ ]  | 1597   | LOW      | LINK runtime errors use fixed per-code messages: a failed `ERROR_ON` is reported as "failed its `SUCCESS_ON` gate", and 77030007 names neither the library nor the symbol, the same for a missing library and a missing symbol |

## Lambdas, native wrappers and function values

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1567   | HIGH     | a lambda capturing a map `FOR EACH` entry (`MapEntry`) stores the per-iteration stack-slot address; calling it after the loop segfaults |
| [ ]  | 1589   | HIGH     | `CInt8`/`CInt16`/`CUInt8`/`CUInt16`/`CUInt32` LINK results (return, `OUT` slot, gates, `RETURN` read) are not sign- or zero-extended: `int8_t -1` → `4294967295`, `OUT CInt16 -7` → `65529`, `RETURN r < 0` is always FALSE |
| [ ]  | 1590   | HIGH     | LINK wrapper parameter/result types are never checked against the ABI ctypes they bind: `Integer`→`CPtr` forges pointers (SIGSEGV), a `CInt32` return used as a `String` gives SIGSEGV/SIGBUS, `Integer`↔`CDouble` passes raw bits |
| [ ]  | 1592   | HIGH     | Float operands in LINK `SUCCESS_ON`/`ERROR_ON`/`RETURN` are silently wrong: a `CDouble` return is read from `x0` not `d0`, every float literal folds to 0 (also `CONST a = 0.5` pins), and `OUT CDouble` slots compare as integer bits |
| [ ]  | 1599   | HIGH     | direct calls to `alias::func(...)` (LINK functions) are not checked by `ir::shape`: too few args pass register garbage, extras are dropped, a `String` goes in as an Integer, an Integer literal reaches a `CDouble` as raw bits, named args bind by position |
| [ ]  | 1961   | HIGH     | a lambda nested inside a `collections::forEach` action captures an outer `MUT` by value with no `TYPE_LAMBDA_CAPTURE_UNSUPPORTED`: an escaping one keeps a frozen copy, and a nested forEach action loses every write (`m` stays 5, expected 28) |
| [ ]  | 1510   | MED      | a lambda that captures a MUT inside a WHEN guard or a CASE value is accepted instead of `TYPE_LAMBDA_CAPTURE_UNSUPPORTED` (`ir/verify/mod.rs:op_carries_closure`'s Match arm looks only at the scrutinee) |
| [ ]  | 1565   | MED      | an inline TRAP on a call through a top-level `FUNC` value is an internal error "native raw result call 'g' has no return type" (the raw path lacks the globals branch) |
| [ ]  | 1595   | MED      | the NUL-terminated copy made for every `CString` argument and `CString` `BIND IN` field is never freed: 200,000 calls with a 4,000-byte string reach 810 MB RSS |
| [ ]  | 1596   | MED      | a LINK `AS String` result used as a temporary (`len(n::f())`, `"a" & n::f()`, a discarded call, `FREE` wrappers) is never freed (`call_returns_fresh_string` exempts LINK symbols): 20,000 calls reach 82 MB |
| [ ]  | 1972   | MED      | a call through a function value (`f(1)` with `f AS FUNC…`), or an unannotated top-level LET, has no type in the monomorphizer: `take/drop/sort/distinct([f(1)])` die unlocated in native lowering or give a false `TYPE_UNKNOWN_VALUE` |
| [ ]  | 1570   | LOW      | a user `toString(Pt)` override passed as a built-in callback (`collections::transform(pts, toString)`) is refused as "Built-in `toString` is not a value"; it works in every other value position |
| [ ]  | 1942   | LOW      | `LAMBDA(i AS Integer) -> i = 2` is read as an assignment-bodied lambda: the common predicate shape fails with three cascading errors, root `TYPE_ASSIGN_REQUIRES_MUT` printed last, and no hint that `(i = 2)` spells equality |

## Diagnostics quality

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1544   | MED      | an error inside a lambda passed to a source-generic helper or user template (`any`/`all`/`findIndex`/…) is dropped; only "cannot infer template arguments from FUNC(…) AS Nothing" is shown |
| [ ]  | 1546   | MED      | one bare `List OF fs::File` declaration repeats "In the body of collections::…" errors up to 8 times per call site plus an unlocated line-1 error for zip's Pair; identity-valFn `groupBy` on a `List OF RES` shows the same 5× pattern |
| [ ]  | 1549   | MED      | `mfb build` stops parsing at the first source file with a lexer/parse error (`parse_project`'s `?`), so errors in every later file are never reported; which file is first is filename order |
| [ ]  | 1591   | MED      | duplicates in a LINK block are never diagnosed: a second `RETURN`/`SUCCESS_ON`/`ERROR_ON`/`SYMBOL`/`ABI` silently replaces the first, a repeated ABI slot name is accepted, and two native FUNCs with one name stop the build unlocated ("NIR import 'n.f' is declared more than once") |
| [ ]  | 1594   | MED      | a native FUNC missing `SYMBOL`, or with an `ABI` line that fails to parse, swallows the next line (the next FUNC header or `END LINK`), so `FUNC main` is parsed as a native function; `AS CVoid` without a return name gets "Expected an ABI slot C type" |
| [ ]  | 1681   | MED      | a nested block missing its `END` (`IF`, `WHILE`, `FOR`, function-level `TRAP`) is reported as `MFB_PARSE_EXPECTED_EXPRESSION` at the enclosing `END FUNC` and repeats for every later function; no error points at the open block |
| [ ]  | 1700   | MED      | `pkg::Name[...]` over an exported binding/function or a non-exported type is unreported: `LET` sees only `TYPE_UNKNOWN_VALUE`, a direct use is an unlocated internal error ("constructor type 'shapes.Names' is not a record"); in-project it is `SYMBOL_UNKNOWN_TYPE` |
| [ ]  | 1701   | MED      | misuse of an imported record (hidden-field read/`WITH`/constructor, `LET` of an imported thread handle) is judged only by the merged-project gate (bare one-line error, first only); `t.nope` on an imported record gets no `TYPE_UNKNOWN_FIELD` |
| [ ]  | 1769   | MED      | a verify-stage type error in a binding's initializer (wrong arity or argument type) is never reported when the binding later feeds a source-generic call: `front_end` monomorphizes (`?` early return) before `ir::verify`, so only the inference cascade shows (pins bug-1544's mechanism) |
| [ ]  | 1780   | MED      | a run-time error raised inside a generic builtin helper (`collections::findIndex`/… `OF T` bodies) reports `Location: src/main.mfb:<helper line>`; non-generic helpers say `builtins/<pkg>.mfb` (`monomorph/lower/mod.rs:into_project` hosts them in the first user file) |
| [ ]  | 1840   | MED      | through `IMPORT pkg AS z`, an undeclared enum member `z::Suit.Joker` is never `TYPE_UNKNOWN_ENUM_MEMBER`: a LET gets only `TYPE_UNKNOWN_VALUE`, and a CASE arm / comparison / argument dies with the unlocated "NIR local reference 'z.Suit' does not resolve" |
| [ ]  | 1869   | MED      | `EXPORT_IN_EXECUTABLE` uses a root-relative path (`src/main.mfb:2`), so `mfb build <other dir>` or a source-dependency build renders the caret over the invoking project's own `src/main.mfb` |
| [ ]  | 1884   | MED      | a statement that fails at its terminator (`io::print"hi")`, `MUT i AS Integer := 0`, `ELSE IF`) is not resynchronized: the rest of the line is reparsed as new statements (3–4 diagnostics at one spot) and `ELSE IF` swallows the IF's own `END IF` |
| [ ]  | 1885   | MED      | a binary operator dangling at end of line (`i = i + 1 +`) consumes the newline in `parse_primary`, so the whole next line is silently discarded; an `END IF` there is lost and the block cascades to EOF |
| [ ]  | 1886   | MED      | a failed block header (`IF x` without THEN, a deleted `WHILE`, bare `END`) spills its body into the FUNC, whose `END IF`/`END WHILE` then ends the FUNC with a false "END must name the block kind it closes" and a per-line top-level cascade (generalizes bug-1587) |
| [ ]  | 1889   | MED      | an effect-free expression statement (bare identifier `ENDIF`/`NXET`, a literal, `5 = i`, `i + 1`) compiles silently, so a dropped `RETURN`/`WHILE` or a misspelled `END IF`/`NEXT` is never reported (42 harness mutants accepted) |
| [ ]  | 1892   | MED      | every resolver, shape/verify, DOC and entry diagnostic puts its caret in column 1 (145 rules), often inside the indentation: `Resolver::report`, `render_pending`, `Parser::report_at` and `manifest/entry.rs` hard-code `(1, 1)` though the HIR has the columns |
| [ ]  | 1893   | MED      | writing a TYPE/ENUM/UNION name like a call (`P(1)`) has no diagnostic of its own: as a statement the build dies unlocated ("NIR call target 'P' does not resolve"), as a value only `TYPE_UNKNOWN_VALUE`, as an argument an `(Unknown)` mismatch |
| [ ]  | 1921   | MED      | `WITH` over a non-record data value (`Integer`, `String`, `List`) has no diagnostic: as an argument it reaches native lowering ("WITH target 'Integer' is not a record"), in a binding only `TYPE_UNKNOWN_VALUE` (data half of bug-1762) |
| [ ]  | 1945   | MED      | an in-place self-update (`xs = collections::removeAt(xs, 0)`, `set`, `insert`, `mid`, `repeat`, `s = strings::mid/left/repeat/padLeft(s, …)`) raises its error at `Location: src/main.mfb:0:0`: `try_inplace_self_update` bypasses the `lower_value` frame that sets `current_loc` |
| [ ]  | 1969   | MED      | `c.Blue` on an ENUM value has no root diagnostic; in `=`, a MATCH scrutinee or a call argument it reaches native lowering ("field access target 'C' is not a record or variant") |
| [ ]  | 1980   | MED      | a builtin written in MFBASIC (`compress`, `json`, `encoding`, `datetime`, `color`, `net`, `csv`, `regex`, `crypto::hkdf`/`argon2id`…) stamps `Error.source` (and the `Location:` banner) inside `builtins/<pkg>.mfb:<line>` instead of the user's call, contrary to `mfb man errors` |
| [ ]  | 1986   | MED      | a TYPE/UNION/ENUM name used as a value is never reported by the resolver: `LET c = Color` is only a `TYPE_UNKNOWN_VALUE` cascade, a bare `Color` statement builds and runs, and `takes(Color)` / `MATCH Color` fail with unlocated native errors (sibling of bug-1893) |
| [ ]  | 937    | LOW      | one unknown record field produces cascading `TYPE_CALL_ARGUMENT_MISMATCH` (overloaded builtin) and a duplicated `TYPE_UNKNOWN_VALUE` (stopped bs43: clean `Unknown`s remain, see 2000, 2001) |
| [ ]  | 1041   | LOW      | `PRIVATE_SHADOWS_PUBLIC` fires on a legal `PRIVATE`+`PUBLIC` overload set in one file (NEEDS AN OWNER DECISION; item 1, the `#<hash>$r` in a no-match call, no longer reproduces at main `9494e20a3`; with 836) |
| [ ]  | 1490   | LOW      | builtin call diagnostics spell the same callee two ways (`collections.sort` from the shape pass, `collections::sort` from monomorph) |
| [ ]  | 1516   | LOW      | an `expect*` assertion in a parameter default or a CASE value gets an unrelated type error instead of `TESTING_EXPECT_OUTSIDE_TCASE` (`testing/desugar/placement.rs`) |
| [ ]  | 1522   | LOW      | `LET v AS Integer = 1e3` (an exponent literal in an Integer/Byte slot) is reported as `TYPE_INTEGER_LITERAL_OVERFLOW` instead of a Float-to-Integer mismatch (`check_literal_range` judges the Float by the slot type) |
| [ ]  | 1523   | LOW      | `-(-9223372036854775808)` / `-(-2147483648.0F)` report a literal spelled `--9223372036854775808` (Fixed with the wrong UNDERFLOW direction); the Money twin is not diagnosed at compile time |
| [ ]  | 1541   | LOW      | a Map literal's run-time duplicate-key `ErrInvalidArgument` records `e.source.char` 1 instead of the literal's column (bug-1135 fixed the line only) |
| [ ]  | 1550   | LOW      | a misplaced line inside `TESTING`/`TGROUP` (a `TCASE` directly under `TESTING`, a bare `END`) reports every following line with `MFB_PARSE_TESTING_EXPECTED_*`; `END TGROUP` closing a `TCASE` adds a false `TESTING_DESCRIPTION` error |
| [ ]  | 1552   | LOW      | a failed `CSTRUCT` header inside a `LINK` block (missing `AS <Type>`) reports every field line and the closing `END` as "A LINK block may only contain native FUNC and CSTRUCT declarations" (LINK instance of bug-1886) |
| [ ]  | 1571   | LOW      | unreachable MATCH arms are accepted silently: `CASE ELSE` before other arms, a duplicate literal arm, a duplicate unguarded union-member arm |
| [ ]  | 1587   | LOW      | a parse error in a statement carrying an inline `TRAP` leaves `END TRAP` unmatched, which ends the enclosing `FUNC`; every later line is an unexpected top-level statement (13 errors from one mistake) |
| [ ]  | 1628   | LOW      | cascading errors: a bad call under an inline TRAP adds "RECOVER must supply a Unknown value"; String `+` String adds a phantom `(Integer)` argument error printed before the real one |
| [ ]  | 1640   | LOW      | the expression-depth guard (`enter_expr`) does not latch like `note_expr_tree_depth`: a 300-deep `(((…)))` yields 261 `MFB_PARSE_UNEXPECTED_TOKEN` diagnostics (bug-501 promised one); `NOT`/unary-minus chains add a trailing cascade |
| [ ]  | 1641   | LOW      | `TESTING_EXPECT_OUTSIDE_TCASE` renders the project-relative path (`src/main.mfb:3`) with no source window/caret because `placement.rs` never joins the project dir; the `testing-placement-invalid` golden pins the wrong form |
| [ ]  | 1675   | LOW      | type-mismatch diagnostics print package types with a dot (`expected net.Url`, `RECOVER must supply a tls.Socket`) instead of `net::Url` |
| [ ]  | 1694   | LOW      | an assertion already rejected by a TESTING_* check is still expanded and type-checked, adding `TYPE_BINARY_OPERATOR_MISMATCH`/`TYPE_REQUIRES_COMPARABLE` about generated code (an `<>` the user never wrote), out of line order |
| [ ]  | 1766   | LOW      | diagnostics spell a built-in package member with a dot (`does not export collections.concat`, `Call to collections.repeat`, `Call to thread.start`); the member half of bug-1675 |
| [ ]  | 1790   | LOW      | calling a FUNC-typed record field (`ops.f(10)`) gives a bare "Expected end of statement" at the `(`, with no hint that `LET g = ops.f` is the spelling (`parse_member_access` never checks for a following `(`) |
| [ ]  | 1793   | LOW      | the source checker treats FUNC types variantly (covariant return, a union accepts its member) but verify is exact: `useRet(mkC)` goes unreported while any other error exists, then appears as a bare unlocated merged-gate line, one per build |
| [ ]  | 1823   | LOW      | `encoding::utf8Decode([])` dies with the unlocated `error: NIR call target 'encoding.utf8Decode' does not resolve` (ambiguous overload on `List OF Unknown` falls through bug-443's deferral); `utf16Decode([])` works |
| [ ]  | 1843   | LOW      | call diagnostics through an alias spell the callee `z.double` while constructor/symbol diagnostics in the same file say `zoo.Point` / "Package `zoo`", three spellings for one package and none the source `z::double` (callee half of bug-1675) |
| [ ]  | 1848   | LOW      | a PRIVATE type and a same-named PUBLIC type render identically in mismatch diagnostics ("Argument 1 for `showB` has type Point, expected Point"): `display_text` strips every `#<hash>$` prefix with no disambiguation |
| [ ]  | 1872   | LOW      | `pkg add`/`pkg update` print 6-605 refusals as `error: PACKAGE_IDENT_REANCHORED: …` (rule name as text, no code or headline) instead of through the diagnostic renderer |
| [ ]  | 1874   | LOW      | a package with two equally specific locators for one target builds and publishes silently; the consumer's `NATIVE_LIBRARY_AMBIGUOUS`/`NO_MATCH` is followed by a duplicate `error: cannot resolve native library` line |
| [ ]  | 1887   | LOW      | a misspelled or doubled declaration keyword at top level (`FNUC main`, `FUNC FUNC main`) reports every following body line as an "unexpected statement at the top level" |
| [ ]  | 1888   | LOW      | an unterminated string also reports `MFB_LEX_UNCLOSED_BRACKET` once per bracket opened earlier on its line, and `\` before a newline is reported on two lines: one missing quote gives 3–5 diagnostics |
| [ ]  | 1894   | LOW      | a rejected unary operator (`NOT 1`, `-TRUE`) or Money `*` gives three contradictory errors: `TYPE_UNKNOWN_VALUE` says the value has no type, then `TYPE_BINDING_MISMATCH`/`TYPE_RETURN_MISMATCH` give it one (verify's Bind arm ignores the poison flag) |
| [ ]  | 1896   | LOW      | a misspelled argument name (`TYPE_UNKNOWN_ARGUMENT_NAME`) also triggers a `TYPE_CALL_ARITY_MISMATCH` that miscounts the call ("has 0 argument(s)" for `f(b := 1)`); on a builtin an `(Unknown)` mismatch prints before the root cause |
| [ ]  | 1897   | LOW      | an inline TRAP on a call to a user FUNC that provably cannot fail gives no `TYPE_INLINE_TRAP_DEAD_HANDLER` warning, while the same call in `name() & "b"` does: `check_inline_trap_scrutinee` checks only builtins |
| [ ]  | 1899   | LOW      | a type or resolver error inside a statement spanning several lines (inside open brackets) is reported on the statement's first line, not the line of the bad argument or element; the spec's own rendering example shows the opposite |
| [ ]  | 1941   | LOW      | regression of bug-697: a mangled generic name right before the sentence's period (`… and Box$Float.`) is not rewritten because `rules::is_mangled_token_char` admits `.` and swallows the period into the token |
| [ ]  | 1944   | LOW      | the ordering-operator `TYPE_BINARY_OPERATOR_MISMATCH` text says "requires numeric or String operands", omitting `Scalar`, which the checker accepts and spec §4.11 lists as orderable |
| [ ]  | 1962   | LOW      | `TYPE_THREAD_NOT_SENDABLE` and the `=` comparability message print mangled instantiation names (`Box$FUNC$$$AS$Integer`; "Box OF List OF Integer and Box$List$OF$Integer") |
| [ ]  | 1966   | LOW      | statements after `RETURN` (or an IF/ELSE whose arms all return) are skipped by the source checker: their errors print as one bare `error: src/main.mfb:N: RULE:` line per build, or not at all if another located error exists |
| [ ]  | 2000   | LOW      | a field read off an imported `.mfp` record is never checked: no `TYPE_UNKNOWN_FIELD`, only a cascade (blocks 937) |
| [ ]  | 2001   | LOW      | `WITH` on a value that is not a record has no rule of its own; as a builtin argument it reaches native lowering (blocks 937) |
| [ ]  | 2002   | LOW      | `money::toRate`, `os::getConfigOr` and `process::poll` mismatches say "expected supported overload" (registry table; bug-1391 fixed `error`) |

## Codegen internals

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1526   | HIGH     | `MUT w = v` in a loop, where `v` is a String/collection/record bound by an inline `TRAP`, segfaults on the second iteration at `-O1`..`-O3`: placefwd forwards `LET v = $trap_valN` into the loop and `trap_analysis.rs:trap_delivery_moves` treats the one textual read as a last-use move |
| [ ]  | 1682   | HIGH     | at the default `-O1`, two sibling `IF` blocks on a constant-true condition that each declare the same local fail the build with the unlocated internal error "NIR local 'x' is declared more than once" (`opt1::branches::simplify_body` never updates its name set) |
| [ ]  | 1702   | HIGH     | through `IMPORT pkg AS alias`, a call omitting a defaulted parameter passes nothing in its slot (garbage for `= 10`, segfault for a String default) and a named argument is not routed by name (`call_args.rs:normalize_local_call_arguments` looks up the aliased spelling only) |
| [ ]  | 1723   | HIGH     | last-use liveness `fixed_point` re-walks nested loops to convergence: compile time is exponential in nesting depth when each loop carries a `MUT` dead after it (depth 14: 6 s, depth 16: 27 s for ~1k instructions) |
| [ ]  | 1725   | HIGH     | bug-2011's `stranded::remove` calls the full `ssa::build`, bringing bug-1280's `variables × joins` overlay back at Level 1: 800 record locals take 16.5 s in `constant folding` and 1.6 GB (same-day regression) |
| [ ]  | 1726   | HIGH     | last-use/hand-over liveness clones a `HashSet<String>` live set per op and runs about 4× per function: 2,000 Integer locals 1.3 GB / 2.9 s, 2,000 String locals 2.7 GB / 11.7 s |
| [ ]  | 1860   | HIGH     | leaf-function inlining (`-O1`, the default) removes a `Float` helper's return check: `IF big(a) > 1.0` no longer raises `ErrFloatOverflow` (it does at `-O0`), and `sq(a) - one` is fused into one multiply-add, so `-O1`+ prints a different number than `-O0` |
| [ ]  | 1861   | HIGH     | when an `IF` arm is spliced into its parent (constant fold at `-O1`, loop unswitching at `-O3`), a later block declaring the same name fails the build with the unlocated "NIR local 'x' is declared more than once" (a different cause from bug-1682's stale set) |
| [ ]  | 1862   | HIGH     | `-O3` recovery-region simplification deletes a function-level `TRAP` whose body has a `FOR` loop: the loop's increment overflow (or a `Fixed` bound's out-of-range conversion) skips the handler and exits 255 |
| [ ]  | 1863   | HIGH     | the optimizer's "pure, non-trapping" class includes every comparison, but `Fixed`-vs-`Integer`/`Float` comparisons raise: `-O1` DCE erases the raise, `-O3` unswitching raises in a loop that runs zero times, and `-O3` recovery simplification leaves the raise uncaught |
| [ ]  | 946    | MED      | `Operand::Raw` keeps operands as untyped strings — remove the arm and give every operand kind a typed variant (together with 930; do after the behaviour fixes so its diffs are measured on a stable tree) |
| [ ]  | 1506   | MED      | a gated builtin helper (`compress::crc32`, `strings::lineBreaks`, …) called only in a MATCH guard, a CASE value, a function TRAP body or a parameter default is never injected, and the build fails unlocated ("NIR call target '#compress_crc32' does not resolve"): `registry/ast_scan.rs:item_callees` / `hir_scan.rs:hir_item_callees` skip those positions |
| [ ]  | 1507   | MED      | a runtime call (`fs::exists`, `typeName`, `os::args`) used only in a computed CASE value fails unlocated with "NIR runtime call requires undeclared helper 'fs'": `runtime/usage.rs:push_op_helpers` never walks match patterns (owner: are computed CASE values legal?) |
| [ ]  | 1508   | MED      | a runtime call used only in a CASE value gets no runtime symbol ("internal relocation target '_mfb_rt_fs_fs_isBuffered' is not defined"): the `plan/symbols.rs` symbol and platform-import walkers and `validate/capabilities.rs` skip patterns |
| [ ]  | 1513   | MED      | `CASE r.x` or `CASE 1, mkBox(5).v` is lowered as an enum-member pattern and fails unlocated with "enum member 'r.x' does not resolve while lowering match" (`builder_value_semantics/mod.rs:match_member_key`) |
| [ ]  | 1547   | MED      | large collection literals compile superlinearly (List regalloc coloring about 5× per doubling, 6.6 s at 4000 elements) and a Set literal inlines a full hash insert per element (about 3.2 KB each; 2000 elements give a 6.5 MB executable) |
| [ ]  | 1649   | MED      | `relax branches` (`arch/aarch64/encode/relax.rs:relax_function`, same loop on x86_64) splices one veneer per out-of-range branch into the instruction `Vec`, O(k·n) per round: a `main` of 2000 five-call statements builds in 32 s (relax 16.9 s, 4.75× per doubling) |
| [ ]  | 1724   | MED      | `TypeModel::variants_for_union` rescans and sorts (String key allocation) per query: an N-arm MATCH over an N-member union takes 7.7 s, and N union locals 29.8 s / 1.5 GB at N=800 (quadratic, linear code) |
| [ ]  | 1730   | MED      | `regalloc::linear_scan::run` is superlinear in the statements of one function: 16,000 `x = x + i` → `coloring` ×2.4 per doubling, 3.4 s, 382 MB; 4,000 `s = s & "lit"` → 7.9 s / 793 MB |
| [ ]  | 1768   | MED      | a HOF result fed by a capturing lambda is untyped by the module-analysis census (`static_nir_value_type` → `Closure` = None): `RETURN sum(transform(xs, LAMBDA -> y))`, `1.0F + get(…)`, `-get(…)` fail the `-O0` build unlocated ("string literal … has no data object"); `-O1` builds |
| [ ]  | 1789   | MED      | N lambdas in one function compile in O(N²): each Lambda arm clones the enclosing function's whole locals map (`ir/shape` walk_expecting, `ir/lower/typing`, monomorph body lowering); 4,000 lambdas take 51 s / 665 MB against 2 s for 4,000 locals |
| [ ]  | 1907   | MED      | in one statement every call's error exit inlines a drop of each earlier record/`DrawItem` temporary, so code and compile time grow quadratically (a 32-item `List OF canvas::DrawItem` literal: 646k instructions, 11 s); this makes `examples/canvas-demo` take 84 s and 2.7 GB (`emit_call_error_exit` → `emit_pending_temp_free`) |
| [ ]  | 1965   | MED      | the codegen pre-pass walkers never visit a MATCH `WHEN` guard, so a Float `^`/`MOD`, `math::sqrt`, `collections::get` or `io::readLine` used only in a guard fails the build unlocated ("string literal … has no data object" / "`_mfb_rt_stdin_log` relocation"); in an `IF` it builds |
| [ ]  | 930    | LOW      | the `.mir` dump documented as "target-neutral" contains the runtime helpers, which are hand-written per architecture with physical register names |
| [ ]  | 1080   | LOW      | a defaulted record updated with `WITH` costs about 27 KB of machine code a statement (the program is right; the executable is large and slower to build) |
| [ ]  | 1791   | LOW      | a lambda capture is always a deep copy (`lower_closure_value` → `lower_value_owned`) even at the binding's last use: a closure over a 1M-element list copies 8 MB per creation, and a `prev = f` wrapper chain is quadratic to build |

## Packages and registry

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 952    | SECURITY | `/signing` signs and permanently logs attestations for idents/versions that the registry's REPO-17 charset forbids |
| [ ]  | 954    | SECURITY | package idents differing only in owner-prefix case are distinct packages, so a former owner can re-publish a transferred package's name (also covers 947) |
| [ ]  | 955    | SECURITY | ident-authorized mutations (release-state, org role, token revoke) sign no nonce, so a captured signature can be replayed with any live session |
| [ ]  | 1706   | SECURITY | an unsigned `.mfp` is accepted for a dependency whose project.json pins an `identKey` (build, `pkg verify` and `pkg validate` all pass), so stripping the signature bypasses the trust anchor; a signed swap under another key is refused |
| [ ]  | 1708   | SECURITY | `pkg info` prints payload strings unescaped (export, import, symbol, global and manifest names), and the pin-mismatch line and `pkg verify` print the header version raw, so a crafted package can inject ESC sequences and fake lines (the gaps bug-210 left) |
| [ ]  | 1709   | SECURITY | `mfb pkg verify` prints `OK … [Tampered]` and exits 0 when the signature or payload hash fails, with no diagnostic, while `mfb build` refuses the same package (different from bug-916) |
| [ ]  | 1710   | SECURITY | IR type strings in a `.mfp` have no nesting cap: 300k levels of `List OF`/`RES` crash the importer's build with a stack overflow, 8k levels cost 30 s and 1.5 GB in `check_map_key_rules`, and 200k nested parentheses time out |
| [ ]  | 1713   | SECURITY | changing one IR byte in a `.mfp` so a `Call` becomes a `CallResult` passes the merged-IR verifier; the importer reads the Result as the value (`sum2(3,4)` prints 0, a String call returns "", a LINK call returns garbage) |
| [ ]  | 1714   | SECURITY | a crafted `.mfp` `UnionExtract` on a non-union operand (e.g. a `Result`) passes the merged-IR verifier (`check_union_extract` only reconciles a known union); the importer reads it as a union payload (`safeDiv(10,2)` prints `481060061200`) |
| [ ]  | 1715   | SECURITY | a crafted `.mfp` flipping a lambda `Capture` node's `by_ref` flag passes the verifier (`check_closure_captures` checks only the `Closure` site); the importer dereferences a by-value scalar as a slot pointer and segfaults |
| [ ]  | 1716   | SECURITY | a crafted `.mfp` `Constructor` naming the compiler-owned `Error`/`ErrorLoc` record passes the merged-IR verifier with no arity or argument-type check (`check_constructor` returns on the records-table miss); the importer builds an ill-formed Error record and segfaults |
| [ ]  | 1717   | SECURITY | the merged-IR verifier runs `check_binding_type` only for an `explicit_type`, trusting an inferred bind's stored type: retagging a TRAP-chain value (`CallResult`→`Call` on `$trap_res`, `ResultError`→`ResultIsOk`) passes the verifier and segfaults the importer |
| [ ]  | 1806   | SECURITY | `mfb pkg add <owner>#<pkg>@<version>` compares only the downloaded header's ident with the request, not its version: a registry mapping `@1.10.0` to an older signed release's hash gets that release installed and pinned, exit 0 (`add_package_from_registry`) |
| [ ]  | 1809   | SECURITY | `mfb info` reports an ident the owner rotated away as `ident key: current` once the binary's unsigned `registry` URL is edited (`contents: intact` stays) to point at a proxy replaying an old name binding: the binding carries no freshness |
| [ ]  | 1810   | SECURITY | `pkg install` applies `mfb.lock` entries that contradict `project.json` when `projectHash` still matches: a lock-only edit installs another owner's package under a declared name, or a release below the declared floor, which the build accepts as `[Verified]` |
| [ ]  | 1811   | SECURITY | the resolver checks the log checkpoint last, so a rolled-back registry is reported as `PACKAGE_IDENT_REANCHORED` ("verify out of band") instead of `registry log ROLLBACK` |
| [ ]  | 1813   | SECURITY | a signed transfer link with one field nulled is read as a legacy link instead of malformed, producing a false "recorded before transfers were signed" or a `REANCHORED` verdict; the spec defines legacy as all five fields null |
| [ ]  | 1816   | SECURITY | `mfb repo trust` pins `server.pub` trust-on-first-use before it verifies the root and keeps the pin when verification fails; the next `pkg add` trusts that unverified key without even the first-use warning |
| [ ]  | 1817   | SECURITY | `pkg update` silently replaces the locked content hash of an unchanged version: a second validly signed `9.9.9` is installed with no change marker; only the opt-in `pkg verify --proof` notices |
| [ ]  | 1824   | SECURITY | `mfb info` vets only the URL scheme of a binary's unsigned `registry` field (`ensure_transport_security`), never the address, so `mfb info <untrusted-binary>` connects to RFC-1918 / `169.254.169.254` / LAN hosts (blind SSRF); `is_blocked_redirect_ip` runs only on redirects |
| [ ]  | 1826   | SECURITY | `mfb-repo reanchor-root` ignores a mismatched `--registry-id` and silently renames the registry in `root.json` (`renew-root` refuses the same mismatch), stranding clients that re-pin the known id |
| [ ]  | 1827   | SECURITY | `POST /tokens` never charset-validates the scope's package component, so `alice#../evil` (and control bytes) is issued, stored, and written permanently to the transparency log (token-scope sibling of bug-952) |
| [ ]  | 1871   | SECURITY | a registry log rollback is reported as `PACKAGE_ATTESTATION_INVALID` once per dependency by `pkg verify --proof`, and as a bare `error: registry log ROLLBACK:` by `pkg add`/`update`; `REGISTRY_LOG_ROLLBACK` is emitted only by `repo publish` |
| [ ]  | 1814   | HIGH     | `mfb repo link` overwrites the machine's existing ident key with no check: linking the wrong way from a stale machine destroys the only copy of the current ident, after which rotate, sign and release-state fail and only an operator re-anchor recovers |
| [ ]  | 1844   | HIGH     | a package function that floats a fresh `RES` into the package's own module-level `MUT List OF …` builds as a `.mfp`, but every importer's build dies with the internal "floats to 'cache', which has no owned-list for it" (`prefix_package_symbols` never rewrites `ResOwner::Float(name)`); in-project it works |
| [ ]  | 947    | MED      | `/log/publish` returns another release's entry for idents/versions that differ only in ASCII case |
| [ ]  | 1683   | MED      | `EXPORT FUNC absval AS c::absval` (re-exporting a `LINK` function) builds into the `.mfp`, but an importer gets "Package `cbind` does not export `absval`" (`install_package_type_names` lists only close-op aliases); the sqlite example on `mfb man link` cannot be finished |
| [ ]  | 1712   | MED      | `pkg add` of a name differing only in case (`GEO` vs `geo`) overwrites the other installed package's `packages/geo.mfp` on case-insensitive filesystems and leaves both entries in project.json |
| [ ]  | 1740   | MED      | `mfb doc` / `mfb pkg doc` signatures (and the `.mfp` doc section) drop `OF T` on template functions and types, parameter defaults, `RES` and `STATE`, and print `fs.File` for `fs::File` (`Function::signature_line` / `TypeDecl::signature_line`) |
| [ ]  | 1807   | MED      | a versionless `pkg add` takes "newest" as the most recently published release (`max_by_key(published_at)`), so after a backport `--pin` pins `0.2.1` over `1.10.0`, while the resolver and `pkg update` sort by version |
| [ ]  | 1808   | MED      | `compare_versions` does not follow semver order: `2.0.0-beta.2` > `2.0.0-beta.10` (text compare), floating resolution moves a stable `1.0.0` dependency onto a pre-release, and `3.1`/`3.1.0` compare equal so `3.1` can never be selected |
| [ ]  | 1815   | MED      | a package whose `/index` grows past the client's 1 MiB JSON cap (about 11,500 exported-symbol × release pairs) can never be installed again, and `repo publish` never warns |
| [ ]  | 1825   | MED      | `mfb-repo gc --delete` racing a publish deletes a now-referenced native blob's object (object before row), leaving a permanent dangling reference: `GET /blob` 404s, the version is uninstallable, and gc never re-examines it |
| [ ]  | 1867   | MED      | `NATIVE_LIBRARY_VENDOR_COLLISION` is unreachable: `resolved_vendor_libraries` dedups by output filename before the collision check, so project `a-b`/`c.dylib` and dependency `a`/`b-c.dylib` silently load one `a-b-c.dylib` |
| [ ]  | 1868   | MED      | an installed `packages/<name>.mfp` whose embedded manifest name is another package builds with no `IMPORT_PACKAGE_NAME_MISMATCH`; the importer gets `(Unknown)` / `SYMBOL_UNKNOWN_IMPORT` cascades (`pkg verify` says Invalid Package) |
| [ ]  | 909    | LOW      | a malformed `.mfp` that only fails the lossy metadata readers is reported as an unrelated type/symbol/manifest error, never as an invalid package |
| [ ]  | 916    | LOW      | `mfb pkg verify` reports a working `file:<dir>` source dependency as `Invalid Package`, and exits 0 when a dependency is `Invalid Package` or `Needs Update` |
| [ ]  | 925    | LOW      | `mfb pkg install` with no registry dependencies but a leftover `mfb.lock` fails instead of "nothing to install" |
| [ ]  | 940    | LOW      | `mfb repo link --start` with no owner runs the new-machine pairing flow with owner `--start` |
| [ ]  | 943    | LOW      | `mfb pkg remove <name>` on a declared local (`file://`) package says it "is not declared in project.json" |
| [ ]  | 950    | LOW      | the registry publishes a package whose header identity disagrees with its embedded manifest, and every client then refuses to install it |
| [ ]  | 951    | LOW      | `/search` matches description text from the newest release of any state but shows the newest *active* release's description |
| [ ]  | 953    | LOW      | `mfb repo transfer` tells the recipient to run a `transfer-accept` command that always fails |
| [ ]  | 956    | LOW      | package-manager spec (01–04) drift and small protocol status/message defects (after 950) |
| [ ]  | 1129   | LOW      | vector Fixed/Integer overloads don't declare `ErrOverflow`; math Constants table shows Float values for the `*Fixed` twins |
| [ ]  | 1704   | LOW      | a package named like a built-in (`io`, `strings`) passes `init-pkg`, package build and `pkg add`, but `IMPORT io` binds the built-in, so the package is unreachable |
| [ ]  | 1812   | LOW      | `mfb.lock`'s `repoFingerprint` is copied from the `/index` response's unchecked `serverFingerprint`, so a lying registry makes every `pkg install` fail with a message blaming "the pinned registry key" |
| [ ]  | 1818   | LOW      | `mfb repo trust` compares the root fingerprint byte for byte, unlike `MFB_REPO_SERVER_FINGERPRINT` (trimmed, case-insensitive): the right fingerprint in upper case or with a space is "does not match", the same message as garbage |
| [ ]  | 1845   | LOW      | `Error.source.filename` and the untrapped `Location:` for code in a merged package is the package-relative path (`src/lib.mfb`), identical for two packages and the importer's own `src/lib.mfb`; the banner names a line that does not exist in the importer's file |
| [ ]  | 1873   | LOW      | `pkg verify` labels a corrupt `.mfp` header `PACKAGE_IDENT_KEY_UNTRUSTED` (".mfp author is not valid UTF-8") while `build` says `PACKAGE_INVALID` (`follow_identity_pin` maps every `read_mfp_header` error to the trust rule) |
| [ ]  | 1946   | LOW      | behaviour fixed by bc014952d0 (bug-907 follow-up; measured 2026-11-14: the doc's union and ENUM repros import, `examples/browser/app` builds by its README), but no regression test pins a record field of an imported UNION/ENUM; close the doc when one lands (`src/binary_repr/reader/type_agreement.rs:table_spelling`) |
| [ ]  | 2010   | LOW      | `FUNCTION_TABLE` still carries the bytecode-era `registerCount`/register table, `codeOffset`/`codeLength` and `sourceMap` fields, which nothing reads (NEEDS AN OWNER DECISION; split from bug-856) |

## Audit

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 918    | SECURITY | `mfb audit` misses `AUDIT-TLS-RELAXED-TRUST` when `allowSelfSigned` is passed positionally |
| [ ]  | 1512   | MED      | `mfb audit` calls a function total when its only failure is in a CASE value or a parameter default, and labels calls inside a function TRAP body `-> trap` (`audit/collect/source.rs` walkers) |
| [ ]  | 1742   | MED      | `mfb audit` reports a call through a function value or to an imported package function as total, so functions an error escapes from show `fallible: false` (the spec promises it "never under-reports") |
| [ ]  | 1870   | MED      | `mfb audit` on a `pin: true` version mismatch emits `TYPE_CALL_ARGUMENT_MISMATCH … (Unknown)` and exits 3 instead of `PACKAGE_PIN_MISMATCH`/`AUDIT-DEP-OUTDATED` (the unpinned twin reports correctly) |

## Formatter

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1643   | MED      | `mfb fmt <project>` returns on the first file past the nesting cap, so the remaining files are neither formatted nor reported by `--check`; which files survive depends on filename order |
| [ ]  | 921    | LOW      | `mfb fmt` deletes a comma-only line inside a bracket, shifting every later source line (changes `e.source.line` and test output) |
| [ ]  | 922    | LOW      | `mfb fmt` deletes a trailing comment on an `END LINK` line |
| [ ]  | 926    | LOW      | `mfb fmt` turns each leading tab in a DOC `EXAMPLE` into one space, changing the rendered example |
| [ ]  | 1548   | LOW      | `mfb fmt` opens a phantom block when a line starts with `tcase`/`tgroup` used as an ordinary identifier (`tcase = tgroup(tcase)`), over-indenting the rest of the file; the words are contextual only inside TESTING |
| [ ]  | 1551   | LOW      | `mfb fmt` treats a block `IF … THEN :` (a block IF to the parser) as a single-line IF: the body is not indented and its `END IF` pops the FUNC frame, dedenting the rest of the function to column 0 |
| [ ]  | 1553   | LOW      | `mfb fmt` measures DOC `EXAMPLE` indentation in bytes, so a line indented with U+00A0 is shifted by its byte width and rewritten to ASCII spaces; the DOC renderer's `dedent` counts chars (bug-19) |

## Debugger and debug report

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1925   | HIGH     | `mfb dbg` (macOS): when 2+ threads hit breakpoints at about the same time some stops print `--[BP] T: - P: - F: -` and the program is then killed by SIGTRAP (`Program ended by signal (5)`) |
| [ ]  | 1743   | MED      | `mfb dbg` `be any` / `be <code>` never stops on a user `FAIL error(code, msg)`, trapped or not: FAIL never calls `_mfb_rt_park_error` (reported 4+ times in `debugger-report.md`, never filed) |
| [ ]  | 1926   | MED      | `bp <address>` on non-code memory writes `brk` into program data: on a string literal it reports `protection failure` but leaves the bytes changed; on a heap address it corrupts the value and leaves the page read-only, so the program faults |
| [ ]  | 942    | LOW      | debug report `perf` durations come from macOS `CLOCK_MONOTONIC`, which has microsecond resolution, so `mfb_alloc`/`mfb_free` read as 0 ns |
| [ ]  | 1614   | LOW      | the `--debug` perf section of a program with workers loses 1.0–1.8M of 25.2M `mfb_alloc`/`mfb_free` events and pairs one thread's span start with another's end: the global perf tables have no lock |
| [ ]  | 1927   | LOW      | `be any` stops twice for one `ErrStackOverflow` (first at `src/main.mfb:0:0`, then inside `_mfb_rt_restamp_parked_error`) and stops a `LINK` failure inside `_mfb_rt_locate_error` instead of the user function |
| [ ]  | 1928   | LOW      | `be any` misses the waiting thread's stop for a worker error when `thread::waitFor` has an inline `TRAP` (the inline path never parks it); the man page and spec promise two stops, as the function-`TRAP` and untrapped forms give |
| [ ]  | 1930   | LOW      | `show mem` over a breakpoint shows the debugger's `brk #0` (`00 00 20 d4`) while `dis` at the same address shows the real instruction (`show mem` does not read through `read_code`) |
| [ ]  | 1931   | LOW      | `bp nanosleep` / `_usleep` / `_malloc` is refused with "no function is named" though `dis nanosleep` finds it in libSystem (`library_functions` is used only by `dis`), so a `LINK` program cannot stop in the C function it calls |

## Build, linker and platform

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1707   | SECURITY | `mfb info` on a crafted 1 MB ELF or PE uses 0.85–3.2 GB RSS and prints 400 MB (one PE past 7 GB): DT_NEEDED and PE import names are uncapped copies of the same NUL-less string |
| [ ]  | 1616   | HIGH     | on linux-x86_64 `fs::tempDirectory` returns the literal "TMPDIR" whenever TMPDIR is set (even empty), so `fs::createTempFile()` fails with ErrPathNotFound: a scratch register maps onto `rdi` and overwrites the `getenv` result |
| [ ]  | 1645   | MED      | `mfb build` and `mfb fmt` panic (exit 101, "failed printing to stdout: Broken pipe") when the output reader closes; `mfb fmt proj \| head -n1` leaves 7 of 9 files unformatted (bug-787 fixed only `spec`) |
| [ ]  | 1711   | MED      | two packages that `LINK` the same logical library name with different locators build silently; one locator wins and the executable dies at startup with 7-703-0007 |
| [ ]  | 1728   | MED      | an unused `IMPORT crypto` adds 134,338 instructions / +1.65 s (all 30 `always_natively_called` helpers are DCE roots); an unused `IMPORT color`/`astrings` adds 17,508 (`nameTable`/`srgbTable` initialisers) |
| [ ]  | 1900   | MED      | `mfb build`/`mfb test --target <well-formed but unsupported os-arch>` (e.g. `linux-arm64`) empties `build/` (other targets' outputs, user files) and only then fails; the `--app` check runs early and leaves `build/` alone |
| [ ]  | 1901   | MED      | a `resources` entry can silently overwrite the executable just built (`build/<name>.out`/`.exe`) and the build still reports `Wrote executable`; a `**/*` resource copies `build/` into `build/build/` |
| [ ]  | 1904   | MED      | the `libraries` locator validator ignores unknown keys, so a typo like `"archh"` makes the locator a wildcard and bakes another arch's soname into the binary; it accepts `os`/`arch` pairs no target has (`macos`+`riscv64`) |
| [ ]  | 1905   | MED      | a `sources` root or resource `src` inside `build/` passes validation and the build then deletes it (next build: `MFB_SOURCE_ROOT_MISSING`; a resource: nothing copied, file deleted, exit 0) |
| [ ]  | 1906   | MED      | windows-x86_64: `os::prog()` in a program whose `main` takes no `args` fails to link (`external relocation target 'GetCommandLineW' is not imported`): the import table covers only `os.args`/`accepts_args`; fixture `func_os_prog_valid` shows it |
| [ ]  | 853    | LOW      | importing a source dependency whose manifest is `kind: "executable"` first compiles and links it into its own `build/`, then refuses it |
| [ ]  | 923    | LOW      | A `libraries` locator with `libc` on `os: "windows"` passes validation but can never match |
| [ ]  | 959    | LOW      | `LINK … AS win` with a function named `pathbuf`/`vendorsep` fails the Windows vendoring build with an internal duplicate-symbol error |
| [ ]  | 1096   | LOW      | a program that calls `math::seed` but never `math::rand` still draws OS entropy at startup and links the unused `_mfb_rng_next` (all five targets) |
| [ ]  | 1097   | LOW      | linux-x86_64 declares a libc `getentropy` import for `math::rand`/`math::seed` that no emitted code calls (the seed uses the raw `getrandom` syscall); left by bug-71 |
| [ ]  | 1311   | LOW      | a macOS executable has no header padding, so `install_name_tool -add_rpath` (or any edit that grows the load commands) refuses it (bug-958's `-add_rpath` goal item depends on it) |
| [ ]  | 1593   | LOW      | more than 8 `CDouble` ABI slots fail every non-Windows target (linux-x86_64 and riscv64 too) with the unlocated "aarch64 code plan cannot pass float argument 8"; Win64's 4 shared positions contradict the man page, and its message calls the doubles "integer ABI slots" |
| [ ]  | 1902   | LOW      | project `name` accepts Windows reserved device names (`nul`, `CON`, `com1`…), so the build writes `build/nul.exe` and reports success (Windows-side behavior inferred, not measured) |
| [ ]  | 1903   | LOW      | a second `--target` or `-O` is silently accepted with the last one winning, unlike `--sign`/`--app`/`--debug`/`--config`, which reject duplicates |

## Test tooling

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1059   | MED      | two GPU text tests in `rt_canvas_font` fail with main's compiler on the development Mac (6 of 6 runs on 2026-10-11; they passed in the batch 20 gate hours earlier, 5 of 5 times on 2026-10-12, and all 61 tests pass at main `9494e20a3` on 2026-10-31; cause not traced; the same two tests as bug-1024, closed in `bugs/completed/`) |
| [ ]  | 1527   | MED      | `mfb test` killed by SIGTERM/SIGALRM/SIGHUP orphans the running test executable (reparented to pid 1, still spinning) and never removes its `$TMPDIR/mfb-test-<pid>-<nanos>` dir, contradicting `spec architecture flows`; `run_test_binary` blocks in `Command::status()` with no signal forwarding |
| [ ]  | 1685   | MED      | assertion builtins ignore argument names: `expectString(expected := "want", actual := "got")` reports `expected got, got want`; unknown and duplicate names are accepted where `strings::padLeft` rejects them |
| [ ]  | 1686   | MED      | when the test program dies by a signal (SIGSEGV/SIGABRT) `mfb test` prints nothing (no summary, no `error:` line, exit 1): `run_test_binary` drops the signal and exit code; §22 says it "adopts its exit status" but `os::exit(3)` gives 1 |
| [ ]  | 1688   | MED      | `mfb test --target linux-x86_64` clears `build/` and writes the test driver over the release `build/<name>-glibc.out` / `-musl.out` under the same names, then exits 0 although no case ran |
| [ ]  | 1695   | MED      | the test driver inlines the whole failure-report handler (15 concatenations, 4 prints) into every case: 2000 one-line cases take 28.9 s user to build against 6.0 s for the same checks as plain functions (about 5×) |
| [ ]  | 1741   | MED      | `mfb test --coverage` reports every line run on a `thread::start` worker as uncovered: the counters are a per-thread `MUT` global, so the worker's counts are lost when it ends |
| [ ]  | 1744   | MED      | when a run writes no `coverage.covdata` (a case calls `os::exit`), `mfb test --coverage` builds `coverage.html` from the previous run's file, misaligned with the new slot map, with no warning; a missing file silently reports 0% |
| [ ]  | 1745   | MED      | `mfb test` exits 0 with no `Tests:` summary when a case calls `os::exit(0)`, silently skipping every later case, including failing ones |
| [ ]  | 1947   | MED      | `mfb test` on a `"mode": "app"` project passes the sealed `.app` bundle directory to `Command::new` and dies with "failed to run test executable: Permission denied" before any case runs (weather, dungeon, canvas-demo, …); in console mode it passes |
| [ ]  | 987    | LOW      | the Windows test scripts still default to the retired box 2230 (owner decided: repoint to box 206) |
| [ ]  | 1033   | LOW      | the man example `variable::guide#2` is an intentional error example (the page shows a rejected program), so `scripts/man-run-examples.sh variable --topic --run` reports it as `failed: variable::guide#2(build)`; the runner has no way to mark an expected-error example |
| [ ]  | 1095   | LOW      | `scripts/test-appimage.sh` fails three checks on box 2226 with a correct compiler: two need `readelf`, which the box lacks, and the liveness check assumes ssh cannot reach a display |
| [ ]  | 1105   | LOW      | wall-clock tests fail under the full suite's load and pass alone: `rt_canvas_autopaint::the_project_option_sets_how_long_a_flash_lasts`, `rt_canvas_pointer::the_graphics_thread_reads_each_scripted_pointer_state` (main `7bb985ed8`), `rt_compress_throughput::crc32_and_inflate_run_within_their_bounds_of_a_native_copy` (main `079395542`), `rt_field_map_fifo_removal_flat::removing_the_oldest_key_of_a_field_is_flat_in_the_window_size` (main `c60f81037`) |
| [ ]  | 1290   | LOW      | fifteen more TCP fixtures (`func_tcp_read_valid`, `tcp-poll-list-rt`, …) connect their own client and take the first accepted connection, so a port probe can take its place (bug-1240 class, outside phase 13's list; found by bs32-agent-b2) |
| [ ]  | 1480   | LOW      | the `Body::Mfb` declared-errors guard only sees `FAIL error(<digits>, …)`; a `FAIL error(errorCode::<Name>, …)` (24 sites, 23 in `http` helpers) counts as raising nothing (found by bs42-agent-a) |
| [ ]  | 1585   | LOW      | a `TESTING` String mismatch prints unequal operands identically (`expected é, got é`, NBSP vs space), against §22's "never print the same" |
| [ ]  | 1586   | LOW      | `expectTrap(10 / z)` is rejected as `TESTING_EXPECT_TRAP_REQUIRES_FALLIBLE` ("got a non-call") although inline `TRAP` accepts any expression since 2026-10-05; the gate and the man text are stale |
| [ ]  | 1642   | LOW      | an assertion builtin in expression position inside a TCASE (LAMBDA body, call argument, LET initializer) is neither expanded nor rejected: it types `Unknown` with only cascades, no root diagnostic |
| [ ]  | 1689   | LOW      | `mfb test` (and `mfb build -q`) print a source dependency's `Wrote package to …` and `uses <dep> - [Unsigned]` before the tree, against §22's "builds quietly" (`announce: true` ignores verbosity) |
| [ ]  | 1690   | LOW      | an assertion with an inline TRAP (`expectInteger(1, 2) TRAP(e) … END TRAP`) passes every check, then fails the build unlocated ("NIR call target 'expectInteger' does not resolve") (bug-1642 sibling) |
| [ ]  | 1691   | LOW      | a run-time error raised by `expectEqual`/`expectNEqual`'s own comparison (Fixed vs an out-of-range Integer) is reported at `(src/main.mfb:0)`: `expand_eq` builds the `=` with `hir::build::binary`, which hard-codes line 0 |
| [ ]  | 1692   | LOW      | `expectEqual` rejects an enum (comparable and printable) as `TESTING_EXPECT_NOT_PRINTABLE`, while §22 and the diagnostic advertise `List OF Byte` as printable although `=` never accepts it; the man page says the opposite of the spec |
| [ ]  | 1693   | LOW      | a user `FUNC expectEqual(label AS String, a AS Integer, b AS Integer)` is accepted but can never be called (`TESTING_EXPECT_OUTSIDE_TCASE` in `main`, `TESTING_EXPECT_ARITY` in a TCASE); a user `typeName` overload works |
| [ ]  | 1909   | LOW      | the `--debug` pointer script `MFB_CANVAS_POINTER` drops minus signs (`-30` is read as `30`), and a short entry pulls the next entry's numbers into its fields |
| [ ]  | 1910   | LOW      | `MFB_MOUSE_INJECT` loses every report after one unreadable report (e.g. a zero coordinate): the inject loop never drains the bytes the decoder hands back; the same bytes on stdin decode correctly |
| [ ]  | 1948   | LOW      | `examples/weather/tests/cache_corruption_test.sh` (bug-711's guard) no longer compiles: its heredoc driver writes `List OF Byte` literals without the `b` suffix (bug-978/839 rule), and no gate runs it |

## Spec and man drift

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1890   | MED      | a decimal literal above `u64::MAX` is not `MFB_LEX_NUMBER_OUT_OF_RANGE` (only radix literals are): `toFloat(99999999999999999999999)` dies with the unlocated `error: invalid immediate`, `toString(…)` prints the spelling |
| [ ]  | 830    | LOW      | stdlib spec drift — regex/datetime/csv/json topics contradict the code |
| [ ]  | 857    | LOW      | language spec §9–§15 drift — stale claims, misplaced/dangling citations, nonexistent §15.4 (was waiting on 975, which is fixed) |
| [ ]  | 873    | LOW      | stdlib spec topics http/url/math-rng/encoding/vector drift from the code — two stale line citations and a dozen inaccurate claims (close after the networking bugs) |
| [ ]  | 883    | LOW      | diagnostics/rule-codes spec drift (a dangling "Code Collisions" section, stale shared-code prose) and seven registry rules that nothing emits but the spec presents as live |
| [ ]  | 884    | LOW      | language spec §16–§22 drift — dangling citations, incomplete surface lists, and grammar/test-framework claims the compiler contradicts (needs 857 and 873) |
| [ ]  | 889    | LOW      | `mfb man tls connect` says macOS refuses certificates valid ≥ ~398 days even with `allowSelfSigned`; the measured limit is 825 days |
| [ ]  | 890    | LOW      | stdlib spec drift in 12_bits / 13_money / 14_os / 15_astrings / 17_transports — dangling citations, a stale SWAR claim, missing rows and values |
| [ ]  | 894    | LOW      | stdlib spec 20–23 imprecisions (io ESC-in-data claim, openData write-mode reads, openData man vs spec backing, stale compress sizes) |
| [ ]  | 896    | LOW      | memory spec (heap-values, collections) drift — stale sort description, set literal "tight", union tag, map stride, grow-family list, dangling §15.1 |
| [ ]  | 904    | LOW      | memory 06–09 and threading spec drift — stale `.result` helper rule, wrong `MOUSE_STATE_SLOTS` count, closure x28 save and thread-entry wording |
| [ ]  | 910    | LOW      | unicode + package spec drift — stale fold/runtime "differences", `author` called informational though trust-bound, path-component claim overstated, lenient flags undocumented |
| [ ]  | 917    | LOW      | architecture spec topics 02/03/04/05/06/08/12 drift from the implementation (glob base, pin-enforcement site, `.ir` field claims, breadth-limit example, removed seam accessors) (needs 930 and 946, so it is the very last bug) |
| [ ]  | 927    | LOW      | tooling spec 01–06 drift: stale `Sub` block, missing `network` rank, unstated behaviors, small validator gaps |
| [ ]  | 938    | LOW      | architecture spec 13–23 (NIR, ISA catalogs, MIR, math kernels, internal naming, IR JSON, type inference, escape analysis) drift from the code (needs 977 and 978) |
| [ ]  | 944    | LOW      | tooling spec 07–10 drift: app-mode targets/texts stale, help screens disagree with the CLI, small CLI parser gaps |
| [ ]  | 961    | LOW      | `mfb spec linker` drift — wrong macOS vendor rpath, wrong ELF stub registers, stale object-plan relocation kinds, dangling citations |
| [ ]  | 974    | LOW      | `mfb spec app` drift (macOS runtime, Linux runtime, console-io, term-backend, presentation-mode, canvas): stale layouts and counts, a dangling citation, and a wrong enum-naming rule |
| [ ]  | 1102   | LOW      | `mfb man os name` and `mfb spec stdlib os` say `os::name` is `"macos"` or `"linux"`; a Windows build returns `"windows"` |
| [ ]  | 1525   | LOW      | `toString(Float)` rounds exact ties half-to-even (`toString(0.125, 2)` is `0.12`) while Fixed/Money go half-away; the Float rule is in neither `mfb man general toString` nor the spec |
| [ ]  | 1554   | LOW      | `mfb spec tooling fmt` says "`OF` is itself a keyword" but `OF` is not in the lexer keyword set (`lookup_keyword`), so fmt leaves `List of Integer` lowercase while re-casing the rest |
| [ ]  | 1598   | LOW      | the `NATIVE_LIBRARY_FILE_MISSING` headline, its man row and rule-code row say "the consumer project's `vendor/`", but an imported binding's library is read from `packages/<name>.vendor/` |
| [ ]  | 1626   | LOW      | four man/spec gaps: the fs overview's symlink list omits the atomic writers; `thread::send` to a finished worker raises an undocumented ErrInterrupted; `thread::start` queue limits have an undocumented upper bound; the ErrStackOverflow message does not match the spec table |
| [ ]  | 1634   | LOW      | `mfb man http respondPath` says `//etc/hosts` is 403 from the lexical check; measured 404, because the `*` capture drops the leading empty segment so the "still absolute" branch is unreachable (no escape found) |
| [ ]  | 1647   | LOW      | grapheme segmentation (folded `unicode-segmentation 1.13.3` and the runtime utf8proc 17.0 overlay) follows Unicode 17.0 (GraphemeBreakTest-16.0.0 line 1081 fails) while `mfb man strings`/`unicode` say 16.0 and the classifiers are pinned to 16.0 |
| [ ]  | 1652   | LOW      | `spec language builtin-functions` §18.2 quotes `toString`'s mismatch table as `Float[, Byte], …` (the compiler renders `[, Integer]` and rejects a Byte precision), and `man general toString` declares `value AS Scalar`, the concrete type |
| [ ]  | 1670   | LOW      | `mfb man http server`/`serverSSL` still say an out-of-range port is "truncated modulo 65536" (since bug-876 it raises `ErrAddressInvalid`); a "a your own" typo on three pages |
| [ ]  | 1671   | LOW      | the http client rewrites a lone `%` in the path/query as `%25`; `mfb man http read` says it is sent unchanged |
| [ ]  | 1672   | LOW      | `http::finish`/`read` give every captured failure the message "http stream transport failed"; the spec says the 64 MiB cap reports "response too large" |
| [ ]  | 1673   | LOW      | `mfb man` breaks a list item written over several source lines: continuation lines render at column 0 as a separate paragraph (e.g. `collections::drop`, `http::withHeader`) |
| [ ]  | 1684   | LOW      | seven man pages describe their example or rule differently from what runs: hexEncode/hexDecode #2, isLeapYear comments, flow match "bare CASE Red", the json parse caption, io write #1, the variable topic's "declared once per function", thread waitFor #2 |
| [ ]  | 1705   | LOW      | `mfb pkg add` exits 1 instead of the spec's 2 for usage errors (`--no-pin` on a `file://` target, a target that is neither `file://` nor `owner#pkg`); `pkg update <malformed ident>` likewise |
| [ ]  | 1746   | LOW      | `mfb man debug values` and `mfb spec tooling debugger` say `show type string` names `mfb_str_2` ("symbol less one '_'"); on macOS it prints `_mfb_str_11`, the symbol unchanged |
| [ ]  | 1751   | LOW      | `tls::listen` validates the identity differently per platform (Linux rejects a mismatched key, a CA-first chain and a DER cert at `listen`; macOS accepts and fails in `accept`); `mfb man tls listen` says no backend verifies the pair while `man http serverSSL` documents `SSL_CTX_check_private_key` |
| [ ]  | 1765   | LOW      | `mfb man thread` (overview, cancel, isCancelled) says only a blocked channel call is interrupted by cancellation, but `os::sleep` in a worker also fails with ErrInterrupted (as the spec and `man os sleep` say) |
| [ ]  | 1772   | LOW      | `ErrThreadLimit`'s run-time message is "`<N> threads are already running; raise options.maxThreads …`" but `mfb man thread`'s Errors table and the error-codes spec print the constant's description as the message (twin of bug-1626 item 4) |
| [ ]  | 1792   | LOW      | `mfb man lambda`'s escaping-MUT-capture example also fails with `TYPE_RETURN_MISMATCH` (the assignment-bodied lambda is `FUNC() AS Nothing`); the page names only `TYPE_LAMBDA_CAPTURE_UNSUPPORTED` |
| [ ]  | 1864   | LOW      | `FOR b = 250b TO 252b` with no STEP gets an `Integer` counter (`lower_statement_inner` types the missing step `Integer` before promotion) while spec and `man flow for` say an all-`Byte` loop is `Byte`; with `STEP 1b` the same loop raises `ErrOverflow` past 255 |
| [ ]  | 1883   | LOW      | `mfb spec language templates` §3 says template arguments infer from "expected result types", but a FUNC template never reads the expected type (only constructors do, as the monomorphization topic says) |
| [ ]  | 1895   | LOW      | the `UNKNOWN_FOR_IDENTIFIER` header message is a sentence fragment ("…]: is not the variable of an enclosing FOR loop"), and the rule-codes rows for 2-203-0148..0153 hold descriptions, not the printed message |
| [ ]  | 1929   | LOW      | out-of-line builtins not in the helper catalog (`fs::pathJoin` → `_mfb_rt_fs_path_join`, `isEven` as a value) and `LINK` wrappers list as `-` in `mfb dbg` and `bp` by the written name is refused; the man page says they are named |
| [ ]  | 1943   | LOW      | `mfb man collections find`'s `item` row says "compared with `=`" while the Description, spec §4.1 and the binary match Float bitwise (`find([0.0], -0.0)` is ErrNotFound) |
| [ ]  | 1950   | LOW      | the network-client README and `mfb man tls connect` promise `AUDIT-TLS-RELAXED-TRUST` for every call passing `allowSelfSigned`, but the audit (by design, bug-918) reports only a literal `TRUE`; `mfb audit examples/network-client` prints `warnings: 0` |
| [ ]  | 1984   | LOW      | grammar §19 `patternList` derives `CASE Circle(c), Square(q)` and `CASE Circle(c), 5`, but the parser refuses any union pattern in a comma list (the grammar is the drifted side) |
| [ ]  | 1985   | LOW      | §9 says every non-ELSE union case "must bind one local", but a bare member arm (`CASE Circle`) is accepted, matches by tag and counts toward exhaustiveness (`examples/water` relies on it; the spec is the drifted side) |
