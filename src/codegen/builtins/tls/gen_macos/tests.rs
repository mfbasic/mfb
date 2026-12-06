// Regression guard for bug-52: on macOS, `tls::read`'s encoding-error
// exit must release the mapped `dispatch_data` (MAPPED) and the retained nw
// content object (CTX_CONTENT) before failing, exactly as the success exit
// does. Before the fix that exit jumped straight to `emit_fail`, so every
// invalid-UTF-8 read leaked one map + one content object — a peer-controlled
// (remote) memory-exhaustion DoS. Runtime proof lives in the fix's leak
// measurement (`leaks` shows the per-read `dispatch_data_t` leak drop to 0);
// this test pins the codegen so the releases cannot silently regress.
// --- codegen tier imports (migration) ---
use super::*;
use crate::arch::ops::CodeOp;
use crate::codegen::engine::mir;
use crate::target::shared::abi;
use std::collections::HashMap;
struct TlsReadTestPlatform;

#[rustfmt::skip]
impl CodegenPlatform for TlsReadTestPlatform {
    fn target(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::target") }
    fn arch(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::arch") }
    fn backend(&self) -> &'static dyn crate::codegen::engine::mir::Backend { &crate::arch::aarch64::backend::AARCH64_BACKEND }
    fn emit_stack_limit(&self, _from: &str, _pi: &HashMap<String, String>, _stack: crate::codegen::engine::types::ThreadStack, _i: &mut Vec<CodeInstruction>, _r: &mut Vec<CodeRelocation>) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_stack_limit") }
    fn emit_apply_raw_mode(&self, _b: crate::target::shared::abi::Reg, _o: usize, _m: usize, _de: bool, _dc: bool, _s: [crate::target::shared::abi::Reg; 2], _i: &mut Vec<CodeInstruction>) { unimplemented!("TlsReadTestPlatform::emit_apply_raw_mode") }
    fn emit_program_exit(
    &self,
    _from: &str,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_program_exit") }
    fn emit_write(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_write") }
    fn emit_poll_input(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_poll_input") }
    fn emit_is_terminal(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_is_terminal") }
    fn emit_terminal_size(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_terminal_size") }
    fn emit_path_exists(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_path_exists") }
    fn emit_path_stat(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_path_stat") }
    fn emit_stat_is_kind(&self, _so: usize, _ek: &str, _m: crate::target::shared::abi::Reg, _mk: crate::target::shared::abi::Reg, _e: crate::target::shared::abi::Reg, _f: &str, _mi: &str, _i: &mut Vec<CodeInstruction>) { unimplemented!("TlsReadTestPlatform::emit_stat_is_kind") }
    fn emit_current_directory(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_current_directory") }
    fn emit_environ_pointer(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_environ_pointer") }
    fn emit_environ_slot(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_environ_slot") }
    fn emit_fs_path_operation(
    &self,
    _from: &str,
    _operation: FsPathOperation,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_fs_path_operation") }
    fn emit_errno(
    &self,
    _from: &str,
    _dst: crate::target::shared::abi::Reg,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_errno") }
    fn emit_external_call(
    &self,
    _base: &str,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> {
        // Minimal stand-in: a plain `bl` to the named libc function is
        // enough for the read helper to lower and register-allocate; the
        // test only inspects the resulting encoding-error release block.
        _instructions.push(crate::target::shared::abi::branch_link(&format!("_{_base}")));
        Ok(())
    }
    fn emit_open_file(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> {
        // Same minimal stand-in as `emit_external_call`: `tls::listen` reads the
        // cert and key PEMs through these, and the tests below inspect its frame
        // setup, not the file calls themselves.
        _instructions.push(crate::target::shared::abi::branch_link("_emit_open_file"));
        Ok(())
    }
    fn emit_read_file(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> {
        // Same minimal stand-in as `emit_external_call`: `tls::listen` reads the
        // cert and key PEMs through these, and the tests below inspect its frame
        // setup, not the file calls themselves.
        _instructions.push(crate::target::shared::abi::branch_link("_emit_read_file"));
        Ok(())
    }
    fn emit_close_file(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> {
        // Same minimal stand-in as `emit_external_call`: `tls::listen` reads the
        // cert and key PEMs through these, and the tests below inspect its frame
        // setup, not the file calls themselves.
        _instructions.push(crate::target::shared::abi::branch_link("_emit_close_file"));
        Ok(())
    }
    fn emit_sync_file(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_sync_file") }
    fn emit_seek_file(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> {
        _instructions.push(crate::target::shared::abi::branch_link("_emit_seek_file"));
        Ok(())
    }
    fn emit_rename_path(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_rename_path") }
    fn emit_mkstemps(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_mkstemps") }
    fn emit_random_bytes(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_random_bytes") }
    fn emit_temp_directory(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_temp_directory") }
    fn emit_opendir(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_opendir") }
    fn emit_readdir(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_readdir") }
    fn emit_closedir(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_closedir") }
    fn emit_read_dir_entry(&self, _p: &str, _np: crate::target::shared::abi::Reg, _nl: crate::target::shared::abi::Reg, _b: crate::target::shared::abi::Reg, _s: crate::target::shared::abi::Reg, _i: &mut Vec<CodeInstruction>) { unimplemented!("TlsReadTestPlatform::emit_read_dir_entry") }
    fn emit_realpath(
    &self,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_realpath") }
    fn emit_arena_map(
    &self,
    _size_reg: crate::target::shared::abi::Reg,
    _instructions: &mut Vec<CodeInstruction>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_arena_map") }
    fn emit_arena_vm(&self, _op: crate::codegen::engine::types::ArenaVm, _addr: abi::Reg, _size: abi::Reg, _platform_imports: &HashMap<String, String>, _instructions: &mut Vec<CodeInstruction>, _relocations: &mut Vec<CodeRelocation>) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_arena_vm") }
    fn emit_host_memory_probe(&self, _from: &str, _platform_imports: &HashMap<String, String>, _ram: crate::target::shared::abi::Reg, _scratch: crate::target::shared::abi::Reg, _instructions: &mut Vec<CodeInstruction>, _relocations: &mut Vec<CodeRelocation>) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_host_memory_probe") }
    fn host_memory_probe_name(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::host_memory_probe_name") }
    fn addrinfo_addr_offset(&self) -> usize { 32 } // Darwin `struct addrinfo`: `ai_addr` at offset 32 (bug-885)
    fn sol_socket(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::sol_socket") }
    fn so_reuseaddr(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::so_reuseaddr") }
    fn so_rcvtimeo(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::so_rcvtimeo") }
    fn so_sndtimeo(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::so_sndtimeo") }
    // plan-110-A net::ping constants: this platform drives only the TLS read path
    // and never reaches them, so keep the stub's fail-loudly convention.
    fn so_rcvbuf(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::so_rcvbuf") }
    fn ipproto_ip(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::ipproto_ip") }
    fn ip_ttl(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::ip_ttl") }
    fn ip_recvttl(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::ip_recvttl") }
    fn cmsg_ip_ttl_type(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::cmsg_ip_ttl_type") }
    fn clock_monotonic(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::clock_monotonic") }
    fn socket_would_block_code(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::socket_would_block_code") }
    fn socket_message_size_code(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::socket_message_size_code") }
    fn socket_in_progress_code(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::socket_in_progress_code") }
    fn emit_set_nonblocking(&self, _fd: usize, _fl: usize, _s: crate::target::shared::abi::Reg, _from: &str, _pi: &HashMap<String, String>, _i: &mut Vec<CodeInstruction>, _r: &mut Vec<CodeRelocation>) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_set_nonblocking") }
    fn so_error(&self) -> &'static str { unimplemented!("TlsReadTestPlatform::so_error") }
    fn emit_variadic_external_call(
    &self,
    _base: &str,
    _from: &str,
    _platform_imports: &HashMap<String, String>,
    _instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> { unimplemented!("TlsReadTestPlatform::emit_variadic_external_call") }
    fn emit_program_entry(
    &self,
    _spec: &ProgramEntrySpec<'_>,
    _platform_imports: &HashMap<String, String>,
) -> Result<CodeFunction, String> { unimplemented!("TlsReadTestPlatform::emit_program_entry") }
    fn emit_thread_trampoline(
    &self,
    _platform_imports: &HashMap<String, String>,
    _uses_stdin: bool,
    _arena_init: ArenaInitSymbols,
) -> Result<CodeFunction, String> { unimplemented!("TlsReadTestPlatform::emit_thread_trampoline") }
}

/// Number of `blr` (indirect call) instructions between the `start` and the
/// next `end` label in the finalized instruction stream.
fn blr_between(ins: &[CodeInstruction], start: &str, end: &str) -> usize {
    let s = ins
        .iter()
        .position(|i| i.op == CodeOp::Label && i.get("name").as_deref() == Some(start))
        .unwrap_or_else(|| panic!("missing label {start}"));
    let e = ins[s + 1..]
        .iter()
        .position(|i| i.op == CodeOp::Label && i.get("name").as_deref() == Some(end))
        .map(|p| p + s + 1)
        .unwrap_or_else(|| panic!("missing label {end}"));
    ins[s + 1..e]
        .iter()
        .filter(|i| i.op == CodeOp::BranchLinkRegister)
        .count()
}

// bug-52 was a leak on `tls::readText`'s encoding-error exit: it failed without
// releasing the `dispatch_data` map and the retained nw content, so a peer that
// kept sending invalid UTF-8 to a program looping on readText drove an unbounded
// leak — a remotely-triggerable memory-exhaustion DoS.
//
// plan-110-D deleted `tls::readText`, so that exit no longer exists and the
// original assertions have no subject. The PROPERTY it protected still matters
// and now lives one level down: `tls::read`'s drain is the only place that maps
// an nw content object, and it must release both the map and the content before
// publishing the plaintext into CTX_PEND. If it did not, the same peer-driven
// leak would be back with a different label on it.
#[test]
fn read_drain_releases_mapped_and_content_before_publishing() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, rel, _slots) =
        lower_tls_read_macos("t_read", &imports, &TlsReadTestPlatform).expect("lower tls::read");

    // Exactly two indirect calls between publishing the copy and serving it:
    // dispatch_release(MAPPED) and dispatch_release(ctx->pcontent).
    let releases = blr_between(&ins, "t_read_drain_publish", "t_read_check_pend");
    assert_eq!(
        releases, 2,
        "bug-52: the drain must release the map and the retained content before \
         publishing into CTX_PEND, or a peer can drive an unbounded leak"
    );
    assert!(
        rel.iter()
            .filter(|r| r.to.contains("dispatch_release"))
            .count()
            >= 2,
        "the drain must resolve dispatch_release"
    );
}

// plan-110-D: `tls::read` is bytes-only, so no path validates UTF-8 and no
// encoding-error exit is emitted at all. This is the successor to the old
// `readbytes_has_no_encoding_error_exit`, which distinguished the byte form from
// a text form that no longer exists.
#[test]
fn read_has_no_encoding_error_exit() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, _rel, _slots) = lower_tls_read_macos("t_readbytes", &imports, &TlsReadTestPlatform)
        .expect("lower tls::read");
    assert!(
        !ins.iter().any(|i| i.op == CodeOp::Label
            && i.get("name").as_deref() == Some("t_readbytes_encoding_error")),
        "tls::read must not have an encoding_error exit"
    );
}

// plan-110-D: a read bounded by `tls::setReadTimeout` must leave the outstanding
// receive ARMED when its deadline elapses. `nw_connection_receive` cannot be
// cancelled, so the completion block will still land in CTX_PCONTENT later; if
// the timeout exit cleared CTX_ARMED, the next read would post a SECOND receive
// and the first one's bytes would be stranded (and its content object leaked).
#[test]
fn read_timeout_exit_leaves_the_receive_armed() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, _rel, _slots) =
        lower_tls_read_macos("t_rto", &imports, &TlsReadTestPlatform).expect("lower tls::read");
    let win = window(&ins, "t_rto_read_timeout", "t_rto_load_fail");
    assert!(
        !win.iter().any(|i| {
            i.op == CodeOp::StrU64 && i.get("offset").as_deref() == Some(&CTX_ARMED.to_string())
        }),
        "the read-timeout exit must not write CTX_ARMED: the receive is still outstanding"
    );
    assert!(
        !win.iter().any(|i| i.op == CodeOp::BranchLinkRegister),
        "the read-timeout exit must not release anything: nw still owns the content"
    );
}

fn has_label(ins: &[CodeInstruction], name: &str) -> bool {
    ins.iter()
        .any(|i| i.op == CodeOp::Label && i.get("name").as_deref() == Some(name))
}

/// The instructions from label `start` up to (not including) label `end`.
fn window<'a>(ins: &'a [CodeInstruction], start: &str, end: &str) -> &'a [CodeInstruction] {
    let at = |name: &str| {
        ins.iter()
            .position(|i| i.op == CodeOp::Label && i.get("name").as_deref() == Some(name))
            .unwrap_or_else(|| panic!("missing label {name}"))
    };
    let (from, to) = (at(start), at(end));
    assert!(from < to, "expected {start} to precede {end}");
    &ins[from..to]
}

/// Whether `dlsym(<name>)` is emitted inside this instruction window.
///
/// `emit_dlsym` materialises the symbol's data address with an `adrp`
/// carrying `_mfb_tls_sym_<name>`, so the resolution is visible positionally
/// in the instruction stream. A whole-function relocation scan cannot
/// substitute here: `accept` already resolves `nw_release` in its listener
/// drain loop, so only a windowed check proves the *error exits* release.
fn resolves_in(win: &[CodeInstruction], name: &str) -> bool {
    let want = sym_data_symbol(name);
    win.iter()
        .any(|i| i.get("symbol").as_deref() == Some(&want))
}

// bug-317 T1: `accept` owns a +1 on the popped connection (the
// new-connection trampoline retains it into the ring). Its handshake-failure
// exits used to only `nw_connection_cancel`, which stops network activity
// but keeps the retain — so a server looping on `tls::accept` leaked one
// nw_connection per handshake failure, an unbounded remote-triggerable DoS.
#[test]
fn accept_failure_exits_release_the_connection() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, _r, _s) =
        lower_tls_accept_macos("t_a", &imports, &TlsReadTestPlatform).expect("lower");
    // Each exit is checked against its own window (up to the next exit's
    // label), so one exit's release cannot stand in for the other's.
    for (exit, end) in [
        ("t_a_conn_fail", "t_a_hs_timeout"),
        ("t_a_hs_timeout", "t_a_accept_timeout"),
    ] {
        let win = window(&ins, exit, end);
        assert!(
            resolves_in(win, "nw_connection_cancel"),
            "{exit} must cancel the accepted connection"
        );
        assert!(
            resolves_in(win, "nw_release"),
            "{exit} must nw_release the accepted connection, not just cancel it"
        );
        // The accepted socket shares the listener's serial queue, so these
        // exits must NOT release it — that would over-release a queue still
        // in use by the listener and every other accepted socket.
        assert!(
            !resolves_in(win, "dispatch_release"),
            "{exit} must not release the shared listener queue"
        );
    }
}

// bug-317 T3: `connect`'s failure exits own both the nw_connection (+1 from
// nw_connection_create) and the per-connection dispatch queue; the success
// path hands both to the record for `close` to release. Cancelling alone
// leaked one connection and one queue per failed connect.
#[test]
fn connect_failure_exits_release_connection_and_queue() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, _r, _s) =
        lower_tls_connect_macos("t_c", &imports, &TlsReadTestPlatform, false).expect("lower");
    for (exit, end) in [
        ("t_c_conn_fail", "t_c_conn_timeout"),
        ("t_c_conn_timeout", "t_c_net_fail"),
    ] {
        let win = window(&ins, exit, end);
        assert!(
            resolves_in(win, "nw_connection_cancel"),
            "{exit} must cancel the connection"
        );
        assert!(
            resolves_in(win, "nw_release"),
            "{exit} must nw_release the connection, not just cancel it"
        );
        assert!(
            resolves_in(win, "dispatch_release"),
            "{exit} must dispatch_release the per-connection queue"
        );
    }
}

// bug-55: `emit_fresh_sem` used to store a brand-new dispatch_semaphore into
// ctx->sem on every readText/write, leaking the previous one (~211k residual
// objects over 200k reads under `leaks`). The fix releases the prior
// semaphore first, emitting a `<sym>_sem_skip_release` guard label. These
// tests pin that label so the release cannot silently regress.
// plan-110-D: `tls::read` no longer recycles CTX_SEM -- it waits on CTX_PSEM,
// created once at connection setup. Recycling CTX_SEM underneath a `tls::write`
// that has a send outstanding is the stale-semaphore hazard the fresh-sem
// invariant exists to prevent, so read must not do it. (`tls::write` still does,
// and `write_releases_previous_semaphore` below pins that.)
#[test]
fn read_does_not_recycle_the_shared_semaphore() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, _rel, _s) =
        lower_tls_read_macos("t_rd", &imports, &TlsReadTestPlatform).expect("lower");
    assert!(
        !has_label(&ins, "t_rd_sem_skip_release"),
        "tls::read must not recycle CTX_SEM: tls::write may have a send outstanding on it"
    );
}

#[test]
fn write_releases_previous_semaphore() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, _r, _s) =
        lower_tls_write_macos("t_w", &imports, &TlsReadTestPlatform, false).expect("lower");
    assert!(
        has_label(&ins, "t_w_sem_skip_release"),
        "write must release the prior semaphore before creating a fresh one"
    );
}

// bug-55: connect retains the endpoint/parameters via nw_connection_create,
// so it must nw_release its own references; before the fix they leaked on
// every successful connect.
#[test]
fn connect_releases_endpoint_and_params() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (_ins, rel, _s) =
        lower_tls_connect_macos("t_c", &imports, &TlsReadTestPlatform, false).expect("lower");
    assert!(
        rel.iter().any(|r| r.to.contains("nw_release")),
        "connect must resolve nw_release to free the endpoint and parameters"
    );
}

// bug-55: close now releases the connection (nw_release) and — only when it
// owns them — the dispatch queue and ctx semaphore. The queue release is
// guarded by a `<sym>_skip_queue_release` label because an accepted socket
// shares the listener's queue (queue slot = 0) and must not release it.
#[test]
fn close_releases_connection_queue_and_sem() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, rel, _s) =
        lower_tls_close_macos("t_cl", &imports, &TlsReadTestPlatform).expect("lower");
    assert!(
        rel.iter().any(|r| r.to.contains("nw_release")),
        "close must resolve nw_release for the connection"
    );
    assert!(
        rel.iter().any(|r| r.to.contains("dispatch_release")),
        "close must resolve dispatch_release for the queue and semaphore"
    );
    assert!(
        has_label(&ins, "t_cl_skip_queue_release"),
        "close must guard the queue release so an accepted (queue=0) socket skips it"
    );
}

// bug-55: an accepted socket stores 0 in its queue slot (it shares the
// listener's serial queue), so the shared close skips the queue release.
#[test]
fn accept_stores_zero_queue_slot() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, _r, _s) =
        lower_tls_accept_macos("t_a", &imports, &TlsReadTestPlatform).expect("lower");
    // The accepted-record build stores x31 (zero) into REC_QUEUE rather than
    // the shared listener queue; assert no `store [x1+REC_QUEUE] <- vN` from a
    // loaded queue exists by checking the record store uses the zero register.
    let stores_zero_queue = ins.iter().any(|i| {
        i.op == CodeOp::StrU64
            && i.get("src").as_deref() == Some(abi::ZERO_SPELLING)
            && i.get("base").as_deref() == Some(abi::mfb_return(1).to_string().as_str())
            && i.get("offset").as_deref() == Some(&REC_QUEUE.to_string())
    });
    assert!(
        stores_zero_queue,
        "accept must store 0 in the accepted socket's queue slot (shared listener queue)"
    );
}

/// bug-412: a cancel-drain loop that blocks on the arena ctx's semaphore
/// (offset `CTX_SEM`) until the terminal `cancelled` state is observed at
/// `CTX_STATE`, so no queued state-changed handler can dereference the freed
/// arena ctx after the exit returns and the program tears the arena down.
/// Mirrors the connect-path drain (bug-380, `client/connect.rs`). Detected
/// structurally within `win`: the loop's back-edge label, an
/// `ldr_u32 [ctx+CTX_STATE]`, a `cmp_imm <cancelled_state>`, and a
/// `b.ne <drain_label>` that closes the loop.
fn has_cancel_drain(win: &[CodeInstruction], drain_label: &str, cancelled_state: &str) -> bool {
    let has_drain_label = win
        .iter()
        .any(|i| i.op == CodeOp::Label && i.get("name").as_deref() == Some(drain_label));
    let reads_state = win.iter().any(|i| {
        i.op == CodeOp::LdrU32 && i.get("offset").as_deref() == Some(&CTX_STATE.to_string())
    });
    let checks_cancelled = win
        .iter()
        .any(|i| i.op == CodeOp::CmpImm && i.get("rhs").as_deref() == Some(cancelled_state));
    let loops_back = win
        .iter()
        .any(|i| i.op == CodeOp::BranchNe && i.get("target").as_deref() == Some(drain_label));
    has_drain_label && reads_state && checks_cancelled && loops_back
}

// bug-412: `accept`'s handshake-failure exits cancel the accepted connection
// (`nw_connection_cancel` is asynchronous) and used to return immediately. The
// per-connection state handler runs over the arena-allocated CCTX on the
// listener's shared serial queue; if the server exits before the async
// `cancelled` transition fires, that pending handler dereferences the freed
// CCTX (EXC_BAD_ACCESS). Each fail exit must drain to `cancelled` (connection
// state 5) before returning, mirroring the connect-path drain bug-380 added.
#[test]
fn accept_failure_exits_drain_to_cancelled() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, _r, _s) =
        lower_tls_accept_macos("t_a", &imports, &TlsReadTestPlatform).expect("lower");
    for (exit, end, drain) in [
        ("t_a_conn_fail", "t_a_hs_timeout", "t_a_conn_fail_drain"),
        (
            "t_a_hs_timeout",
            "t_a_accept_timeout",
            "t_a_hs_timeout_drain",
        ),
    ] {
        let win = window(&ins, exit, end);
        assert!(
            has_cancel_drain(win, drain, "5"),
            "{exit} must drain to the connection `cancelled` state (5) before failing, \
             so a queued state handler cannot run against the freed CCTX"
        );
    }
}

// bug-736: `accept` computed one absolute deadline before the connection wait
// and reused it for the handshake wait, so a connection popped late in the
// window got only the remainder and a healthy handshake was cut off with
// `ErrTimeout`. The handshake deadline must be computed afresh between popping
// the connection and waiting for `ready`: `dispatch_time` is resolved in that
// window, and the window ends in its own deadline block. The runtime proof is
// `tests/net/rt_tls_accept_handshake_budget.rs` (macOS only); this pin runs
// everywhere.
#[test]
fn accept_handshake_gets_a_fresh_deadline_after_the_pop() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, _r, _s) =
        lower_tls_accept_macos("t_a", &imports, &TlsReadTestPlatform).expect("lower");
    let win = window(&ins, "t_a_pop", "t_a_hs_wait");
    assert!(
        resolves_in(win, "dispatch_time"),
        "the handshake deadline must be computed after the connection is popped, \
         not inherited from the connection wait"
    );
    assert!(
        has_label(win, "t_a_hs_deadline_ready"),
        "the handshake must use its own deadline block (sentinel / 0 / positive)"
    );
    // The connection wait keeps its own deadline, computed before the wait.
    let before = window(&ins, "t_a_conn_deadline_ready", "t_a_pop");
    assert!(
        has_label(before, "t_a_wait"),
        "the connection wait must follow its own deadline block"
    );
}

// bug-412: `closeListener` cancels the listener (`nw_listener_cancel` is
// asynchronous) and used to return immediately. The listener's state handler
// runs over the arena-allocated LCTX and still fires the `cancelled`
// transition; a process exit before it runs dereferences the freed LCTX.
// closeListener must drain to the listener `cancelled` state (listener state 4)
// before returning.
#[test]
fn close_listener_drains_to_cancelled() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, rel, _s) =
        lower_tls_close_listener_macos("t_ll", &imports, &TlsReadTestPlatform).expect("lower");
    assert!(
        has_cancel_drain(&ins, "t_ll_lcancel_drain", "4"),
        "closeListener must drain to the listener `cancelled` state (4) before returning, \
         so a queued listener state handler cannot run against the freed LCTX"
    );
    assert!(
        rel.iter().any(|r| r.to.contains("dispatch_semaphore_wait")),
        "the closeListener drain must resolve dispatch_semaphore_wait to block on LCTX->sem"
    );
}

// bug-564: `tls::close` cancels the connection (`nw_connection_cancel` is
// asynchronous) and used to return immediately. The connection's state handler
// (STATE_INVOKE) runs over the arena-allocated ctx on the `mfb.tls` queue and
// still fires the `cancelled` transition; a process exit before it runs
// dereferences the ctx after `_mfb_shutdown`'s `arena_destroy` has munmapped it
// — EXC_BAD_ACCESS / KERN_INVALID_ADDRESS on an unmapped page, after the program
// has already printed all of its output.
//
// Every other cancel site in this backend already drains: connect's failure exit
// (bug-380), accept's two failure exits and `closeListener` (bug-412). The
// ordinary `tls::close` — the most-executed of the five — was the one left out.
#[test]
fn close_drains_to_cancelled() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, rel, _s) =
        lower_tls_close_macos("t_cl", &imports, &TlsReadTestPlatform).expect("lower");
    assert!(
        has_cancel_drain(&ins, "t_cl_cancel_drain", "5"),
        "close must drain to the connection `cancelled` state (5) before returning, \
         so a queued state handler cannot run against the ctx after arena_destroy"
    );
    assert!(
        rel.iter().any(|r| r.to.contains("dispatch_semaphore_wait")),
        "the close drain must resolve dispatch_semaphore_wait to block on ctx->sem"
    );
}

// bug-55: closeListener releases the listener, its queue, and the listener
// ctx semaphore; before the fix it only cancelled the listener.
#[test]
fn close_listener_releases_queue_and_sem() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (_ins, rel, _s) =
        lower_tls_close_listener_macos("t_ll", &imports, &TlsReadTestPlatform).expect("lower");
    assert!(
        rel.iter().any(|r| r.to.contains("dispatch_release")),
        "closeListener must resolve dispatch_release for the queue and ctx semaphore"
    );
}

// bug-462: `tls::listen`'s CoreFoundation cleanup slots were never initialized.
//
// The `cert_fail` exit best-effort-releases CERTREF/KEYREF/ITEMS/DATA, each
// NULL-guarded, and its comment asserted that an exit taken before a slot was
// filled would find it "still NULL -- a no-op". Nothing established that: the
// prologue stored only the four arguments, so the four cleanup slots held
// whatever the caller had left on the stack. Any failure BEFORE both refs were
// set -- an unreadable cert, a malformed PEM, an encrypted key, a mismatched
// pair -- therefore `CFRelease`d stack garbage.
//
// Measured on macOS aarch64 before the fix: `tls::listen` with a
// passphrase-protected key died with `EXC_BREAKPOINT` in
// `CF_IS_OBJC <- CFRelease`, exit 133, instead of raising a catchable
// `ErrTlsFailed`. That is a server's misconfiguration path, so it is the one an
// operator is most likely to take.
#[test]
fn listen_zeroes_its_cleanup_slots_before_any_failure_exit() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, _rel, _slots) = lower_tls_listen_macos("t_listen", &imports, &TlsReadTestPlatform)
        .expect("lower macos tls::listen");

    // The frame offsets the cert_fail exit releases (server/listen/mod.rs DATA/ITEMS/
    // CERTREF/KEYREF). Hardcoded on purpose: this test exists to notice if a slot
    // is added to that release list without being zeroed here.
    const CLEANUP_SLOTS: [&str; 4] = ["168", "176", "184", "192"];

    // Everything up to the first branch that can reach `cert_fail`.
    let first_fail = ins
        .iter()
        .position(|i| {
            i.get("target").as_deref() == Some("t_listen_cert_fail")
                || i.get("target").as_deref() == Some("t_listen_read_fail_fd")
        })
        .expect("listen must have a failure branch");

    for slot in CLEANUP_SLOTS {
        let zeroed = ins[..first_fail].iter().any(|i| {
            i.get("offset").as_deref() == Some(slot)
                && i.get("src").as_deref() == Some(abi::ZERO_SPELLING)
                && i.get("base").as_deref() == Some(abi::SP_SPELLING)
        });
        assert!(
            zeroed,
            "bug-462: cleanup slot +{slot} must be zeroed before any exit that \
             CFReleases it, or the exit releases stack garbage"
        );
    }
}

// bug-483: `tls::write` to a departed peer must raise `ErrConnectionClosed`,
// the code `mfb man tls write` and `mfb man tcp write` both state and the one
// the OpenSSL backend has raised since bug-467. macOS reported `ErrTlsFailed`
// for it — "TLS handshake, certificate validation, SNI validation, or protocol
// operation failed", for a session whose handshake had long since succeeded.
//
// Runtime proof is the host itself (`rt-behavior/tls/tls-write-peer-closed-raises-rt`);
// these pin the SHAPE of the classification, which is the part that is easy to
// get subtly wrong:
//
//  * both write-time terminal conditions route through ONE `write_classify`,
//    because measured against a departed peer only the FIRST failing write takes
//    the send-completion error path — every later one hits the terminal-state
//    guard, and reporting two different codes for one disconnect is the bug;
//  * the classification reads `CTX_EDOM`, the domain the SEND trampoline
//    recorded, and NOT the `nw_error` object (see the trampoline test below);
//  * anything that is not `nw_error_domain_posix` still raises `ErrTlsFailed`,
//    so the terminal-state guard is not reclassified wholesale.
#[test]
fn write_names_a_posix_send_failure_connection_closed() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    for text in [false, true] {
        let (ins, rel, _s) =
            lower_tls_write_macos("t_w", &imports, &TlsReadTestPlatform, text).expect("lower");
        assert!(
            has_label(&ins, "t_w_write_classify"),
            "both write-time terminal conditions must reach one classification point"
        );
        assert!(
            has_label(&ins, "t_w_peer_closed"),
            "the POSIX-domain arm needs its own exit"
        );
        let classify = window(&ins, "t_w_write_classify", "t_w_peer_closed");
        assert!(
            classify.iter().any(|i| i.get("offset").as_deref()
                == Some(&crate::codegen::builtins::tls::gen_macos::CTX_EDOM.to_string())),
            "the classification must read CTX_EDOM (the domain SEND_INVOKE recorded), \
             never the nw_error object — that reference dies with the block"
        );
        for code in ["ErrConnectionClosed", "ErrTlsFailed"] {
            let symbol = crate::codegen::registry::runtime_error_emission(code)
                .expect("errorCode name")
                .1;
            assert!(
                rel.iter().any(|r| r.to == symbol),
                "tls::write must keep {code} reachable (text={text}): a non-POSIX domain \
                 is still a protocol failure"
            );
        }
    }
}

// bug-483, the lifetime half. The `nw_error_t` a completion block is handed is
// borrowed for the block's duration only, so `tls::write` cannot ask it for its
// domain after the semaphore wakes — measured, an instrumented build that did
// SIGSEGV'd 2 runs in 6 (3 in 5 under `MallocScribble=1`) and the surviving runs
// disagreed about the answer. The domain is therefore read inside the send
// trampoline, on the dispatch queue, while the object is alive.
//
// This pins that the read happens THERE. If a later change moves it back into
// the write helper the test goes red instead of the fix going intermittently
// fatal in production.
#[test]
fn the_send_completion_records_the_error_domain_itself() {
    use crate::codegen::builtins::tls::gen_macos::{CTX_EDOM, CTX_EDOMFN, SEND_INVOKE};
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let send = crate::target::macos_aarch64::tls::block_trampolines(false)
        .into_iter()
        .find(|f| f.symbol == SEND_INVOKE)
        .expect("the send completion trampoline is emitted");
    let reads = |off: usize| {
        send.instructions
            .iter()
            .any(|i| i.get("offset").as_deref() == Some(&off.to_string()))
    };
    assert!(
        reads(CTX_EDOMFN),
        "the send completion must load nw_error_get_error_domain from the ctx"
    );
    assert!(
        reads(CTX_EDOM),
        "the send completion must store the domain it read into the ctx"
    );
    assert!(
        send.instructions
            .iter()
            .any(|i| i.op == CodeOp::BranchLinkRegister),
        "…which means it calls through that pointer"
    );
}

// bug-564 (second sighting): a trampoline must publish the error DOMAIN before
// the gate that tells `tls::write` to read it.
//
// `tls::write` reads two things a Network.framework handler writes on another
// thread, with no lock between them: a gate (`CTX_STATE >= 4` in the
// terminal-state guard, or `CTX_ERROR != 0` after the send wait) and then the
// payload, `CTX_EDOM`. Both trampolines stored the gate first and `CTX_EDOM` last,
// with the call into `nw_error_get_error_domain` in between, so a writer landing
// in that window saw a dead connection with no domain yet and raised
// `ErrTlsFailed` for a departed peer
// (`rt-behavior/tls/tls-write-peer-closed-raises-rt`: `write raised=FALSE`). The
// send completion is reachable the same way: the writer can be woken by the
// STATE handler's signal and then read a `CTX_ERROR` the send completion has
// stored but not yet classified.
//
// Program order is necessary but not sufficient. Under the ARMv8 memory model
// another core may observe plain `str`s out of program order. A store-release
// (`stlr`) becomes visible only after every program-order-prior store, so each
// GATE store must be one; the payload store may stay a plain `str`. The reader
// half (a load-acquire on the gate) is pinned by
// `write_loads_its_gates_by_load_acquire`.

/// Every store in `instructions` that lands at `[ctx + off]`, as
/// `(index, op)`. A plain store addresses `[x19, #off]` directly. A store-release
/// has no offset form, so it addresses a register the instruction immediately
/// before it set to `x19 + off`.
fn ctx_stores(instructions: &[CodeInstruction], ctx: &str, off: usize) -> Vec<(usize, CodeOp)> {
    let off = off.to_string();
    instructions
        .iter()
        .enumerate()
        .filter(|(n, i)| match i.op {
            // Stores into the CTX (x19), not the frame: the trampoline parks
            // its arguments at sp+16/24, and 16 is also CTX_STATE.
            CodeOp::StrU64 | CodeOp::StrU32 => {
                i.get("base").as_deref() == Some(ctx) && i.get("offset").as_deref() == Some(&off)
            }
            CodeOp::StlrU64 => addressed_by_previous(instructions, *n, ctx, &off),
            _ => false,
        })
        .map(|(n, i)| (n, i.op))
        .collect()
}

/// Is the `base` of `instructions[n]` the result of `add_imm base, ctx, #off` at
/// `n - 1`?
fn addressed_by_previous(instructions: &[CodeInstruction], n: usize, ctx: &str, off: &str) -> bool {
    let Some(prev) = n.checked_sub(1).map(|p| &instructions[p]) else {
        return false;
    };
    prev.op == CodeOp::AddImm
        && prev.get("dst") == instructions[n].get("base")
        && prev.get("src").as_deref() == Some(ctx)
        && prev.get("imm").as_deref() == Some(off)
}

#[test]
fn trampolines_publish_the_error_domain_before_the_gate() {
    use crate::codegen::builtins::tls::gen_macos::{
        CTX_EDOM, CTX_ERROR, CTX_STATE, SEND_INVOKE, STATE_INVOKE,
    };
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    for server in [false, true] {
        let trampolines = crate::target::macos_aarch64::tls::block_trampolines(server);
        for (symbol, gates) in [
            (STATE_INVOKE, vec![CTX_STATE, CTX_ERROR]),
            (SEND_INVOKE, vec![CTX_ERROR]),
        ] {
            let f = trampolines
                .iter()
                .find(|f| f.symbol == symbol)
                .unwrap_or_else(|| panic!("{symbol} is emitted (server={server})"));
            let stores_to = |off: usize| ctx_stores(&f.instructions, abi::LOCAL_SPELLINGS[0], off);
            let edom = stores_to(CTX_EDOM);
            assert_eq!(edom.len(), 1, "{symbol} stores CTX_EDOM exactly once");
            let edom = edom[0].0;
            for gate in gates {
                let gate_stores = stores_to(gate);
                assert!(
                    !gate_stores.is_empty(),
                    "{symbol} stores the gate at offset {gate}"
                );
                assert!(
                    gate_stores.iter().all(|&(g, _)| g > edom),
                    "{symbol} must store CTX_EDOM (index {edom}) BEFORE the gate at offset \
                     {gate} (stores {gate_stores:?}): tls::write reads the gate first and \
                     the domain second, unsynchronised, so a gate published first lets a \
                     departed peer be reported as ErrTlsFailed"
                );
                assert!(
                    gate_stores.iter().all(|&(_, op)| op == CodeOp::StlrU64),
                    "{symbol} must publish the gate at offset {gate} with a store-release \
                     (stores {gate_stores:?}): ARMv8 lets another core see a plain `str` \
                     before the CTX_EDOM store that precedes it in program order"
                );
            }
        }
    }
}

// bug-564, the reader half. `tls::write` loads a gate and then, at
// `write_classify`, the payload `CTX_EDOM`. Under the ARMv8 memory model a plain
// load may execute out of program order, so the `CTX_EDOM` load could run first
// against memory older than the gate even though the handler published in order.
// A load-acquire executes before every program-order-later load, which closes
// that. Both gates are pinned: the terminal-state guard (`CTX_STATE`) and the
// send-completion error after the wait (`CTX_ERROR`).
#[test]
fn write_loads_its_gates_by_load_acquire() {
    use crate::codegen::builtins::tls::gen_macos::{CTX_EDOM, CTX_ERROR, CTX_STATE};
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    for text in [false, true] {
        let (ins, _rel, _s) =
            lower_tls_write_macos("t_w", &imports, &TlsReadTestPlatform, text).expect("lower");
        // `lower_tls_write_macos` keeps the ctx pointer in the frame at `CTX`
        // (sp+24) and reloads it before each ctx access. Only loads through
        // THAT register count; offsets 16 and 32 are also record-header fields
        // this helper reads through other pointers. If the slot moves, the
        // "loads the gate" assert below fails rather than passing vacuously.
        const WRITE_CTX_SLOT: &str = "24";
        let loads_of = |off: usize| -> Vec<(usize, CodeOp)> {
            let off_text = off.to_string();
            let mut ctx_reg: Option<String> = None;
            let mut found = Vec::new();
            for (n, i) in ins.iter().enumerate() {
                let base = i.get("base");
                let through_ctx = |reg: Option<&str>| reg.is_some() && reg == ctx_reg.as_deref();
                match i.op {
                    CodeOp::LdrU64 | CodeOp::LdrU32
                        if through_ctx(base.as_deref())
                            && i.get("offset").as_deref() == Some(&off_text) =>
                    {
                        found.push((n, i.op));
                    }
                    CodeOp::LdarU64 | CodeOp::LdarU32 => {
                        let prev = n.checked_sub(1).map(|p| &ins[p]);
                        if prev.is_some_and(|p| {
                            p.op == CodeOp::AddImm
                                && p.get("dst") == base
                                && through_ctx(p.get("src").as_deref())
                                && p.get("imm").as_deref() == Some(&off_text)
                        }) {
                            found.push((n, i.op));
                        }
                    }
                    _ => {}
                }
                // Track the register the ctx pointer was last loaded into; any
                // other write to it ends that.
                if i.op == CodeOp::LdrU64
                    && base.as_deref() == Some("sp")
                    && i.get("offset").as_deref() == Some(WRITE_CTX_SLOT)
                {
                    ctx_reg = i.get("dst").map(|d| d.to_string());
                } else if i.get("dst").is_some() && i.get("dst").as_deref() == ctx_reg.as_deref() {
                    ctx_reg = None;
                }
            }
            found
        };
        for (gate, acquire) in [(CTX_STATE, CodeOp::LdarU32), (CTX_ERROR, CodeOp::LdarU64)] {
            let loads = loads_of(gate);
            assert!(
                !loads.is_empty(),
                "tls::write (text={text}) loads the gate at offset {gate}"
            );
            assert!(
                loads.iter().all(|&(_, op)| op == acquire),
                "tls::write (text={text}) must load the gate at offset {gate} with \
                 {acquire:?} (loads {loads:?}): a plain load lets the later CTX_EDOM \
                 load run first on another core's older memory"
            );
        }
        let classify = window(&ins, "t_w_write_classify", "t_w_peer_closed");
        assert!(
            classify.iter().any(|i| i.op == CodeOp::LdrU32
                && i.get("offset").as_deref() == Some(&CTX_EDOM.to_string())),
            "the payload load stays where the gate loads precede it"
        );
    }
}

// bug-564 (found while measuring the OPEN finding): `tls::write`'s terminal-state
// guard (`CTX_STATE >= 4`, bug-386/483) ran AFTER `dispatch_data_create`, and
// `write_classify`'s exits never release that content. So every write to a
// failed connection leaked the copy of its payload `dispatch_data_create` had
// just made — a program that TRAPs each failing write and retries grows by the
// payload size per attempt. The guard must run before the content exists.
#[test]
fn write_checks_the_terminal_state_before_creating_its_content() {
    use crate::codegen::builtins::tls::gen_macos::CTX_STATE;
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    for text in [false, true] {
        let (ins, _rel, _s) =
            lower_tls_write_macos("t_w", &imports, &TlsReadTestPlatform, text).expect("lower");
        let first_resolve = |name: &str| {
            let want = sym_data_symbol(name);
            ins.iter()
                .position(|i| i.get("symbol").as_deref() == Some(&want))
                .unwrap_or_else(|| panic!("tls::write resolves {name}"))
        };
        let create = first_resolve("dispatch_data_create");
        let state_guard = ins
            .iter()
            .enumerate()
            .position(|(n, i)| {
                i.op == CodeOp::LdarU32
                    && n > 0
                    && ins[n - 1].get("imm").as_deref() == Some(&CTX_STATE.to_string())
            })
            .expect("tls::write keeps its terminal-state guard");
        assert!(
            state_guard < create,
            "tls::write (text={text}): the terminal-state guard (index {state_guard}) must \
             run before dispatch_data_create ({create}); its failure exit does not \
             release the content, so a guard after the create leaks one payload copy \
             per failed write"
        );
    }
}

// bug-564 (owner decision 2026-09-25): once `tls::read` has reported the peer's
// close, every later `tls::write` raises `ErrConnectionClosed` on every target.
// Network.framework gives the writer nothing to go on (sends complete with no
// error, the connection stays `ready`), so the read records the close in
// `CTX_RXEOF` and the write checks it FIRST: before any call, so it neither
// creates the `dispatch_data` content nor posts a send. The pair is
// store-release / load-acquire, like the handler gates.
#[test]
fn a_read_that_reports_the_close_makes_every_later_write_raise() {
    use crate::codegen::builtins::tls::gen_macos::CTX_RXEOF;
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let rxeof = CTX_RXEOF.to_string();
    let addresses_flag = |ins: &[CodeInstruction], n: usize| {
        n > 0
            && ins[n - 1].op == CodeOp::AddImm
            && ins[n - 1].get("imm").as_deref() == Some(rxeof.as_str())
            && ins[n - 1].get("dst") == ins[n].get("base")
    };

    let (ins, _rel, _s) =
        lower_tls_read_macos("t_r", &imports, &TlsReadTestPlatform).expect("lower tls::read");
    let from = ins
        .iter()
        .position(|i| i.op == CodeOp::Label && i.get("name").as_deref() == Some("t_r_peer_closed"))
        .expect("tls::read has a peer_closed exit");
    let sets = (from..ins.len())
        .take_while(|&n| n == from || ins[n].op != CodeOp::Label)
        .any(|n| ins[n].op == CodeOp::StlrU64 && addresses_flag(&ins, n));
    assert!(
        sets,
        "tls::read's peer_closed exit must publish CTX_RXEOF with a store-release"
    );

    for text in [false, true] {
        let (ins, _rel, _s) =
            lower_tls_write_macos("t_w", &imports, &TlsReadTestPlatform, text).expect("lower");
        let check = (0..ins.len())
            .find(|&n| ins[n].op == CodeOp::LdarU64 && addresses_flag(&ins, n))
            .unwrap_or_else(|| {
                panic!("tls::write (text={text}) must load CTX_RXEOF with a load-acquire")
            });
        assert!(
            ins[check..(check + 4).min(ins.len())]
                .iter()
                .any(|i| i.op == CodeOp::BranchNe
                    && i.get("target").as_deref() == Some("t_w_peer_closed")),
            "tls::write (text={text}): a set CTX_RXEOF must raise ErrConnectionClosed"
        );
        let first_call = ins
            .iter()
            .position(|i| matches!(i.op, CodeOp::BranchLink | CodeOp::BranchLinkRegister))
            .expect("tls::write calls something");
        assert!(
            check < first_call,
            "tls::write (text={text}): the CTX_RXEOF check (index {check}) must come before \
             the first call ({first_call}), so nothing is created or sent"
        );
    }
}

/// The server path's CoreFoundation names (`CFArrayGetCount`,
/// `CFArrayGetValueAtIndex`, `CFRelease`) are also verify-block entry points,
/// which the unconditional path already emits. Emitting them twice defined each
/// `_mfb_tls_sym_*` symbol at two offsets (found by plan-166's `--debug` symbol
/// table refusing the duplicate).
#[test]
fn data_objects_define_each_symbol_once() {
    for server in [false, true] {
        let objects = data_objects(server);
        let mut seen = std::collections::HashSet::new();
        for object in &objects {
            assert!(
                seen.insert(object.symbol.as_str()),
                "server={server}: '{}' emitted twice",
                object.symbol
            );
        }
        for (name, _) in VERIFY_FN_NAMES {
            assert!(seen.contains(sym_data_symbol(name).as_str()), "{name}");
        }
        if server {
            for name in SERVER_SYMBOLS {
                assert!(seen.contains(sym_data_symbol(name).as_str()), "{name}");
            }
        }
    }
}

/// bug-1752: `mfb man tls` promises a server with no session resumption, and
/// Network.framework's default resumes TLS 1.2 sessions (measured with
/// `openssl s_client -tls1_2 -sess_out/-sess_in`: "Reused"). The listener's
/// configure-TLS block must therefore run the invoke that switches resumption
/// off, and that invoke must call the resolved
/// `sec_protocol_options_set_tls_resumption_enabled` with `false` (x1 = 0).
#[test]
fn listener_configure_block_switches_session_resumption_off() {
    use crate::codegen::builtins::tls::gen_macos::{SERVER_CFG_INVOKE, SRV_CAP_NORESUMEFN};
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (_ins, rel, _slots) = lower_tls_listen_macos("t_listen", &imports, &TlsReadTestPlatform)
        .expect("lower macos tls::listen");
    assert!(
        rel.iter().any(|r| r.to == SERVER_CFG_INVOKE),
        "the listener must install the resumption-disabling configure invoke"
    );
    assert!(
        rel.iter().any(|r| r
            .to
            .contains("sec_protocol_options_set_tls_resumption_enabled")),
        "the listener must resolve sec_protocol_options_set_tls_resumption_enabled"
    );
    let invoke = crate::target::macos_aarch64::tls::block_trampolines(true)
        .into_iter()
        .find(|f| f.symbol == SERVER_CFG_INVOKE)
        .expect("the server configure invoke is emitted for a server module");
    assert!(
        invoke
            .instructions
            .iter()
            .any(|i| i.get("offset").as_deref() == Some(&SRV_CAP_NORESUMEFN.to_string())),
        "the invoke must load the captured resumption setter"
    );
    assert!(
        crate::target::macos_aarch64::tls::block_trampolines(false)
            .iter()
            .all(|f| f.symbol != SERVER_CFG_INVOKE),
        "a client-only module carries no server configure invoke"
    );
}

/// bug-1753: a receive-side TLS protocol failure (a record that fails
/// authentication) raises `ErrTlsFailed`; a departed peer stays
/// `ErrConnectionClosed`. Two halves: the receive completion must record the
/// error's domain while the borrowed `nw_error` is alive (the same constraint the
/// send completion has, `.ai/net-tls.md`), and `tls::read`'s ended-session exit
/// must branch on a recorded TLS domain to an `ErrTlsFailed` exit.
#[test]
fn read_names_a_tls_domain_failure_tls_failed_and_a_departed_peer_closed() {
    use crate::codegen::builtins::tls::gen_macos::{
        CTX_EDOM, CTX_EDOMFN, NW_ERROR_DOMAIN_TLS, RECV_POLL_INVOKE,
    };
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let recv = crate::target::macos_aarch64::tls::block_trampolines(false)
        .into_iter()
        .find(|f| f.symbol == RECV_POLL_INVOKE)
        .expect("the receive completion trampoline is emitted");
    let touches = |off: usize| {
        recv.instructions
            .iter()
            .any(|i| i.get("offset").as_deref() == Some(&off.to_string()))
    };
    assert!(
        touches(CTX_EDOMFN) && touches(CTX_EDOM),
        "the receive completion must record the error domain in the ctx itself"
    );

    let imports = HashMap::new();
    let (ins, rel, _s) =
        lower_tls_read_macos("t_r", &imports, &TlsReadTestPlatform).expect("lower tls::read");
    let from = ins
        .iter()
        .position(|i| i.op == CodeOp::Label && i.get("name").as_deref() == Some("t_r_peer_closed"))
        .expect("tls::read has a peer_closed exit");
    let to = ins
        .iter()
        .position(|i| {
            i.op == CodeOp::Label && i.get("name").as_deref() == Some("t_r_protocol_failed")
        })
        .expect("tls::read has a protocol_failed exit");
    assert!(from < to);
    let window = &ins[from..to];
    assert!(
        window
            .iter()
            .any(|i| i.get("offset").as_deref() == Some(&CTX_EDOM.to_string())),
        "the ended-session exit must load the recorded domain"
    );
    assert!(
        window.iter().any(|i| i.op == CodeOp::BranchEq
            && i.get("target").as_deref() == Some("t_r_protocol_failed")),
        "a recorded TLS domain (= {NW_ERROR_DOMAIN_TLS}) must take the protocol_failed exit"
    );
    let symbol = crate::codegen::registry::runtime_error_emission("ErrTlsFailed")
        .expect("errorCode name")
        .1;
    assert!(
        rel.iter().any(|r| r.to == symbol),
        "the protocol_failed exit must raise ErrTlsFailed"
    );
}
