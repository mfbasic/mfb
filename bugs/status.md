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

## Phases (bug-staging-54)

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
  Round 1 done 2026-11-12; reviewed, merged and gated 2026-11-14 (the run was continued from the staging branch).
  Fixed: 1583, 1540, 1545, 1720 (A); 1660, 1620, 1621, 1625, 1568 (B). 1621's Windows half read, not measured: box 206
  unreachable. Stopped: 1960 (no declaration identity exists in IR/NIR or the `.mfp` owner table; the fix changes the
  package format: owner ruling; finding in its doc). Filed: 2030.
  Gate green (artifact-gate all 0 diffs, test-accept 1848 passed, man 1146 passed, check-generated ok, clippy: no warning
  on an added line; 41 proven goldens: 30 byte-identity ncodesum for csv/fs/http/process/thread/tls on 5 targets,
  4 app-mouse-surface, 7 http-source `.ir`; main's compiler reproduces every old golden).
* **Phase 26 (bug-staging-45, list fixed 2026-11-14):** HIGH in table order after phase 25 (1960 waits for its owner
  ruling; SECURITY, 688 and 765 are not scheduled): 1515, 1968, 1650, 1606, 1747, 1748, 1608, 1609, 1611, 1560.
  A: 1515, 1968, 1650, 1560, 1747 (handler walk shared with the hoist; STATE target check; strict nominal identity;
  top-level initializer order; the macOS cert slot accepts only a certificate). B: 1748, 1606 (macOS ring-full closes
  the connection; Linux poll waits for application data), 1608 + 1609 + 1611 (the one env-lock rule).
  Nothing else joins it.
  Agent numbers: A 2040-2049, B 2050-2059.
  All ten fixed and on main (gate: artifact-gate all 0 diffs, test-accept 1857 passed, man 1146 passed, check-generated
  ok, clippy: no warning on an added line; 19 proven goldens: tls/http macOS and Linux, process, datetime, fs Linux;
  main's compiler reproduces every old golden). bug-1580's repro now passes (its doc says so; still open). Linux halves
  proven by the agents on Docker and one box each (2224/2226), not re-run by the coordinator. Windows halves unmeasured.
  Filed: 2040, 2050, 2051. bug-1650 corrected one test line (the bare `Json` assertion), with proof in its doc.
* **Phase 27 (bug-staging-46, list fixed 2026-11-14):** HIGH in table order after phase 26: 1509, 1584, 1973, 1567,
  1589, 1590, 1592, 1599, 1961, 1526. A: 1509, 1584, 1973, 1526, 1567 (CASE values in the fallibility oracle; a
  ValueResult moves by register class; RECOVER inside a loop leaves the handler; a move needs a once-per-store read;
  a MapEntry capture is owned). B: 1589, 1590, 1592, 1599, 1961 (LINK narrow-int extension; wrapper types against ctypes;
  float gate expressions refused; LINK calls checked; nested-lambda capture check). Nothing else joins it.
  Agent numbers: A 2060-2069, B 2070-2079.
  Landed: 1509, 1584, 1973, 1526, 1567, 1589, 1590, 1592 (gate: artifact-gate all 0 diffs, test-accept 1860 passed,
  man 1146 passed, check-generated ok, clippy: no warning on an added line; no golden moved). Moved out: 1599 (agent
  stopped by a T3 server restart mid-fix; its uncommitted work stays on `bs46-agent-b`) and 1961 (not started) -> phase 28.
  Filed: 2060, 2070.
* **Phase 28 (bug-staging-47, list fixed 2026-11-14):** HIGH after phase 27, the perf rows 1723, 1725 and 1726 held for
  a quiet machine (perf bugs run alone, at load < 4) and 1814 and 1925 to phase 29 (ten bugs a phase): 1682 + 1861 (one
  fix), 1860, 1862, 1863 (A, the optimizer's splice guard and its can-raise oracle); 1599, 1961, 1702, 1844, 1616 (B: LINK
  calls checked, nested-lambda capture check, alias call normalization, package ownership tables, x86-64 scratch alias).
  Agent numbers: A 2080-2089, B 2090-2099. 1599's partial uncommitted work (agent stopped by a server restart) is in the
  worktree `bs46-agent-b`.
  Landed: all ten (1682 + 1861, 1860, 1862, 1863, 1599, 1961, 1702, 1844, 1616). Gate: artifact-gate all 3 diffs proven
  (fs Linux native sums, runtime.fs.tempDirectory only; main's compiler reproduces the old sums), then 0; test-accept 1872
  passed, man 1146 passed, check-generated ok, clippy: no warning on an added line. bug-1599's doc expectation was corrected
  by its agent (an Integer literal for a Float parameter is rejected like any declared function; checked against a plain FUNC).
  bug-1862 and bug-1863 each added missing declarations/constant proofs to existing optimizer unit-test fixtures (proofs in
  their docs). bug-1616's Linux x86_64 half measured on box 2227. No bug filed.
* **Phase 29 (bug-staging-48, list fixed 2026-11-15):** the last non-perf HIGH rows (1814, 1925), then MED in table order
  (1581 waits for its owner decision; 1963 and 1964 are phase 30; the perf rows 1723, 1725, 1726 run alone at load < 4):
  A (resources): 1580 (fixed by 1515: regression test and close), 1582, 1511, 1529, 1922. B: 1814, 1925, 1762, 1781, 1802.
  Agent numbers: A 2100-2109, B 2110-2119.
  Landed: 1580 (regression tests; fixed by 1515), 1582, 1511, 1529, 1922, 1781, 1762, 1814, 1925. Stopped: 1802 (the
  canvas spec says a function result is not assumed to hold its arguments; owner ruling in its doc, patch measured).
  Gate: artifact-gate all 9 diffs proven (bug-1529's owned-list drain retire and union-drop record free: http x5, app
  mouse surface x4; main's compiler reproduces every old sum), then 0; test-accept 1883 passed, man 1146 passed,
  check-generated ok, clippy: no warning on an added line. bug-2110 (a package with `RES f` and `LET f` in sibling
  blocks fails in every consumer; package-format class, like 1960) filed. builder_resource_cleanup.rs was split to stay
  under the file-size budget (pure motion, dumps byte-identical on 15 builds). Filed: 2100, 2101, 2110, 2120.
* **Phase 30 (bug-staging-49, list fixed when its agent starts): the three performance HIGH rows, ONE agent, alone on a
  quiet machine (perf bugs run alone, measured at load < 4 against a main build from git archive):** 1723, 1726, 1725.
  Agent numbers: 2120-2129. Held for owner rulings: 1960, 1802, 1581, 2110 (package-format and ownership contracts).
  Landed: 1723 (D=16 15.6 s -> 0.05 s), 1726 (Integer N=2000 2.4 s / 1.3 GB -> 0.47 s / 120 MB; the String probe stays
  quadratic in logimm and emit ops: bug-2130, bug-2131). Stopped: 1725 (the Cause note's fix is in and exact, halving time and
  memory, but the cost is the phis `build_tracking`'s semi-pruned placement puts at the chained `error_return_pad_*` labels:
  the fix is pruned phi placement inside `ssa::build_tracking`, which the doc lists as a non-goal; owner question in its doc).
  Gate: artifact-gate all 0 diffs (every output byte-identical: 112 sums on the byte-identity fixtures x 2 targets and 854
  corpus projects, main vs after), test-accept 1883 passed, man 1146 passed, check-generated ok, clippy: one existing
  too-many-arguments warning on `lower_function` (15 -> 16). Filed: 2130, 2131.
* **Phase 31 (bug-staging-50, list fixed when its first agent starts):** MED in table order after the held rows (1581, 1802,
  2110: owner; 1082: hardware; 1729: perf, run alone; 1865: Windows box): A (resources): 1963, 1964, 2100, 2101, 1803.
  B (canvas, term): 1800, 1805, 1908, 1783, 1784. Agent numbers: A 2140-2149, B 2150-2159.
  Landed: 1963, 1964, 2100, 2101, 1800, 1908, 1783, 1784. Stopped: 1805 (the CPU reads an arc's sweep from header
  slots 20/21 but the Metal/Vulkan shaders from the cap points, so no header-only fix empties the band: a shader case or
  separate sweep words in the item block; owner choice in its doc). Held: 1803 (its fix, commits 6958843ed4 + db9f604e66 on
  `bs50-agent-a`, exposes bug-2142, a pre-existing graphics-thread SIGBUS; land 2142, then cherry-pick). bug-1783 keeps
  ISIG (Ctrl+C still stops a busy program, per `mfb man term on`) and disables QUIT/SUSP/DSUSP/IXON/IEXTEN instead of
  clearing ISIG as its Cause note said. Gate: artifact-gate all 18 diffs proven (io/term/app/.ir, main's compiler reproduces
  every old golden), then 0; test-accept 1885 passed, man 1146 passed, check-generated ok, clippy: no warning on an added
  line. Filed: 2140, 2141, 2142 (HIGH).
* **Phase 32 (bug-staging-51, list fixed when its first agent starts):** HIGH 2142 first (it holds 1803), then MED in table
  order. Held for owner rulings: 1524 and 1932 (the Fixed rounding rule is not settled by the spec; 1932 depends on it).
  A: 2142, 1803 (cherry-pick after 2142), 1923, 1542, 1880. B: 1974, 1520, 1687 + 1891 (one fix), 1600.
  Agent numbers: A 2160-2169, B 2170-2179.
  Landed: 2142, 1803 (cherry-picked after 2142), 1923, 1542, 1520, 1600. Stopped for owner choices: 1880 (the rule
  works but breaks `flatten-inline-rt`, which relies on the `flatten$Unknown` instance until bug-1881; options: land
  1881 first, re-baseline that fixture, or type list literals by all their elements), 1687 + 1891 (the rule rejects the
  compiler's own padded `timeoutMs` sentinel `9223372036854775808` = i64::MIN spelled unsigned; re-spelling it as
  `-9223372036854775808` changes 60 `.ir` goldens, 2 native goldens and package IR bytes), 1974 (no shared payload
  classification exists: the first failing site is `construct.rs:emit_payload_length_to_stack`; two designs fit, an owned
  pointer payload like `Func` or a two-field record in `TypeModel.record_fields`). Held: 1524, 1932 (the Fixed rounding
  rule is not settled by the spec). Gate: artifact-gate all 50 diffs proven (32 `.ir` = one identical 36-line change;
  18 native sums), then 0; test-accept 1887 passed, man 1146 passed, check-generated ok, clippy: no warning on an added
  line. Filed: 2160 (HIGH: every canvas `--app` program fails to build at -O2/-O3 with `unknown AArch64 register
  'incoming_args'`).
* **Phase 33 (bug-staging-52, list fixed when its first agent starts):** HIGH 2160 first, then MED in table order (rows
  held for owners or hardware skipped). A: 2160, 1646, 1760, 1820, 1821. B (http): 1661, 1664, 1666, 1669, 1822.
  Agent numbers: A 2180-2189, B 2190-2199.
  Landed: all ten (2160, 1646, 1760, 1820, 1821, 1661, 1664, 1666, 1669, 1822). Cause notes corrected by measurement:
  2160 (a frameless leaf returned before the sentinel rewrite, not a cross-function move), 1821 (the literal is typed in
  IR lowering, not the layout). bug-1664 departs from its note on `__http_serializeHead` (it applies RFC 9110 section
  8.6's own rule: HEAD and 304 keep `Content-Length`, 1xx and 204 drop it); a 304's `Content-Length` stays the handler
  body's length (owner question in its doc). bug-1820 adds a 20 ms grace to a zero-timeout macOS poll that arms a new
  receive (spec only; `mfb man tls poll` still says "returns immediately": owner). bug-1646 (Option 1) also fixed the
  ranged `clearAttributes` flanks and left-clipped pieces by the same `origin` field. Gate: artifact-gate all 36 diffs
  proven (28 `.ir`, 8 sums; main's compiler reproduces every old golden), then 0; test-accept 1891 passed after one
  `build.log` line was corrected (`attribute-bounds-rt`, `astrings.mfb:187` -> `188`, the line bug-1646's new field shifts),
  man 1146 passed, check-generated ok, clippy: no warning on an added line. Filed: 2190.
* **Phase 34 (bug-staging-53, list fixed when its first agent starts):** HIGH 2060 first, then MED in table order (owner,
  perf and hardware rows skipped). A (memory, ownership): 2060, 2140, 2141, 1770, 1771. B (language): 1562, 1703,
  1940 + 1983 (one fix), 1982, 1651. Agent numbers: A 2200-2209, B 2210-2219.
  Landed: 2060, 2141, 1770, 1771, 1562, 1703, 1940, 1983, 1982, 1651. Stopped: 2140 (its Cause note pointed at the wrong
  place: a record with a `RES` and a `FUNC` field belongs to no owned category, `mfb spec memory arenas` says "a
  resource-bearing type never gets a kind", so freeing only the block leaves 64 of the 80 bytes; owner question in its
  doc: should a value whose resources are only alias slots be owned like its resource-free twin? that changes `LET k2 = k`
  from an alias to a copy). Cause notes corrected by measurement: 1771 (NIR call values carry no result type: the
  checker's own overload tables are used), 1982 (codegen already walked `expand_union`; the missing piece was the cycle
  diagnostic `TYPE_UNION_INCLUDE_CYCLE` 2-203-0156), 1651 (the deciding oracle is `TypeIndex::is_enum` in lowering, fixed
  with `ShapeKinds`). Full suite on b3940f5155 failed one binary (`rt_http_header_framing_injection`: bug-865's pin of a
  handler's status 100; bug-1664 made a 1xx a 500; the one assertion corrected with the four-question proof). Gate:
  artifact-gate all 10 diffs proven (thread and resource-xfer-slots covers, the `thread::transfer` call sites), then 0;
  test-accept 1903 passed, man 1146 passed, check-generated ok, clippy: no warning on an added line. Filed: 2200, 2201.
* **Phase 35 (bug-staging-54, list fixed when its first agent starts):** MED in table order (owner, perf, hardware and
  design rows skipped: 1610 and 1617 need a live-handle registry design, 2190 says "the owner picks the rule"). A (process,
  io): 1612, 1613, 1622, 1627, 1629. B: 1631, 1633, 1680, 1604, 1749. Agent numbers: A 2220-2229, B 2230-2239.
  Landed: 1612, 1613, 1622, 1627, 1629, 1631, 1633, 1604, 1749. Stopped: 1680 (a real SDK in `LC_BUILD_VERSION` also
  opts `--app` windows into Dark Mode: black transcript text on dark grey, measured; owner question in its doc: keep the
  light look or follow the system). Cause notes corrected by measurement: 1612 (a store after the `write` still
  duplicates 11 of 30 runs, since the signal is handled on the syscall's return; the drain stores `OUT_FILLED = 0`
  before each write and the unwritten count back after a partial write), 1631 (one clamp in the macOS `emit_write` and
  `emit_read_file`, not in each loop), 1604 (a read that ends early is re-measured, so a shrunk stored file stays a
  hard error). 1627 raises `ErrReadFailed` for a FIFO (the fs layer's answer to the same failed rewind). Gate:
  artifact-gate all 236 diffs proven (219 are `_mfb_rt_io_stdout_drain`), then 0; test-accept 1904 passed, man 1146
  passed, check-generated ok, test-fast with 81 package-named test binaries ok. Filed: 2220, 2230, 2231, 2232.
* **Phase 36 (bug-staging-55, list fixed when its first agent starts):** MED, the rows not yet reached (owner, perf,
  hardware and design rows skipped: 2200 waits on bug-1974's containment ruling, 1750 needs a contract choice, 1624 an
  option choice, 1307 and 1524 owner rulings). A (PRIVATE rename misses type positions, `scope_privates.rs`): 2030 +
  1971 (one fix), 1850, 1846, 1847. B (host bytes, resolver, trap): 1623 + 1605 (one fix: validate host bytes into a
  String), 1564, 1644, 2201. Agent numbers: A 2240-2249, B 2250-2259.
  Landed: 2030, 1971, 1850, 1846, 1847, 1623, 1605, 1564 (also covers the RESOURCE type namespace), 1644, 2201.
  Cause notes held. 1623/1605 add `ErrEncoding` to nine canvas members' errors tables (bug-2252, owner question: keep,
  or treat a malformed `MFB_CANVAS_*` knob as unset). Gate: artifact-gate all 14 diffs proven (host-to-String
  validation call sites), then 0; test-accept 1914 passed, man 1146 passed, check-generated ok, test-fast with 270
  related test binaries ok. Filed: 2240, 2241, 2250, 2251, 2252.
* **Phase 37 (bug-staging-56, list fixed when its first agent starts):** MED, the rows not yet reached (owner rows
  skipped: 1761 awaits the templates-vs-threads ruling, 1507 asks whether computed CASE values are legal). A (inline
  TRAP lowering): 1565 + 1721 (one rule: the raw call path mirrors `lower_call`), 1722, 1967, 1517. B (monomorph
  typing): 1767 + 1972 (one fix), 1561, 1563, 1514. Agent numbers: A 2260-2269, B 2270-2279.
  Landed: 1565, 1721, 1722, 1967, 1517, 1767, 1972, 1561 (partly: the member-of-a-union case is bug-2270), 1563, 1514.
  Cause notes held. 1967 names a bare handler `#err` plus the number of bare handlers around it (a first rule that
  counted named ones too moved an existing golden for no collision; narrowed on review). 1561 reports an
  uninferrable constructor as `TYPE_CALL_ARGUMENT_MISMATCH`, and 1563 lets a template constructor take the expected
  type at an argument, `RETURN`, map and `WITH` position (spec expected-type table updated): both are recorded in the
  docs as defaults for the owner to confirm. Gate: artifact-gate all 0 diffs (1887 tests), test-fast with the
  trap/monomorph/template/codegen/vector test binaries ok, test-accept 1925 ran with the one mismatch environmental
  (`openFileNoFollow` refuses the symlinked `target/` of a staging worktree; passes with a real `target/`), man 1146
  passed, check-generated ok. Filed: 2260, 2270.
* **Phase 38 (bug-staging-57, list fixed when its first agent starts, started while phase 37 was in agent B's hands):**
  MED walkers and verifiers: 1506, 1508, 1510, 1513, 1764. Agent numbers 2280-2289.
  Landed: 1506, 1508, 1510, 1513, 1764. Cause notes held; 1506 and 1508 added one AST, one HIR and one NIR visitor
  and replaced six hand-written walkers with them. Filed: 2280. Gated together with phase 39.
* **Phase 39 (bug-staging-58, list fixed when its first agent starts, started while phase 37 was gating):** MED, imports
  and inference. 1841, 1842, 1840 (written spelling versus canonical identity under `IMPORT ... AS`), 2240, 1881.
  Agent numbers 2290-2299.
  Landed: 1841, 1842, 1840, 2240, 1881. The three import rows did not share one code site (1841 is checked in the
  parser where the written root is still visible; 1842 and 1840 in the resolver and lowering, which now map the written
  name to its canonical identity once). 1881: the position's declared type seeds a template parameter the arguments
  leave Unknown (a parameter that only the return type names stays the bug-226 refusal). Filed: 2290. Gate (phases 38
  and 39 together): artifact-gate all 0 diffs after one proven golden (`flatten-inline-rt` .ir: main reproduces the
  old golden; only that call's types change from `List OF Unknown` to `List OF String`), test-fast with the
  import/template/walker/trap test binaries ok, test-accept 1936 ran with the one environmental mismatch
  (`openFileNoFollow` under the symlinked `target/`), man 1146 checked (one canvas example failed under load and passed
  twice alone), check-generated ok.
* **Phase 40 (bug-staging-59, list fixed when its first agent starts):** MED, diagnostics. A (parser recovery): 1884,
  1885, 1681, 1886, 1889 (agent numbers 2300-2309). B (names that denote a type, and package constructors): 1986,
  1893, 1969, 1921, 1700 (agent numbers 2310-2319). 1892 (caret columns, large) and 1701 are not in this phase.
  Landed: 1885, 1884, 1681, 1886 (one open-block stack in `src/ast/block_pairing.rs`: an `END <kind>` pairs with the
  innermost open block of that kind; a block missing its END is reported once at its header; a failed statement
  resumes at the next line), 1986, 1893 (one `visible_type_kind` lookup), 1969, 1921 (closes 2001; one
  `fieldless_class` classifier shared by verify and shape), 1700. Bug-1587 half fixed (inline TRAP form; the
  lambda-as-FUNC form stays open). NOT done: 1889 (the proposed `TYPE_EXPRESSION_STATEMENT_NO_EFFECT` would reject
  five existing fixtures, three of which pin a discarded arithmetic statement trapping at run time: owner question,
  reject only expressions that cannot trap, or reject all and change those fixtures). Owner question: the
  `MFB_PARSE_UNTERMINATED_BLOCK` registry message still reads 'reached end-of-file inside a block' although it now
  also reports a block whose END was never met before an enclosing END; reword it, or add a rule (moves the LINK
  goldens). Gate: artifact-gate all 0 diffs; test-accept full: ten proven goldens moved (six parser, four
  diagnostic), plus the environmental `openFileNoFollow` mismatch under the symlinked `target/`; test-fast ok;
  man 1146 checked, 0 failed; check-generated ok; clippy nothing on touched lines. Two unit-test asserts corrected
  with the four-question proof (`with_update_typing`, `untyped_record_and_variant_constructor`).
* **Phase 41 (bug-staging-60, list fixed when its first agent starts):** MED, diagnostics and locations. A (parser, native
  LINK, paths): 1594, 1591, 1549, 1869 (agent numbers 2320-2329). B (template cascades and error locations): 1544 and
  1769 (one fix), 1546, 1780, 1945 (agent numbers 2330-2339).
  Landed: 1594, 1591, 1549, 1869, 1544, 1769, 1546, 1780, 1945. 1591: one duplicate-clause check shared by every
  native FUNC clause (BIND STATE wording), repeated ABI slot names are `SYMBOL_DUPLICATE_LOCAL`, duplicate native
  FUNC names per LINK alias `SYMBOL_DUPLICATE_TOP_LEVEL`; six `native-library-*` fixtures that declared the same slot
  name twice were renamed (a slot name binds by name, so `RETURN value` was ambiguous). 1544/1769: when
  monomorphization refuses a call over an argument only verify can judge (an `Unknown` part, a lambda), the build
  keeps verifying so the root error is printed; the cascade verify itself prints (a duplicate mismatch,
  `TYPE_UNKNOWN_VALUE`) still follows it (bug-937 class; suppressing it needs a cross-pass 'already reported' fact,
  an owner decision). 1546: one report per helper call remains. 1945: the in-place self-update arms install their
  call's location, so every in-place error exit (including allocation failure and size overflow) carries its
  line/column; 114 native goldens moved (exits with different locations no longer share one stub). Gate: artifact-gate
  all 133 diffs, all explained (13 `.ir` + 1 build.log are 1780's file name; 6 `.ast` and 4 `.mfp` are the fixture slot
  rename; 114 native are 1945: the same tree with only the 1945 hunk reverted leaves exactly the first two sets);
  after regeneration 0 diffs. test-accept full: the ten parse/diagnostic build.logs proven and regenerated plus the
  environmental `openFileNoFollow` mismatch under the symlinked `target/`; test-fast ok; man 1146 checked, 0 failed;
  check-generated ok; clippy nothing on touched lines.
* **Phase 42 (bug-staging-61, list fixed when its first agent starts):** MED, packages and `mfb test`. A (package
  versions, installs, doc): 1808, 1807, 1712, 1868, 1740 (agent numbers 2340-2349). B (`mfb test`): 1745 and 1686
  (one classification), 1744, 1688, 1685 (agent numbers 2350-2359).
  Landed: 1808, 1807, 1712, 1868, 1740, 1745 and 1686 (one classification: a test run is complete only if the driver
  printed its `Tests:` line after every declared case; otherwise an error naming the exit status or signal and the
  running case), 1744, 1688, 1685. Filed: 2340 (the registry's own 'latest version' is still publish-time; the
  comparator must move to a shared crate). Decisions recorded for owner confirmation: a versionless `pkg add` can pick
  a pre-release if it is the highest version; `pkg publish --check` still compares against the most recently published
  release; `mfb test --target <non-host>` now compiles into the private temp dir, never touches `build/`, and exits 1
  ('cannot run on this host; no case ran'), so no cross-target test driver is kept; `mfb test` pipes the program's
  stdout (relayed unchanged, but no longer a terminal). Gate: artifact-gate all 0 diffs; test-accept full: only the
  environmental `openFileNoFollow` mismatch; test-fast ok; man 1146 checked, 0 failed; check-generated ok; clippy
  nothing on touched lines.
* **Phase 43 (bug-staging-62, list fixed when its first agent starts):** MED, codegen census/LINK memory and CLI build/fmt. A (codegen): 1588, 1965, 1768, 1595, 1596 (agent numbers 2360-2369). B (CLI): 1643, 1645, 1900, 1901, 1905 (agent numbers 2370-2379).
  Landed: all ten. 1595 was already fixed by bug-2141 (60d52d7ce6): the Cause note was stale; the agent added the RSS regression test and closed the doc. 1588 moved 9 native `.ncodesum` goldens (compress 5 targets, app-mouse-surface 4): a later file's global initializer error exits now name that file; with only the 1588 hunk reverted both dumps equal main's. Filed: 2370 (a `sources` root containing `build/` selects and deletes its files). Decisions for owner confirmation: a package build with an unsupported `--target` now fails (exit 1) instead of writing the `.mfp`; a resource whose destination already exists in `build/` is a build error; every `println!`/`eprintln!` under `src/cli` goes through `src/out.rs` (closed pipe is quiet, other write errors exit 1). Gate: artifact-gate all 0 diffs after regeneration; test-accept only the environmental `openFileNoFollow` mismatch; test-fast ok; man 1146 checked, 0 failed; check-generated ok; clippy nothing on touched lines.
* **Phase 44 (bug-staging-63, list fixed when its first agent starts):** MED, CLI build inputs/test and audit/packages. A (CLI): 2370, 1904, 1947, 1527, 1867 (agent numbers 2380-2389). B (audit, packages, diagnostics): 1512, 1742, 1870, 1683, 1701 (agent numbers 2390-2399).
  Landed: 2370, 1904, 1947 (the `Permission denied` repro only: a test build is always a console build; the canvas residual is bug-2380), 1527, 1867, 1870, 1512, 1742, 1701. Not fixed: 1683 (owner question: how the `.mfp` records an exported LINK alias; the doc's Investigation section has options A/B/C). Filed: 2380 (`mfb test` on an app project that uses `canvas::` fails to link). Proven golden moves: audit-resources and audit-trap-recovery (a call inside a function-level TRAP handler is `-> return`, was `-> trap`; bug-1512 and the audit spec: a handler does not cover its own body); imported-func-value-state-located-invalid (judged on the source path since 1701: located snippet form, exit 1 for `-ast -ir`, dumps removed; the merged gate's one-line rendering is now pinned by a unit test). Decisions for owner confirmation: `mfb audit` runs the per-package verification (not the manifest-closure check); audit now treats a call through a function value or to an imported package function as fallible; `mfb test` ends by the signal on SIGTERM/SIGHUP/SIGALRM/SIGINT; the `libraries` locator is a closed schema (unknown keys and impossible os/arch pairs are errors). Gate: artifact-gate all 0 diffs after regeneration; test-accept only the environmental `openFileNoFollow` mismatch; test-fast ok; man 1146 checked, 0 failed; check-generated ok; clippy nothing on touched lines.
* **Phase 45 (bug-staging-64, list fixed when its first agent starts):** MED, registry and test driver. A (repository): 947, 1825, 2340, 1815 (agent numbers 2400-2409). B (test driver, LINK): 1695, 1741, 1711 (agent numbers 2410-2419).
  Landed: 947, 2340, 1825, 1815, 1695, 1711. Not fixed: 1741 (neither design fits ~600 lines: the compiler has no atomic read-modify-write on any target, and a non-atomic counter would lose counts; needs a plan for a native atomic-counter builtin across all backends). Filed: 2400, 2401, 2402 (registry, LOW). Test corrections proven: `gc` test `a_failed_row_delete_is_reported_and_the_next_run_self_heals` asserted the dangling state bug-1825 reports (object already gone after a refused row delete); `forget_blob` test became `forget_unreferenced_blob`. Decisions for owner confirmation: `/publish` now refuses a release that would push `/index` past the client's 1 MiB cap (400 naming the limit); the registry headline version is the highest SemVer (matches `pkg add`); the label-conflict rule is `NATIVE_LIBRARY_LABEL_CONFLICT` (2-203-0158) and compares locator sets target-independently, the project's own `libraries` counts as a unit; the `mfb test` failure report is now one generated helper `__mfb_test_report`. Gate: artifact-gate all 0 diffs (no golden moved); test-accept only the environmental `openFileNoFollow` mismatch; test-fast ok; repository/wire lib tests 615+60 ok, new and related binaries ok; man 1146 checked, 0 failed; check-generated ok; clippy nothing on touched lines.
* **Phase 46 (bug-staging-65, list fixed when its first agent starts):** MED, stdlib quadratic builtins and debugger/lexer. A (stdlib perf): 1502, 1503, 1504, 1505 (agent numbers 2420-2429). B (lexer, debugger): 1890, 1743, 1926 (agent numbers 2430-2439).
  Landed: 1502, 1503, 1504, 1505, 1890, 1926, 1743. Filed: 2420 (`lineBreaks` still quadratic in a run of regional indicators), 2421 (`astrings::addAttribute` is O(existing spans)), 2430 (Linux debugger `bp` on non-code memory, unmeasured), 2431 (duplicate of 2120: `src/ir/verify/link.rs` over the file-size budget). Proven golden moves: 112 builtin `.ir` goldens differ only inside the touched helper functions plus line numbers and ErrorLoc line constants (python proof over HEAD vs regenerated); encoding/regex fixture ncodesums (10) and app-mouse-surface ncodesums/nir/nplan (one ErrorLoc line 1413 to 1418); two `Location: builtins/encoding.mfb` lines shift by 5. Fixture literal-range-field-and-match-invalid now spells its out-of-range Integer as 9223372036854775808 (a decimal above u64::MAX is now a lexer error per the spec). Decisions for owner confirmation: `htmlUnescape` man wording is now 'scalar by scalar' (it always was); `--debug` builds call `_mfb_rt_fail_error` on a freshly built `FAIL` (release code byte-identical, measured by sha at three -O levels); debugger `bp <addr>` refuses a non-executable page. Gate: artifact-gate all 0 diffs after regeneration; test-accept only the environmental `openFileNoFollow` mismatch; test-fast ok; scaling and dbg binaries ok; man 1146 checked, 0 failed; check-generated ok; clippy nothing on touched lines.
* **Phase 47 (bug-staging-66, list fixed when its first agent starts):** MED, platform and housekeeping. A (platform): 1680, 1906, 1865, 1866 (agent numbers 2440-2449). B: 2120 (with 2431), 2140, 1624, 2190 (agent numbers 2450-2459).
  Landed: 2120 (and 2431: `link.rs` 1029 -> 763 code lines, new `resource_containment.rs`, pure motion), 1624, 2190, 1906, 1865, 1866. Not fixed: 1680 (owner question: a real SDK in `LC_BUILD_VERSION` also opts `--app` windows into Dark Mode, black transcript text on dark grey; keep the light look or follow the system), 2140 (owner question: a `Kit` temp cannot be freed because a call result of that type can share a live binding's block and closure; needs resource-alias-only records admitted into the owned class, the bs53 open question). The three Windows fixes are proven by codegen inspection and cross builds only (the Windows box timed out on every connect; no Windows run). Proven golden moves (26): 7 http `.ir` goldens differ only in `#http_addPart` (2190); 19 native ncodesums; each restored by reverting exactly one bug's src hunk in a scratch worktree (io windows-x86_64 needs both 1624 and the Windows fixes reverted). Decisions for owner confirmation: a `main` that has not read stdin when a worker reads past `stdinLogCap` now starts at the log frontier (idle-subscribed main, `_mfb_rt_stdin_subscribe` takes a second argument); a multipart part head with a non-UTF-8 byte is decoded leniently (UTF-8, else ISO-8859-1 per byte) and kept; Windows `writeTextAtomic`/`writeBytesAtomic` rely on `MOVEFILE_WRITE_THROUGH` and no longer open the parent directory. Gate: artifact-gate all 0 diffs after regeneration; test-accept only the environmental `openFileNoFollow` mismatch; test-fast ok; new and related binaries ok; man 1146 checked, 0 failed; check-generated ok; clippy only `needless_borrow` on moved or neighbouring-style lines.
* **Phase 48 (bug-staging-67, list fixed when its first agent starts):** MED, compile-time performance (output byte-identical). A (front end and model): 1724, 1727, 1789 (agent numbers 2460-2469). B (back end): 1649, 2131, 2130, 1730 (agent numbers 2470-2479).
  Landed: 1724, 1727 (the Cause note's two causes: remaining cubic term filed as 2460), 1789 (front end linear; its `emit ops` term is 2131, also landed), 1649 (aarch64 only: the x86_64 relax pass has no splice and is linear), 2131, 2130 (cause was phi placement, not the tracked set), 1730 (`overlaps` binary search). Not fixed: 1547's literal case (dominated by `regalloc::analysis::analyze` liveness: filed as 2470; 1547 stays open). Filed: 2460, 2461 (N `IF` blocks compile quadratically), 2470. No golden moved (artifact-gate all 0 diffs, no regeneration); output compared byte-for-byte with main's compiler over hundreds of fixtures, probes and five targets. Gate: test-accept only the environmental `openFileNoFollow` mismatch; test-fast ok; scaling binaries ok; man 1146 checked, 0 failed; check-generated ok; clippy nothing on touched lines.
* **Phase 49 (bug-staging-68, list fixed when its first agent starts):** MED, runtime and compile-time performance. A: 1662, 2461, 1728 (agent numbers 2480-2489). B: 2470 (with 1547's coloring row), 1907 (agent numbers 2490-2499).
  Landed: 1662 (http response accumulation linear: `PendingState` field order puts `raw` last so the append is in place, and `__http_frameComplete` keeps a chunk-walk cursor; `scanAt` is a new public field and `done` now advances it), 2461 (block scopes layer over the parent; also `resource_hoist`, `trap_init` census and the verifier `muts` map), 2470 (`analyze` builds busy runs from block edges: coloring N=4000 1,130 -> 73 ms, output byte-identical), 1907 (a call's error exit branches into one chain of drop pads per statement: canvas-demo `dawnDraw` 252,163 -> 102,730 instructions). Partly fixed: 1728 (unused `IMPORT crypto` 131,247 -> 11,649 machine instructions; the remaining constant-table global initialisers need an owner decision on when an initialiser is droppable); 1547 narrowed to the Set literal's per-element inlined hash insert. Filed: 2480 (`string_symbols` per-block clones), 2481 (`validate_ops` per-block clones). Proven golden moves (244): 7 http `.ir` goldens differ only in the `http.PendingState` type and `#http_done`, `#http_finish`, `#http_frameComplete`, `#http_chunkedComplete` (1662); the other 237 (231 `.ncode`/sums, 1 `.mir`, 5 http ncode sums) are attributed by a compiler built with bug-1907's src hunks reverted: `artifact-gate.sh all` with it leaves exactly the 12 http diffs and nothing else, so every remaining move is 1907's pad chain (rt programs run in test-accept, leak test `rt_statement_temp_error_exit_frees` requires alloc = free). Regenerated with `sync-goldens.sh` and `regen-native-goldens.sh` (53 fixtures, 252 files), then `artifact-gate.sh all` 0 diffs. Gate: test-accept only those moves plus the environmental `openFileNoFollow` mismatch; test-fast red only in the 6 `build_replay` shards that read the moved http goldens; extra binaries ok; man 1146 checked, 0 failed; check-generated ok; clippy nothing on touched lines.
* **Phase 50 (bug-staging-69, list fixed when its first agent starts):** MED, in table order. A (codegen): 1729, 2250, 1980 (agent numbers 2500-2509). B (front end): 1882 (with 1823, same cause), 1892 (agent numbers 2510-2519). Not scheduled: 2380 (needs an owner decision: how `mfb test` builds a canvas app).
  Landed: 2250 (the five host-directory readers validate the host base and raise `ErrEncoding`), 1980 (an error raised in a `Body::mfb` builtin takes the user's call location; a callback's own error keeps its origin; supersedes the `builtins/<pkg>.mfb` location bug-1780 left on generic helpers), 1882 + 1823 (a bare `[]` that keeps several overloads alive is a located `TYPE_OVERLOAD_AMBIGUOUS`), 1892 (semantic, resolver, DOC and entry diagnostics caret the judged node). Partly fixed: 1729 (the whole-`#canvas_*` DCE root is gone, two-line app 471,464 -> 372,783 instructions; the size goal is not met, row narrowed). Filed: 2500 (in-place `appResourcePath` rejects a non-UTF-8 executable name the copying form accepts), 2501 (other path-based builtin-source checks), 2502 (`runtime_helpers.rs` over the file-size budget), 2510 (ambiguity rule header wording), 2511 (coarse verify carets). Proven golden moves (912 files with the fixture comment and run marker): 700 text goldens differ only in caret rows (3425 rows, all previously column 1; python mask proof over golden vs actual; 1892); 19 build.logs differ only in the error location, each new `Location:` landing on the failing builtin call in `src/main.mfb` (1980); 191 native goldens: a compiler with bug-1980's src reverted leaves exactly 11 diffs (5 `os` sums: only the 5 host-directory helpers differ after string-number normalisation, 2250; 6 `app-mouse-surface`: NIR functions 500 -> 250, none added or changed, 1729), so the other 180 are 1980's. Decisions for owner confirmation: bug-1980 follows `mfb man errors` over bug-1780's location; a compiled package's built-in-source flag is inferred from the injected label plus a compiler-only `#` name (no format change); single-survivor `[]` overloads build, and a declared result type does not choose between concrete builtin overloads; `collections::find([], [])` and an imported `List OF List OF T`/`List OF U` pair are now ambiguous. Not scheduled: 2380 (owner: how `mfb test` builds a canvas app).
  Follow-up on main after landing (the full suite found it): bug-1729's `produced_resource_closes` was quadratic in union-typed locals (N=1600 42.5 s -> 5.9 s, `e6525456de`); two canvas tests whose programs relied on unreachable canvas code were corrected (`94b4216eab`). Gate lesson: a phase touching module-wide analyses or canvas runs every `*_linear`/scaling and `rt_canvas_*` binary before landing. Full suite on `e6525456de`: only load-timing failures (`logimm` scaling passes alone; `rt_canvas_image_decode`'s 20 s deadlines: the bomb decoder runs in 0.08 s at load 49, as with the pre-phase compiler, and only a new binary's first launch is slow).
* **Phase 51 (bug-staging-70, list fixed when its first agent starts):** the last two actionable HIGH/MED rows, then LOW in table order. A: 1547, 1920, 1804, 1801, 2050 (agent numbers 2520-2529). B: 2430, 1785, 1786, 1787, 1788 (agent numbers 2530-2539). Left of HIGH/MED: owner questions, 946 (huge refactor: needs a plan), 1741 (needs a plan), 1729's remainder (renderer split), 1059 (not reproducible; waits on a next failure).
  Landed: 2430 (Linux `bp <address>` refuses memory that is not code; verified on box 2226), 1785, 1786, 1787, 1788 (terminal), 1547 (the last large-literal cost: a Set or checked Map literal shares one insert, a constant Set is packed; constant Set 686 -> 49 instructions per element), 1920, 1804, 1801, 2050 (musl churn program exit 139 -> 0). Filed: none. Proven golden moves (212 files): 5 `.ir` goldens differ only in one function each (`#term_drawTextAttr` for 1785 x2, `#canvas_loadImage` for 1804 x3); 3 term `build.log`s differ only by the repeated pooled-cluster rewrite 1801 removes (`func_term_measure_vs16_valid`'s golden was recorded under 1788 alone, before 1801); 201 native dumps: old vs new `-ncode` compared function by function for every moved fixture and target, every changed symbol belongs to one bug: `_main` (51 fixtures, only the new HUP/QUIT signal installs, 1786), `_mfb_rt_process_process_spawn/spawnEnv/shell` (the fork child resets the signals a program may catch, 1786), `_mfb_rt_term_term_on/off/sync`, the stop/continue handlers and the job-control block (1786, 1801), `_mfb_rt_input_decode` and `io_read*` (1787), `_mfb_unicode_stage1/2/properties` and `_mfb_rt_cell_cluster` (1788), `enableMouse` and the env lock (2050); imports added only `pthread_sigmask`/`__errno_location`. Regenerated, then `artifact-gate.sh all` 0 diffs, `test-accept.sh` only the environmental `openFileNoFollow` mismatch, replay shards 25 passed. Gate: test-fast red only in the replay shards for the moved `.ir`; 69 extra binaries (every `rt_canvas_*`, `codegen_canvas_*`, term, scaling and key-reader binary) ok; man 1146 checked, 0 failed; clippy nothing on touched lines. Bug-1786 on Linux (agent B ran macOS only): the same six pty scenarios on Debian aarch64 glibc and Alpine aarch64 musl pass, and the pre-phase program fails the stop/continue scenario (`AssertionError: raw`). Decisions for owner confirmation: 1786 keeps an inherited `SIG_IGN` for HUP/QUIT/TSTP, SIGQUIT exits 131 (no core), HUP 129, a continue repaints at the next `term::sync`; 1547 constant Set is about 220 B per element (the goal's tens of bytes needs read-only data for constant blocks) and a computed Set literal ends with shrink-to-fit; 1920 keeps `TYPE_MAP_VALUE_MISMATCH` for a STATE disagreement (the doc wanted `TYPE_STATE_MISMATCH`); 1801 uses a front copy of the pool (64 B per cell, +27.6%) because the doc's dirty bit is cleared by `term::clear`; 1788 makes `[0-9#*] U+FE0F` two cells.
  Full suite on `0985b94e0a`: red only in `rt_canvas_image_decode`'s two bomb tests (20 s deadline on a loaded machine; they pass alone in 9.4 s): filed as bug-2540.
* **Phase 52 (bug-staging-71, list fixed when its first agent starts):** LOW in table order (Unicode, strings, datetime, lexer, compile time). A: 1543, 1500, 1501 (after 1500), 1648, 2420 (agent numbers 2550-2559). B: 1898, 2421, 2460, 1601 + 1602 (one overflow-free form) (agent numbers 2560-2569).
  Landed: 1543 (repeat frees the copy it owns before an OOM raise), 1500 (upper/lower from vendored Unicode 16.0 data, generated; 28 scalars fewer), 1501 (a `(?i)` class holds every scalar case-equivalent to the subject; 31 of 900 literal/class pairs disagreed, now 0), 1648 (NFC ordering O(k log k); 64k pairs 7.2 s -> linear; vendored NormalizationTest, 19,965 cases pass), 2420 (lineBreaks RI parity carried), 1898 (a leading UTF-8 BOM dropped by `ast::read_source_file`), 2460 (nested generic walks borrow instead of copy; D=200 2.33 s -> 0.64 s), 1601 + 1602 (one overflow-free second-count form for datetime). Documented, code unchanged: 2421 (the value model forces one span-list copy per call; cost now in `mfb spec stdlib astrings`). Filed: 2550 (`collections::add` on a Set may leak its copy on an OOM grow; unreproduced). Proven golden moves (73 files): 46 `.ir` (only datetime helpers in 35, regex class matchers in 8, lineBreaks in 3, no type/global change); 25 native sums (case-table length constant 1488 -> 1460 and the datetime helpers; four unicode data objects shrink); `datetime-arith-errors-rt`'s `startOfDayOverflow` pinned bug-1602's spurious overflow at the last civil day, so its input became the first civil day (ErrOverflow on both compilers) with the expected result unchanged. Gate: artifact-gate all 0 diffs after regeneration; test-accept only the `openFileNoFollow` mismatch; replay shards 25 passed; test-fast red only in the replay shards; 34 strings/regex/datetime/scaling binaries ok; man 1146 checked; clippy nothing on touched lines. Decisions for owner confirmation: vendored `NormalizationTest-16.0.0.txt` (2.8 MB) plus a conformance test, and UnicodeData/SpecialCasing 16.0.0 (2 MB); 1501 uses equal full `caseFold` (identical orbits to C+S: 1,454 orbits over 2,938 scalars); the orbit table costs about 24 KB of rodata in every program that reaches a regex class; a leading BOM is accepted and `mfb fmt` rewrites drop it.
  Full suite on `be167850a2`: red only in wall-clock deadline tests (`rt_canvas_font` glyph bomb, `rt_canvas_golden` huge_angles x2), all passing alone: added to bug-2540.
* **Phase 53 (bug-staging-72, list fixed when its first agent starts):** LOW in table order, with 2540 first because every full run hits it. A: 2540, 1607, 1782, 1667, 1668 (agent numbers 2570-2579). B: 1752, 1753, 1949, 1981, 2220 (agent numbers 2580-2589).
  Landed: 2540 (one CPU-time deadline helper, `tests/common/cpu_deadline.rs`, used by the canvas bomb/glyph/huge-angle tests and four more with the same inline kill loop), 1607 (`tzset` before `localtime_r`; glibc box -18000/-18000/-18000 -> -18000/32400/0), 1782 (datetime text members linear: x15.8 -> x3.5), 1667 and 1668 (http status-line and request-line grammar, one shared `__http_isHttpVersion`), 1752 (the TLS listener never resumes: Linux and macOS), 1753 (macOS `tls::read` raises `ErrTlsFailed` for a TLS-domain error), 1981 (a net host with an embedded NUL raises `ErrInvalidArgument`), 2220 (stale spec citations re-pointed; 2241 and 2280 closed as duplicates). Stopped: 1949 (measured: only macOS is wrong, but Network.framework reports a refused connect and a handshake reset identically, so the Cause note's domain rule would break Linux parity; needs a decision, doc has the measurements). Filed: 2570, 2571, 2580-2584. Proven golden moves (74 files): 43 `.ir` (datetime text members in 36 files, http parse helpers in 6 plus the two byte-identity covers; no type or global change); 31 native sums, attributed per function against the old compiler (tcp/net/udp host scan, tls listener and read, http parse helpers, datetime tzset; the rest string, raise and trap numbering). Gate: artifact-gate all 0 diffs after regeneration; test-accept only the `openFileNoFollow` mismatch; replay shards 25 passed; test-fast red only in the replay shards; 59 extra binaries ok; man 1146 checked; clippy nothing on touched lines. Decisions for owner confirmation: 1949 (a refused connect on macOS: map POSIX domain alone to `ErrNetworkFailed`, diverging from Linux on a handshake reset, or map only connect-phase errno codes via a new `nw_error_get_error_code` slot); 1752 (a libssl without `SSL_CTX_set_num_tickets`, 1.1.0, now fails `tls::listen`; the macOS listener also resumed TLS 1.2 and now does not); 2581 (after a forged record `tls::write` raises `ErrTlsFailed` on Linux and `ErrConnectionClosed` on macOS); 1667 (status range 100..599, a reason-less status line stays valid); 1668 (absolute-form targets get a 400); 1607 (`tzset` also on macOS and musl); 2540 (CPU budgets reuse the old wall numbers, backstop 10x).
  Full suite on `962df918fe`: green (exit 0, 4770 s).
* **Phase 54 (bug-staging-73, list fixed when its first agent starts):** LOW in table order, skipping rows that need an owner, a Windows box or a plan (1763 asks the owner which diagnostic). A: 2583, 2500, 2502, 1615, 1630 (agent numbers 2590-2599). B: 1460, 1461, 1492, 1493, 1924 (agent numbers 2600-2609).
  Landed: 2583 (tls hosts, serverName and certPath refuse an embedded NUL through net's one marshaller; its copy deleted), 2500 (in-place `appResourcePath` validates only the base it keeps; box 2226 `same FALSE` -> `same TRUE`), 2502 (`runtime_helpers.rs` split into `runtime_helpers/{mod,windows_call,start,trampoline}.rs`, pure motion: -ncode of the tls fixture identical on 5 targets), 1630 (a thread wait's deadline is clamped to 2^62 ns: macOS no longer returns at once), 1615 (an `io::print` line of up to 2047 bytes is one `write`: 12000 lines `bad=0` on macOS and box 2226 where `bad=9771`/`267` before), 1461 (a call no member of a template-plus-plain overload set accepts names every member), 1492 (a call no member of an imported overload set accepts reports the call rule's mismatch), 1493 (a lone exported template instantiation is callable), 1924 (a `STATE` clause naming a template record is instantiated at every position). Stopped: 1460 (the Cause note's rule would reject a program that builds and runs today; the doc offers dedupe-only or a language change). Filed: 2590, 2600, 2601. Proven golden moves (262 files, 244 dumps): no `.ir`/`.ast`/diagnostic golden moved; every changed native function belongs to one bug (io print/printError/write/writeError for 1615 in 54 fixtures; tls connect/connectAddr/listenKey for 2583; the thread wait and resource helpers and os sleep for 1630). Gate: artifact-gate all 0 diffs after regeneration; test-accept only the `openFileNoFollow` mismatch; replay shards 25 passed; test-fast ok; 99 extra binaries ok; man 1146 checked; clippy: 99 `needless_borrow` hits, all in the moved `runtime_helpers/{mod,start}.rs` (pure motion of existing lines, left as they were). Decisions for owner confirmation: 1460 (see above); 1615 (a line of 2048 bytes or more still writes the text and the LF separately); 1630 (clamp 146 years, not 24.8 days); 1492 reports `TYPE_CALL_ARGUMENT_MISMATCH` (or `TYPE_CALL_ARITY_MISMATCH`), not `TYPE_OVERLOAD_NO_MATCH`; a refused template call now resolves nothing further.
  Full suite on `dba8d03094`: green (exit 0, 4754 s).
* **Phase 55 (bug-staging-74, list fixed when its first agent starts):** LOW in table order, skipping rows that need an owner, a Windows box or a plan. A: 2590, 1632, 2051, 1472, 2571 (agent numbers 2610-2619). B: 2600, 2601, 1970, 1481, 1849 (agent numbers 2620-2629).
  Landed: 2590 (`tls::listen` refuses an embedded NUL in `keyPath` as `ErrInvalidArgument`), 1632 (`io::readLine`/`io::input` keep a CR that ends an unterminated final line), 2051 (every POSIX spawn form holds the env lock across the fork), 2571 (`datetime::parse` matches a month name against the value's own scalars), 2600 (an overload over template-record instantiations matches its call), 2601 (a template parameter named only in a `STATE` clause is bound from it), 1970 (`typeName` of a template instance is its source spelling), 1481 (every name the TESTING desugar generates carries the internal sigil), 1849 (a same-file PRIVATE declaration of an import's binding is `SYMBOL_DUPLICATE_IMPORT`). Stopped: 1472 (the only rule that fits every target is a worker thread that resolves and is abandoned on timeout: about 4400 lines of lookup emitters, and today's man pages say host resolution is not bounded by `timeoutMs`; `timeoutMs = 0` would change meaning; needs a decision, the doc has the investigation). Filed: 2620. Proven golden moves (91 files): 62 `.ir` (datetime month-name helpers in 38, `#tls_listen` in 27, no type/global change); native sums attributed per function (process spawn/spawnEnv/shell for 2051, io readLine/input for 1632, datetime parse helpers for 2571, tls listen helpers for 2590; the rest string/raise renumbering). Gate: artifact-gate all 0 diffs after regeneration; test-accept only the `openFileNoFollow` mismatch; replay shards 25 passed; test-fast red only in the replay shards; 98 extra binaries ok; man 1146 checked; clippy nothing on touched lines. Decisions for owner confirmation: 1472 (what `timeoutMs = 0` should mean for a host name; whether a worker thread per lookup is acceptable); 2051 (the lock is taken for every spawn form, including the four-argument one that does not need it); 2051's end-to-end churn fixture passed before the fix on musl and glibc, so its RED is structural; 2601 (a `STATE` clause of another shape reports 'cannot infer template arguments' at the call); 1849 (the conflict check applies to a file's own imports only); 1970 (an instantiation made by an imported package's own compilation keeps its mangled `typeName`, unmeasured).
* Review 2026-11-14 (HEAD 090201c9df, release build): all 431 open docs re-run or source-checked, one agent per area
  (results in /tmp/bugreview, not committed). 411 reproduce as filed; 18 cannot be measured on macOS (Windows or Linux
  halves, box 2226/206, a slow resolver, load-only timing, owner rulings); 1946's behaviour is fixed (its row says what
  is owed); 1033's row text corrected. Partly fixed, still open: 857, 884, 910, 974. Duplicates/overlaps to fold when
  worked: 2001 = 1921; 857 item 2 = 1985; 1772 = 1626 item 4. Stale doc titles: 688, 765 (their Status lines are current).
* Later phases: the rest of HIGH (1560, 1584, ...), then MED, then LOW, in table order.

## Resources and STATE

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1960   | HIGH     | a `RES` binding named like a sibling-scope `RES` that floats into a `List OF RES` takes over that float: it is never closed at its scope (unflushed write, fd exhaustion in a loop), or the build fails with an internal "has no owned-list" error (`resource_escape.rs` keys owners by name) |
| [ ]  | 1581   | MED      | a function-level `TRAP` handler runs before the function's own `RES` are closed, while §8.6 rule 3 and the `TYPE_USE_AFTER_MOVE` check say they close first; the handler sees an unflushed buffered file (owner: pick which side is right) |
| [ ]  | 1802   | MED      | `canvas::setGroup` does not take over an image that reaches it through a helper function's returned `DrawItem`; the caller's scope closes the image, the group draws nothing, and later use is not flagged as use-after-move |
| [ ]  | 2110   | MED      | a package with `RES f` and `LET f` in sibling blocks builds (bug-1781), but every consumer rejects it with `TYPE_RES_REQUIRES_RESOURCE`: the `.mfp` carries no per-bind `RES` marker and the decoder restores it from the name-keyed owner table (bug-1960 class; package-format decision) |
| [ ]  | 2140   | MED      | a record with a `RES` field and a `FUNC` field, returned by a call and consumed in the same statement, leaks its block and closure (80 B per call, `live_bytes` 800 at N = 10, 1600 at 20); either field alone leaks nothing (owner: resource-alias-only records, see the doc's 2026-11-22 measurement) |

## Canvas and graphics

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [*]  | 688    | HIGH     | Vulkan canvas parity with Metal: V1 to V4 fixed and Windows presents through a swapchain. The 10,000-item render on the Intel GPU (box 206) is down from 106 to 58 ms a frame for squares and circles and from 108 to 92 for the sweep's polygon quads (bug-staging-23: the coverage shader's centre sample is straight-line code), still as large as the program's own 94 ms a present, so not closed; what is left is the size of the one live shader and the polygon edge walk. The cold pipeline compile went from 35 s to 67 s (bug-996 takes it off the first frame). Linux present is bug-1082 |
| [*]  | 765    | HIGH     | Canvas renders 100,000 color-changing dots under 30 PPS / 30 FPS. The frame cap is gone (2026-10-12: a frame past one frame buffer is drawn in passes, every frame a GPU frame on Metal and Vulkan): plan-175 (A to D) made a paint-only change a refresh in place and an unchanged `present` copy-free: 34 PPS / 35 FPS on Metal and 11 / 12 on box 206, both headless. Left: confirm 30 / 30 on Metal in a real window, the worker's compare and per-frame block upload (57 ms a `present` at 100,000 on box 206), and the Intel GPU's own draw time |
| [ ]  | 1082   | MED      | on Linux a windowed Vulkan canvas frame is read back and blitted, never presented through a swapchain (split from 688; blocked on a real-GPU Linux box and the GTK4 surface decision) |
| [ ]  | 1729   | MED      | a two-line canvas app still lowers 372,783 instructions (was 471,464): the whole-package root is fixed in bug-staging-69; what remains is reached (every item kind through `__canvas_drawGeometry`, so the glyph cache: needs a renderer split plan) or is a global-initializer table (bug-1728's owner decision) |
| [ ]  | 1805   | MED      | a Round- or Square-capped Arc with `endAngle < startAngle` draws a notched reflex arc instead of only its two end caps as the spec requires (bug-1088 fixed only Butt) |
| [ ]  | 2252   | LOW      | nine `canvas` members now declare `ErrEncoding` because the runtime reads its `MFB_CANVAS_*` knobs through `os::getEnvOr` (bug-1623); owner: keep it, or have one canvas helper treat a malformed knob as unset |

* Partial fix landed: 10,000 squares 110 → 58 ms on box 206. Render is still about 93 ms at 10,000 moving quads.
* 765: after plan-175 (`planning/completed/plan-175-A-canvas-geometry-identity-split.md`), 100,000 changing dots run at 34 / 35 on Metal and 11 / 12 on box 206, headless (bug-765, "Re-measured after plan-175-A and plan-175-D"). Box 206's goal is set from the Intel draw cost, not 30 (owner ruling 2026-10-12).

## App windows and GTK

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |

## Terminal and input

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |

## Collections

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1880   | MED      | a bare `[]` at a generic parameter nothing else binds passes shape as `List OF Unknown` and then dies unlocated in native lowering (`sort/take/drop/chunks/window/toSet/zip`), is reported at the wrong later call, or silently instantiates a user template over `Unknown` (`Box$Unknown`) |
| [ ]  | 1974   | MED      | a map loop's `MapEntry` cannot be a List element or Map value (`[kv]`, `append([kv], kv)`): native lowering fails unlocated ("packed payload does not support type 'MapEntry OF …'") |
| [ ]  | 2200   | MED      | a record with a `MapEntry OF K TO V` field never frees the entry copy it holds (32 B per record for a `String` key, `live_bytes 64` for two): a record holding one is classified flat; decide with 1974 |
| [ ]  | 2251   | MED      | a successful inline `TRAP` on a `MapEntry`-returning call leaks the returned entry (64 B per call for a 32-byte key): `Result OF MapEntry` is classified flat so its wrapper is freed shallow; same root as 2200, decide with 1974 |

## Strings and Unicode

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |

## Numbers (Float, Fixed, Byte, Money)

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1524   | MED      | `Fixed` multiply rounds toward negative infinity while divide truncates toward zero: `(-0.1F)*0.1F <> -(0.1F*0.1F)` (`emit_fixed_multiply_or_branch` arithmetic-shifts the 128-bit product) |
| [ ]  | 1687   | MED      | an out-of-range literal used as an operator operand is never range-checked: `1 + 9223372036854775808` prints `-9223372036854775807`; `1F + 4294967296F` and `1m + 99999999999999999m` fail unlocated ("constant … is out of range while lowering"); `1.0 + 1e999` traps at run time |
| [ ]  | 1891   | MED      | a numeric literal passed straight to an overloaded builtin skips the range check: `toString(9223372036854775808)` prints the spelling, `toString(-9223372036854775809)` prints `9223372036854775807`, `toString(1e400)` prints `f64::MAX` |
| [ ]  | 1932   | MED      | `Fixed` `^` (and `math::pow` with a whole exponent) multiplies n times flooring each step, so the result drifts (`1.0001F ^ 100000F` = `22015.569…` for `22015.594…`) and a large exponent runs 2^31 multiplies (3.7 s); the spec calls the loop "exact" (`emit_fixed_pow`) |

## Data formats (datetime, JSON, CSV, base64)

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |

## Crypto and TLS

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 2580   | LOW      | the Windows (Schannel) TLS listener's session resumption was never measured or switched off; `mfb man tls` promises none (bug-1752 fixed the OpenSSL and Network.framework listeners; a guess until run on the Windows box) |
| [ ]  | 2581   | LOW      | `tls::write` after a receive-side protocol failure raises `ErrTlsFailed` on Linux and `ErrConnectionClosed` on macOS (the macOS write takes the `CTX_RXEOF` gate that `tls::read` now also sets); needs an owner ruling |
| [ ]  | 2582   | LOW      | the Windows (Schannel) `tls::read` classification of a forged or corrupt record (`SEC_E_MESSAGE_ALTERED`/`SEC_E_DECRYPT_FAILURE`) was never run; bug-1753 aligned OpenSSL and macOS (a guess until the fixture runs on the Windows box) |

## Networking and HTTP

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 980    | SECURITY | the HTTP chunked decoder accepts framing llhttp (and RFC 9112) rejects (builds on 859's rule) |
| [ ]  | 1017   | SECURITY | on Windows, `http::respondPath` still answers 403 vs 404 by existence for a `..\` traversal (bug-862's oracle, through a backslash) |
| [ ]  | 1042   | SECURITY | `net::toUrl` does no IDNA (UTS #46) host processing: a non-ASCII or `xn--` host is stored as written (what bug-979 left; owner decided: a documented difference for now) |
| [ ]  | 1663   | SECURITY | one idle TCP connection blocks an HTTPS `http::handleRequest` loop indefinitely: the TLS handshake inside `tls::accept` has no deadline (bug-507 deferred this; its reason is gone since bug-736) |
| [ ]  | 1665   | SECURITY | `Transfer-Encoding` is not a reserved header: a caller header gives `http::write` both CL and TE, and a handler header gives the server CL plus TE; header names and methods are never checked to be tokens |
| [ ]  | 1674   | SECURITY | the server's strict header parse still accepts header names that are not tokens (`Transfer-Encoding\x0b`, `X Transfer-Encoding`) and NUL / bare CR / control bytes in values |
| [ ]  | 1750   | MED      | over TLS `http::handleRequest` never delivers the documented `400 Bad Request` to a peer that closes mid-request: the response `tls::write` raises after the read-side close, so the client gets a bare close or a `decode_error` alert; TCP delivers the 400 |
| [ ]  | 1949   | LOW      | `tls::connect` to a port with no listener raises `ErrTlsFailed` ("TLS handshake … failed") on macOS; the man page lists `ErrNetworkFailed` for exactly this, and the transports spec reserves `ErrTlsFailed` for handshake, certificate and protocol failures |

## File system, I/O and OS

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1603   | SECURITY | on linux-x86_64 and linux-riscv64, `fs::openFileNoFollow`/`openWithin` fall back to a plain open when `openat2` is ENOSYS and then follow every symlink: the fallback's `O_NOFOLLOW` is the AArch64 bit `0x8000` (`O_LARGEFILE` there) (`gen_open.rs:open_flag_set`); fixture `fs-nofollow-symlink-rt` fails under Rosetta |
| [ ]  | 1610   | MED      | a program ended by SIGTERM or SIGINT leaves its non-detached spawned children running (the handler's `_mfb_shutdown` never kills them); every other exit path kills them as documented |
| [ ]  | 1617   | MED      | a program stopped by SIGINT/SIGTERM drops a buffered `fs::File`'s pending bytes while still draining buffered stdout; `os::exit` keeps them (same mechanism as bug-1610) |
| [ ]  | 1680   | MED      | `os::version` returns `10.16` on macOS 15.8.1: the Mach-O `LC_BUILD_VERSION` is written with SDK 0 (`build_version` in `os/macos/link/commands.rs`), so macOS answers with its old-SDK compatibility value (owner: Dark Mode question, see phase 47) |
| [ ]  | 2230   | LOW      | on a keyboard source, Backspace over an ill-formed run leaves `readLine`'s line bad in that call (ErrEncoding) but the same keys resumed after an ErrTimeout come back as a clean line: the erase edits the buffer, not the per-call `BAD_LINE` mark (needs a ruling) |
| [ ]  | 2231   | LOW      | windows-x86_64 passes the 64-bit transfer length to `WriteFile`/`ReadFile` (a 32-bit `DWORD`), so a write or read of 4 GiB or more moves the length modulo 2^32 (bug-1631's macOS clamp, not applied there; not run) |
| [ ]  | 2232   | LOW      | on Linux `fs::eof` measures with `lseek(SEEK_END)`, so it raises ErrReadFailed on a `/proc` seq_file (`WHILE NOT fs::eof(f)` over `/proc/self/status` fails at once) and would answer by the 4096 measure on a `/sys` attribute (bug-1604's twin for `eof`) |
| [ ]  | 2501   | LOW      | a project file whose path is an injected builtin label (`builtins/astrings.mfb`, a `sources` root of `builtins`) is homed and resolved as the builtin's own source (path-keyed checks in `ir::package` and monomorph; found by bug-1980) |
| [ ]  | 2550   | LOW      | `collections::add` on a `Set` takes a tight copy then raises `ErrOutOfMemory` from the grow with nothing dropping it, the shape bug-1543 fixed for `repeat`; unreproduced (the probe's failures landed at the copy) |
| [ ]  | 2570   | LOW      | `common::run_bounded` and `run_bounded_with_rss` (39 test files) still kill a launched program at a WALL deadline, the bug-2540 shape; convert them to `cpu_deadline::wait_within` with a per-caller wall backstop |
| [ ]  | 893    | LOW      | Windows half: fs::canonicalPath / fs::isWithin on `file\`, `file\.`, `file\..` unmeasured (POSIX fixed in phase 21; box 206 unreachable) |
| [ ]  | 1123   | LOW      | Windows half: `fs::readAll`/`fs::readAllBytes` on a write-only `File` unmeasured (POSIX fixed in phase 21; box 206 unreachable) |
| [ ]  | 1127   | LOW      | Windows half: `process::poll` follows the timeout convention (optional trailing `timeoutMs`, omitted = unbounded, `< 0` rejected) unmeasured (macOS fixed in phase 22; box 206 unreachable) |
| [ ]  | 1450   | LOW      | Windows half: `process::poll` clamps a `timeoutMs` above 2,147,483,647 instead of overflowing the deadline, unmeasured (macOS fixed in phase 22; box 206 unreachable) |
| [ ]  | 1470   | LOW      | built-ins that wait with no `timeoutMs` at all: 57 public members listed in `planning/timeout.md` (spec §18.4 says every waiting built-in takes one; needs an owner ruling) |
| [ ]  | 1471   | LOW      | `process::send`/`sendBytes`'s `timeoutMs` bounds each write chunk on Unix and nothing on Windows, not the whole call |
| [ ]  | 1472   | LOW      | `tcp::connect`/`tls::connect`/`net::ping`'s `timeoutMs` does not bound the DNS lookup that runs before the deadline |

## Types, records and unions

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1307   | MED      | not every type is defaultable: unions, functions, resources and threads have no default, so `Rec[]`/`MUT r AS Rec` with such a field is refused (owner direction: "everything should be defaultable"; NEEDS A DESIGN) |

## Templates and overloads

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 2270   | MED      | a template parameter cannot be bound through a MEMBER of a template union: `d(Some[1])` for `FUNC d OF T(o AS Opt OF T)` and `Cell[Some[1]]` for a field `slot AS Opt OF T` are rejected without an annotation (binder `unify_at` UserOf arm; owner question on the bug-1022 rule) |
| [ ]  | 1761   | MED      | a thread entry declared `AS Nothing` (`ThreadWorker OF Msg TO Nothing`) is rejected by `thread::start`/`waitFor` with a `TYPE_CALL_ARGUMENT_MISMATCH` whose printed signature matches (`unify.rs` refuses `Nothing` at the result slots; owner decision: templates spec vs threads spec) |
| [ ]  | 1460   | LOW      | a template's `AS RES T` return gets `TYPE_RES_REQUIRES_RESOURCE` once per instantiation, naming each concrete type, never `T` |
| [ ]  | 1566   | LOW      | two template FUNCs differing only by return type are accepted as an overload set but every call is `TYPE_OVERLOAD_AMBIGUOUS`, even with an expected type |
| [ ]  | 1763   | LOW      | naming a template FUNC as a value (a `thread::start` entry `ISOLATED FUNC first OF T`, a `transform` callback) reports `SYMBOL_UNKNOWN_IDENTIFIER` "is not declared in this scope" |
| [ ]  | 2620   | LOW      | a template parameter named only in a `STATE` clause the argument does not carry (`peek(a)` for a bare `fs::File`) is reported as "appearing only in the return type", not as the missing clause |

## Modules, visibility and entry point

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1569   | LOW      | `EXPORT FUNC/TYPE … OF T` in a package builds silently and is absent from the exports; the importer sees "Package does not export" |

## Globals and initializers

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |

## Inline TRAP and runtime errors

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1528   | LOW      | an inline `TRAP` around a String call that codegen folds to a constant (`toString(7)`, `strings::upper` of a literal, …) leaks one 16-byte block per evaluation at -O0..-O3; without the TRAP, or with a run-time argument, it does not leak |
| [ ]  | 1597   | LOW      | LINK runtime errors use fixed per-code messages: a failed `ERROR_ON` is reported as "failed its `SUCCESS_ON` gate", and 77030007 names neither the library nor the symbol, the same for a missing library and a missing symbol |
| [ ]  | 2260   | LOW      | an inline `TRAP` on a `general` predicate (`isPositive`, `isEven`, `isEmpty`, `isNumeric`, ...) draws no `TYPE_INLINE_TRAP_DEAD_HANDLER` advisory although the predicate never fails (owner decision: census guard rows vs documenting them unflagged) |

## Lambdas, native wrappers and function values

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1570   | LOW      | a user `toString(Pt)` override passed as a built-in callback (`collections::transform(pts, toString)`) is refused as "Built-in `toString` is not a value"; it works in every other value position |
| [ ]  | 1942   | LOW      | `LAMBDA(i AS Integer) -> i = 2` is read as an assignment-bodied lambda: the common predicate shape fails with three cascading errors, root `TYPE_ASSIGN_REQUIRES_MUT` printed last, and no hint that `(i = 2)` spells equality |
| [ ]  | 2070   | LOW      | a LINK wrapper parameter read only by `BUFFER … SIZE` is never type-checked: a `String` sizes the buffer from its pointer (build clean, run-time SIZE gate trips) |

## Diagnostics quality

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1889   | MED      | an effect-free expression statement (bare identifier `ENDIF`/`NXET`, a literal, `5 = i`, `i + 1`) compiles silently, so a dropped `RETURN`/`WHILE` or a misspelled `END IF`/`NEXT` is never reported (42 harness mutants accepted) |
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
| [ ]  | 1587   | LOW      | a parse error in a statement carrying an inline `TRAP` leaves `END TRAP` unmatched, which ends the enclosing `FUNC`; every later line is an unexpected top-level statement (13 errors from one mistake); the inline-TRAP form is fixed (bug-staging-59), the lambda-as-`FUNC` form is still open |
| [ ]  | 1628   | LOW      | cascading errors: a bad call under an inline TRAP adds "RECOVER must supply a Unknown value"; String `+` String adds a phantom `(Integer)` argument error printed before the real one |
| [ ]  | 1640   | LOW      | the expression-depth guard (`enter_expr`) does not latch like `note_expr_tree_depth`: a 300-deep `(((…)))` yields 261 `MFB_PARSE_UNEXPECTED_TOKEN` diagnostics (bug-501 promised one); `NOT`/unary-minus chains add a trailing cascade |
| [ ]  | 1641   | LOW      | `TESTING_EXPECT_OUTSIDE_TCASE` renders the project-relative path (`src/main.mfb:3`) with no source window/caret because `placement.rs` never joins the project dir; the `testing-placement-invalid` golden pins the wrong form |
| [ ]  | 1675   | LOW      | type-mismatch diagnostics print package types with a dot (`expected net.Url`, `RECOVER must supply a tls.Socket`) instead of `net::Url` |
| [ ]  | 1694   | LOW      | an assertion already rejected by a TESTING_* check is still expanded and type-checked, adding `TYPE_BINARY_OPERATOR_MISMATCH`/`TYPE_REQUIRES_COMPARABLE` about generated code (an `<>` the user never wrote), out of line order |
| [ ]  | 1766   | LOW      | diagnostics spell a built-in package member with a dot (`does not export collections.concat`, `Call to collections.repeat`, `Call to thread.start`); the member half of bug-1675 |
| [ ]  | 1790   | LOW      | calling a FUNC-typed record field (`ops.f(10)`) gives a bare "Expected end of statement" at the `(`, with no hint that `LET g = ops.f` is the spelling (`parse_member_access` never checks for a following `(`) |
| [ ]  | 1793   | LOW      | the source checker treats FUNC types variantly (covariant return, a union accepts its member) but verify is exact: `useRet(mkC)` goes unreported while any other error exists, then appears as a bare unlocated merged-gate line, one per build |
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
| [ ]  | 2002   | LOW      | `money::toRate`, `os::getConfigOr` and `process::poll` mismatches say "expected supported overload" (registry table; bug-1391 fixed `error`) |
| [ ]  | 2040   | LOW      | a package call rejected with `TYPE_CALL_ARGUMENT_MISMATCH` also reports `TYPE_UNKNOWN_VALUE` at the `LET`/`RETURN` receiving it (even an explicitly typed `LET`): one mistake, two errors per line |
| [ ]  | 2510   | LOW      | `TYPE_OVERLOAD_AMBIGUOUS` heads a parameter ambiguity (a bare `[]` at an overload set, two equally specific templates) with "return-type overload cannot be resolved without an expected type" |
| [ ]  | 2511   | LOW      | an `ir::verify` rule about a member access, constructor or local read carets the enclosing expression or the statement (`IrValue` holds no location for them): `TYPE_UNKNOWN_FIELD` in `toString(point.zz)` underlines `toString` |

## Codegen internals

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1725   | HIGH     | bug-2011's `stranded::remove` calls the full `ssa::build`, bringing bug-1280's `variables × joins` overlay back at Level 1: 800 record locals take 16.5 s in `constant folding` and 1.6 GB (same-day regression) |
| [ ]  | 946    | MED      | `Operand::Raw` keeps operands as untyped strings — remove the arm and give every operand kind a typed variant (together with 930; do after the behaviour fixes so its diffs are measured on a stable tree) |
| [ ]  | 1507   | MED      | a runtime call (`fs::exists`, `typeName`, `os::args`) used only in a computed CASE value fails unlocated with "NIR runtime call requires undeclared helper 'fs'": `runtime/usage.rs:push_op_helpers` never walks match patterns (owner: are computed CASE values legal?) |
| [ ]  | 2480   | LOW      | `string_symbols` (`data_objects/string_values.rs`) clones its constants and types maps per nested block: N `IF` blocks in one function cost 170 / 752 / 2,111 ms in the `string symbols` row at N = 1,000 / 2,000 / 4,000 (plain locals: 3.4 / 6.4 / 12.6 ms); found by the bug-2461 fix |
| [ ]  | 2481   | LOW      | `target::shared::validate::body::validate_ops` clones its locals map per nested block: N `IF` blocks cost 17 % of the N = 4,000 build (659 of 3,838 samples under `callgraph::eliminate`); found by the bug-2461 fix |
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
| [ ]  | 1683   | MED      | `EXPORT FUNC absval AS c::absval` (re-exporting a `LINK` function) builds into the `.mfp`, but an importer gets "Package `cbind` does not export `absval`" (`install_package_type_names` lists only close-op aliases); the sqlite example on `mfb man link` cannot be finished (owner: how the `.mfp` records an exported LINK alias, see the doc's Investigation) |
| [ ]  | 2400   | LOW      | the package detail's `author`/`url`/`description` and `/search`'s description match come from the most recently published release, not the release the same response names as `latestVersion` (found by bug-2340) |
| [ ]  | 2401   | LOW      | `PUT /blob/<hash>` answers `200` for a hash whose object exists but whose `package_blobs` row does not, so the upload records nothing and the next publish cannot reference it (found by bug-1825; read from the code, not reproduced) |
| [ ]  | 2402   | LOW      | only `/publish` is held to the client's 1 MiB cap on `/index`; a release-state change (`available` -> `legal-tombstoned` adds 7 bytes per release) or an ownership transfer can still grow an at-limit index past it (found by bug-1815) |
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

## Formatter

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 921    | LOW      | `mfb fmt` deletes a comma-only line inside a bracket, shifting every later source line (changes `e.source.line` and test output) |
| [ ]  | 922    | LOW      | `mfb fmt` deletes a trailing comment on an `END LINK` line |
| [ ]  | 926    | LOW      | `mfb fmt` turns each leading tab in a DOC `EXAMPLE` into one space, changing the rendered example |
| [ ]  | 1548   | LOW      | `mfb fmt` opens a phantom block when a line starts with `tcase`/`tgroup` used as an ordinary identifier (`tcase = tgroup(tcase)`), over-indenting the rest of the file; the words are contextual only inside TESTING |
| [ ]  | 1551   | LOW      | `mfb fmt` treats a block `IF … THEN :` (a block IF to the parser) as a single-line IF: the body is not indented and its `END IF` pops the FUNC frame, dedenting the rest of the function to column 0 |
| [ ]  | 1553   | LOW      | `mfb fmt` measures DOC `EXAMPLE` indentation in bytes, so a line indented with U+00A0 is shifted by its byte width and rewritten to ASCII spaces; the DOC renderer's `dedent` counts chars (bug-19) |

## Debugger and debug report

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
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
| [ ]  | 1728   | MED      | an unused `IMPORT crypto` adds 134,338 instructions / +1.65 s (all 30 `always_natively_called` helpers are DCE roots; fixed in bug-staging-68, 11,649 left); an unused `IMPORT color`/`astrings` adds 17,508 and crypto's remaining 11,649 are the constant-table global initialisers: stopped for an owner decision (what makes an initialiser droppable) |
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
| [ ]  | 1741   | MED      | `mfb test --coverage` reports every line run on a `thread::start` worker as uncovered: the counters are a per-thread `MUT` global, so the worker's counts are lost when it ends (needs a plan: a native atomic-counter builtin on every backend; see phase 45) |
| [ ]  | 2380   | MED      | `mfb test` on a `"mode": "app"` project whose code uses `canvas::` fails to link the console test driver (`_mfb_macapp_canvas_blit is not defined`, `runtime helper requires _free import`): dungeon, weather, canvas-demo, fractals; the console backend has no canvas runtime or `ErrWrongMode` lowering (found by bug-1947) |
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
| [ ]  | 2290   | LOW      | `LET g AS Integer = collections::get([], 0)` is `TYPE_UNKNOWN_VALUE`: a NATIVE generic member's call type comes from the unseeded argument types, so the declared type does not seed `T` there (the source-generic members are fixed by bug-1881) |
| [ ]  | 2584   | LOW      | two spec citations are stale: `ast/stmt.rs:MAX_STMT_DEPTH` (moved) in `language/22_test-framework.md` and `ir/shape/calls.rs:types_from_builtin_non_value` (deleted; claim suspect) in `language/06_functions.md` |
