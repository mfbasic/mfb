//! bug-574: who owns the marshalling **scratch** a fixed runtime helper allocates
//! for its own use, asserted on the emitted code.
//!
//! A `fs::`/`os::`/`net::`/`udp::`/`tcp::` call copies its `String` argument into a
//! fresh NUL-terminated arena block so the host call can read it. That block is not
//! a `ValueResult` any node yielded — no `Bind`, no statement-scope drop and no
//! `TRAP` desugar can see it — so nothing freed it and every such call leaked its
//! argument, in proportion to the argument's LENGTH (a 415-byte path cost ~1 819 B
//! per call; a zero-argument helper was flat).
//!
//! The RSS cases in `tests/runtime/rt_scope_drop_leaks.rs` prove the leak is gone.
//! They cannot prove the *shape* of the fix, and the shape is what keeps it sound:
//!
//! * **No free** is the leak, and nothing goes red.
//! * **An unguarded free** frees a pointer that was never allocated on the paths
//!   that reach the helper's `done` without allocating — the `ErrOutOfMemory` tail,
//!   an empty-path rejection, `net::listen`'s bind-all host that jumps straight past
//!   its `emit_cstring`. A behavioural probe sees that only if the garbage pointer
//!   happens to corrupt something it then reads.
//! * **Freeing the RESULT** is a use-after-free the caller performs: `fs::readText`
//!   allocates the marshalled path AND the `String` it returns, and only the first
//!   is scratch.
//!
//! So the assertion is a per-symbol table of `(alloc, free, guarded-free)` counts
//! over the packages' own `codegen_cover` fixtures, and the table's key set is
//! asserted to BE the set of that package's runtime helpers. A new member, or a new
//! allocation inside an existing one, changes a triple or adds a key and reds this
//! file — the decision cannot be inherited.
//!
//! Build-only `-ncode` cross-built for `linux-x86_64`, matching the sibling
//! codegen-inspection suites: ownership is target-independent codegen.

#[path = "../common/mod.rs"]
mod common;

use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const TARGET: &str = "linux-x86_64";

/// The three `tls::` backends are mutually exclusive per platform and each has
/// its own marshaller call sites (bug-575): OpenSSL on Linux, Network.framework
/// on macOS, Schannel on Windows. Only one of them can ever be exercised at
/// runtime on a given host, so each is pinned here by cross-built codegen — the
/// half of the evidence that is target-independent.
const TARGET_MACOS: &str = "macos-aarch64";
const TARGET_WINDOWS: &str = "windows-x86_64";

/// `(allocations, frees, guarded scratch releases)` for one emitted function.
type Counts = (usize, usize, usize);

/// Copy the package's `codegen_cover` byte-identity fixture into a scratch
/// directory and dump its code plan. The fixture is copied rather than built in
/// place because `-ncode` writes its dump beside `project.json`.
fn cover_plan(package: &str, target: &str, level: &str) -> Value {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/byte-identity")
        .join(package);
    let project = common::temp_project(&format!("b574_cover_{package}_{target}_O{level}"), "");
    copy_tree(&fixture, &project);
    let plan = common::build_ncode_opt(
        &project,
        target,
        &format!("{package}_codegen_cover_rt"),
        level,
    );
    let _ = std::fs::remove_dir_all(&project);
    plan
}

fn copy_tree(from: &Path, to: &PathBuf) {
    for entry in std::fs::read_dir(from).expect("read fixture directory") {
        let entry = entry.expect("fixture entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            std::fs::create_dir_all(&target).expect("create fixture subdirectory");
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy fixture file");
        }
    }
}

/// Every `_mfb_rt_<package>_*` function in `plan`, with its counts.
///
/// The prefix filter is what makes the key-set assertion meaningful: it selects
/// exactly the package's own runtime helpers and none of the shared runtime
/// (`_mfb_rt_park_error`, `_mfb_rt_int_to_string`, …) or the user function, whose
/// allocation counts move for unrelated reasons.
fn helper_counts(plan: &Value, package: &str) -> BTreeMap<String, Counts> {
    let prefix = format!("_mfb_rt_{package}_");
    let mut out = BTreeMap::new();
    for function in plan["functions"].as_array().expect("functions array") {
        let symbol = function["symbol"].as_str().expect("symbol").to_string();
        if !symbol.starts_with(&prefix) {
            continue;
        }
        let instructions = function["instructions"]
            .as_array()
            .expect("instructions array");
        let calls = |target: &str| expanded_calls(instructions, target);
        out.insert(
            symbol,
            (
                calls("_mfb_arena_alloc"),
                calls("_mfb_arena_free"),
                // plan-171-B: a `cbz ptr, kept` guard reads as the
                // `cmp_imm ptr, 0; b.eq kept` it replaced.
                guarded_scratch_releases(&common::split_compare_branches(instructions)),
            ),
        );
    }
    out
}

/// Call sites of `target` in `instructions`, counting each shared exit once per
/// branch that enters it.
///
/// plan-171-H: from `-O1` every copy of a repeated exit tail but one becomes a
/// `b`/`b.cc shared_exit_N` to the kept copy, so one `bl _mfb_arena_free` there
/// serves several exits and a plain count of call sites undercounts the frees the
/// exits run. Adding, for each branch to `shared_exit_N`, the calls of the run
/// from that label to the end of its tail (the next `b`/`ret`/`br_table`/
/// `branch_self`, itself followed when it enters another shared exit) counts what
/// the stream holds with every shared tail back in place: the `-O0` count.
fn expanded_calls(instructions: &[Value], target: &str) -> usize {
    fn shared_target(instruction: &Value) -> Option<&str> {
        // Every branch form (`b`, `b.cc`, `cbz`, `tbz`, ...) names its label in
        // `target`; a call names a symbol, never a `shared_exit_` label.
        let label = instruction["target"].as_str()?;
        (instruction["op"].as_str() != Some("bl") && label.starts_with("shared_exit_"))
            .then_some(label)
    }
    fn count(instructions: &[Value], run: &[Value], target: &str, depth: usize) -> usize {
        assert!(depth < 64, "shared exits enter each other without end");
        run.iter()
            .map(|instruction| {
                let own = usize::from(
                    instruction["op"].as_str() == Some("bl")
                        && instruction["target"].as_str() == Some(target),
                );
                own + shared_target(instruction).map_or(0, |label| {
                    count(instructions, tail(instructions, label), target, depth + 1)
                })
            })
            .sum()
    }
    /// The instructions from `label` to the end of its tail, inclusive.
    fn tail<'a>(instructions: &'a [Value], label: &str) -> &'a [Value] {
        let start = instructions
            .iter()
            .position(|i| i["op"].as_str() == Some("label") && i["name"].as_str() == Some(label))
            .unwrap_or_else(|| panic!("no `{label}:` for a branch to it"));
        let end = (start..instructions.len())
            .find(|index| {
                matches!(
                    instructions[*index]["op"].as_str(),
                    Some("b" | "ret" | "br_table" | "branch_self")
                )
            })
            .unwrap_or_else(|| panic!("`{label}:` runs off the function's end"));
        &instructions[start..=end]
    }
    count(instructions, instructions, target, 0)
}

/// How many `..._scratch_kept_N` labels this function carries, checking each one
/// is the tail of a complete guard-and-free sequence:
///
/// ```text
///   compare  <scratch pointer>, 0
///   branch_eq  <symbol>_scratch_kept_N
///   move  ARG[0], <scratch pointer>
///   move  ARG[1], <scratch size>
///   bl  _mfb_arena_free
/// <symbol>_scratch_kept_N:
/// ```
///
/// This is the assertion that the free is a **runtime pointer guard** and not a
/// whole-program claim: a helper that reaches `done` without having allocated
/// carries a null there and frees nothing. A refactor that dropped the compare
/// would leave the label and the free in place and pass a count-only check.
fn guarded_scratch_releases(instructions: &[Value]) -> usize {
    let op = |index: usize| instructions[index]["op"].as_str().unwrap_or_default();
    let target = |index: usize| instructions[index]["target"].as_str().unwrap_or_default();
    let mut guarded = 0;
    for (index, instruction) in instructions.iter().enumerate() {
        let Some(name) = instruction["name"].as_str() else {
            continue;
        };
        if instruction["op"].as_str() != Some("label") || !name.contains("_scratch_kept_") {
            continue;
        }
        // The call immediately before the label — reload/staging instructions may
        // sit between them, but no other call and no other label may.
        let call = (0..index)
            .rev()
            .find(|candidate| op(*candidate) == "bl")
            .unwrap_or_else(|| panic!("{name}: no call precedes the scratch label"));
        assert_eq!(
            target(call),
            "_mfb_arena_free",
            "{name}: the instruction the guard jumps over must be \
             `_mfb_arena_free`, not `{}`",
            target(call),
        );
        // The branch that skips that call must be a conditional on the scratch
        // pointer being null, and must target THIS label. That is the whole
        // safety argument: a helper that reaches `done` without allocating (the
        // `ErrOutOfMemory` tail, an empty-path rejection, `net::listen`'s
        // bind-all host) carries a null and frees nothing.
        let guard = (0..call)
            .rev()
            .find(|candidate| op(*candidate).starts_with("b.") || op(*candidate) == "label")
            .unwrap_or_else(|| panic!("{name}: no guard branch precedes the free"));
        assert_eq!(
            op(guard),
            "b.eq",
            "{name}: the scratch free must be guarded by an equality branch, not \
             `{}` — an UNGUARDED free releases a pointer the OOM path never \
             allocated",
            op(guard),
        );
        assert_eq!(
            target(guard),
            name,
            "{name}: the scratch guard must branch to its OWN label"
        );
        assert_eq!(
            op(guard - 1),
            "cmp_imm",
            "{name}: the scratch guard must be preceded by a compare"
        );
        assert_eq!(
            instructions[guard - 1]["rhs"].as_str(),
            Some("0"),
            "{name}: the scratch guard must compare the pointer against 0"
        );
        guarded += 1;
    }
    guarded
}

/// Assert `package`'s runtime helpers are exactly `expected`, counts included.
fn assert_package(package: &str, expected: &[(&str, Counts)]) {
    assert_package_for(package, TARGET, expected);
}

/// [`assert_package`] against one named backend target.
fn assert_package_for(package: &str, target: &str, expected: &[(&str, Counts)]) {
    // plan-188-D: at `-O1` identical code folding removes a helper whose code
    // equals another's (`fs::open` and its sibling, an audio close pair, the TLS
    // `localAddress` twins), so the classified SET is read at `-O0`, which never
    // folds, and each helper's counts at `-O1` (the shipped code), falling back
    // to `-O0` only for a helper folded away there - its code is the survivor's.
    let shipped = helper_counts(&cover_plan(package, target, "1"), package);
    let unfolded = helper_counts(&cover_plan(package, target, "0"), package);
    let actual: BTreeMap<String, Counts> = unfolded
        .iter()
        .map(|(symbol, counts)| (symbol.clone(), *shipped.get(symbol).unwrap_or(counts)))
        .collect();
    assert!(
        shipped.keys().all(|symbol| unfolded.contains_key(symbol)),
        "`{package}` has a helper at -O1 that -O0 does not emit: {:?}",
        shipped
            .keys()
            .filter(|s| !unfolded.contains_key(*s))
            .collect::<Vec<_>>()
    );
    let expected: BTreeMap<String, Counts> = expected
        .iter()
        .map(|(symbol, counts)| ((*symbol).to_string(), *counts))
        .collect();
    assert_eq!(
        actual.keys().collect::<Vec<_>>(),
        expected.keys().collect::<Vec<_>>(),
        "the set of `{package}` runtime helpers changed for `{target}`. Every new \
         one must be \
         classified here: does it copy a `String` argument into an arena block for \
         the host call, and if so does it release that block at its `done` \
         (bug-574)? Inheriting the answer is how the whole family leaked."
    );
    for (symbol, counts) in &expected {
        assert_eq!(
            actual.get(symbol),
            Some(counts),
            "{symbol}: (arena_alloc, arena_free, guarded scratch release) counts \
             changed. A NEW allocation with no matching free is bug-574 again — \
             marshalling scratch nothing on the caller side can see. A new FREE \
             with no guard, or one covering the block the helper RETURNS, is a \
             use-after-free"
        );
    }
}

/// `fs` is the family the report measured: `fs::exists` leaked ~65 B per call for
/// a 10-character path and ~1 819 B for a 415-character one.
///
/// The rows that are NOT `(n, n, n)` are the interesting ones, and each is a
/// deliberate answer:
///
/// * `openFile`/`open`/`openFileNoFollow`/`createTempFile` allocate the path
///   scratch AND the `File` record they hand back — one free.
/// * `currentDirectory`/`tempDirectory` allocate the scratch (or the `getcwd`
///   buffer) AND the `String` result — one free.
/// * `listDirectory` allocates the path scratch AND the `List` result, and has TWO
///   guarded frees: the scratch, and the List on the one path that does not return
///   it — the directory vanishing between the two scans, after the List was sized
///   (bug-696). That free's pointer is null on every path that returns the List.
/// * `readText` and `canonicalPath` marshal NOTHING: plan-146-F replaced their
///   `len + 1` path copy with a pointer into the argument block's own bytes at
///   `+8`, which already end in a NUL (`borrow_cstring`, `os/gen_shared.rs`; the
///   interior-NUL rejection survives as the read-only `emit_cstring_nul_scan`).
///   `readText` therefore allocates only its result `String` (no free);
///   `canonicalPath` the PATH_MAX `realpath` buffer and the result — one free.
///   A borrowed argument is the caller's block: freeing it would be the
///   use-after-free this test exists to catch, so a `1` here would be the bug.
/// * `openWithin` allocates the root C-string, the PATH_MAX join buffer, and the
///   `File` record — two frees.
/// * `readBytes` allocates the path scratch and an INTERNAL `File` record it only
///   uses to call `readAllBytes` through — both are scratch, both freed.
/// * `readLine` has five allocations (the lazily-created per-`File` read buffer,
///   which the `File` owns; the line accumulator; up to two accumulator regrows;
///   the result `String`) and three frees: the accumulator's guarded release plus
///   the two regrow paths handing back the block they just drained.
/// * `readAll`/`writeAll`/`writeAllBytes`/`path_join` take a `File` or a
///   `List OF String` — no `String` argument to marshal, one result block.
/// * `readText`, `readAll` and `readAllBytes` (bug-1604) carry a second path, the
///   read-to-end-of-input loop for a `/proc` or `/sys` file whose measured length
///   is only a hint (`fs/gen_read_write/read_to_eof.rs`): its first block, each
///   doubling and the exact final block are allocations of the RESULT, and every
///   free is of a block that loop itself allocated and replaced (the sized block
///   it grew from, a grown block it copied out of, or what it holds on an error
///   exit) — never the block it returns, never a caller's argument. So these
///   three read `(4, 5, 0)`: more sites than before, no scratch, nothing guarded.
/// * `path_class` (bug-701, the failure-path classifier) copies the path it is
///   asked about into one scratch block so it can cut it at each separator, and
///   frees it before returning — unguarded, because the only route that skips the
///   allocation (its failure) returns straight away and never reaches the free.
const FS_HELPERS: &[(&str, Counts)] = &[
    ("_mfb_rt_fs_file_drain", (0, 0, 0)),
    ("_mfb_rt_fs_fs_appendBytes", (1, 1, 1)),
    ("_mfb_rt_fs_fs_appendText", (1, 1, 1)),
    ("_mfb_rt_fs_fs_canonicalPath", (2, 1, 1)),
    ("_mfb_rt_fs_fs_close", (0, 0, 0)),
    ("_mfb_rt_fs_fs_createDirectories", (1, 1, 1)),
    ("_mfb_rt_fs_fs_createDirectory", (1, 1, 1)),
    ("_mfb_rt_fs_fs_createTempFile", (2, 1, 1)),
    ("_mfb_rt_fs_fs_currentDirectory", (2, 1, 1)),
    ("_mfb_rt_fs_fs_deleteDirectory", (1, 1, 1)),
    ("_mfb_rt_fs_fs_deleteFile", (1, 1, 1)),
    ("_mfb_rt_fs_fs_directoryExists", (1, 1, 1)),
    ("_mfb_rt_fs_fs_eof", (0, 0, 0)),
    ("_mfb_rt_fs_fs_exists", (1, 1, 1)),
    ("_mfb_rt_fs_fs_fileExists", (1, 1, 1)),
    ("_mfb_rt_fs_fs_flush", (0, 0, 0)),
    ("_mfb_rt_fs_fs_isBuffered", (0, 0, 0)),
    ("_mfb_rt_fs_fs_isWithin", (4, 4, 4)),
    ("_mfb_rt_fs_fs_listDirectory", (2, 2, 2)),
    ("_mfb_rt_fs_fs_open", (2, 1, 1)),
    ("_mfb_rt_fs_fs_openFile", (2, 1, 1)),
    ("_mfb_rt_fs_fs_openFileNoFollow", (2, 1, 1)),
    ("_mfb_rt_fs_fs_openWithin", (3, 2, 2)),
    ("_mfb_rt_fs_fs_readAll", (4, 5, 0)),
    ("_mfb_rt_fs_fs_readAllBytes", (4, 5, 0)),
    ("_mfb_rt_fs_fs_readBytes", (2, 2, 2)),
    // bug-809: one allocation per line instead of three (4 allocs, frees unchanged).
    ("_mfb_rt_fs_fs_readLine", (4, 3, 1)),
    ("_mfb_rt_fs_fs_readText", (4, 5, 0)),
    ("_mfb_rt_fs_fs_setBuffered", (0, 0, 0)),
    ("_mfb_rt_fs_fs_setCurrentDirectory", (1, 1, 1)),
    ("_mfb_rt_fs_fs_tempDirectory", (2, 1, 1)),
    ("_mfb_rt_fs_fs_writeAll", (1, 0, 0)),
    ("_mfb_rt_fs_fs_writeAllBytes", (1, 0, 0)),
    ("_mfb_rt_fs_fs_writeBytes", (1, 1, 1)),
    ("_mfb_rt_fs_fs_writeBytesAtomic", (3, 3, 3)),
    ("_mfb_rt_fs_fs_writeText", (1, 1, 1)),
    ("_mfb_rt_fs_fs_writeTextAtomic", (3, 3, 3)),
    ("_mfb_rt_fs_path_class", (1, 1, 0)),
    ("_mfb_rt_fs_path_join", (1, 0, 0)),
];

/// `os`'s environment family marshals NOTHING since plan-146-F (finding F4): the
/// shared `marshal_cstring` became `borrow_cstring` (`os/gen_shared.rs`), which
/// hands the host a pointer to the argument `String` block's own bytes at `+8` —
/// already NUL-terminated (`mfb spec` `03_heap-values.md`) — instead of a
/// `len + 1` arena copy. So `setEnv` (which marshalled TWO arguments), `unsetEnv`
/// and `hasEnv` are flat `(0, 0, 0)`: they allocate nothing at all, and their
/// `ErrOutOfMemory` tails went with the copies. `getEnv` allocates only the
/// result `String` built from `getenv`'s answer; `getEnvOr` that plus the
/// fallback copy. None of the four frees anything: the borrowed block belongs to
/// the caller, and freeing it would be the use-after-free this test guards.
/// The rest of the package takes no `String` argument and
/// allocates only its result: `args`, `environ`, `hostName`, `userName`,
/// `executablePath`, `name`, `arch`, `appResourcePath`. `os::arch()` being flat is
/// the report's own contrast row.
///
/// The plan-157 user-path family reads its `relative` argument in place (no
/// copy) and allocates only the `String` it returns, once per join site in
/// `gen_host_paths.rs`. On this POSIX target `appDataPath`/`appCachePath` join
/// either `$XDG_*_HOME` or `$HOME/<dir>` and `userDocumentsPath` either the
/// documents directory or its `$HOME` fallback — two exclusive sites each, one
/// result — while `userHomePath` has the one `$HOME` site. None frees anything:
/// the block is the result.
const OS_HELPERS: &[(&str, Counts)] = &[
    ("_mfb_rt_os_os_arch", (1, 0, 0)),
    ("_mfb_rt_os_os_args", (1, 0, 0)),
    ("_mfb_rt_os_os_cpuCount", (0, 0, 0)),
    ("_mfb_rt_os_os_environ", (1, 0, 0)),
    ("_mfb_rt_os_os_executablePath", (1, 0, 0)),
    ("_mfb_rt_os_os_getEnv", (1, 0, 0)),
    ("_mfb_rt_os_os_getEnvOr", (2, 0, 0)),
    ("_mfb_rt_os_os_hasEnv", (0, 0, 0)),
    ("_mfb_rt_os_os_hostName", (1, 0, 0)),
    ("_mfb_rt_os_os_name", (1, 0, 0)),
    ("_mfb_rt_os_os_pid", (0, 0, 0)),
    ("_mfb_rt_os_os_appResourcePath", (1, 0, 0)),
    ("_mfb_rt_os_os_appDataPath", (2, 0, 0)),
    ("_mfb_rt_os_os_appCachePath", (2, 0, 0)),
    ("_mfb_rt_os_os_userHomePath", (1, 0, 0)),
    ("_mfb_rt_os_os_userDocumentsPath", (2, 0, 0)),
    ("_mfb_rt_os_os_setEnv", (0, 0, 0)),
    ("_mfb_rt_os_os_unsetEnv", (0, 0, 0)),
    ("_mfb_rt_os_os_userName", (1, 0, 0)),
];

/// `net`'s three resolvers each marshal the host name for `getaddrinfo`; the rest
/// of their allocations build the `List OF net::Address` / `net::PingResult` they
/// return.
///
/// bug-599 / plan-132: every `net::Address` is the flat record image, built by
/// `emit_address_from_sockaddr` through the record marshaller. The builder
/// allocates three blocks — the 64-byte `inet_ntop` buffer, a scratch host `String`
/// and the record — and frees the first two inline: UNGUARDED, sound without a null
/// guard because each is reached only past both allocations (`alloc_fail` branches
/// away first), never from `done`.
///
/// `lookup` adds a `(pointer, size)` pair array and the list, and
/// `emit_build_record_list` frees each element block (one free site, inside its
/// loop) and the pair array: 6 allocations, 4 unguarded frees plus the host
/// C-string. `ping`/`pingAddr` inline the built `Address` into the `PingResult`
/// and free it — 3 unguarded — and plan-132 C8 releases the echo packet and the
/// receive buffer at `done` with the host C-string: 3 guarded. The list, the result
/// and everything inlined into them stay allocated.
const NET_HELPERS: &[(&str, Counts)] = &[
    ("_mfb_rt_net_net_lookup", (6, 5, 1)),
    ("_mfb_rt_net_net_ping", (7, 6, 3)),
    ("_mfb_rt_net_net_pingAddr", (7, 6, 3)),
];

/// `tcp::connect`/`connectAddr`/`listen` all route through the shared endpoint
/// helper and marshal their host; `accept`, `read`, `localAddress`,
/// `remoteAddress` and `pollList` take no `String` argument. `pollList`'s five
/// frees are its own poll-array bookkeeping: the three exits that predate this change,
/// plus bug-1130's closed and moved element exits, which free the array before raising.
/// `localAddress`/`remoteAddress` are the address builder's 3 allocations and its 2
/// inline frees (see `NET_HELPERS`).
const TCP_HELPERS: &[(&str, Counts)] = &[
    ("_mfb_rt_tcp_tcp_accept", (1, 0, 0)),
    ("_mfb_rt_tcp_tcp_close", (0, 0, 0)),
    ("_mfb_rt_tcp_tcp_connect", (2, 1, 1)),
    ("_mfb_rt_tcp_tcp_connectAddr", (2, 1, 1)),
    ("_mfb_rt_tcp_tcp_listen", (2, 1, 1)),
    ("_mfb_rt_tcp_tcp_localAddress", (3, 2, 0)),
    ("_mfb_rt_tcp_tcp_poll", (0, 0, 0)),
    ("_mfb_rt_tcp_tcp_pollList", (1, 5, 0)),
    ("_mfb_rt_tcp_tcp_read", (2, 5, 0)),
    ("_mfb_rt_tcp_tcp_remoteAddress", (3, 2, 0)),
    ("_mfb_rt_tcp_tcp_setReadTimeout", (0, 0, 0)),
    ("_mfb_rt_tcp_tcp_setWriteTimeout", (0, 0, 0)),
    ("_mfb_rt_tcp_tcp_write", (0, 0, 0)),
    ("_mfb_rt_tcp_tcp_writeText", (0, 0, 0)),
];

/// `udp::bind` marshals its bind host; `send`/`sendText` marshal the destination
/// host out of the `net::Address` they are handed. `localAddress` is the address
/// builder's 3 allocations and 2 inline frees (see `NET_HELPERS`). `receive`
/// (plan-132, C8) allocates its `recvfrom` buffer, the address builder's three
/// blocks, the byte list and the `Datagram`; it frees the builder's two scratch
/// blocks, then the `Address` and the byte list once the `Datagram` holds copies of
/// both, and releases the receive buffer guarded at `done` — every exit, including
/// the timeout a polling receive ends on.
const UDP_HELPERS: &[(&str, Counts)] = &[
    ("_mfb_rt_udp_udp_bind", (2, 1, 1)),
    ("_mfb_rt_udp_udp_close", (0, 0, 0)),
    ("_mfb_rt_udp_udp_localAddress", (3, 2, 0)),
    ("_mfb_rt_udp_udp_poll", (0, 0, 0)),
    ("_mfb_rt_udp_udp_pollList", (1, 5, 0)),
    ("_mfb_rt_udp_udp_receive", (6, 5, 1)),
    ("_mfb_rt_udp_udp_send", (1, 1, 1)),
    ("_mfb_rt_udp_udp_sendText", (1, 1, 1)),
    ("_mfb_rt_udp_udp_setReadTimeout", (0, 0, 0)),
    ("_mfb_rt_udp_udp_setWriteTimeout", (0, 0, 0)),
];

#[test]
fn every_fs_helper_releases_the_path_it_marshalled() {
    assert_package("fs", FS_HELPERS);
}

#[test]
fn every_os_helper_releases_the_name_it_marshalled() {
    assert_package("os", OS_HELPERS);
}

#[test]
fn every_net_helper_releases_the_host_it_marshalled() {
    assert_package("net", NET_HELPERS);
}

#[test]
fn every_tcp_helper_releases_the_host_it_marshalled() {
    assert_package("tcp", TCP_HELPERS);
}

#[test]
fn every_udp_helper_releases_the_host_it_marshalled() {
    assert_package("udp", UDP_HELPERS);
}

/// `tls` has its OWN marshaller (`builtins/tls/gen_shared.rs::emit_cstring`,
/// distinct from the `os/socket/shared/` one the tables above go through), and
/// three mutually exclusive backends behind it. bug-575 converted its twelve call
/// sites; these three tables are the per-backend result.
///
/// Only ONE of the three can ever be exercised at runtime on a given host, which
/// is exactly why they are pinned as cross-built codegen: the RSS case in
/// `tests/runtime/rt_scope_drop_leaks.rs` was measured against the OpenSSL and
/// Network.framework backends and cannot reach Schannel at all.
///
/// OpenSSL (`gen_openssl/`). `connect`/`connectAddr` marshal the host for
/// `getaddrinfo` and the SNI/validation name for `SSL_set1_host` — two scratch
/// blocks; the `snihost` and `sni` arms are the two exclusive halves of one choice
/// writing one slot, so they share the second. Their other two allocations are the
/// `Socket` record and its result envelope. `listen` marshals the host and the
/// certificate path — two (bug-864: the key is no longer a path the helper opens; it
/// arrives as a byte list, so `listenKey` is 3/2/2 where `listen` was 4/3/3). `accept`, `read`, `localAddress`,
/// `localAddressListener` allocate only results.
const TLS_HELPERS_OPENSSL: &[(&str, Counts)] = &[
    ("_mfb_rt_tls_tls_accept", (1, 0, 0)),
    ("_mfb_rt_tls_tls_close", (0, 0, 0)),
    ("_mfb_rt_tls_tls_closeListener", (0, 0, 0)),
    ("_mfb_rt_tls_tls_connect", (4, 2, 2)),
    ("_mfb_rt_tls_tls_connectAddr", (4, 2, 2)),
    ("_mfb_rt_tls_tls_listenKey", (3, 2, 2)),
    ("_mfb_rt_tls_tls_localAddress", (3, 2, 0)),
    ("_mfb_rt_tls_tls_localAddressListener", (3, 2, 0)),
    ("_mfb_rt_tls_tls_poll", (0, 0, 0)),
    ("_mfb_rt_tls_tls_pollList", (0, 0, 0)),
    ("_mfb_rt_tls_tls_read", (2, 6, 0)),
    ("_mfb_rt_tls_tls_write", (0, 0, 0)),
    ("_mfb_rt_tls_tls_writeText", (0, 0, 0)),
];

/// Network.framework (`gen_macos/`). The same two scratch blocks on
/// `connect`/`connectAddr` — the host `nw_endpoint_create_host` reads and the SNI
/// copy `sec_protocol_options_set_tls_server_name` reads. `listen` reads both PEM
/// files through the SHARED `emit_read_whole_file` sub-emitter, which has no `ret`
/// of its own: its scratch is declared by `lower_tls_listen_macos` and threaded
/// in, once per call, because both calls stage through the same `PATHCSTR` slot.
/// `listen`'s other four allocations are the two PEM buffers, the listener context
/// and the `Listener` record. The unguarded frees on `close`/`read` release the
/// per-connection state block and the read buffer, which are owned, not scratch.
///
/// **`listen` is 7/2/2, not 7/3/3, and that is the interesting row.** It marshals
/// THREE C-strings and releases two: the host copy is not scratch on this backend.
/// `tls::listen` parks it in the `Listener` record at `REC_LHOST`, and
/// `tls::localAddress(listener)` reads it back for the listener's whole life,
/// because `nw_listener_get_port` answers the port and Network.framework answers
/// no address at all (bug-465). A third release here is a use-after-free, and it
/// reads back as an empty host with the port intact —
/// `tls_local_address_reports_the_port_a_listener_bound_to` in
/// `tests/net/rt_tls_listener_local_address.rs` is the test that catches it, and
/// the bind-all spelling does NOT: that path parks a rodata pointer.
///
/// **bug-885: `listen` grew to 7/4/2.** A non-empty `host` is now resolved with
/// `getaddrinfo`/`inet_ntop` (under an AF_INET hint, exactly as `tcp::listen`
/// resolves it) before `nw_endpoint_create_host`, instead of handing
/// Network.framework a raw, unvalidated string — which used to silently bind
/// the wildcard address on an OS-chosen port for any non-numeric host. That is
/// ONE new allocation (`RESOLVEDCSTR`, the 64-byte `inet_ntop` output buffer)
/// and TWO new frees of it: one after `nw_endpoint_create_host` has read it
/// (success or failure of that call — it has read `BINDHOSTCSTR` by then
/// either way), guarded non-NULL (label `..._resolved_buf_freed`, since the
/// empty-host/numeric-literal paths never allocate it); and one on the
/// `inet_ntop`-failure exit (label `..._inet_ntop_fail_buf_freed`), also
/// guarded non-NULL for defence in depth even though that exit is reached
/// only after the allocation already ran. `RESOLVEDCSTR` is never the block
/// `listen` returns — it is read once by `nw_endpoint_create_host`, which
/// copies it into its OWN representation, and `REC_LHOST` (what
/// `tls::localAddress` reports) stores the ORIGINAL `HOSTCSTR`, not this
/// buffer. The guarded-scratch-release count stays 2 (unchanged): neither new
/// free uses the `HelperScratch`/`_scratch_kept_N` convention
/// `guarded_scratch_releases` specifically counts (that convention is for
/// `cert_scratch`/`key_scratch`); it is a hand-written compare+branch guard
/// with a different label, verified by direct inspection of the emitted
/// `.ncode` rather than by this test's label-matching.
///
/// **bug-984: `listen` is 8/7/5 and `closeListener` 0/1/0.** The 7/4/2 row pinned
/// a leak: the two PEM buffers and the host block were allocated by `listen` and
/// freed by nothing (`--debug`: `tls::listen` + `tls::close` left `live_bytes`
/// 2,848 higher each cycle, `tcp` flat). `CFDataCreate` copies the bytes it is
/// handed, so both PEM buffers are scratch and join the guarded release at `done`
/// (+2 frees, +2 guarded). The host block is still the `Listener`'s, exactly as
/// the 7/2/2 paragraph says, and it is still never released while the listener can
/// be asked for its address: `listen` releases it at `done` only on the exits that
/// built no listener (the success path nulls the scratch pointer as the record
/// takes the block: +1 free, +1 guarded), and `closeListener` frees the one the
/// record holds (0/0/0 -> 0/1/0), after which `tls::localAddress` refuses the
/// closed record before it loads the word. The eighth allocation is the bind-all
/// path's arena copy of `"0.0.0.0"`, so the record's word is always a block its
/// close can free. `tls_local_address_reports_the_port_a_listener_bound_to` still
/// guards the use-after-free the 7/2/2 paragraph describes.
const TLS_HELPERS_NETWORK_FRAMEWORK: &[(&str, Counts)] = &[
    // bug-623 D: the connection and listener ctx blocks moved from the arena to the C
    // heap (`gen_macos::emit_ctx_calloc` / `emit_ctx_free`), so accept, connect and
    // listen each allocate one fewer arena block and close / closeListener /
    // connect's failure exit free one fewer. No guarded scratch release changed.
    ("_mfb_rt_tls_tls_accept", (1, 0, 0)),
    ("_mfb_rt_tls_tls_close", (0, 1, 0)),
    // bug-984: frees the bound-host block the record owns.
    ("_mfb_rt_tls_tls_closeListener", (0, 1, 0)),
    ("_mfb_rt_tls_tls_connect", (3, 2, 2)),
    ("_mfb_rt_tls_tls_connectAddr", (3, 2, 2)),
    // bug-885: +1 alloc (RESOLVEDCSTR), +2 frees of it (both guarded non-NULL,
    // neither using the counted _scratch_kept_N convention) -- see the comment
    // above the table.
    // bug-984: +1 alloc (the bind-all host copy), +3 guarded scratch releases
    // (both PEM buffers, and the host block on the exits that built no listener).
    // bug-864: -2 allocs, -2 guarded releases: the key path C string and the key
    // PEM buffer are gone (the key arrives as a byte list; `listen` -> `listenKey`).
    ("_mfb_rt_tls_tls_listenKey", (6, 5, 3)),
    ("_mfb_rt_tls_tls_localAddress", (3, 2, 0)),
    // plan-132: `emit_address_from_host_and_port` allocates the scratch host
    // `String` and the record, and frees the scratch once the record holds it.
    ("_mfb_rt_tls_tls_localAddressListener", (2, 1, 0)),
    ("_mfb_rt_tls_tls_poll", (1, 0, 0)),
    ("_mfb_rt_tls_tls_pollList", (0, 0, 0)),
    ("_mfb_rt_tls_tls_read", (2, 1, 0)),
    ("_mfb_rt_tls_tls_write", (0, 0, 0)),
    ("_mfb_rt_tls_tls_writeText", (0, 0, 0)),
];

/// Schannel (`gen_schannel*.rs`). The host `getaddrinfo` reads is each helper's
/// scratch. `connect`/`connectAddr` marshal it inside the shared `socket_connect`
/// sub-emitter, whose `fail` exit is the caller's — so `lower_tls_connect` declares
/// the scratch and releases it at its own `done`. The Windows serverName is
/// marshalled WIDE, not through `emit_cstring`, and `connect` frees it itself.
const TLS_HELPERS_SCHANNEL: &[(&str, Counts)] = &[
    ("_mfb_rt_tls_tls_accept", (2, 0, 0)),
    ("_mfb_rt_tls_tls_close", (0, 1, 0)),
    ("_mfb_rt_tls_tls_closeListener", (0, 1, 0)),
    // bug-623 C: the 64 KiB wide server-name buffer is freed after its last use on
    // success, and each failure exit (`fail`, `alloc_fail`) frees it, STATE and the
    // record after releasing the SSPI handles and the socket: 1 + 3 + 3 frees.
    ("_mfb_rt_tls_tls_connect", (5, 8, 1)),
    ("_mfb_rt_tls_tls_connectAddr", (5, 8, 1)),
    // bug-864: -3 allocs (the key path's wide copy, its PEM buffer and its DER
    // buffer): the key arrives as a byte list (`listen` -> `listenKey`).
    // bug-1150: the six allocations are the host C string, the certificate path's
    // wide copy, its PEM buffer, its DER buffer, the WORK block and the record. The
    // first five are scratch released (guarded) at `done`; the WORK block's scratch
    // pointer is nulled once the record owns it, so only a failed listen frees it.
    ("_mfb_rt_tls_tls_listenKey", (6, 5, 5)),
    ("_mfb_rt_tls_tls_localAddress", (3, 2, 0)),
    ("_mfb_rt_tls_tls_localAddressListener", (3, 2, 0)),
    ("_mfb_rt_tls_tls_poll", (0, 0, 0)),
    ("_mfb_rt_tls_tls_pollList", (0, 0, 0)),
    ("_mfb_rt_tls_tls_read", (2, 2, 0)),
    // bug-564: the one allocation is the per-write send buffer. `(1, 0, 0)` pinned
    // its leak (~16 KiB per write; 20000 writes peaked at 400 MB on box 2230, 9 MB
    // fixed). It is now released, null-guarded like `tls_read`'s buffers
    // (`emit_free_buffer_guarded`), on success and on each exit reached after the
    // allocation (peer closed, timeout, send failure): 4 frees.
    ("_mfb_rt_tls_tls_write", (1, 4, 0)),
    ("_mfb_rt_tls_tls_writeText", (1, 4, 0)),
];

/// `audio` on its three backends — Core Audio, ALSA and WASAPI each have their own
/// device enumerator. No host running this suite has an audio device, so these
/// cross-built counts are the device builders' standing proof (plan-132 Phase 2).
///
/// `devices` builds every `audio::AudioDevice` through the record marshaller: per
/// call it allocates the `(pointer, size)` pair array, the scratch `id` and `name`
/// `String`s, the record and the list — 5 allocation sites — and frees `name` and
/// `id` once the record holds them, each element block once the list holds it, and
/// the pair array: 4 free sites. Before plan-132 it was `(3, 0, 0)` everywhere — the
/// list and the two `String`s the list's records pointed at. The other members did
/// not move; `openInputDevice`/`openOutputDevice` only rebased their `id` read.
///
/// plan-158-B: a failed open used to leak the handle record it had allocated. Every
/// open failure tail now runs `emit_open_cleanup`, which frees it, and an open has
/// two such tails on Core Audio (the status tail and the static one): `(1, 2, 0)`.
/// The frees are unguarded because both tails are reached only after the record's
/// allocation, and neither hands the record back.
const AUDIO_HELPERS_MACOS: &[(&str, Counts)] = &[
    ("_mfb_rt_audio_audio_available", (0, 0, 0)),
    ("_mfb_rt_audio_audio_closeInput", (0, 0, 0)),
    ("_mfb_rt_audio_audio_closeOutput", (0, 0, 0)),
    ("_mfb_rt_audio_audio_devices", (5, 4, 0)),
    ("_mfb_rt_audio_audio_openInput", (1, 2, 0)),
    ("_mfb_rt_audio_audio_openInputDevice", (1, 2, 0)),
    ("_mfb_rt_audio_audio_openOutput", (1, 2, 0)),
    ("_mfb_rt_audio_audio_openOutputDevice", (1, 2, 0)),
    ("_mfb_rt_audio_audio_poll", (0, 0, 0)),
    ("_mfb_rt_audio_audio_pollTimeout", (0, 0, 0)),
    ("_mfb_rt_audio_audio_read", (2, 1, 0)),
    ("_mfb_rt_audio_audio_readTimeout", (2, 1, 0)),
    ("_mfb_rt_audio_audio_write", (0, 0, 0)),
    ("_mfb_rt_audio_audio_xruns", (0, 0, 0)),
    ("_mfb_rt_audio_input_callback", (0, 0, 0)),
    ("_mfb_rt_audio_output_callback", (0, 0, 0)),
];

/// ALSA (`gen_alsa_*`). `devices` as described on `AUDIO_HELPERS_MACOS`.
// plan-158-B: ALSA's open has three failure tails (unavailable, the static device
// failure, and the status tail), each freeing the handle record: `(1, 3, 0)`.
const AUDIO_HELPERS_ALSA: &[(&str, Counts)] = &[
    ("_mfb_rt_audio_audio_available", (0, 0, 0)),
    ("_mfb_rt_audio_audio_closeInput", (0, 0, 0)),
    ("_mfb_rt_audio_audio_closeOutput", (0, 0, 0)),
    ("_mfb_rt_audio_audio_devices", (5, 4, 0)),
    ("_mfb_rt_audio_audio_openInput", (1, 3, 0)),
    ("_mfb_rt_audio_audio_openInputDevice", (1, 3, 0)),
    ("_mfb_rt_audio_audio_openOutput", (1, 3, 0)),
    ("_mfb_rt_audio_audio_openOutputDevice", (1, 3, 0)),
    ("_mfb_rt_audio_audio_poll", (0, 0, 0)),
    ("_mfb_rt_audio_audio_pollTimeout", (0, 0, 0)),
    ("_mfb_rt_audio_audio_read", (1, 0, 0)),
    ("_mfb_rt_audio_audio_readTimeout", (2, 1, 0)),
    ("_mfb_rt_audio_audio_write", (0, 0, 0)),
    ("_mfb_rt_audio_audio_xruns", (0, 0, 0)),
];

/// WASAPI (`gen_windows_*`). `devices` as described on `AUDIO_HELPERS_MACOS`; a
/// device whose friendly name falls back to its id frees that one block once, so
/// the free-site count does not change with the fallback.
///
/// plan-158-A/-C: an open allocates the handle, the STATE block and one carry buffer
/// (capture's tail stash, or an EXCLUSIVE output's render carry): 3 allocation
/// sites for either direction. Its three failure tails (unavailable, device status,
/// a failed carry allocation) each free the carry (null-guarded inside
/// `emit_free_wasapi_state`), the STATE and the handle: 9 free sites, all reached
/// only after the handle and STATE exist and none returning the handle. `close`
/// frees the carry and the STATE the open allocated: `(0, 2, 0)`.
const AUDIO_HELPERS_WASAPI: &[(&str, Counts)] = &[
    ("_mfb_rt_audio_audio_available", (0, 0, 0)),
    ("_mfb_rt_audio_audio_closeInput", (0, 2, 0)),
    ("_mfb_rt_audio_audio_closeOutput", (0, 2, 0)),
    ("_mfb_rt_audio_audio_devices", (5, 4, 0)),
    ("_mfb_rt_audio_audio_openInput", (3, 9, 0)),
    ("_mfb_rt_audio_audio_openInputDevice", (3, 9, 0)),
    ("_mfb_rt_audio_audio_openOutput", (3, 9, 0)),
    ("_mfb_rt_audio_audio_openOutputDevice", (3, 9, 0)),
    ("_mfb_rt_audio_audio_poll", (0, 0, 0)),
    ("_mfb_rt_audio_audio_pollTimeout", (0, 0, 0)),
    ("_mfb_rt_audio_audio_read", (1, 0, 0)),
    ("_mfb_rt_audio_audio_readTimeout", (2, 1, 0)),
    ("_mfb_rt_audio_audio_write", (0, 0, 0)),
    ("_mfb_rt_audio_audio_xruns", (0, 0, 0)),
];

#[test]
fn every_core_audio_helper_frees_its_device_scratch() {
    assert_package_for("audio", TARGET_MACOS, AUDIO_HELPERS_MACOS);
}

#[test]
fn every_alsa_audio_helper_frees_its_device_scratch() {
    assert_package_for("audio", TARGET, AUDIO_HELPERS_ALSA);
}

#[test]
fn every_wasapi_audio_helper_frees_its_device_scratch() {
    assert_package_for("audio", TARGET_WINDOWS, AUDIO_HELPERS_WASAPI);
}

#[test]
fn every_openssl_tls_helper_releases_what_it_marshalled() {
    assert_package_for("tls", TARGET, TLS_HELPERS_OPENSSL);
}

#[test]
fn every_network_framework_tls_helper_releases_what_it_marshalled() {
    assert_package_for("tls", TARGET_MACOS, TLS_HELPERS_NETWORK_FRAMEWORK);
}

#[test]
fn every_schannel_tls_helper_releases_what_it_marshalled() {
    assert_package_for("tls", TARGET_WINDOWS, TLS_HELPERS_SCHANNEL);
}

/// bug-575 converted the second marshaller, so there is no residue left to pin —
/// but there are still exactly twelve `emit_cstring` call sites, and each one must
/// be handed a DECLARED `HelperScratch`, named `*_scratch*`. That is the weaker
/// half of the contract on purpose: whether the block is released, or transferred
/// to a resource that outlives the helper (`lower_tls_listen_macos`'s
/// `host_scratch_the_listener_owns`), is a decision made at the declaration and
/// asserted by the per-backend tables above. What this test catches is the
/// decision never being made: a thirteenth site, or one that goes back to
/// allocating a block nothing names. The tables would catch that only if its
/// helper is one the `codegen_cover` fixture reaches.
#[test]
fn every_tls_marshalling_site_is_handed_a_scratch() {
    let tls = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/codegen/builtins/tls");
    // bug-2583: `tls` marshals through `net`'s one `emit_cstring`, not a copy of its own.
    let marshaller = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/codegen/os/socket/shared/mod.rs"),
    )
    .expect("read os/socket/shared/mod.rs");
    assert!(
        marshaller.contains("scratch: &HelperScratch,"),
        "the marshaller `tls` shares with `net` no longer takes the scratch it allocates; every \
         `tls::connect`/`tls::listen` would leak its host name again (bug-575)"
    );
    let mut sites = Vec::new();
    for entry in walk(&tls) {
        let text = std::fs::read_to_string(&entry).expect("read tls source");
        let lines: Vec<&str> = text.lines().collect();
        for (index, line) in lines.iter().enumerate() {
            if !line.contains("emit_cstring(") || line.contains("fn emit_cstring(") {
                continue;
            }
            // The scratch is the seventh argument (bug-2583 added `done`), so it is inside
            // the call's first ten lines at every site (the widest spells the call over ten).
            let window = lines[index..(index + 10).min(lines.len())].join("\n");
            sites.push((entry.clone(), index + 1, window.contains("scratch")));
        }
    }
    // bug-864: 12 -> 11, the OpenSSL listener's key-path site is gone.
    assert_eq!(
        sites.len(),
        11,
        "the number of `tls` C-string marshalling sites changed. A NEW one is a new \
         leak unless it is handed a `HelperScratch` whose owner the enclosing helper \
         decides, and its helper's row in the three tables above must move (bug-575)"
    );
    for (file, line, threaded) in &sites {
        assert!(
            threaded,
            "{}:{line}: this `emit_cstring` site is not handed a `*_scratch*` — so \
             nothing names the block it allocates and nobody decided who owns it \
             (bug-575)",
            file.display()
        );
    }
}

fn walk(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(root).expect("read source directory") {
        let entry = entry.expect("source entry");
        if entry.file_type().expect("file type").is_dir() {
            out.extend(walk(&entry.path()));
        } else if entry.path().extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(entry.path());
        }
    }
    out
}
