# bug-1127: Windows `process::poll` with a negative timeout returns at once instead of waiting forever

Last updated: 2026-11-09
Effort: small (≤1h)
Severity: LOW
Class: Runtime (platform parity)

Status: Open: fixed and measured on macOS (bug-staging-41, agent b); the Windows half is unmeasured and stays open (owner, 2026-11-09). Run `cargo test --release --test rt_process_poll_unbounded` on box 206 when it is reachable.
Regression Test: `cargo test --release --test rt_process_poll_unbounded` (four tests: omitted, omitted with a stream, negative, above C int)

## Cause (coordinator, bug-staging-41)

See the owner ruling at the end of this doc: `process::poll` follows spec §18.4 exactly (an optional trailing
`timeoutMs`; omitted = unbounded; `0` = one check; `> 0` waits, clamped to `2147483647`; `< 0` =
`ErrInvalidArgument`). It is a readiness query (`FALSE` on the deadline). The fix routes `process::poll`'s timeout
through the same normalization every conforming function uses: the `TIMEOUT_UNBOUNDED_SENTINEL` pad for omitted,
and a rejection of every other negative. It replaces both the Unix pass-through and the phase-21 Windows `i64::MAX`
branch. Done with bug-1306 and bug-1450, which are the same rule.

## Cause (coordinator, bug-staging-40)

The rule (`mfb man process poll`, and the user principle that all runtime logic is the same on all targets): a
negative `ms` means no deadline. Unix already behaves that way. The Windows lowering in
`src/codegen/builtins/process/func_poll.rs` computes `DEADLINE = GetTickCount64() + ms` unconditionally, so a
negative value is a deadline already past. The fix normalizes the timeout once, before the deadline is computed:
negative means unbounded (no deadline check, or INFINITE for the wait). Use the same normalization the Unix path
uses, shared if both paths go through one helper. **Owner decision (2026-11-09): rename `ms` to `timeoutMs`**, the name every other timeout parameter uses (13 of them;
`grep -rhoE 'name: "[A-Za-z]*[Tt]imeout[A-Za-z]*"' src/codegen/builtins`). Use no alias, like those parameters,
and migrate any `ms :=` call. `os::sleep(ms)` is a duration, not a timeout, and keeps its name. The regression test is a Windows-row test that polls a child which writes after about 1 s with
`ms = -1` and reads the late line. One box-206 run is allowed.

`mfb man process poll` says a negative `ms` waits with no deadline, until the
stream is readable or the child exits. On Unix that holds (probe: `poll(sh, -1)`
on `shell("sleep 1; echo late")` returns after 1.17 s and reads `late`). On
Windows (read, not run) `src/codegen/builtins/process/func_poll.rs` computes
`DEADLINE = GetTickCount64() + ms` and exits `FALSE` once `now >= DEADLINE`, so a
negative `ms` is a deadline already past: an immediate check.

Related naming drift: `poll` names the parameter `ms` while its siblings
`process::send`/`sendBytes` name the same quantity `timeoutMs`.

**The correct behavior a fix produces:** on Windows a negative `ms` waits with no
deadline, as on Unix. (Renaming `ms` to `timeoutMs`, with `ms` kept as an alias,
is an owner decision.)

References:

- Found by the plan-125 B recheck (`process` package), findings 3 and 5; probe
  `/tmp/plan-125-scratch/B-recheck/man-pkg-process/pollproj`.

## Fix (bug-staging-40)

**Negative timeout (done).** `lower_process_poll_helper_win` now tests `ms < 0` before it computes the deadline:
a negative value stores the deadline `i64::MAX` (which the signed `now >= deadline` test never reaches) and skips
the `GetTickCount64() + ms` sum; a non-negative value computes the deadline as before. That is the meaning the
Unix path already has, which hands the value to `poll(2)` (negative = infinite). The two paths share no helper (the
Unix normalization is the kernel's), so there is no shared step to reuse. Nothing deleted. The `ms` parameter
desc now also says a negative value waits with no deadline, as the page's description already did.

**`ms` → `timeoutMs` rename (held, needs a ruling).** Spec `language builtin-functions` §18.4 "Timeout
convention" is normative: "Every built-in that can wait takes an optional trailing `timeoutMs AS Integer` and
interprets it identically ... There is no per-package variation", with `< 0` → `ErrInvalidArgument` (77050002) and
omission = unbounded. `process::poll` is not in its Conforming list today, and it can keep its contract (required,
negative = no deadline) because the parameter is named `ms`. Renaming it to `timeoutMs` while keeping that contract
puts a `timeoutMs` whose negative value means "unbounded" next to 31 conforming functions where it is an error.
That is exactly the per-package variation §18.4 rules out. The alternative, conforming to §18.4 (optional, omit =
unbounded, `< 0` rejected), reverses this bug's own rule and the man page. Neither is settled by this doc or the
owner decision, so the rename is not made. (`thread::poll` keeps `ms` too; §18.4 notes it as the one exception,
and it rejects negatives.) `git grep -n -E 'process::poll\([^)]*ms *:='` → no call sites, so either ruling
migrates nothing.

Measured:
- `cargo test --release --test rt_process_poll_unbounded`: 1 passed on macOS aarch64. That is the Unix half, which
  was already correct; there is no local RED for a Windows-only lowering.
- Probe `/tmp/bs40b/p1127` (macOS): `ready=TRUE`, `waited=TRUE`, `line=late`.
- `bash scripts/test-fast.sh --test rt_process_poll_unbounded --artifact process`: first run red on the test
  (it did not allow for the empty line `process::receive`'s trailing newline prints; fixed in the test); re-run:
  fmt/check/build/skips/tests/release-mfb ok, `artifact-process` 1 diff, the expected Windows `.ncodesum` below.
- Windows NOT measured: box 206 did not answer (`ssh -o ConnectTimeout=15 test@192.168.1.206 ver` → `connect ...
  Operation timed out`, three tries over the session; `ping` 100% loss). Ready to run: `/tmp/bs40b/w1127/build/w1127.exe`
  (fixed) and `/tmp/bs40b/w1127-head/build/w1127.exe` (HEAD), child `ping -n 2 127.0.0.1 >nul & echo late`. The
  expected answers are `ready=TRUE waited=TRUE line=late` fixed and `ready=FALSE waited=FALSE` at HEAD.
- Emitted code, localized with a per-function JSON diff of `mfb build -q -ncode -target windows-x86_64
  tests/byte-identity/process` (HEAD vs this compiler): only `_mfb_rt_process_process_poll` and `..._pollFrom`
  change (the `cmp ms,0; b.lt unbounded` test, `b poll_loop`, and the `unbounded:` store of
  `9223372036854775807`); imports are equal.

Expected golden movement (not regenerated):
`tests/byte-identity/process/golden/process_codegen_cover_rt.windows-x86_64.ncodesum` only. The POSIX lowering is
unchanged.

Filed while here: bug-1450 (`process::poll` with an `ms` above `2147483647` truncates on Unix, `2^32+50` → 50 ms
measured, and overflows the deadline on Windows).

## Owner ruling (2026-11-09): every timeout follows spec §18.4, everywhere and always

"Follow the standard timeout rules and names for all timeouts everywhere and always." So `process::poll`'s
`ms` becomes `timeoutMs`, an optional trailing parameter. Omitted means unbounded (the `TIMEOUT_UNBOUNDED_SENTINEL`
pad), `0` is one immediate check, `> 0` waits that long (clamped to `2147483647`), and `< 0` raises
`ErrInvalidArgument` (77050002) on every target. This replaces the earlier "negative waits with no deadline" rule.
The Windows `i64::MAX` normalization that landed in phase 21 (0ab9cf62cc) becomes the sentinel path, and a
negative value is rejected, as on every other conforming function. Add `process::poll` to §18.4's Conforming list.
`process::poll` is readiness-shaped (it returns `Boolean`), so it is a readiness query: `FALSE` on the deadline.
The rest of the sweep is bug-1306. The INT_MAX clamp is bug-1450, the same rule. One agent takes all three.

## Fix (bug-staging-41, agent b)

The rule restored: spec §18.4, through the one shared normalization (`codegen::os::timeout::route_timeout` and
`clamp_timeout_to_c_int`, commit "timeout: one shared normalization ..."). `process::poll` is now two forms, each
ending in the optional `timeoutMs` padded with `TIMEOUT_UNBOUNDED_SENTINEL`: `poll(p, timeoutMs?)` and
`poll(p, from, timeoutMs?)`. **API reorder (reported):** the stream moved before the timeout, so
`poll(p, 500, Stream.StdErr)` is now `poll(p, Stream.StdErr, 500)`; this is the form that keeps `timeoutMs` the
optional trailing parameter. In-tree callers migrated: `tests/byte-identity/process/src/main.mfb`,
`tests/cli/cli_process_windows_build.rs`, `src/codegen/builtins/tests/process_overloads.rs` and the page's example.
Both lowerings route the value first, before any other check: sentinel → unbounded (POSIX `poll(2)` `-1`, Windows
deadline `i64::MAX`), other negative → `ErrInvalidArgument`, else clamp to 2147483647 (bug-1450).

Deleted: the POSIX pass-through of a raw negative to `poll(2)`, the phase-21 Windows `ms < 0 → i64::MAX` branch,
and the `ms` parameter (no alias, no `ms :=` callers: `git grep -n -E 'process::poll\([^)]*ms *:='` → none).
`tests/runtime/rt_process_poll_unbounded.rs` asserted the overturned "negative waits" rule (written bs40-b for this
bug; disproved by the owner ruling above); it now pins the ruled contract.

Measured (macOS aarch64):
- RED before the fix: `cargo test --release --test rt_process_poll_unbounded` → 4 failed (omitted forms do not
  compile: TYPE_CALL_ARITY_MISMATCH / TYPE_CALL_ARGUMENT_MISMATCH; `poll(p, -1, ...)` reorder does not compile;
  `poll(p, 4294967346)` → `ready=FALSE waited=FALSE`).
- GREEN: same command → 4 passed.
- New fixtures `tests/rt-behavior/process/poll-timeout-forms` and `tests/syntax/process/process_poll_invalid`:
  `bash scripts/test-accept.sh target/release/mfb /tmp/bs41b-accept process_poll_invalid poll-timeout-forms` → passed.
- Windows NOT run (box 206 unreachable). `.ncode` read: `pollFrom` stores `from` (`rdx`) and `timeoutMs` (`r8`),
  then route → clamp → `GetTickCount64() + ms` or `i64::MAX`.

Expected golden movement (not regenerated), localized by a per-function `.ncode` diff against a HEAD build:
- `tests/byte-identity/process/golden/*` (all 7): the fixture's `poll` call reordered (AST/IR, `_mfb_fn_main`), and
  `_mfb_rt_process_process_poll`/`pollFrom` (routing) and `sendTimeout`/`sendBytesTimeout` (bug-1306 commit) in
  every `.ncodesum`. On Windows `sendTimeout`/`sendBytesTimeout` become their own bodies (at HEAD they were folded
  into `send`/`sendBytes`, since the timeout was unused).
- Any other fixture calling `process::poll` with an explicit timeout: only the two helpers' bodies.
