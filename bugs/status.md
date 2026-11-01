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

## Phases (bug-staging-26)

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
* **Phase 7 (bug-staging-26, list fixed 2026-10-31):** 1138 (phase 6's regression, first), 1114, 1119, 1107 + 1068 (one fix: same cause, measured), 1131. Nothing else joins it.
  864 + 1137 left phase 7 (2026-10-31): Schannel did not serve from an ephemeral key over ssh (measured);
  waits for the owner and a console logon on box 206 (their docs).
* Phase 8 (next): the next MED rows in table order (1120, 1121, 1124, 1115, ...).
* Later phases: the rest of MED, then LOW, in table order.

## Resources and STATE

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1029   | LOW      | a call through a function value that returns a resource union leaks the 16-byte union box |
| [ ]  | 1031   | LOW      | `RES` on a non-resource type is not refused at the top level or on a return type (a record field that also carries `STATE` is now refused, as `TYPE_STATE_REQUIRES_RESOURCE`) |

## Canvas and graphics

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [*]  | 688    | HIGH     | Vulkan canvas parity with Metal: V1 to V4 fixed and Windows presents through a swapchain. The 10,000-item render on the Intel GPU (box 206) is down from 106 to 58 ms a frame for squares and circles and from 108 to 92 for the sweep's polygon quads (bug-staging-23: the coverage shader's centre sample is straight-line code), still as large as the program's own 94 ms a present, so not closed; what is left is the size of the one live shader and the polygon edge walk. The cold pipeline compile went from 35 s to 67 s (bug-996 takes it off the first frame). Linux present is bug-1082 |
| [*]  | 765    | HIGH     | Canvas renders 100,000 color-changing dots under 30 PPS / 30 FPS. The frame cap is gone (2026-10-12: a frame past one frame buffer is drawn in passes, every frame a GPU frame on Metal and Vulkan): plan-175 (A to D) made a paint-only change a refresh in place and an unchanged `present` copy-free: 34 PPS / 35 FPS on Metal and 11 / 12 on box 206, both headless. Left: confirm 30 / 30 on Metal in a real window, the worker's compare and per-frame block upload (57 ms a `present` at 100,000 on box 206), and the Intel GPU's own draw time |
| [ ]  | 1082   | MED      | on Linux a windowed Vulkan canvas frame is read back and blitted, never presented through a swapchain (split from 688; blocked on a real-GPU Linux box and the GTK4 surface decision) |
| [ ]  | 1086   | LOW      | the Vulkan canvas path reads a frame back without testing `vkQueueSubmit`'s or `vkQueueWaitIdle`'s result (Metal's twin fixed under 1024) |
| [ ]  | 1090   | LOW      | under a huge magnification the zero-gradient coverage fallback lights a stray column of pixels far from the shape (73 pixels at x = 450 for two off-surface squares at a 14,000 times transform, 191 before bug-991); software and Metal |
| [ ]  | 1103   | LOW      | a banded polygon drawn under a group matrix renders about 1.4x slower on Metal since bug-1085 (owner accepted the cost; speed-up wanted) |

* Partial fix landed: 10,000 squares 110 → 58 ms on box 206. Render is still about 93 ms at 10,000 moving quads.
* 765: after plan-175 (`planning/completed/plan-175-A-canvas-geometry-identity-split.md`), 100,000 changing dots run at 34 / 35 on Metal and 11 / 12 on box 206, headless (bug-765, "Re-measured after plan-175-A and plan-175-D"). Box 206's goal is set from the Intel draw cost, not 30 (owner ruling 2026-10-12).

## App windows and GTK

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 960    | LOW      | `mfb build --app` bundles fail `codesign --verify` ("code has no resources but signature indicates they must be present") |
| [ ]  | 972    | LOW      | closing an `--app` window (or Cmd-Q) ends a running program with exit status 0 and no teardown — buffered file output is lost, no `--debug` report (owner decided: new `app::shouldClose`) |
| [ ]  | 997    | LOW      | Windows `--app` windows open at 400×300 (a 384×261 client) while macOS and Linux open at 900×640 |
| [ ]  | 1118   | LOW      | macOS `--app` `term::drawGlyph` drops a wide glyph in the last column instead of drawing its first cell |
| [ ]  | 1132   | LOW      | the macOS `--app` `CFBundleIdentifier` is `dev.mfbasic.<name>` unsanitized, so a project named `my_app` ships the invalid bundle ID `dev.mfbasic.my_app` |

## Terminal and input

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1114   | MED      | `io::readLine` on a terminal raises `ErrEncoding` when Backspace follows a non-ASCII character |
| [ ]  | 971    | LOW      | the SGR mouse decoder and the key decoder accept malformed/overflowing numeric parameters |
| [ ]  | 973    | LOW      | in an `--app` window, `io::readKey` right after `io::readLine`/`io::input` (or a canvas `readLine`) first returns the Return key's `Release`, a release whose press was never reported |
| [ ]  | 1117   | LOW      | a flag emoji measures and draws as one terminal cell; terminals show it as two |
| [ ]  | 1128   | LOW      | Linux `--app` `term::clear`/`hideCursor`/`showCursor` present a frame without `term::sync` |

## Collections

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1138   | MED      | `collections::toSet` makes two arena allocations per call since bug-1009's shrink step, even for a distinct list (bug-769 G1 test red at main bf664e651) |
| [ ]  | 1002   | LOW      | `TYPE_COLLECTION_OWNERSHIP_VIOLATION` is reported twice for one collection declaration that holds a thread worker |
| [ ]  | 1111   | LOW      | `collections::sort` of a `List OF Byte` is slower than of a `List OF Integer` with the same values (1M elements: 81–86 ms vs 66–69 ms): Byte and Scalar take the generic `<` compare, with a multiply, a stack round-trip and a Boolean per comparison |

## Strings and Unicode

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 887    | LOW      | `AttributedString & String` fails with an unlocated diagnostic naming the internal helper `#astrings_concat` |
| [ ]  | 888    | LOW      | `astrings::toMarkdown` renders an empty font name (documented as allowed) exactly like an omitted slot, so `font("")` + size reads as "font unchanged" |
| [ ]  | 906    | LOW      | runtime grapheme segmentation treats 5,222 unassigned code points as Other — diverges from UAX #29 and from the folded path |
| [ ]  | 1005   | LOW      | `strings::repeat("", n)` spends O(n) time copying zero bytes |

## Numbers (Float, Fixed, Byte, Money)

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 837    | LOW      | `toString` argument-mismatch diagnostic lists accepted types without `Money` |
| [ ]  | 839    | LOW      | `LET b AS Byte = -0` is `TYPE_BINDING_MISMATCH`, while the spec and the range checker treat `-0` as an in-range Byte literal (with 978) |
| [ ]  | 878    | LOW      | `toString(Fixed, n)` does not round the exact Q32.32 value: it truncates at n >= 10 (not "trailing zeros") and over-rounds just below a midpoint at n < 10 (after 977) |
| [ ]  | 879    | LOW      | `mfb test` equality-failure detail renders Float/Fixed/Money with 2 decimals, so a failing `expectFloat` reads "expected 0.30, got 0.30" |
| [ ]  | 934    | LOW      | `math::min`/`math::max` on `Float` give a different signed zero on x86-64 than on AArch64/riscv64 (`min(-0.0, 0.0)` prints `0.00` on x86, `-0.00` elsewhere) |
| [ ]  | 977    | LOW      | `toString`'s `precision` is a `Byte` — a number typed as data; make it an `Integer` with a checked 0..32 range (owner-confirmed language change; first of 977 → 878, 978 + 839) |
| [ ]  | 978    | LOW      | there is no `Byte` literal suffix, and an Integer literal silently becomes a `Byte` argument — add `3b` and stop the coercion (owner-confirmed language change) |
| [ ]  | 1109   | LOW      | the general conversion `toInt` is the only `to*` builtin not named after its result type; rename it `toInteger` (mechanical but large: about 8,100 occurrences, about 330 golden files) |

## Data formats (datetime, JSON, CSV, base64)

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1119   | MED      | `IF datetime::isLeapYear(year) THEN` fails to build at -O1 ("string literal 'builtins/datetime.mfb' has no data object") |
| [ ]  | 828    | LOW      | json::parse depth cap admits 257 nested containers when the innermost is empty |
| [ ]  | 829    | LOW      | csv::stringify → csv::parse drops a trailing single-empty-cell row and turns a zero-cell row into a one-cell row |
| [ ]  | 869    | LOW      | `encoding::base64Decode` accepts excess `=` padding (`"AAAA===="`, `"AA======"`) |

## Crypto and TLS

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 864    | MED      | `tls::listen` / `http::serverSSL` fail with ErrTlsFailed for an EC (P-256) PKCS#8 key on macOS |
| [ ]  | 1137   | MED      | Windows `tls::listen` fails with ErrTlsFailed for every key (RSA included) outside an interactive logon: the key goes into a persisted user key store an ssh or service logon cannot open (fix with 864's Windows half) |
| [ ]  | 1107   | MED      | a program that calls `crypto::seal` and `crypto::open` ends with 4,592 bytes live (13 blocks: 378 allocs / 365 frees at main `9494e20a3`) |
| [ ]  | 871    | LOW      | `crypto::hmac(crypto::Hash.SHA1, key, "text")` reports CRYPTO_SHA1_INSECURE — the String-data overload misses the sound-use exemption |
| [ ]  | 1133   | LOW      | Windows `tls::listen` never frees its four 64 KiB PEM/DER buffers or the two CryptoAPI decode blocks (256 KiB + LocalAlloc per listen) |

## Networking and HTTP

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 980    | SECURITY | the HTTP chunked decoder accepts framing llhttp (and RFC 9112) rejects (builds on 859's rule) |
| [ ]  | 1017   | SECURITY | on Windows, `http::respondPath` still answers 403 vs 404 by existence for a `..\` traversal (bug-862's oracle, through a backslash) |
| [ ]  | 1042   | SECURITY | `net::toUrl` does no IDNA (UTS #46) host processing: a non-ASCII or `xn--` host is stored as written (what bug-979 left; owner decided: a documented difference for now) |
| [ ]  | 1131   | MED      | a dropped `RES Thread` handle can still count against `maxThreads`: start-drop-start in a loop fails `7-705-0029` under load (flaky `rt_scope_drop_leaks` b695_thread_pool) |
| [ ]  | 1132   | LOW      | `tls_accept_bounds_the_whole_handshake` can lose its one `tls::accept` to another local process probing new loopback ports (flake: 77070008 vs 77050008) |
| [ ]  | 865    | LOW      | http server emits the handler's stale reason phrase (`418 OK` from the spec's own teapot example) and any status integer verbatim (`HTTP/1.1 -5 OK`, `1000`, `0`) |
| [ ]  | 866    | LOW      | `http` route `:name` binds an empty segment — `/t/:id` matches `/t//` with `id = ""` |
| [ ]  | 867    | LOW      | the http server's 8 KiB-line and 100-field caps are enforced only after the head is complete |
| [ ]  | 872    | LOW      | an IPv6-literal URL parses but cannot be used: `tcp::connect("::1")` raises `ErrAddressNotFound` (spec: `ErrAddressInvalid`), and http's Host header would drop the brackets |
| [ ]  | 986    | LOW      | an http client HEAD request waits for the server to close when the response carries a non-zero Content-Length (owner decided: a `method` field on `http::PendingState`) |
| [ ]  | 1003   | LOW      | the `http::pump` man example can hang forever: it fetches a live remote (example.com) with no deadline (flake) |
| [ ]  | 1130   | LOW      | list-form `udp::poll`/`tcp::poll` report a socket handed to another thread as `ErrResourceClosed`, not `ErrResourceMoved` |

## File system, I/O and OS

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1120   | MED      | `fs::deleteDirectory` goes through a directory symbolic link: `link/` removes the target dir; Windows removes the link |
| [ ]  | 1121   | MED      | `thread::transfer` of a buffered `fs::File` drops the bytes still in its buffer |
| [ ]  | 1124   | MED      | Windows `fs::openWithin` follows a symbolic link that stays inside `root` (other hosts refuse any link) |
| [ ]  | 892    | LOW      | fs::readAll / fs::readAllBytes raise ErrReadFailed after fs::seek past end of file |
| [ ]  | 893    | LOW      | fs::canonicalPath / fs::isWithin accept "file/" and "file/.." on macOS but raise ErrInvalidPath on Linux |
| [ ]  | 1122   | LOW      | `fs::isWithin`'s `child` parameter is aliased `parent`, the opposite of what it names |
| [ ]  | 1123   | LOW      | `fs::readAll`/`fs::readAllBytes` on a write-only `File` return empty instead of raising `ErrReadFailed` |
| [ ]  | 1127   | LOW      | Windows `process::poll` with a negative timeout returns at once instead of waiting with no deadline |

## Types, records and unions

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1115   | MED      | field access on an `AttributedString` is not type-checked — `a.text` compiles and `a.foo` crashes the lowering |
| [ ]  | 855    | LOW      | walking a recursive union with `MUT cur = c.rest` deep-copies the remaining tail every step — O(n²) time and allocations |
| [ ]  | 1126   | LOW      | `Point[]` (all-defaults record constructor, documented by bug-1021) is rejected with `TYPE_CONSTRUCTOR_ARITY_MISMATCH` |

## Templates and overloads

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1136   | MED      | a generic record's by-field constructor infers its type arguments by position: `Duo[second := "x", first := 7]` infers `Duo OF (String, Integer)` and fails |
| [ ]  | 1038   | MED      | an imported return-type overload set cannot be selected by the expected type (`TYPE_OVERLOAD_AMBIGUOUS`) |
| [ ]  | 1039   | MED      | a template call whose argument is a direct imported-package call infers `T` as `Unknown` |
| [ ]  | 1060   | MED      | a direct call of an overloaded FUNC whose matching overload takes a `STATE` parameter fails with `SYMBOL_UNKNOWN_IDENTIFIER: Callable `p` is not a top-level function` |
| [ ]  | 1061   | MED      | a generic `FUNC bump OF T(x AS fs::File STATE Cur, v AS T)` cannot be called: `cannot infer template arguments from fs.File STATE Cur` (near 1032) |
| [ ]  | 836    | LOW      | a call that matches no user overload reports `SYMBOL_UNKNOWN_IDENTIFIER: Callable `f` is not a top-level function` |
| [ ]  | 870    | LOW      | a return-type overload (`encoding::utf8Encode`) loses its expected type under an inline TRAP |
| [ ]  | 1032   | LOW      | a generic `FUNC gen OF T(x AS T STATE Cur)` called with a `fs::File STATE Cur` argument is rejected; the instantiation carries the clause twice (NEEDS AN OWNER DECISION: is `T STATE S` on a generic parameter legal at all?) |

## Modules, visibility and entry point

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 848    | MED      | a `PUBLIC` field of an `EXPORT TYPE` is readable, constructible and `WITH`-updatable by importers |
| [ ]  | 849    | MED      | `WITH` can overwrite a `PRIVATE` record field from another file or an importing project |
| [ ]  | 920    | MED      | Source selection with a directory-symlink alias depends on `read_dir` order (files silently dropped or renamed) |
| [ ]  | 924    | LOW      | Overloaded (or `PRIVATE`) `main` is reported as "must declare an entry point named `main`"; the "exactly one" diagnostic is unreachable |
| [ ]  | 1040   | LOW      | a `PRIVATE FUNC` named like a built-in (`len`) hides the built-in in its file, and the error prints the mangled name |

## Globals and initializers

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 875    | MED      | calling a non-function top-level binding is not `SYMBOL_NOT_CALLABLE` — statement form dies in the linker |
| [ ]  | 901    | MED      | a module-level initializer that reads stdin fails with `ErrInvalidContext` — the main thread is subscribed only after global initialization |
| [ ]  | 1068   | MED      | the heap values of module-level bindings (lists, strings, resource records, `STATE` payloads) are not freed at exit; owner ruled they are held until exit and must then be freed by the teardown (only what the module scope owns, never everything live), because the free overwrites the memory |
| [ ]  | 903    | LOW      | a user `FUNC __mfb_init_globals_<project>` collides with the compiler's global initializer — unlocated internal error |

## Inline TRAP and runtime errors

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1035   | MED      | a function's emitted code is quadratic in its fallible statements (every exit path repeats the cleanup) and the compiler holds about 700 bytes per instruction, so 150 inline TRAPs peak at 1.14 GB (what bug-860 left; owner decided: share cleanup tails, which moves goldens, and cut the allocator's memory) |
| [ ]  | 838    | LOW      | `ErrStackOverflow` carries `source.line = 0`, `source.char = 0` — no usable origin location |
| [ ]  | 1134   | MED      | an inline `TRAP` over a collection literal holding recursive values (`[t] TRAP(e)`, `t` a recursive record) leaks two blocks per element per evaluation |
| [ ]  | 1135   | LOW      | the `ErrInvalidArgument` a colliding non-constant-key `Map` literal raises (bug-847) reports `line 0, char 0`: a map literal carries no source location |

## Lambdas, native wrappers and function values

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 915    | MED      | a built-in passed as a callback argument (`collections::forEach(xs, io::print)`) fails with the unlocated internal error `NIR local reference 'io.print' does not resolve` (`toString` and `len` now get a located `TYPE_CALL_ARGUMENT_MISMATCH`) |
| [ ]  | 877    | LOW      | a lambda assignment body targeting a captured `LET` reaches the NIR validator as an internal error |
| [ ]  | 880    | LOW      | a native `LINK` wrapper with more than eight MFBASIC parameters fails the build with an internal aarch64 error, regardless of its ABI slot count |

## Diagnostics quality

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1100   | MED      | `WITH r { z := … }` naming a field the record does not have passes every check and fails in native lowering with no code and no location |
| [ ]  | 882    | LOW      | `LET x = []` binds `List OF Unknown` silently, and the first `collections::append(x, v)` then fails the build with an internal error |
| [ ]  | 936    | LOW      | wrong-arity `collections::merge`/`partition` diagnostics print the internal monomorph name `#collections_merge$String$Integer` |
| [ ]  | 937    | LOW      | one unknown record field produces cascading `TYPE_CALL_ARGUMENT_MISMATCH` (overloaded builtin) and a duplicated `TYPE_UNKNOWN_VALUE` |
| [ ]  | 1041   | LOW      | `PRIVATE_SHADOWS_PUBLIC` fires on a legal `PRIVATE`+`PUBLIC` overload set in one file (NEEDS AN OWNER DECISION; item 1, the `#<hash>$r` in a no-match call, no longer reproduces at main `9494e20a3`; with 836) |
| [ ]  | 1058   | LOW      | `wantsCur(1)` (an Integer to an `fs::File STATE Cur` parameter) reports a second, misleading `TYPE_STATE_MISMATCH` after the argument mismatch |
| [ ]  | 1062   | LOW      | `TYPE_STATE_MISMATCH` for a bare file given to an imported FUNC value (`LET j = pkg::bump`) has no file and line |

## Codegen internals

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 946    | MED      | `Operand::Raw` keeps operands as untyped strings — remove the arm and give every operand kind a typed variant (together with 930; do after the behaviour fixes so its diffs are measured on a stable tree) |
| [ ]  | 1106   | MED      | the native encoder accepts a floating-point register as the source of an integer store (`str_u64` with `d0`) and stores another register's bits |
| [ ]  | 1110   | MED      | every `FOR` loop re-tests the sign of a constant `STEP` on each iteration (27 instructions an iteration where about 11 do the work, all targets, -O1 to -O3): the test is built after opt1, and opt2 does not fold a branch on a Boolean immediate |
| [ ]  | 1113   | MED      | plan-171-A's paired callee-saved saves (`stp`/`ldp`) slow `dispatch/union` 13.0 → 15.1 ms (+16 %) on Apple M2: the `x23` save/restore round trip on the recursion's critical path loses store-to-load forwarding (net benchmark still −2.4 %) |
| [ ]  | 930    | LOW      | the `.mir` dump documented as "target-neutral" contains the runtime helpers, which are hand-written per architecture with physical register names |
| [ ]  | 1080   | LOW      | a defaulted record updated with `WITH` costs about 27 KB of machine code a statement (the program is right; the executable is large and slower to build) |

## Packages and registry

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 952    | SECURITY | `/signing` signs and permanently logs attestations for idents/versions that the registry's REPO-17 charset forbids |
| [ ]  | 954    | SECURITY | package idents differing only in owner-prefix case are distinct packages, so a former owner can re-publish a transferred package's name (also covers 947) |
| [ ]  | 955    | SECURITY | ident-authorized mutations (release-state, org role, token revoke) sign no nonce, so a captured signature can be replayed with any live session |
| [ ]  | 947    | MED      | `/log/publish` returns another release's entry for idents/versions that differ only in ASCII case |
| [ ]  | 948    | MED      | owner names of 241–255 bytes pass validation but cannot register (246+) or ever rotate their ident (241–245) |
| [ ]  | 949    | MED      | an empty `MFB_HOME` (or empty `HOME`) puts the private key store in the current directory |
| [ ]  | 1094   | MED      | a builtin package's code and globals are linked once per importing package even when identical: `color` used by a package and its program is in the binary twice (45 + 45 functions, 132,096 bytes release); `browser.out` carries 668,700 duplicate bytes. Each copy also has its own builtin globals - possible split `canvas` state (unverified) |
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
| [ ]  | 850    | MED      | `mfb audit` exits 3 with spurious errors on any project that uses an imported package's exported types or globals, so `EXPORT MUT` is never surfaced |
| [ ]  | 919    | MED      | `mfb audit` exits 0 with `errors: 0` for a program that does not type-check |
| [ ]  | 941    | MED      | `mfb audit --locked` always fails a project with no registry dependencies, the state where `pkg update` deletes `mfb.lock` (after 925) |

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
| [ ]  | 958    | MED      | Mach-O `__LINKEDIT` layout is non-canonical — `strip`, `install_name_tool`, `dyld_info` refuse every mfb macOS executable |
| [ ]  | 853    | LOW      | importing a source dependency whose manifest is `kind: "executable"` first compiles and links it into its own `build/`, then refuses it |
| [ ]  | 923    | LOW      | A `libraries` locator with `libc` on `os: "windows"` passes validation but can never match |
| [ ]  | 959    | LOW      | `LINK … AS win` with a function named `pathbuf`/`vendorsep` fails the Windows vendoring build with an internal duplicate-symbol error |
| [ ]  | 1096   | LOW      | a program that calls `math::seed` but never `math::rand` still draws OS entropy at startup and links the unused `_mfb_rng_next` (all five targets) |
| [ ]  | 1097   | LOW      | linux-x86_64 declares a libc `getentropy` import for `math::rand`/`math::seed` that no emitted code calls (the seed uses the raw `getrandom` syscall); left by bug-71 |

## Test tooling

| Done | Number | Priority | Description |
| ---- | ------ | -------- | ----------- |
| [ ]  | 1059   | MED      | two GPU text tests in `rt_canvas_font` fail with main's compiler on the development Mac (6 of 6 runs on 2026-10-11; they passed in the batch 20 gate hours earlier, 5 of 5 times on 2026-10-12, and all 61 tests pass at main `9494e20a3` on 2026-10-31; cause not traced; the same two tests as bug-1024, closed in `bugs/completed/`) |
| [ ]  | 1139   | LOW      | `rt_http_close_delimited_body` fails all five tests intermittently: the client cannot connect to the test's own loopback listener (fails on 51325db61 too) |
| [ ]  | 987    | LOW      | the Windows test scripts still default to the retired box 2230 (owner decided: repoint to box 206) |
| [ ]  | 1033   | LOW      | the man example `variable::guide#2` does not build |
| [ ]  | 1095   | LOW      | `scripts/test-appimage.sh` fails three checks on box 2226 with a correct compiler: two need `readelf`, which the box lacks, and the liveness check assumes ssh cannot reach a display |
| [ ]  | 1105   | LOW      | wall-clock tests fail under the full suite's load and pass alone: `rt_canvas_autopaint::the_project_option_sets_how_long_a_flash_lasts`, `rt_canvas_pointer::the_graphics_thread_reads_each_scripted_pointer_state` (main `7bb985ed8`), `rt_compress_throughput::crc32_and_inflate_run_within_their_bounds_of_a_native_copy` (main `079395542`), `rt_field_map_fifo_removal_flat::removing_the_oldest_key_of_a_field_is_flat_in_the_window_size` (main `c60f81037`) |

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
