// Regression guard for bug-414 item (2): the Schannel `tls::read`/`tls::read`
// entry must reject `maxBytes <= 0` with `ErrInvalidArgument`, matching the
// OpenSSL backend (`openssl.rs`, which branches to an `_invalid` exit emitting
// `ERR_INVALID_ARGUMENT`). Before the fix the Schannel read had no such guard:
// `maxBytes == 0` ran a full blocking recv+DecryptMessage then served 0 bytes as
// OK, and a negative `maxBytes` routed to `alloc_fail`/`ErrOutOfMemory` — a
// cross-platform divergence from Linux/macOS. This lowers the read helper and
// pins the presence of the ErrInvalidArgument exit so it cannot silently
// regress. Runtime proof of the Schannel path is Windows-only (box 2230).
// --- codegen tier imports (migration) ---
use super::*;
use crate::arch::ops::CodeOp;
use crate::codegen::engine::mir;
use crate::codegen::engine::tests::TestPlatform;
use std::collections::HashMap;
/// The Schannel read helper emits an `ErrInvalidArgument` failure exit, produced
/// only by `emit_fail(ERR_INVALID_ARGUMENT_*)` — which relocates the error
/// message data symbol. bug-414 (2): before the fix no such exit existed.
fn reads_reject_invalid_maxbytes() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (_ins, rel, _slots) =
        lower_tls_read("t_read", &imports, &TestPlatform).expect("lower schannel tls::read");
    let invalid_argument_symbol =
        crate::codegen::registry::runtime_error_emission("ErrInvalidArgument")
            .expect("errorCode name")
            .1;
    assert!(
        rel.iter().any(|r| r.to == invalid_argument_symbol),
        "bug-414: schannel tls::read must reject maxBytes <= 0 with ErrInvalidArgument"
    );
}

// plan-110-D: one form now, `tls::read` being bytes-only.
#[test]
fn read_rejects_nonpositive_maxbytes() {
    reads_reject_invalid_maxbytes();
}

// bug-461 pinned that the Schannel listener accepted a PKCS#1 key as well as PKCS#8,
// by the labels of its CryptoAPI fallback (`key_pkcs1` / `key_decoded`). bug-864
// moved the decision out of every backend: `__tls_listen` (MFBASIC) reads either
// encoding and hands `listenKey` one PKCS#8 `PrivateKeyInfo` for RSA and EC alike,
// so the Windows half of bug-461's contract is now "one import, of the PKCS#8 blob,
// whatever the file's encoding" -- pinned here. The encoding side is proven at run
// time by `tests/net/rt_tls_listen_key_formats.rs` (PKCS#1 and PKCS#8 served), and
// the Windows handshake on box 206 (bug doc).
//
// bug-864 also requires that the stored key is never left behind: every failure
// exit after the import deletes it (`NCryptDeleteKey`), and a key-store refusal
// raises the bug-1137 message rather than the generic one.
#[test]
fn listen_imports_every_key_as_one_named_cng_pkcs8_key() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, rel, _slots) =
        lower_tls_listen("t_listen", &imports, &TestPlatform).expect("lower schannel tls::listen");
    let calls = |name: &str| {
        let target = format!("_{name}");
        ins.iter()
            .filter(|i| i.get("target").as_deref() == Some(target.as_str()))
            .count()
    };
    assert_eq!(
        calls("NCryptImportKey"),
        1,
        "one key import, for every key type"
    );
    for gone in [
        "CryptDecodeObjectEx",
        "CryptImportKey",
        "CryptAcquireContextW",
    ] {
        assert_eq!(
            calls(gone),
            0,
            "{gone}: the CryptoAPI RSA-only key path is gone"
        );
    }
    assert!(
        rel.iter().any(|r| r.to == sym(NCRYPT_PKCS8_BLOB)),
        "the import must name the PKCS#8 blob type"
    );
    // One cleanup per failure exit that can follow the import (the generic
    // ErrTlsFailed exit and the key-store exit).
    assert_eq!(
        calls("NCryptDeleteKey"),
        2,
        "every failed listen deletes a stored key"
    );
    assert!(
        rel.iter().any(|r| r.to == KEYSTORE_MESSAGE_SYMBOL),
        "bug-1137: a key-store refusal raises the profile message"
    );
    // bug-1150: each failure exit releases what WORK holds before the block goes
    // back to the arena at `done`: the credential handle and the certificate context.
    assert_eq!(
        calls("FreeCredentialsHandle"),
        2,
        "every failed listen frees an acquired credential"
    );
    assert_eq!(
        calls("CertFreeCertificateContext"),
        2,
        "every failed listen frees the certificate context it created"
    );
    let (close, _rel, _slots) =
        lower_tls_close_listener("t_close", &imports, &TestPlatform).expect("lower closeListener");
    assert_eq!(
        close
            .iter()
            .filter(|i| i.get("target").as_deref() == Some("_NCryptDeleteKey"))
            .count(),
        1,
        "closeListener deletes the listener's stored key"
    );
}

// bug-597: Winsock's `getaddrinfo`, like glibc's, refuses a NULL node together
// with a NULL service, so the empty-host bind-all `tls::listen` could never
// resolve. The bind-all path stages the C string "0" (0x30) as the service, and
// nothing between `resolved` and the call may zero it. Execution proof is
// Windows-only (box 2230).
#[test]
fn listen_bind_all_passes_a_non_null_service() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, _rel, _slots) =
        lower_tls_listen("t_listen", &imports, &TestPlatform).expect("lower schannel tls::listen");
    let at = |label: &str| {
        ins.iter()
            .position(|i| i.op == CodeOp::Label && i.get("name").as_deref() == Some(label))
            .unwrap_or_else(|| panic!("missing label {label}"))
    };
    let (null_host, resolved) = (at("t_listen_null_host"), at("t_listen_resolved"));
    assert!(
        ins[null_host..resolved]
            .iter()
            .any(|i| i.op == CodeOp::MovImm && i.get("value").as_deref() == Some("48")),
        "bug-597: the bind-all path must stage the service string \"0\""
    );
    let service_reg = abi::c_arg(1).to_string();
    let zeroed_service = ins[resolved..].iter().take(8).any(|i| {
        i.op == CodeOp::MovImm
            && i.get("dst").as_deref() == Some(service_reg.as_str())
            && i.get("value").as_deref() == Some("0")
    });
    assert!(
        !zeroed_service,
        "bug-597: getaddrinfo's service argument must not be a literal NULL"
    );
}

// bug-483: the Schannel `tls::write` collapsed every `send` failure into
// `ErrNetworkFailed`. Measured on box 2230 before the fix, an MFBASIC TLS server
// writing to a client that had gone away reported "Network operation failed
// before a connection was established" — for a connection that WAS established
// and had been used — where the OpenSSL backend reported `ErrConnectionClosed`,
// which is what `mfb man tls write` and `mfb man tcp write` both state.
//
// The same arm swallowed the `tls::setWriteTimeout` deadline: `SO_SNDTIMEO`
// expiry is `WSAETIMEDOUT` (10060) on Winsock, and `mfb man tls setWriteTimeout`
// says a write that reaches its deadline raises `ErrTimeout`. The read side was
// taught exactly this in plan-110-D; the write side never was.
//
// Windows codegen cannot be executed from this host, so this lowering test is
// the instrument that covers the change here (`.ncodesum` only says a hash
// moved). Runtime proof is box 2230, recorded in the bug document.
#[test]
fn write_classifies_the_winsock_error_behind_a_failed_send() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    for text in [false, true] {
        let (ins, rel, _slots) = lower_tls_write("t_write", &imports, &TestPlatform, text)
            .expect("lower schannel tls::write");
        let has_label = |name: &str| ins.iter().any(|i| i.get("name").as_deref() == Some(name));
        assert!(
            has_label("t_write_send_fail"),
            "`send` needs a failure arm of its own to classify (text={text})"
        );
        for arm in ["t_write_peer_closed", "t_write_timed_out"] {
            assert!(has_label(arm), "missing {arm} (text={text})");
        }
        // The positive half, and the one that matters: `EncryptMessage`'s own
        // negative return and any unrecognised Winsock error are NOT transport
        // failures and must keep the code they always had. A fix that routed
        // every write failure to `ErrConnectionClosed` would pass the runtime
        // proof and be a worse bug than the one it replaced.
        for code in [
            "ErrConnectionClosed",
            "ErrTimeout",
            "ErrNetworkFailed",
            "ErrResourceClosed",
        ] {
            let symbol = crate::codegen::registry::runtime_error_emission(code)
                .expect("errorCode name")
                .1;
            assert!(
                rel.iter().any(|r| r.to == symbol),
                "schannel tls::write must keep {code} reachable (text={text})"
            );
        }
    }
}

// bug-564 (found while measuring its OPEN finding on box 2230): a peer that sent
// close_notify and kept its socket open — a TLS half-close, which is what
// `openssl s_client` and .NET `SslStream.ShutdownAsync` both do — hung the
// Schannel `tls::read` forever. `DecryptMessage` reports close_notify as
// SEC_I_CONTEXT_EXPIRED (0x00090317), a SUCCESS status with no plaintext, and the
// read loop treated it as an empty record and went back to a `recv` that only the
// peer's FIN could end. OpenSSL and Network.framework both raise
// `ErrConnectionClosed` at that point.
//
// Pinned three ways: the status routes to an exit that records the close in the
// state block; a later read raises from that record before it can reach `recv`;
// and `tls::poll` reports such a socket readable, since the next read will not
// block. Execution proof is Windows-only (box 2230).
#[test]
fn a_close_notify_ends_the_read_and_stays_ended() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let peer_closed = st::PEER_CLOSED.to_string();
    let position = |ins: &[CodeInstruction], what: &str, f: &dyn Fn(&CodeInstruction) -> bool| {
        ins.iter()
            .position(|i| f(i))
            .unwrap_or_else(|| panic!("missing {what}"))
    };
    let label_at = |ins: &[CodeInstruction], name: &str| {
        position(ins, name, &|i| {
            i.op == CodeOp::Label && i.get("name").as_deref() == Some(name)
        })
    };

    let (ins, _rel, _slots) =
        lower_tls_read("t_read", &imports, &TestPlatform).expect("lower schannel tls::read");
    let status_check = position(&ins, "a SEC_I_CONTEXT_EXPIRED arm", &|i| {
        i.op == CodeOp::CmpImm && i.get("rhs").as_deref() == Some(SEC_I_CONTEXT_EXPIRED)
    });
    assert!(
        ins[status_check + 1].op == CodeOp::BranchEq
            && ins[status_check + 1].get("target").as_deref() == Some("t_read_context_expired"),
        "DecryptMessage's SEC_I_CONTEXT_EXPIRED must leave the read loop"
    );
    let (expired, peer) = (
        label_at(&ins, "t_read_context_expired"),
        label_at(&ins, "t_read_peer"),
    );
    // The record is made at the COMMON `peer` exit, which the close_notify arm
    // falls into: since the 2026-09-25 owner decision, every read that raises
    // ErrConnectionClosed (close_notify, or the transport's own end of stream)
    // must leave the flag set for `tls::write`, not only the close_notify one.
    assert!(
        expired < peer
            && ins[expired + 1..peer].iter().all(|i| i.op != CodeOp::Label)
            && ins[peer + 1..]
                .iter()
                .take_while(|i| i.op != CodeOp::Label)
                .any(|i| i.op == CodeOp::StrU64
                    && i.get("offset").as_deref() == Some(&peer_closed)
                    && i.get("src").as_deref() != Some(abi::ZERO_SPELLING)),
        "the close_notify exit must fall into the ErrConnectionClosed exit, which records \
         PEER_CLOSED for every read that reports the close"
    );
    let sticky = position(&ins, "a PEER_CLOSED check at read entry", &|i| {
        i.op == CodeOp::LdrU64 && i.get("offset").as_deref() == Some(&peer_closed)
    });
    assert!(
        sticky < label_at(&ins, "t_read_dloop")
            && ins[sticky..sticky + 3]
                .iter()
                .any(|i| i.op == CodeOp::BranchNe
                    && i.get("target").as_deref() == Some("t_read_peer")),
        "a read after the close_notify must raise before it reaches recv"
    );

    let (ins, _rel, _slots) =
        lower_tls_poll("t_poll", &imports, &TestPlatform).expect("lower schannel tls::poll");
    let sticky = position(&ins, "a PEER_CLOSED check in poll", &|i| {
        i.op == CodeOp::LdrU64 && i.get("offset").as_deref() == Some(&peer_closed)
    });
    assert!(
        sticky < label_at(&ins, "t_poll_poll_infinite")
            && ins[sticky..sticky + 3]
                .iter()
                .any(|i| i.op == CodeOp::BranchNe
                    && i.get("target").as_deref() == Some("t_poll_ready")),
        "tls::poll must report a socket whose close_notify was consumed as readable"
    );
}

// bug-564 (found on box 2230 while measuring its OPEN finding): a second
// `tls::connect` in one Windows process crashed with 0xC0000005 inside
// `_mfb_arena_alloc` (`rt-behavior/tls/tls-poll-rt` never printed `loop=`,
// `tls-poll-list-rt` printed nothing). The connect body mints its vregs from
// `%v0`, so its host-C-string `HelperScratch` pointer was `%v9` — the very name
// `emit_free_buffer_guarded` hard-coded for the pointer it frees. The success
// path's free of the 64 KiB wide server name therefore overwrote the scratch
// pointer, and `done` freed that 64 KiB block AGAIN as an 8-byte one: it went
// onto the 16-byte quick bin while still linked in large bin 0, the next
// connect's host string was carved from it, and "8.8.8.8" became a bin link
// (captured at the fault: r10 = 0x382E382E382E38).
//
// Pinned on the connect body itself: across every path, the only writes to the
// vreg the scratch release frees are its null-init and the allocation capture.
#[test]
fn connect_keeps_its_host_scratch_pointer_intact_to_the_release() {
    mir::set_backend(&crate::arch::x86_64::backend::X86_64_BACKEND);
    // The real Windows platform, because the generic test platform cannot lower
    // this body. It refuses an import the plan did not declare, so declare each
    // one it names (the library is irrelevant to the vreg flow under test).
    let windows = crate::target::win_x86_64::code::Platform;
    let lower = |address: bool| {
        let mut imports: HashMap<String, String> = HashMap::new();
        loop {
            match lower_tls_connect("t_c", &imports, &windows, address) {
                Ok(parts) => return parts,
                Err(e) => {
                    let name = e
                        .strip_prefix("runtime helper requires ")
                        .and_then(|r| r.strip_suffix(" import"))
                        .unwrap_or_else(|| panic!("lower schannel tls::connect: {e}"));
                    assert!(
                        imports
                            .insert(name.to_string(), "ws2_32.dll".to_string())
                            .is_none(),
                        "{name} was already declared: {e}"
                    );
                }
            }
        }
    };
    for address in [false, true] {
        let (ins, _rel, _s) = lower(address);
        let kept = ins
            .iter()
            .position(|i| {
                i.op == CodeOp::Label && i.get("name").as_deref() == Some("t_c_scratch_kept_0")
            })
            .expect("connect releases its host scratch at `done`");
        // `emit_helper_scratch_release` ends `mov arg0, pointer; mov arg1, size;
        // <free>` before the `kept` label: the pointer is the second-to-last
        // vreg-to-argument move.
        let arg_moves: Vec<String> = ins[..kept]
            .iter()
            .filter(|i| {
                i.op == CodeOp::Mov
                    && i.get("src").is_some_and(|s| s.starts_with("%v"))
                    && i.get("dst").is_some_and(|d| !d.starts_with("%v"))
            })
            .filter_map(|i| i.get("src").map(|s| s.to_string()))
            .collect();
        let freed = arg_moves[arg_moves.len() - 2].clone();
        let writers: Vec<String> = ins
            .iter()
            .filter(|i| i.get("dst").as_deref() == Some(freed.as_str()))
            .map(|i| format!("{:?} {:?}", i.op, i.get("src").or(i.get("base"))))
            .collect();
        assert_eq!(
            writers.len(),
            2,
            "(address={address}) the host scratch pointer {freed} may be written only by its \
             null-init and its allocation capture, or the release frees whatever overwrote \
             it; writers: {writers:?}"
        );
    }
}

// bug-564 (owner decision 2026-09-25): once `tls::read` has reported the peer's
// close, every later `tls::write` raises `ErrConnectionClosed` on every target.
// Schannel's write checks the state block's PEER_CLOSED before any call, so it
// neither allocates its send buffer nor encrypts. It raises through an exit of
// its own, because the send-failure exit runs after the buffer exists.
#[test]
fn a_read_that_reports_the_close_makes_every_later_write_raise() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let peer_closed = st::PEER_CLOSED.to_string();
    for text in [false, true] {
        let (ins, _rel, _s) = lower_tls_write("t_write", &imports, &TestPlatform, text)
            .expect("lower schannel tls::write");
        let check = ins
            .iter()
            .position(|i| {
                i.op == CodeOp::LdrU64 && i.get("offset").as_deref() == Some(&peer_closed)
            })
            .unwrap_or_else(|| panic!("tls::write (text={text}) must read PEER_CLOSED"));
        let target = ins[check..(check + 4).min(ins.len())]
            .iter()
            .find(|i| i.op == CodeOp::BranchNe)
            .and_then(|i| i.get("target"))
            .unwrap_or_else(|| panic!("tls::write (text={text}): a set flag must branch away"));
        let exit = ins
            .iter()
            .position(|i| {
                i.op == CodeOp::Label && i.get("name").as_deref() == Some(target.as_str())
            })
            .expect("the flag's exit exists");
        let raises_closed = ins[exit + 1..]
            .iter()
            .take_while(|i| i.op != CodeOp::Label)
            .any(|i| {
                i.op == CodeOp::BranchLink || i.op == CodeOp::Branch || i.op == CodeOp::MovImm
            });
        assert!(
            raises_closed,
            "tls::write (text={text}): the flag's exit must raise"
        );
        let first_call = ins
            .iter()
            .position(|i| matches!(i.op, CodeOp::BranchLink | CodeOp::BranchLinkRegister))
            .expect("tls::write calls something");
        assert!(
            check < first_call,
            "tls::write (text={text}): the PEER_CLOSED check (index {check}) must precede the \
             first call ({first_call}), so no send buffer is allocated"
        );
    }
}

// bug-564 (found on box 2230 while pinning the write rule): Schannel
// `tls::write` allocated its send buffer (stream header + max message + trailer,
// about 16 KiB) on every call and never released it, on success or failure. 20000
// five-byte writes to a live peer reached a 400 MB peak working set. Every exit
// reached after the allocation must release it; the exits before it must not.
#[test]
fn write_releases_its_send_buffer_on_every_exit_after_allocating_it() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    for text in [false, true] {
        let (ins, _rel, _s) = lower_tls_write("t_write", &imports, &TestPlatform, text)
            .expect("lower schannel tls::write");
        let frees_in = |label: &str| {
            let at = ins
                .iter()
                .position(|i| i.op == CodeOp::Label && i.get("name").as_deref() == Some(label))
                .unwrap_or_else(|| panic!("missing label {label}"));
            ins[at + 1..]
                .iter()
                .take_while(|i| {
                    i.op != CodeOp::Label
                        || i.get("name").is_some_and(|n| n.contains("buf_free_skip"))
                })
                .any(|i| {
                    i.op == CodeOp::BranchLink
                        && i.get("target").as_deref()
                            == Some(crate::codegen::error::constants::ARENA_FREE_SYMBOL)
                })
        };
        for exit in [
            "t_write_wdone",
            "t_write_peer_closed",
            "t_write_timed_out",
            "t_write_fail",
        ] {
            assert!(
                frees_in(exit),
                "tls::write (text={text}): `{exit}` runs after the send buffer exists and must release it"
            );
        }
        for exit in ["t_write_closed", "t_write_peer_gone", "t_write_alloc_fail"] {
            assert!(
                !frees_in(exit),
                "tls::write (text={text}): `{exit}` runs before the send buffer exists"
            );
        }
    }
}

// bug-564 (found while pinning the write rule, owner rule "all errors in all
// targets should be the same"): a peer that resets the connection made the
// Schannel `tls::read` raise ErrNetworkFailed ("failed before a connection was
// established"), where macOS raises ErrConnectionClosed for the same event and
// the write side on this backend already maps the same Winsock codes to it.
#[test]
fn read_names_a_reset_peer_connection_closed() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, _rel, _s) =
        lower_tls_read("t_read", &imports, &TestPlatform).expect("lower schannel tls::read");
    for code in ["10054", "10053", "10058"] {
        let routed = ins.windows(2).any(|w| {
            w[0].op == CodeOp::CmpImm
                && w[0].get("rhs").as_deref() == Some(code)
                && w[1].op == CodeOp::BranchEq
                && w[1].get("target").as_deref() == Some("t_read_peer")
        });
        assert!(
            routed,
            "Winsock {code} after recv must raise ErrConnectionClosed"
        );
    }
}

// bug-748: an AcceptSecurityContext that returned SEC_E_INCOMPLETE_MESSAGE on the
// FIRST call created no context, but FIRSTF ("a context exists") was set before
// the incomplete branch, so the retry handed ASC a handle it never filled in and
// a ClientHello that arrived in more than one piece failed with ErrTlsFailed.
// The incomplete branch back to `hs_read` must come before the FIRSTF store.
// Execution proof is box 2230 (bug-748 doc).
#[test]
fn accept_retries_an_incomplete_first_call_without_a_context() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, _rel, _slots) =
        lower_tls_accept("t_a", &imports, &TestPlatform).expect("lower schannel tls::accept");
    let asc = ins
        .iter()
        .position(|i| i.op == CodeOp::Label && i.get("name").as_deref() == Some("t_a_hs_asc"))
        .expect("missing t_a_hs_asc");
    // FIRSTF is the frame slot at 48; the store of 1 is the only non-zero one.
    let firstf_set = ins[asc..]
        .iter()
        .position(|i| {
            i.op == CodeOp::StrU64
                && i.get("offset").as_deref() == Some("48")
                && i.get("src").as_deref() != Some(abi::ZERO_SPELLING)
        })
        .map(|n| n + asc)
        .expect("the FIRSTF store after AcceptSecurityContext");
    let retry = ins[asc..]
        .iter()
        .position(|i| i.op == CodeOp::BranchEq && i.get("target").as_deref() == Some("t_a_hs_read"))
        .map(|n| n + asc)
        .expect("the SEC_E_INCOMPLETE_MESSAGE retry");
    assert!(
        retry < firstf_set,
        "an incomplete ASC must retry before FIRSTF is set, so the retry passes no context"
    );
}

// bug-739: the handshake's SO_RCVTIMEO/SO_SNDTIMEO bounded each recv/send, so a
// peer that trickled its ClientHello held accept indefinitely. Before every
// handshake recv (`hs_read`) and every ASC pass that may send (`hs_asc`) the
// socket timeouts are re-armed to the time LEFT before one GetTickCount64
// deadline. Execution proof is box 2230 (bug-739 doc).
#[test]
fn accept_rearms_the_handshake_timeouts_to_the_time_left() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, _rel, _slots) =
        lower_tls_accept("t_a", &imports, &TestPlatform).expect("lower schannel tls::accept");
    let at = |name: &str| {
        ins.iter()
            .position(|i| i.op == CodeOp::Label && i.get("name").as_deref() == Some(name))
            .unwrap_or_else(|| panic!("missing label {name}"))
    };
    let next_call = |from: usize, name: &str| {
        ins[from..]
            .iter()
            .position(|i| i.op == CodeOp::BranchLink && i.get("target").as_deref() == Some(name))
            .map(|n| n + from)
            .unwrap_or_else(|| panic!("no {name} after {from}"))
    };
    for (label, io) in [
        ("t_a_hs_read", "_recv"),
        ("t_a_hs_asc", "_AcceptSecurityContext"),
    ] {
        let start = at(label);
        let end = next_call(start, io);
        for want in ["_GetTickCount64", "_setsockopt"] {
            assert!(
                ins[start..end].iter().any(|i| i.op == CodeOp::BranchLink
                    && i.get("target").as_deref() == Some(want)),
                "{label} must re-arm the socket timeouts ({want}) before {io}"
            );
        }
    }
}

// bug-1146: Windows never negotiated TLS 1.3 because both credentials were the
// legacy `SCHANNEL_CRED` (`dwVersion` 4), which Schannel caps at TLS 1.2. Measured
// on box 206: a TLS 1.3-only client failed the server handshake 0x80090331. Both
// `tls::listen` and `tls::connect` now hand `AcquireCredentialsHandleW` an
// `SCH_CREDENTIALS` (`dwVersion` 5) whose one `TLS_PARAMETERS` disables every
// protocol below TLS 1.2 (the floor the spec states for every backend). This pins
// the x64 field offsets the struct is written at — dwVersion +0, cCreds +8,
// paCred +16, dwFlags +52, cTlsParameters +56, pTlsParameters +64, and
// TLS_PARAMETERS.grbitDisabledProtocols +16 — and that nothing is written at the
// legacy `SCHANNEL_CRED` dwFlags (+72) any more. Execution proof is box 206 (bug
// doc).
fn credential_stores(
    ins: &[CodeInstruction],
) -> (HashMap<usize, String>, HashMap<usize, usize>, Vec<usize>) {
    // Up to the AcquireCredentialsHandleW call: u32 stores of a constant
    // (offset -> value), u64 stores of `base + imm` (offset -> imm), and every
    // arena (vreg-based) u32 store offset.
    let end = ins
        .iter()
        .position(|i| {
            i.fields.iter().any(|(k, _)| {
                i.get(k)
                    .is_some_and(|v| v.contains("AcquireCredentialsHandleW"))
            })
        })
        .expect("an AcquireCredentialsHandleW call");
    let def = |at: usize, reg: &str| {
        ins[..at]
            .iter()
            .rev()
            .find(|i| i.get("dst").as_deref() == Some(reg))
            .cloned()
    };
    let (mut consts, mut addrs, mut u32_offsets) = (HashMap::new(), HashMap::new(), Vec::new());
    for (at, i) in ins[..end].iter().enumerate() {
        let arena = i.get("base").is_some_and(|b| b.starts_with("%v"));
        if !arena || !matches!(i.op, CodeOp::StrU32 | CodeOp::StrU64) {
            continue;
        }
        let offset: usize = i.get("offset").unwrap().parse().unwrap();
        let src = i.get("src").unwrap().to_string();
        let defined = def(at, &src);
        if i.op == CodeOp::StrU32 {
            u32_offsets.push(offset);
            if let Some(d) = defined.filter(|d| d.op == CodeOp::MovImm) {
                consts.insert(offset, d.get("value").unwrap().to_string());
            }
        } else if let Some(d) = defined.filter(|d| d.op == CodeOp::AddImm) {
            addrs.insert(offset, d.get("imm").unwrap().parse().unwrap());
        }
    }
    (consts, addrs, u32_offsets)
}

fn assert_sch_credentials(who: &str, ins: &[CodeInstruction], cred: usize, params: usize) {
    let (consts, addrs, u32_offsets) = credential_stores(ins);
    assert_eq!(
        consts.get(&cred).map(String::as_str),
        Some("5"),
        "{who}: dwVersion must be SCH_CREDENTIALS_VERSION (5), not SCHANNEL_CRED's 4"
    );
    assert!(
        u32_offsets.contains(&(cred + 52)),
        "{who}: dwFlags lives at +52"
    );
    assert!(
        !u32_offsets.contains(&(cred + 72)),
        "{who}: nothing may be written at the legacy SCHANNEL_CRED dwFlags (+72)"
    );
    assert_eq!(
        consts.get(&(cred + 56)).map(String::as_str),
        Some("1"),
        "{who}: cTlsParameters = 1"
    );
    assert_eq!(
        addrs.get(&(cred + 64)),
        Some(&params),
        "{who}: pTlsParameters"
    );
    assert_eq!(
        consts.get(&(params + 16)).map(String::as_str),
        Some("1023"),
        "{who}: TLS_PARAMETERS.grbitDisabledProtocols disables PCT/SSL2/SSL3/TLS1.0/TLS1.1"
    );
}

#[test]
fn both_credentials_are_sch_credentials_that_allow_tls13() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (listen, _rel, _slots) =
        lower_tls_listen("t_listen", &imports, &TestPlatform).expect("lower schannel tls::listen");
    assert_sch_credentials("tls::listen", &listen, stl::SC_CRED, stl::TLS_PARAMS);
    let (consts, addrs, _) = credential_stores(&listen);
    assert_eq!(
        consts.get(&(stl::SC_CRED + 8)).map(String::as_str),
        Some("1"),
        "listen: cCreds"
    );
    assert_eq!(
        addrs.get(&(stl::SC_CRED + 16)),
        Some(&stl::CERTPTR),
        "listen: paCred"
    );

    mir::set_backend(&crate::arch::x86_64::backend::X86_64_BACKEND);
    let windows = crate::target::win_x86_64::code::Platform;
    for address in [false, true] {
        let mut imports: HashMap<String, String> = HashMap::new();
        let connect = loop {
            match lower_tls_connect("t_c", &imports, &windows, address) {
                Ok((ins, _rel, _slots)) => break ins,
                Err(e) => {
                    let name = e
                        .strip_prefix("runtime helper requires ")
                        .and_then(|r| r.strip_suffix(" import"))
                        .unwrap_or_else(|| panic!("lower schannel tls::connect: {e}"));
                    assert!(imports
                        .insert(name.to_string(), "ws2_32.dll".to_string())
                        .is_none());
                }
            }
        };
        assert_sch_credentials("tls::connect", &connect, st::SC_CRED, st::TLS_PARAMS);
    }
}

// bug-1146 (second defect, reachable only once TLS 1.3 negotiates): a TLS 1.3
// server's NewSessionTicket makes `DecryptMessage` return SEC_I_RENEGOTIATE with
// the whole record as SECBUFFER_EXTRA; the read hands it to
// `InitializeSecurityContextW`, which returns SEC_E_OK having consumed it, and puts
// anything after it (the application data coalesced into the same recv) in
// INBUF[1] as SECBUFFER_EXTRA. Measured on box 206 with a raw SSPI client
// (`Decrypt -> 0x00090321 bufs 7:5 1:0 6:250 5:255`, then `ISC(in=282) ->
// 0x00000000 in1.type=5 extra=27`). The read went straight back to its decrypt
// loop on SEC_E_OK with RECV still holding the consumed ticket, so the next
// `DecryptMessage` failed and `tls::read` raised ErrNetworkFailed. After every
// renegotiation ISC, RECV must hold exactly INBUF[1]'s EXTRA, or nothing, before
// the read decrypts again -- the rule the connect handshake already follows.
#[test]
fn a_finished_renegotiation_keeps_only_the_isc_extra() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let (ins, _rel, _slots) =
        lower_tls_read("t_read", &imports, &TestPlatform).expect("lower schannel tls::read");
    let nosend = ins
        .iter()
        .position(|i| {
            i.op == CodeOp::Label && i.get("name").as_deref() == Some("t_read_reneg_nosend")
        })
        .expect("the renegotiation's after-send label");
    let extra_type = (st::INBUF + 16 + 4).to_string();
    let check = ins[nosend..]
        .iter()
        .position(|i| {
            i.op == CodeOp::LdrU32 && i.get("offset").as_deref() == Some(extra_type.as_str())
        })
        .expect("the renegotiation reads INBUF[1]'s type");
    let to_dloop = ins[nosend..]
        .iter()
        .position(|i| i.get("target").as_deref() == Some("t_read_dloop"))
        .expect("the renegotiation resumes the decrypt loop");
    assert!(
        check < to_dloop,
        "every renegotiation ISC result, SEC_E_OK included, must settle RECV from INBUF[1] \
         (EXTRA or empty) before the decrypt loop runs again"
    );
}
