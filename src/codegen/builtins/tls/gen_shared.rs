//! Native code generation for the built-in `tls` package (transport-layer
//! security). The Linux backend drives the system OpenSSL via `dlopen`/`dlsym`
//! so one binary spans OpenSSL 1.1.1 and 3.x (plan-03-net.md §4). The macOS
//! backend (see the `macos` submodule) drives Network.framework through a
//! dispatch-semaphore synchronous bridge.
//!
//! On Linux a `Socket` handle is an arena record with the canonical plan-80
//! header (`tag`@0, `fd`@8, `closed`@16, `STATE`@24) and a TLS tail: the
//! `SSL_CTX*` at 40 and the `SSL*` at 48. Each helper
//! re-`dlopen`s `libssl` (cheap once loaded — it just bumps the refcount) and
//! `dlsym`s the `SSL_*` symbols it needs; `dlsym` resolves the library's default
//! symbol version, which is why a single binary works against both OpenSSL
//! series. The macOS record layout differs and is documented in `macos`.

// --- codegen tier imports (migration) ---
use crate::codegen::engine::builder::*;
use crate::codegen::engine::operand::*;
use crate::codegen::engine::types::*;
use crate::codegen::engine::util::*;
use crate::codegen::error::constants::*;
use crate::codegen::error::emission::*;
use crate::codegen::memory::arena::*;
use crate::codegen::os::timeout::route_timeout;
use crate::codegen::string::util::*;
use crate::target::shared::abi;
use crate::target::shared::abi::Reg;
use crate::types::ParameterType;
use std::collections::HashMap;

// TLS handles share the canonical resource-record header (plan-80): tag@0,
// fd (handle)@8, closed@16, STATE@24 — then the TLS-specific `SSL_CTX*`/`SSL*`
// tail at 40+ (32 before bug-755 added the owner word). Before plan-80 this record was 32 bytes with `SSL*` at 16, which
// collided with the generic `STATE` slot and SIGSEGV'd a `Stream STATE` union
// over a `Socket` (plan-76-D D4). An accepted (server-side) `Socket`
// stores 0 in the `SSL_CTX*` slot: the marker that it points at the listener's
// shared server context and must not free it (plan-06-tls-server.md §5.1).
pub(crate) const TLS_OFFSET_FD: usize = RESOURCE_OFFSET_HANDLE;
pub(crate) const TLS_OFFSET_CLOSED: usize = RESOURCE_OFFSET_CLOSED;
pub(crate) const TLS_OFFSET_STATE: usize = RESOURCE_OFFSET_STATE;
pub(crate) const TLS_OFFSET_CTX: usize = RESOURCE_TAIL_START;
pub(crate) const TLS_OFFSET_SSL: usize = RESOURCE_TAIL_START + 8;
pub(crate) const TLS_RECORD_SIZE: &str = RESOURCE_RECORD_SIZE;
// OpenSSL `Socket` only: 1 once `tls::read` has reported the peer's close
// (`ErrConnectionClosed`). From then on every `tls::write` on the socket raises
// `ErrConnectionClosed` before touching the session, the rule every backend
// follows (Schannel keeps the same flag in its state block, Network.framework in
// its connection ctx). `tls::connect` and `tls::accept` zero it, and it is a
// declared live slot so a `thread::transfer` carries it.
pub(crate) const TLS_OFFSET_PEER_CLOSED: usize = RESOURCE_TAIL_START + 16;

// The schannel (Windows) backend stores a pointer to its separate SSPI
// credential/context arena block in the record. Before plan-80 that pointer sat
// at offset 16 (a bare literal); the header now owns 0..32, so it moves to the
// TLS-specific tail at 40 (there is no `SSL*` slot on Windows — SSPI keeps its
// handles in the block this points at).
pub(crate) const TLS_SCHANNEL_OFFSET_BLOCK: usize = RESOURCE_TAIL_START + 8;

// The `Listener` record: the listening fd plus the server `SSL_CTX*` it owns
// (freed exactly once, when the listener closes). Shares the canonical header;
// the `SSL_CTX*` moves to the type-specific tail (`RESOURCE_TAIL_START`, plan-80).
pub(crate) const TLS_LISTENER_OFFSET_FD: usize = RESOURCE_OFFSET_HANDLE;
pub(crate) const TLS_LISTENER_OFFSET_CLOSED: usize = RESOURCE_OFFSET_CLOSED;
pub(crate) const TLS_LISTENER_OFFSET_CTX: usize = RESOURCE_TAIL_START;

// Both OpenSSL records place `closed`/`STATE` at the canonical resource offsets
// (plan-38, plan-80), so the backend-independent closed-default and union STATE
// land on the right bytes. The macOS Network.framework backend carries its own
// `REC_CLOSED`/`REC_STATE` asserts in `macos.rs`.
const _: () = assert!(TLS_OFFSET_CLOSED == RESOURCE_OFFSET_CLOSED);
const _: () = assert!(TLS_LISTENER_OFFSET_CLOSED == RESOURCE_OFFSET_CLOSED);
const _: () = assert!(TLS_OFFSET_STATE == RESOURCE_OFFSET_STATE);
const _: () = assert!(TLS_OFFSET_FD == RESOURCE_OFFSET_HANDLE);
// The widest TLS tail (`SSL*`@40) fits inside the shared envelope.
const _: () = assert!(TLS_OFFSET_SSL + 8 <= RESOURCE_RECORD_SIZE_BYTES);
const _: () = assert!(TLS_SCHANNEL_OFFSET_BLOCK + 8 <= RESOURCE_RECORD_SIZE_BYTES);
const _: () = assert!(TLS_OFFSET_PEER_CLOSED + 8 <= RESOURCE_RECORD_SIZE_BYTES);

pub(crate) const SOCK_STREAM: &str = "1";
pub(crate) const HINTS_FAMILY_WORD: &str = "8589934592"; // ai_family = AF_INET (2 << 32), ai_flags = 0
pub(crate) const HINTS_FAMILY_WORD_PASSIVE: &str = "8589934593"; // ai_flags = AI_PASSIVE (1)
pub(crate) const RTLD_NOW: &str = "2";

// OpenSSL constants (stable across 1.1.1 and 3.x).
pub(crate) const SSL_VERIFY_PEER: &str = "1";
// bug-477 `allowSelfSigned`. The three X509_V_ERR_* codes that mean "the chain is
// fine but I do not trust its root", and NOTHING else. Stable across 1.1.1 and 3.x.
pub(crate) const X509_V_ERR_DEPTH_ZERO_SELF_SIGNED_CERT: &str = "18";
pub(crate) const X509_V_ERR_SELF_SIGNED_CERT_IN_CHAIN: &str = "19";
pub(crate) const X509_V_ERR_UNABLE_TO_GET_ISSUER_CERT_LOCALLY: &str = "20";
/// The emitted `SSL_set_verify` callback (bug-477), and the writable global
/// holding the two `X509_STORE_CTX` accessors it calls.
///
/// The callback takes no user pointer, so it cannot receive per-call `dlsym`
/// results the way a Network.framework block receives captures. The two function
/// pointers therefore live in a process-global slot pair, written during
/// `connect` (where the library handle is in hand) and read by the callback.
/// Safe under concurrent connects: every writer stores the same two
/// process-wide constants.
pub(crate) const TLS_VERIFY_CB: &str = "_mfb_tls_verify_cb";
pub(crate) const TLS_VERIFY_FNS: &str = "_mfb_tls_verify_fns";
pub(crate) const VFN_GET_ERROR: usize = 0;
pub(crate) const VFN_SET_ERROR: usize = 8;
pub(crate) const SSL_CTRL_SET_TLSEXT_HOSTNAME: &str = "55";
pub(crate) const TLSEXT_NAMETYPE_HOST_NAME: &str = "0";
pub(crate) const SSL_CTRL_SET_MIN_PROTO_VERSION: &str = "123";
pub(crate) const TLS1_2_VERSION: &str = "771"; // 0x0303

/// Candidate `libssl` sonames, tried in order at load time. `.so.3` first
/// (OpenSSL 3.x), then `.so.1.1` (OpenSSL 1.1.1).
pub(crate) const TLS_LIB_NAMES: &[&str] = &["libssl.so.3", "libssl.so.1.1"];

/// Every OpenSSL symbol the client-side helpers `dlsym`. Each gets a read-only
/// C-string data object so the load can name it.
pub(crate) const TLS_SYMBOLS: &[&str] = &[
    "TLS_client_method",
    "SSL_CTX_new",
    "SSL_CTX_set_default_verify_paths",
    "SSL_new",
    "SSL_set_fd",
    "SSL_set_verify",
    "SSL_set1_host",
    "SSL_ctrl",
    "SSL_connect",
    "SSL_get_verify_result",
    // bug-477: read/clear the current error inside the verify callback, so the
    // three trust-anchor codes can be forgiven while verification CONTINUES into
    // the hostname and validity-date checks.
    "X509_STORE_CTX_get_error",
    "X509_STORE_CTX_set_error",
    "SSL_read",
    // plan-110-D: classify a failed `SSL_read`. A read that hit the socket's
    // SO_RCVTIMEO surfaces as SSL_ERROR_WANT_READ/WRITE with the session intact,
    // which is `ErrTimeout`, not `ErrTlsFailed`.
    "SSL_get_error",
    // bug-564: tell OpenSSL 3's "unexpected EOF" (SSL_ERROR_SSL, reason 294 --
    // the peer went away without close_notify) from a real protocol failure in a
    // failed `SSL_read`. It lives in libcrypto; `dlsym` on the libssl handle
    // finds it through libssl's own dependency.
    "ERR_peek_last_error",
    // plan-76-B: non-consuming count of already-decrypted, buffered app bytes —
    // the readiness fast-path for `tls::poll` (a TLS record can hold app bytes with
    // the fd idle, so an fd-only poll would under-report).
    "SSL_pending",
    "SSL_write",
    "SSL_shutdown",
    "SSL_free",
    "SSL_CTX_free",
];

/// The additional server-side entry points (`tls::listen`/`tls::accept`).
/// Their name strings are emitted only when a module uses a server helper, so
/// client-only programs stay byte-identical (plan-06-tls-server.md §1).
pub(crate) const TLS_SERVER_SYMBOLS: &[&str] = &[
    "TLS_server_method",
    "SSL_CTX_ctrl",
    // bug-1752: the listener turns every session-resumption path off.
    "SSL_CTX_set_num_tickets",
    "SSL_CTX_set_options",
    "SSL_CTX_use_certificate_chain_file",
    "SSL_CTX_use_PrivateKey_ASN1",
    "SSL_CTX_check_private_key",
    "SSL_accept",
];

/// bug-1606: the probe `tls::poll` gives a readable descriptor before reporting
/// it (`SSL_peek` of one byte with the fd non-blocking; `ERR_clear_error` first,
/// so `SSL_get_error` classifies only that call). Their name strings are emitted
/// only when the module emits the scalar poll helper (the list form calls it),
/// so a program without a poll keeps its exact data section. bug-1749 adds
/// `SSL_get_shutdown`: a received `close_notify` is readiness before any wait.
pub(crate) const TLS_POLL_SYMBOLS: &[&str] = &["SSL_peek", "ERR_clear_error", "SSL_get_shutdown"];

/// The scalar `tls::poll` helper: what the list form calls per element, and what
/// gates [`TLS_POLL_SYMBOLS`].
pub(crate) const TLS_POLL_SCALAR_SYMBOL: &str = "_mfb_rt_tls_tls_poll";

fn lib_data_symbol(index: usize) -> String {
    format!("_mfb_tls_lib_{index}")
}

pub(crate) fn sym_data_symbol(name: &str) -> String {
    format!("_mfb_tls_sym_{name}")
}

/// Read-only C-string data objects (library sonames + symbol names) referenced
/// by the TLS helpers. Emitted once when a module uses any `tls` call; the
/// server-only symbol names are appended only when a server helper
/// (`tls.listen`/`tls.accept`/`tls.closeListener`) is in the plan, and the poll
/// probe's only when the scalar poll helper is.
pub(crate) fn tls_cstring_data_objects(server: bool, poll: bool) -> Vec<CodeDataObject> {
    let mut objects = Vec::new();
    for (index, name) in TLS_LIB_NAMES.iter().enumerate() {
        objects.push(CodeDataObject {
            symbol: lib_data_symbol(index),
            kind: "raw".to_string(),
            layout: "C string (NUL-terminated)".to_string(),
            align: 1,
            size: name.len() + 1,
            value: hex_encode_cstring(name),
        });
    }
    let server_symbols: &[&str] = if server { TLS_SERVER_SYMBOLS } else { &[] };
    let poll_symbols: &[&str] = if poll { TLS_POLL_SYMBOLS } else { &[] };
    let symbols = TLS_SYMBOLS
        .iter()
        .chain(server_symbols.iter())
        .chain(poll_symbols.iter());
    for name in symbols {
        objects.push(CodeDataObject {
            symbol: sym_data_symbol(name),
            kind: "raw".to_string(),
            layout: "C string (NUL-terminated)".to_string(),
            align: 1,
            size: name.len() + 1,
            value: hex_encode_cstring(name),
        });
    }
    // bug-477: the two `X509_STORE_CTX` accessors the emitted verify callback
    // calls. A `raw` object is writable (read-only `constant`s are partitioned
    // ahead of the page boundary, `engine/types/types.rs`), which this needs —
    // `connect` fills the slots after `dlsym` and the callback reads them.
    objects.push(CodeDataObject {
        symbol: TLS_VERIFY_FNS.to_string(),
        kind: "raw".to_string(),
        layout: "struct { void *X509_STORE_CTX_get_error; void *X509_STORE_CTX_set_error }"
            .to_string(),
        align: 8,
        size: 16,
        value: "0".repeat(32),
    });
    objects
}

/// The `SSL_set_verify` callback bug-477 installs when `allowSelfSigned` is set:
///
/// ```c
/// int cb(int preverify_ok, X509_STORE_CTX *ctx) {
///     if (preverify_ok) return 1;
///     int err = X509_STORE_CTX_get_error(ctx);
///     if (err == 18 || err == 19 || err == 20) {   /* untrusted root only */
///         X509_STORE_CTX_set_error(ctx, X509_V_OK);
///         return 1;                                 /* keep verifying */
///     }
///     return 0;                                     /* abort the handshake */
/// }
/// ```
///
/// **Why a callback and not `SSL_VERIFY_NONE`.** The bug document proposed
/// dropping to `SSL_VERIFY_NONE` and widening the post-handshake
/// `SSL_get_verify_result` comparison to accept 18/19/20. That is unsafe, and it
/// was measured so: with a NULL callback the store's default `verify_cb` returns
/// `ok` (0) at the first error, so `X509_verify_cert` stops inside `build_chain`
/// and `check_id` — the hostname check — never runs. A self-signed certificate
/// then reports 18 whether its name matches or not, and accepting 18 accepts a
/// MITM certificate. Returning 1 from here instead lets verification CONTINUE, so
/// the name and validity-date checks still run and still fail the handshake.
///
/// A happy consequence: because the callback resets the error to `X509_V_OK`, the
/// post-handshake `SSL_get_verify_result == 0` check needs no change at all.
///
/// Written with the arch-neutral `abi` tokens, so the one body serves
/// linux-aarch64, linux-x86_64 and linux-riscv64. Note `c_return(0)` — not
/// `return_register()` — for the callback's own result: OpenSSL reads the **C**
/// return register, which on x86-64 SysV is `rax` while `return_register()` is
/// `rdi` (`.ai/arch-abi.md`).
pub(crate) fn tls_verify_callback_function() -> CodeFunction {
    let accept = format!("{TLS_VERIFY_CB}_accept");
    let clear = format!("{TLS_VERIFY_CB}_clear");
    let reject = format!("{TLS_VERIFY_CB}_reject");
    let done = format!("{TLS_VERIFY_CB}_done");
    // A standalone trampoline runs BELOW the register allocator, so this must be
    // a fixed ABI token, never a `%vN` (which reaches the backend as "unknown
    // register"). It must also be caller-saved on every target, because OpenSSL
    // is the caller and keeps its own state in the callee-saved registers across
    // this call: the third C argument register (`x2`/`rdx`/`a2`) is, and this
    // callback takes only two. `SCRATCH[0]` was used here once, and it realizes to
    // the callee-saved `rbx` on x86-64 (bug-982 audit). Every use is
    // re-materialised after the call that would clobber it.
    let v = abi::c_arg(2);
    let mut instructions = vec![
        abi::label("entry"),
        abi::subtract_stack(32),
        abi::store_u64(abi::link_register(), abi::stack_pointer(), 0),
        // preverify_ok != 0 -> nothing to forgive.
        abi::compare_immediate(abi::c_arg(0), "0"),
        abi::branch_ne(&accept),
        // Keep `ctx` across both calls; it is c_arg(1) on entry and c_arg(0) after.
        abi::store_u64(abi::c_arg(1), abi::stack_pointer(), 8),
    ];
    // err = X509_STORE_CTX_get_error(ctx)
    let mut relocations = Vec::new();
    emit_data_address(
        TLS_VERIFY_CB,
        v,
        TLS_VERIFY_FNS,
        &mut instructions,
        &mut relocations,
    );
    instructions.extend([
        abi::load_u64(v, v, VFN_GET_ERROR),
        abi::load_u64(abi::c_arg(0), abi::stack_pointer(), 8),
        abi::branch_link_register(v),
        abi::store_u64(abi::c_return(0), abi::stack_pointer(), 16),
    ]);
    for code in [
        X509_V_ERR_DEPTH_ZERO_SELF_SIGNED_CERT,
        X509_V_ERR_SELF_SIGNED_CERT_IN_CHAIN,
        X509_V_ERR_UNABLE_TO_GET_ISSUER_CERT_LOCALLY,
    ] {
        instructions.extend([
            abi::load_u64(v, abi::stack_pointer(), 16),
            abi::compare_immediate(v, code),
            abi::branch_eq(&clear),
        ]);
    }
    instructions.push(abi::branch(&reject));
    // X509_STORE_CTX_set_error(ctx, X509_V_OK) then accept, so verification
    // continues into check_id (hostname) and the validity dates.
    instructions.push(abi::label(&clear));
    emit_data_address(
        TLS_VERIFY_CB,
        v,
        TLS_VERIFY_FNS,
        &mut instructions,
        &mut relocations,
    );
    instructions.extend([
        abi::load_u64(v, v, VFN_SET_ERROR),
        abi::load_u64(abi::c_arg(0), abi::stack_pointer(), 8),
        abi::move_immediate(abi::c_arg(1), "Integer", "0"),
        abi::branch_link_register(v),
        abi::label(&accept),
        abi::move_immediate(abi::c_return(0), "Integer", "1"),
        abi::branch(&done),
        abi::label(&reject),
        abi::move_immediate(abi::c_return(0), "Integer", "0"),
        abi::label(&done),
        abi::load_u64(abi::link_register(), abi::stack_pointer(), 0),
        abi::add_stack(32),
        abi::return_(),
    ]);
    CodeFunction {
        name: format!("runtime.{TLS_VERIFY_CB}"),
        symbol: TLS_VERIFY_CB.to_string(),
        params: Vec::new(),
        returns: "Nothing".to_string(),
        frame: CodeFrame {
            stack_size: 32,
            callee_saved: vec![abi::link_register().to_string()],
        },
        stack_slots: Vec::new(),
        instructions,
        relocations,
    }
}

/// Copy a NUL-free MFBASIC `String` (pointer at `sp + str_off`) into a freshly
/// allocated NUL-terminated C string, storing the result pointer at
/// `sp + out_off`. Branches to `alloc_fail` on allocation failure.
///
/// bug-575: the block is the enclosing helper's own **scratch** — it is handed to
/// `getaddrinfo`/`SSL_set_tlsext_host_name`/`open` and never returned to MFBASIC,
/// so no caller-side ownership analysis can see it and nothing freed it. `scratch`
/// records the block's pointer and the EXACT byte count `_mfb_arena_alloc` was
/// given, for `emit_helper_scratch_release` to free at the helper's single `ret`.
/// The scratch is declared (and null-initialised) by the enclosing helper rather
/// than here, because several sites sit behind a branch that can reach `done`
/// without marshalling anything — `tls::listen`'s empty-host bind-all path jumps
/// straight past its `emit_cstring`, and the release must read a null there, not
/// an undefined vreg.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_cstring(
    symbol: &str,
    prefix: &str,
    str_off: usize,
    out_off: usize,
    alloc_fail: &str,
    scratch: &HelperScratch,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
    vregs: &mut Vregs,
) {
    let v17 = vregs.next();
    let v18 = vregs.next();
    let v19 = vregs.next();
    let v20 = vregs.next();
    let v21 = vregs.next();
    let v22 = vregs.next();
    let copy_loop = format!("{symbol}_{prefix}_cstr_copy");
    let copy_done = format!("{symbol}_{prefix}_cstr_done");
    instructions.extend([
        abi::load_u64(&v17, abi::stack_pointer(), str_off),
        abi::load_u64(&v18, &v17, 0),
        // The scratch SIZE is the allocation's own byte count: `_mfb_arena_free`
        // re-normalizes exactly as `_mfb_arena_alloc` does, so a size that is not
        // the one allocated returns the block to the wrong bin (bug-560).
        abi::add_immediate(&scratch.size, &v18, 1),
        abi::move_register(abi::return_register(), &scratch.size),
        abi::move_immediate(abi::c_arg(1), "Integer", "1"),
    ]);
    emit_alloc(symbol, instructions, relocations, alloc_fail);
    instructions.extend([
        abi::store_u64(abi::mfb_return(1), abi::stack_pointer(), out_off),
        abi::move_register(&scratch.pointer, abi::mfb_return(1)),
        abi::load_u64(&v17, abi::stack_pointer(), str_off),
        abi::load_u64(&v18, &v17, 0),
        abi::add_immediate(&v19, &v17, 8),
        abi::move_register(&v20, abi::mfb_return(1)),
        abi::move_immediate(&v21, "Integer", "0"),
        abi::label(&copy_loop),
        abi::compare_registers(&v21, &v18),
        abi::branch_eq(&copy_done),
        abi::load_u8(&v22, &v19, 0),
        abi::store_u8(&v22, &v20, 0),
        abi::add_immediate(&v19, &v19, 1),
        abi::add_immediate(&v20, &v20, 1),
        abi::add_immediate(&v21, &v21, 1),
        abi::branch(&copy_loop),
        abi::label(&copy_done),
        abi::store_u8(abi::ZERO, &v20, 0),
    ]);
}

/// `dlopen` `libssl.so.3`, falling back to `libssl.so.1.1`; the handle is stored
/// at `sp + handle_off`. Branches to `fail` when neither loads.
pub(crate) fn emit_dlopen_libssl(
    ctx: &mut EmitCtx,
    handle_off: usize,
    fail: &str,
) -> Result<(), String> {
    let symbol = ctx.symbol;
    let platform = ctx.platform;
    let platform_imports = ctx.platform_imports;

    let loaded = format!("{symbol}_dlopen_done");
    emit_data_address(
        symbol,
        abi::return_register(),
        &lib_data_symbol(0),
        ctx.instructions,
        ctx.relocations,
    );
    ctx.instructions
        .push(abi::move_immediate(abi::c_arg(1), "Integer", RTLD_NOW));
    platform.emit_external_call(
        "dlopen",
        symbol,
        platform_imports,
        ctx.instructions,
        ctx.relocations,
    )?;
    ctx.instructions.extend([
        abi::store_u64(abi::return_register(), abi::stack_pointer(), handle_off),
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_ne(&loaded),
    ]);
    emit_data_address(
        symbol,
        abi::return_register(),
        &lib_data_symbol(1),
        ctx.instructions,
        ctx.relocations,
    );
    ctx.instructions
        .push(abi::move_immediate(abi::c_arg(1), "Integer", RTLD_NOW));
    platform.emit_external_call(
        "dlopen",
        symbol,
        platform_imports,
        ctx.instructions,
        ctx.relocations,
    )?;
    ctx.instructions.extend([
        abi::store_u64(abi::return_register(), abi::stack_pointer(), handle_off),
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_eq(fail),
        abi::label(&loaded),
    ]);
    Ok(())
}

/// `dlsym(handle, name)` into `sp + fnptr_off`. Branches to `fail` if missing.
pub(crate) fn emit_dlsym(
    ctx: &mut EmitCtx,
    handle_off: usize,
    name: &str,
    fnptr_off: usize,
    fail: &str,
) -> Result<(), String> {
    let symbol = ctx.symbol;
    let platform = ctx.platform;
    let platform_imports = ctx.platform_imports;

    ctx.instructions.push(abi::load_u64(
        abi::return_register(),
        abi::stack_pointer(),
        handle_off,
    ));
    emit_data_address(
        symbol,
        abi::c_arg(1),
        &sym_data_symbol(name),
        ctx.instructions,
        ctx.relocations,
    );
    platform.emit_external_call(
        "dlsym",
        symbol,
        platform_imports,
        ctx.instructions,
        ctx.relocations,
    )?;
    ctx.instructions.extend([
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_eq(fail),
        abi::store_u64(abi::return_register(), abi::stack_pointer(), fnptr_off),
    ]);
    Ok(())
}

/// Emit `setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO/SO_SNDTIMEO, &tv, 16)` for the
/// `timeval` already stored at `sp + tv_off`. Used on Linux to bound the
/// blocking TLS handshake by `timeoutMs` (and, with a zero `timeval`, to clear
/// the bound afterwards so `read`/`write` stay unbounded). Best effort: a
/// `setsockopt` failure is ignored — the handshake just falls back to blocking.
pub(crate) fn emit_set_sock_timeouts(
    ctx: &mut EmitCtx,
    fd_off: usize,
    tv_off: usize,
) -> Result<(), String> {
    let symbol = ctx.symbol;
    let platform = ctx.platform;
    let platform_imports = ctx.platform_imports;

    // plan-73-D: Winsock `SO_RCVTIMEO`/`SO_SNDTIMEO` optval is a DWORD of
    // milliseconds (4 bytes), NOT a POSIX `struct timeval` (16 bytes). Callers store
    // the matching shape at `tv_off` per platform; pass the right optlen here (a
    // 16-byte optval to Winsock silently fails to install the timeout, so the socket
    // op then blocks forever).
    let optlen = if platform.family() == PlatformFamily::Windows {
        "4"
    } else {
        "16"
    };
    for opt in [platform.so_rcvtimeo(), platform.so_sndtimeo()] {
        ctx.instructions.extend([
            abi::load_u64(abi::return_register(), abi::stack_pointer(), fd_off),
            abi::move_immediate(abi::c_arg(1), "Integer", platform.sol_socket()),
            abi::move_immediate(abi::c_arg(2), "Integer", opt),
            abi::add_immediate(abi::c_arg(3), abi::stack_pointer(), tv_off),
            abi::move_immediate(abi::c_arg(4), "Integer", optlen),
        ]);
        // plan-73-D: setsockopt has 5 int args; on Win64 the 5th (optlen) is a stack
        // argument above the shadow, not a register (bug-384) — a garbage optlen makes
        // SO_*TIMEO silently fail to install and the later recv blocks forever. Route
        // through emit_external_int_call, which spills the overflow arg on Win64 and
        // is byte-identical on POSIX (all 5 fit in registers → plain emit_external_call).
        crate::codegen::os::ffi::emit_external_int_call(
            platform,
            "setsockopt",
            symbol,
            5,
            platform_imports,
            ctx.instructions,
            ctx.relocations,
        )?;
    }
    Ok(())
}

// The three per-platform backends are now package-level sibling `gen_*` modules;
// alias them so the `openssl::`/`schannel::`/`macos::` call sites below are unchanged.
use super::gen_macos as macos;
use super::gen_openssl as openssl;
use super::gen_schannel as schannel;

/// The `(instructions, relocations, stack_size)` a `tls` OS-seam body emits before
/// the `abi_function` wrapper finalizes it — the successor to the finalized
/// `HelperResult` tuple (see `net`'s `NetBodyParts`). `stack_size` is the sp-relative
/// locals region the body reserves.
pub(crate) type TlsBodyParts = (Vec<CodeInstruction>, Vec<CodeRelocation>, usize);

/// The `void` result every native `tls.*` member returns from its per-member
/// `abi_function` body: every tls body emits its own fallible ABI, so the wrapper
/// appends no epilogue. `type_` is `Nothing`; `text` carries the runtime-call name.
pub(crate) fn void_result(call: &str) -> ValueResult {
    ValueResult {
        origin: None,
        type_: ParameterType::Nothing,
        location: Operand::from("void"),
        text: call.to_string(),
    }
}

// Per-helper platform dispatch, done once here in the package parent — mirroring
// `crypto_ec::lower_crypto_ec_helper` — so neither backend is the entry point
// that owns the other's dispatch (bug-330). Each backend file is a pure
// `*_openssl` / `*_macos` implementation; the macOS decision lives only here.
pub(crate) fn lower_tls_connect_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
    address: bool,
) -> Result<TlsBodyParts, String> {
    match platform.family() {
        PlatformFamily::MacOS => {
            macos::lower_tls_connect_macos(symbol, platform_imports, platform, address)
        }
        PlatformFamily::Linux => {
            openssl::lower_tls_connect_openssl(symbol, platform_imports, platform, address)
        }
        PlatformFamily::Windows => {
            schannel::lower_tls_connect(symbol, platform_imports, platform, address)
        }
    }
}

/// The argument prologue every backend's `connect` starts with, spilling the
/// endpoint and the two optional arguments into its frame.
///
/// Two shapes reach the same body. The host form arrives as
/// `(host, port, timeoutMs, serverName)`. The `net::Address` form
/// (`tls.connectAddr`) arrives as `(address, timeoutMs, serverName)` and reads
/// the endpoint out of the record — `host` String pointer at +0, `port` at +8,
/// the same layout `net`/`tcp`/`udp` build — which shifts the two optional
/// arguments down one register. Everything after this is identical, so the
/// Address form is a pure re-staging, not a second connect implementation.
/// `allow_off` receives `allowSelfSigned` (bug-477).
///
/// **x86-64 argument-bank hazard.** The host form takes the flag at `c_arg(4)`,
/// the fifth slot, which the two x86 ABIs realize to *different* registers and
/// neither of which is a C argument register on its own ABI
/// (`src/arch/x86_64/select.rs`):
///
/// ```text
/// CALL_ARGS       = [rdi, rsi, rdx, rcx, r8,  r9,  rax, rbp]   // SysV
/// CALL_ARGS_WIN64 = [rcx, rdx, r8,  r9,  rdi, rsi, rax, rbp]   // Win64
/// ```
///
/// So index 4 is `r8` on SysV and `rdi` on Win64 — where `rdi` is *non-volatile*
/// in the Win64 C ABI and is simultaneously `c_arg(0)` on SysV. That is why every
/// incoming argument is spilled to the frame **here, before anything else runs**:
/// the first foreign call a backend makes would otherwise stage `c_arg(0)` over
/// the still-live flag on exactly one of the two ABIs, and the result is a *wrong
/// value* rather than a crash, which byte-identity cannot see. On AArch64/RISC-V
/// index 4 is plainly `x4`/`a4` and no hazard exists, which is precisely why a
/// Mac-only test run cannot catch this class (`.ai/arch-abi.md`, "Three x86-64
/// foreign-call traps").
pub(crate) fn connect_arg_prologue(
    address: bool,
    scratch: impl Into<Reg>,
    host_off: usize,
    port_off: usize,
    timeout_off: usize,
    sname_off: usize,
    allow_off: usize,
) -> Vec<CodeInstruction> {
    let scratch: Reg = scratch.into();
    if address {
        vec![
            // x0 = the flat `net::Address` (plan-132): slot 0 holds the host
            // `String`'s block-relative offset, so the host is `x0 + [x0]`.
            abi::load_u64(scratch, abi::return_register(), 0),
            abi::add_registers(scratch, abi::return_register(), scratch),
            abi::store_u64(scratch, abi::stack_pointer(), host_off),
            abi::load_u64(scratch, abi::return_register(), 8),
            abi::store_u64(scratch, abi::stack_pointer(), port_off),
            abi::store_u64(abi::c_arg(1), abi::stack_pointer(), timeout_off),
            abi::store_u64(abi::c_arg(2), abi::stack_pointer(), sname_off),
            abi::store_u64(abi::c_arg(3), abi::stack_pointer(), allow_off),
        ]
    } else {
        vec![
            abi::store_u64(abi::return_register(), abi::stack_pointer(), host_off),
            abi::store_u64(abi::c_arg(1), abi::stack_pointer(), port_off),
            abi::store_u64(abi::c_arg(2), abi::stack_pointer(), timeout_off),
            abi::store_u64(abi::c_arg(3), abi::stack_pointer(), sname_off),
            abi::store_u64(abi::c_arg(4), abi::stack_pointer(), allow_off),
        ]
    }
}

/// `tls::localAddress` / `tls::remoteAddress` (plan-110-D Phase 2). `remote`
/// selects the peer endpoint over the local one.
///
/// Linux and Windows reuse the `net` address emitter unchanged: their TLS record
/// keeps the OS descriptor in the canonical handle slot, so `getsockname` /
/// `getpeername` work on it exactly as on a plain socket. macOS cannot — its
/// handle slot holds an `nw_connection` — and gets a Network.framework
/// implementation instead (plan-110-D §C4).
pub(crate) fn lower_tls_address_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
    remote: bool,
) -> Result<TlsBodyParts, String> {
    match platform.family() {
        PlatformFamily::MacOS => {
            macos::lower_tls_address_macos(symbol, platform_imports, platform, remote)
        }
        _ => crate::codegen::os::socket::shared::lower_net_address_helper(
            symbol,
            platform_imports,
            platform,
            remote,
        ),
    }
}

/// `tls::localAddress(listener)` — the `Listener` overload (bug-465).
///
/// Linux and Windows share the plaintext emitter: their TLS `Listener` keeps the
/// listening descriptor in the canonical handle slot, so `getsockname` on it is
/// the same query `tcp::localAddress(listener)` performs, and the two packages
/// report the same bytes for the same bind. macOS holds an `nw_listener` there
/// instead and needs its own path — see `lower_tls_listener_address_macos`.
pub(crate) fn lower_tls_listener_address_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<TlsBodyParts, String> {
    match platform.family() {
        PlatformFamily::MacOS => {
            macos::lower_tls_listener_address_macos(symbol, platform_imports, platform)
        }
        _ => crate::codegen::os::socket::shared::lower_net_address_helper(
            symbol,
            platform_imports,
            platform,
            false,
        ),
    }
}

/// `tls::setReadTimeout` / `tls::setWriteTimeout` (plan-110-D Phase 2). `write`
/// selects the send deadline over the receive one.
///
/// Linux and Windows push the deadline down to the OS exactly as `tcp` does --
/// their TLS record keeps the descriptor in the canonical handle slot, so
/// `setsockopt(SO_RCVTIMEO/SO_SNDTIMEO)` on it behaves identically to a plain
/// socket, and the same shared emitter serves both packages. macOS cannot:
/// Network.framework owns the socket and exposes no such knob, so the deadline
/// is stored on the connection context and applied at the semaphore waits
/// (`emit_wait_bounded`).
pub(crate) fn lower_tls_set_timeout_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
    write: bool,
) -> Result<TlsBodyParts, String> {
    match platform.family() {
        PlatformFamily::MacOS => {
            macos::lower_tls_set_timeout_macos(symbol, platform_imports, platform, write)
        }
        _ => crate::codegen::os::socket::poll::lower_net_set_timeout_helper(
            symbol,
            platform_imports,
            platform,
            write,
        ),
    }
}

pub(crate) fn lower_tls_listen_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<TlsBodyParts, String> {
    match platform.family() {
        PlatformFamily::MacOS => macos::lower_tls_listen_macos(symbol, platform_imports, platform),
        PlatformFamily::Linux => {
            openssl::lower_tls_listen_openssl(symbol, platform_imports, platform)
        }
        PlatformFamily::Windows => schannel::lower_tls_listen(symbol, platform_imports, platform),
    }
}

pub(crate) fn lower_tls_accept_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<TlsBodyParts, String> {
    match platform.family() {
        PlatformFamily::MacOS => macos::lower_tls_accept_macos(symbol, platform_imports, platform),
        PlatformFamily::Linux => {
            openssl::lower_tls_accept_openssl(symbol, platform_imports, platform)
        }
        PlatformFamily::Windows => schannel::lower_tls_accept(symbol, platform_imports, platform),
    }
}

/// `tls::read`. Bytes only — plan-110-D removed `tls::readText`, so the former
/// `text` parameter (which decoded and validated UTF-8 in the backend) is gone
/// with it. A caller that wants text decodes the returned list with
/// `encoding::utf8Decode`, which is also the only correct place to do it: a
/// stream read stops wherever the network divided the data, which need not be a
/// character boundary.
pub(crate) fn lower_tls_read_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<TlsBodyParts, String> {
    match platform.family() {
        PlatformFamily::MacOS => macos::lower_tls_read_macos(symbol, platform_imports, platform),
        PlatformFamily::Linux => {
            openssl::lower_tls_read_openssl(symbol, platform_imports, platform)
        }
        PlatformFamily::Windows => schannel::lower_tls_read(symbol, platform_imports, platform),
    }
}

pub(crate) fn lower_tls_write_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
    text: bool,
) -> Result<TlsBodyParts, String> {
    match platform.family() {
        PlatformFamily::MacOS => {
            macos::lower_tls_write_macos(symbol, platform_imports, platform, text)
        }
        PlatformFamily::Linux => {
            openssl::lower_tls_write_openssl(symbol, platform_imports, platform, text)
        }
        PlatformFamily::Windows => {
            schannel::lower_tls_write(symbol, platform_imports, platform, text)
        }
    }
}

/// plan-76-B: `tls::poll(sock[, timeoutMs]) AS Boolean` — the TLS readiness query,
/// per-backend (openssl `SSL_pending`+`poll`, schannel carry-over+`WSAPoll`, macOS
/// the outstanding-receive model).
pub(crate) fn lower_tls_poll_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<TlsBodyParts, String> {
    match platform.family() {
        PlatformFamily::MacOS => macos::lower_tls_poll_macos(symbol, platform_imports, platform),
        PlatformFamily::Linux => {
            openssl::lower_tls_poll_openssl(symbol, platform_imports, platform)
        }
        PlatformFamily::Windows => schannel::lower_tls_poll(symbol, platform_imports, platform),
    }
}

/// plan-76-C: `tls::poll(List OF RES Socket[, timeoutMs]) AS Socket` — the TLS
/// readiness multiplex. Blocks until one socket in the list is readable, then returns
/// a BORROWED pointer to the first ready one (lowest index); the list keeps ownership
/// and closes each socket on scope exit (§15.6). Empty list → `ErrInvalidArgument`;
/// expiry with none ready → `ErrTimeout` (producing call).
///
/// **Portable, backend-uniform**: rather than a per-backend fd/ring multiplex, it
/// reuses the per-backend scalar readiness predicate — it scans each socket with
/// `_mfb_rt_tls_tls_poll(rec, 0)` (non-blocking) and, when none is ready, waits a
/// bounded slice on the first socket (also via the scalar helper) before rescanning,
/// so every backend's buffered + raw readiness is honoured with no new native code.
/// The scalar helper also propagates any per-socket error (e.g. a closed socket).
/// `x0` = list ptr, `x1` = timeoutMs.
pub(crate) fn lower_tls_poll_list_helper(
    symbol: &str,
    _platform_imports: &HashMap<String, String>,
    _platform: &dyn CodegenPlatform,
) -> Result<TlsBodyParts, String> {
    let mut vregs = Vregs::new();
    let v13 = vregs.next();
    let v14 = vregs.next();
    let v9 = vregs.next();
    let v10 = vregs.next();
    let v11 = vregs.next();
    const FRAME_SIZE: usize = 64;
    const LIST_OFF: usize = 8;
    const COUNT_OFF: usize = 16;
    const DATABASE_OFF: usize = 24;
    const I_OFF: usize = 32;
    const ROUNDS_OFF: usize = 40;
    const INFINITE_OFF: usize = 48; // 1 = block until ready (omitted timeout)
    const SLICE_MS: &str = "20";
    const SCALAR: &str = TLS_POLL_SCALAR_SYMBOL;

    let invalid = format!("{symbol}_invalid");
    let timeout_lbl = format!("{symbol}_timeout");
    let mode_infinite = format!("{symbol}_mode_infinite");
    let mode_zero = format!("{symbol}_mode_zero");
    let rounds_done = format!("{symbol}_rounds_done");
    let round_loop = format!("{symbol}_round_loop");
    let scan_loop = format!("{symbol}_scan_loop");
    let scan_done = format!("{symbol}_scan_done");
    let do_wait = format!("{symbol}_do_wait");
    let found = format!("{symbol}_found");
    let done = format!("{symbol}_done");

    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel = Vec::new();
    // Loads socks[i]'s record ptr into `dst`: entry = list+HEADER+i*ENTRY_SIZE;
    // rec = load(data_base + load(entry+VALUE_OFFSET)). Uses %v13/%v14 as scratch.
    // (list ptr in LIST_OFF, data_base in DATABASE_OFF, index reg in `idx`.)
    let load_elem = |ins: &mut Vec<CodeInstruction>, dst: Reg, idx: Reg| {
        ins.extend([
            abi::load_u64(&v13, abi::stack_pointer(), LIST_OFF),
            abi::move_immediate(&v14, "Integer", &COLLECTION_ENTRY_SIZE.to_string()),
            abi::multiply_registers(&v14, idx, &v14),
            abi::add_immediate(&v13, &v13, COLLECTION_HEADER_SIZE),
            abi::add_registers(&v13, &v13, &v14),
            abi::load_u64(&v13, &v13, COLLECTION_ENTRY_OFFSET_VALUE_OFFSET),
            abi::load_u64(&v14, abi::stack_pointer(), DATABASE_OFF),
            abi::add_registers(&v13, &v14, &v13),
            abi::load_u64(dst, &v13, 0),
        ]);
    };
    ins.extend([
        abi::store_u64(abi::return_register(), abi::stack_pointer(), LIST_OFF),
        // count = socks.count; reject empty.
        abi::load_u64(&v9, abi::return_register(), COLLECTION_OFFSET_COUNT),
        abi::compare_immediate(&v9, "0"),
        abi::branch_eq(&invalid),
        abi::store_u64(&v9, abi::stack_pointer(), COUNT_OFF),
        // data_base = list + HEADER + capacity * ENTRY_SIZE (kind-0 resource list).
        abi::load_u64(&v10, abi::return_register(), COLLECTION_OFFSET_CAPACITY),
        abi::move_immediate(&v11, "Integer", &COLLECTION_ENTRY_SIZE.to_string()),
        abi::multiply_registers(&v10, &v10, &v11),
        abi::add_immediate(&v11, abi::return_register(), COLLECTION_HEADER_SIZE),
        abi::add_registers(&v11, &v11, &v10),
        abi::store_u64(&v11, abi::stack_pointer(), DATABASE_OFF),
        // Timeout → mode: sentinel = infinite (block); <0 = invalid; 0 = one scan,
        // no wait; >0 = ceil(t / SLICE) rounds.
        abi::store_u64(abi::ZERO, abi::stack_pointer(), INFINITE_OFF),
    ]);
    ins.extend(route_timeout(abi::c_arg(1), v10, &mode_infinite, &invalid));
    ins.extend([
        abi::branch_eq(&mode_zero),
        // rounds = (t + SLICE - 1) / SLICE
        abi::move_immediate(&v10, "Integer", SLICE_MS),
        abi::add_immediate(abi::c_arg(1), abi::c_arg(1), 19),
        abi::unsigned_divide_registers(&v9, abi::c_arg(1), &v10),
        abi::store_u64(&v9, abi::stack_pointer(), ROUNDS_OFF),
        abi::branch(&rounds_done),
        abi::label(&mode_infinite),
        abi::move_immediate(&v9, "Integer", "1"),
        abi::store_u64(&v9, abi::stack_pointer(), INFINITE_OFF),
        abi::branch(&rounds_done),
        abi::label(&mode_zero),
        abi::move_immediate(&v9, "Integer", "1"),
        abi::store_u64(&v9, abi::stack_pointer(), ROUNDS_OFF),
        abi::label(&rounds_done),
        abi::label(&round_loop),
        // Scan every socket non-blocking.
        abi::move_immediate(&v9, "Integer", "0"),
        abi::store_u64(&v9, abi::stack_pointer(), I_OFF),
        abi::label(&scan_loop),
        abi::load_u64(&v9, abi::stack_pointer(), I_OFF),
        abi::load_u64(&v10, abi::stack_pointer(), COUNT_OFF),
        abi::compare_registers(&v9, &v10),
        abi::branch_ge(&scan_done),
    ]);
    load_elem(&mut ins, abi::return_register(), v9.into());
    ins.extend([
        abi::move_immediate(abi::c_arg(1), "Integer", "0"), // non-blocking check
        abi::branch_link(SCALAR),
        // Propagate any scalar error (closed socket etc.).
        abi::compare_immediate(RESULT_TAG_REGISTER, RESULT_OK_TAG),
        abi::branch_ne(&done),
        abi::compare_immediate(RESULT_VALUE_REGISTER, "1"),
        abi::branch_eq(&found),
        abi::load_u64(&v9, abi::stack_pointer(), I_OFF),
        abi::add_immediate(&v9, &v9, 1),
        abi::store_u64(&v9, abi::stack_pointer(), I_OFF),
        abi::branch(&scan_loop),
        abi::label(&scan_done),
        // None ready. Infinite mode always waits; otherwise decrement rounds and
        // raise ErrTimeout when exhausted (zero mode: rounds 1 → 0 → timeout, no wait).
        abi::load_u64(&v9, abi::stack_pointer(), INFINITE_OFF),
        abi::compare_immediate(&v9, "1"),
        abi::branch_eq(&do_wait),
        abi::load_u64(&v9, abi::stack_pointer(), ROUNDS_OFF),
        abi::subtract_immediate(&v9, &v9, 1),
        abi::store_u64(&v9, abi::stack_pointer(), ROUNDS_OFF),
        abi::compare_immediate(&v9, "0"),
        abi::branch_le(&timeout_lbl),
        abi::label(&do_wait),
        // Wait a bounded slice on socket 0 (via the scalar helper) before rescanning.
        abi::move_immediate(&v9, "Integer", "0"),
    ]);
    load_elem(&mut ins, abi::return_register(), v9.into());
    ins.extend([
        abi::move_immediate(abi::c_arg(1), "Integer", SLICE_MS),
        abi::branch_link(SCALAR),
        abi::compare_immediate(RESULT_TAG_REGISTER, RESULT_OK_TAG),
        abi::branch_ne(&done), // propagate a wait-time error
        abi::branch(&round_loop),
        abi::label(&found),
        // Return socks[i] (borrowed) — the list still owns/closes it.
        abi::load_u64(&v9, abi::stack_pointer(), I_OFF),
    ]);
    load_elem(&mut ins, RESULT_VALUE_REGISTER, v9.into());
    ins.extend([
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
        abi::branch(&done),
    ]);
    rel.push(internal_branch(symbol, SCALAR));
    ins.push(abi::label(&invalid));
    emit_fail(symbol, "ErrInvalidArgument", &mut ins, &mut rel, &done);
    ins.push(abi::label(&timeout_lbl));
    emit_fail(symbol, "ErrTimeout", &mut ins, &mut rel, &done);
    ins.extend([abi::label(&done), abi::return_()]);
    Ok((ins, rel, FRAME_SIZE))
}

pub(crate) fn lower_tls_close_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<TlsBodyParts, String> {
    match platform.family() {
        PlatformFamily::MacOS => macos::lower_tls_close_macos(symbol, platform_imports, platform),
        PlatformFamily::Linux => {
            openssl::lower_tls_close_openssl(symbol, platform_imports, platform)
        }
        PlatformFamily::Windows => schannel::lower_tls_close(symbol, platform_imports, platform),
    }
}

pub(crate) fn lower_tls_close_listener_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<TlsBodyParts, String> {
    match platform.family() {
        PlatformFamily::MacOS => {
            macos::lower_tls_close_listener_macos(symbol, platform_imports, platform)
        }
        PlatformFamily::Linux => {
            openssl::lower_tls_close_listener_openssl(symbol, platform_imports, platform)
        }
        PlatformFamily::Windows => {
            schannel::lower_tls_close_listener(symbol, platform_imports, platform)
        }
    }
}

// ===========================================================================
// macOS backend: Network.framework over a dispatch-semaphore synchronous bridge
// ===========================================================================

pub(crate) fn macos_tls_data_objects(server: bool) -> Vec<CodeDataObject> {
    macos::data_objects(server)
}

#[cfg(test)]
mod verify_callback_tests {
    use super::*;
    use crate::arch::ops::CodeOp;

    /// bug-477: the callback must forgive EXACTLY the three trust-anchor codes.
    ///
    /// The failure this pins is not hypothetical — it is the design the bug
    /// document originally specified. Widening this set (or, worse, returning 1
    /// unconditionally) turns `allowSelfSigned` from "do not require a trusted
    /// root" into "do not verify", and no positive fixture can tell the two
    /// apart: a self-signed certificate is accepted either way.
    #[test]
    fn forgives_only_the_three_trust_anchor_codes() {
        let f = tls_verify_callback_function();
        let compared: Vec<String> = f
            .instructions
            .iter()
            .filter(|i| i.op == CodeOp::CmpImm)
            .filter_map(|i| i.get("rhs").map(|v| v.to_string()))
            .collect();
        assert_eq!(
            compared,
            vec![
                "0".to_string(), // the preverify_ok fast path
                X509_V_ERR_DEPTH_ZERO_SELF_SIGNED_CERT.to_string(),
                X509_V_ERR_SELF_SIGNED_CERT_IN_CHAIN.to_string(),
                X509_V_ERR_UNABLE_TO_GET_ISSUER_CERT_LOCALLY.to_string(),
            ],
            "bug-477: the verify callback must test preverify_ok and then exactly \
             X509_V_ERR 18/19/20 — a hostname mismatch (62) and an expiry (9/10) \
             must fall through to the reject path"
        );
    }

    /// The callback returns its result in the **C** return register, which on
    /// x86-64 SysV is `rax` while `return_register()` is `rdi`. Writing the wrong
    /// one is silent and would leave OpenSSL reading a garbage verdict — the same
    /// class as the Win64 `c_result` bug recorded in `.ai/arch-abi.md`.
    #[test]
    fn returns_its_verdict_in_the_c_return_register() {
        let f = tls_verify_callback_function();
        let verdicts: Vec<String> = f
            .instructions
            .iter()
            .filter(|i| i.op == CodeOp::MovImm)
            .filter(|i| i.get("dst").as_deref() == Some(&abi::c_return(0).to_string()[..]))
            .filter_map(|i| i.get("value").map(|v| v.to_string()))
            .collect();
        assert_eq!(
            verdicts,
            vec!["1".to_string(), "0".to_string()],
            "bug-477: the callback must write 1 (continue) and 0 (abort) into the C \
             return register, not the MFB one"
        );
    }
}
