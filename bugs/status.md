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

## Phases (bug-staging-39)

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
* Later phases: the rest of MED, then LOW, in table order.

## Resources and STATE

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |

## Canvas and graphics

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [*]  | 688    | HIGH     | Vulkan canvas parity with Metal: V1 to V4 fixed and Windows presents through a swapchain. The 10,000-item render on the Intel GPU (box 206) is down from 106 to 58 ms a frame for squares and circles and from 108 to 92 for the sweep's polygon quads (bug-staging-23: the coverage shader's centre sample is straight-line code), still as large as the program's own 94 ms a present, so not closed; what is left is the size of the one live shader and the polygon edge walk. The cold pipeline compile went from 35 s to 67 s (bug-996 takes it off the first frame). Linux present is bug-1082 |
| [*]  | 765    | HIGH     | Canvas renders 100,000 color-changing dots under 30 PPS / 30 FPS. The frame cap is gone (2026-10-12: a frame past one frame buffer is drawn in passes, every frame a GPU frame on Metal and Vulkan): plan-175 (A to D) made a paint-only change a refresh in place and an unchanged `present` copy-free: 34 PPS / 35 FPS on Metal and 11 / 12 on box 206, both headless. Left: confirm 30 / 30 on Metal in a real window, the worker's compare and per-frame block upload (57 ms a `present` at 100,000 on box 206), and the Intel GPU's own draw time |
| [ ]  | 1082   | MED      | on Linux a windowed Vulkan canvas frame is read back and blitted, never presented through a swapchain (split from 688; blocked on a real-GPU Linux box and the GTK4 surface decision) |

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

## Strings and Unicode

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |

## Numbers (Float, Fixed, Byte, Money)

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |

## Data formats (datetime, JSON, CSV, base64)

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |

## Crypto and TLS

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |

## Networking and HTTP

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 980    | SECURITY | the HTTP chunked decoder accepts framing llhttp (and RFC 9112) rejects (builds on 859's rule) |
| [ ]  | 1017   | SECURITY | on Windows, `http::respondPath` still answers 403 vs 404 by existence for a `..\` traversal (bug-862's oracle, through a backslash) |
| [ ]  | 1042   | SECURITY | `net::toUrl` does no IDNA (UTS #46) host processing: a non-ASCII or `xn--` host is stored as written (what bug-979 left; owner decided: a documented difference for now) |

## File system, I/O and OS

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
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
| [ ]  | 1460   | LOW      | a template's `AS RES T` return gets `TYPE_RES_REQUIRES_RESOURCE` once per instantiation, naming each concrete type, never `T` |
| [ ]  | 1461   | LOW      | a call no member of a template-plus-plain overload set accepts reports `TYPE_CALL_ARGUMENT_MISMATCH` against the plain member only, never the set |
| [ ]  | 1492   | LOW      | a call no member of an IMPORTED overload set accepts reports only `TYPE_UNKNOWN_VALUE` (or an `Unknown` argument mismatch), never the spec'd call-rule `TYPE_CALL_ARGUMENT_MISMATCH` naming the members (found by plan-170) |
| [ ]  | 1493   | LOW      | a package's lone exported template instantiation (`identity$Integer`) is not callable: `pkg::identity(3)` types `Unknown` with no root diagnostic, while two instantiations form a working set (found by plan-170) |

## Modules, visibility and entry point

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1481   | LOW      | the `TESTING` desugar's generated names (`__mfb_test_case_<n>`, `__mfb_test_main`, `__mfb_cov_*`) are typeable, so a user `FUNC __mfb_test_case_0` collides with a test case (`TYPE_OVERLOAD_AMBIGUOUS`; bug-903 class, found by bs42-agent-a) |

## Globals and initializers

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |

## Inline TRAP and runtime errors

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |

## Lambdas, native wrappers and function values

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |

## Diagnostics quality

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 937    | LOW      | one unknown record field produces cascading `TYPE_CALL_ARGUMENT_MISMATCH` (overloaded builtin) and a duplicated `TYPE_UNKNOWN_VALUE` (stopped bs43: clean `Unknown`s remain, see 2000, 2001) |
| [ ]  | 1041   | LOW      | `PRIVATE_SHADOWS_PUBLIC` fires on a legal `PRIVATE`+`PUBLIC` overload set in one file (NEEDS AN OWNER DECISION; item 1, the `#<hash>$r` in a no-match call, no longer reproduces at main `9494e20a3`; with 836) |
| [ ]  | 1391   | LOW      | a mismatched `error(...)` call's `TYPE_CALL_ARGUMENT_MISMATCH` says `expected supported overload`: `error` is the one general builtin outside bug-837's accepted-signature table (needs the coordinator's call: the message change is outside bug-837's doc) |
| [ ]  | 1400   | LOW      | `TYPE_MONEY_LITERAL_PRECISION` fires only where a Money literal has an expected type, not on an operand or a builtin argument |
| [ ]  | 1490   | LOW      | builtin call diagnostics spell the same callee two ways (`collections.sort` from the shape pass, `collections::sort` from monomorph) |
| [ ]  | 2000   | LOW      | a field read off an imported `.mfp` record is never checked: no `TYPE_UNKNOWN_FIELD`, only a cascade (blocks 937) |
| [ ]  | 2001   | LOW      | `WITH` on a value that is not a record has no rule of its own; as a builtin argument it reaches native lowering (blocks 937) |

## Codegen internals

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 946    | MED      | `Operand::Raw` keeps operands as untyped strings — remove the arm and give every operand kind a typed variant (together with 930; do after the behaviour fixes so its diffs are measured on a stable tree) |
| [ ]  | 1301   | LOW      | opt2 cannot fold a branch on a `Boolean` immediate (`constant_folding::fold_one` admits only Integer immediates); split from bug-1110, whose `FOR` no longer needs it |
| [ ]  | 1302   | LOW      | 67 runtime fixtures write under the tree-relative `target/` and fail `test-accept` in a fresh worktree with no `target/` (7-703-0001) |
| [ ]  | 930    | LOW      | the `.mir` dump documented as "target-neutral" contains the runtime helpers, which are hand-written per architecture with physical register names |
| [ ]  | 1080   | LOW      | a defaulted record updated with `WITH` costs about 27 KB of machine code a statement (the program is right; the executable is large and slower to build) |

## Packages and registry

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 952    | SECURITY | `/signing` signs and permanently logs attestations for idents/versions that the registry's REPO-17 charset forbids |
| [ ]  | 954    | SECURITY | package idents differing only in owner-prefix case are distinct packages, so a former owner can re-publish a transferred package's name (also covers 947) |
| [ ]  | 955    | SECURITY | ident-authorized mutations (release-state, org role, token revoke) sign no nonce, so a captured signature can be replayed with any live session |
| [ ]  | 947    | MED      | `/log/publish` returns another release's entry for idents/versions that differ only in ASCII case |
| [ ]  | 856    | LOW      | §15 requires compiled cleanup metadata for drop-close failures, but the `.mfp` cleanup table is always empty, so `pkg info`'s secondary-close audit line can never fire (owner decided: remove the `.mfp` cleanup table and its `FUNCTION_TABLE` fields (format bump); derive the audit) |
| [ ]  | 907    | LOW      | a package whose IR enum members disagree with its TYPE_TABLE is accepted, and `toString(<enum>)` then returns another member's name |
| [ ]  | 908    | LOW      | FUNCTION_TABLE parameter whose `paramFlags` and `defaultConst` disagree is accepted — ABI hash says "has default", importer says "no default" |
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

## Debugger and debug report

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 942    | LOW      | debug report `perf` durations come from macOS `CLOCK_MONOTONIC`, which has microsecond resolution, so `mfb_alloc`/`mfb_free` read as 0 ns |

## Build, linker and platform

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 853    | LOW      | importing a source dependency whose manifest is `kind: "executable"` first compiles and links it into its own `build/`, then refuses it |
| [ ]  | 923    | LOW      | A `libraries` locator with `libc` on `os: "windows"` passes validation but can never match |
| [ ]  | 959    | LOW      | `LINK … AS win` with a function named `pathbuf`/`vendorsep` fails the Windows vendoring build with an internal duplicate-symbol error |
| [ ]  | 1096   | LOW      | a program that calls `math::seed` but never `math::rand` still draws OS entropy at startup and links the unused `_mfb_rng_next` (all five targets) |
| [ ]  | 1097   | LOW      | linux-x86_64 declares a libc `getentropy` import for `math::rand`/`math::seed` that no emitted code calls (the seed uses the raw `getrandom` syscall); left by bug-71 |
| [ ]  | 1311   | LOW      | a macOS executable has no header padding, so `install_name_tool -add_rpath` (or any edit that grows the load commands) refuses it (bug-958's `-add_rpath` goal item depends on it) |

## Test tooling

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1059   | MED      | two GPU text tests in `rt_canvas_font` fail with main's compiler on the development Mac (6 of 6 runs on 2026-10-11; they passed in the batch 20 gate hours earlier, 5 of 5 times on 2026-10-12, and all 61 tests pass at main `9494e20a3` on 2026-10-31; cause not traced; the same two tests as bug-1024, closed in `bugs/completed/`) |
| [ ]  | 987    | LOW      | the Windows test scripts still default to the retired box 2230 (owner decided: repoint to box 206) |
| [ ]  | 1033   | LOW      | the man example `variable::guide#2` does not build |
| [ ]  | 1095   | LOW      | `scripts/test-appimage.sh` fails three checks on box 2226 with a correct compiler: two need `readelf`, which the box lacks, and the liveness check assumes ssh cannot reach a display |
| [ ]  | 1105   | LOW      | wall-clock tests fail under the full suite's load and pass alone: `rt_canvas_autopaint::the_project_option_sets_how_long_a_flash_lasts`, `rt_canvas_pointer::the_graphics_thread_reads_each_scripted_pointer_state` (main `7bb985ed8`), `rt_compress_throughput::crc32_and_inflate_run_within_their_bounds_of_a_native_copy` (main `079395542`), `rt_field_map_fifo_removal_flat::removing_the_oldest_key_of_a_field_is_flat_in_the_window_size` (main `c60f81037`) |
| [ ]  | 1290   | LOW      | fifteen more TCP fixtures (`func_tcp_read_valid`, `tcp-poll-list-rt`, …) connect their own client and take the first accepted connection, so a port probe can take its place (bug-1240 class, outside phase 13's list; found by bs32-agent-b2) |
| [ ]  | 1480   | LOW      | the `Body::Mfb` declared-errors guard only sees `FAIL error(<digits>, …)`; a `FAIL error(errorCode::<Name>, …)` (24 sites, 23 in `http` helpers) counts as raising nothing (found by bs42-agent-a) |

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
