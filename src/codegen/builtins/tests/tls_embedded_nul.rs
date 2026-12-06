//! bug-2583: a `tls` host, server name or certificate path String with an embedded NUL raises
//! `ErrInvalidArgument` before libc sees it. `tls` marshals those Strings through `net`'s one
//! `emit_cstring` (`codegen/os/socket/shared/mod.rs`) — it used to carry a second copy with no
//! NUL check — so each helper must carry the scan and its exit. A String the helper reaches only
//! after it holds a socket, a context or a framework object is refused at entry as well
//! (`emit_refuse_embedded_nul`), ahead of the first call that acquires one, so the exit leaks
//! nothing. The Linux box runs the OpenSSL rows (`tests/rt-behavior/tls/tls-host-embedded-nul-rt`);
//! this lowers the macOS and Schannel rows too, which no Linux host can execute.

use std::collections::HashMap;

use crate::arch::ops::CodeOp;
use crate::codegen::builtins::tls;
use crate::codegen::engine::mir;
use crate::codegen::engine::tests::{has_label, TestPlatform};
use crate::codegen::engine::types::{CodeInstruction, CodeRelocation};

type Lowered = Result<(Vec<CodeInstruction>, Vec<CodeRelocation>, usize), String>;

/// One lowered helper: the Strings it marshals (each must have a NUL scan), and the Strings it
/// refuses at entry together with the first resource-acquiring calls they must precede.
struct Row {
    member: &'static str,
    symbol: &'static str,
    lowered: Lowered,
    scanned: &'static [&'static str],
    early: &'static [&'static str],
    acquires: &'static [&'static str],
    /// Labels the early refusal must precede (a lowering whose acquiring calls are not plain `bl`s).
    before: &'static [&'static str],
}

fn index_of_label(ins: &[CodeInstruction], name: &str) -> usize {
    ins.iter()
        .position(|i| i.op == CodeOp::Label && i.get("name").as_deref() == Some(name))
        .unwrap_or_else(|| panic!("no label `{name}`"))
}

fn index_of_call(ins: &[CodeInstruction], target: &str) -> Option<usize> {
    ins.iter()
        .position(|i| i.op == CodeOp::BranchLink && i.get("target").as_deref() == Some(target))
}

fn check(row: Row) {
    let (ins, rel, _frame) = row
        .lowered
        .unwrap_or_else(|e| panic!("{}: {e}", row.member));
    let raised = crate::codegen::registry::runtime_error_emission("ErrInvalidArgument")
        .expect("errorCode name")
        .1;
    assert!(
        rel.iter().any(|r| r.to == raised),
        "{}'s NUL exit must raise ErrInvalidArgument",
        row.member
    );
    for prefix in row.scanned.iter().chain(row.early) {
        assert!(
            has_label(&ins, &format!("{}_{prefix}_cstr_nul_found", row.symbol)),
            "{} must scan its `{prefix}` String for a NUL",
            row.member
        );
    }
    for prefix in row.early {
        let scan = index_of_label(&ins, &format!("{}_{prefix}_cstr_nul_found", row.symbol));
        let mut seen = 0;
        for label in row.before {
            seen += 1;
            assert!(
                scan < index_of_label(&ins, &format!("{}_{label}", row.symbol)),
                "{}: the `{prefix}` NUL refusal must precede `{label}`",
                row.member
            );
        }
        for call in row.acquires {
            if let Some(at) = index_of_call(&ins, call) {
                seen += 1;
                assert!(
                    scan < at,
                    "{}: the `{prefix}` NUL refusal must precede `{call}`, which acquires a resource its exit would leak",
                    row.member
                );
            }
        }
        assert!(
            seen > 0,
            "{}: none of {:?} is called, so the ordering of `{prefix}` is unproven",
            row.member,
            row.acquires
        );
    }
}

/// Lower with a real target platform, which refuses an import the plan did not declare: declare
/// each one it names (the library is irrelevant to the instruction order under test), as
/// `gen_schannel_tests` does for Schannel.
fn lower_declaring_imports(mut lower: impl FnMut(&HashMap<String, String>) -> Lowered) -> Lowered {
    let mut imports: HashMap<String, String> = HashMap::new();
    loop {
        match lower(&imports) {
            Err(e) => match e
                .strip_prefix("runtime helper requires ")
                .and_then(|r| r.strip_suffix(" import"))
            {
                Some(name) => {
                    assert!(
                        imports
                            .insert(name.to_string(), "lib.dylib".to_string())
                            .is_none(),
                        "{name} was already declared: {e}"
                    );
                }
                None => return Err(e),
            },
            done => return done,
        }
    }
}

#[test]
fn every_tls_string_marshalling_member_refuses_an_embedded_nul() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let p = &TestPlatform;
    let sockets: &[&str] = &["_socket", "_getaddrinfo"];
    let macos = crate::target::macos_aarch64::code::Platform;
    for address in [false, true] {
        check(Row {
            member: "tls::connect (Linux / OpenSSL)",
            symbol: "t_conn_ssl",
            lowered: tls::gen_openssl::lower_tls_connect_openssl(
                "t_conn_ssl",
                &imports,
                p,
                address,
            ),
            scanned: &["host", "snihost", "sni"],
            early: &["sni_arg"],
            acquires: sockets,
            before: &[],
        });
        check(Row {
            member: "tls::connect (macOS / Network.framework)",
            symbol: "t_conn_mac",
            lowered: lower_declaring_imports(|imports| {
                tls::gen_macos::lower_tls_connect_macos("t_conn_mac", imports, &macos, address)
            }),
            scanned: &["host", "sni"],
            early: &["sni_arg"],
            acquires: &["_calloc", "_dlsym"],
            before: &[],
        });
    }
    check(Row {
        member: "tls::listen (Linux / OpenSSL)",
        symbol: "t_listen_ssl",
        lowered: tls::gen_openssl::lower_tls_listen_openssl("t_listen_ssl", &imports, p),
        scanned: &["host", "cert"],
        early: &["cert_arg"],
        acquires: sockets,
        before: &[],
    });
    check(Row {
        member: "tls::listen (macOS / Network.framework)",
        symbol: "t_listen_mac",
        lowered: lower_declaring_imports(|imports| {
            tls::gen_macos::lower_tls_listen_macos("t_listen_mac", imports, &macos)
        }),
        scanned: &["host", "cert"],
        early: &["host_arg"],
        acquires: &[],
        before: &["cert_cstr_nul_found"],
    });
    check(Row {
        member: "tls::listen (Windows / Schannel)",
        symbol: "t_listen_sch",
        lowered: tls::gen_schannel::lower_tls_listen("t_listen_sch", &imports, p),
        scanned: &["host"],
        early: &["cert_arg"],
        acquires: &[],
        before: &["host_cstr_nul_found"],
    });
    // The Windows connect lowering needs the real Windows platform (it refuses an import the
    // plan did not declare, so declare each one it names, as `gen_schannel_tests` does).
    mir::set_backend(&crate::arch::x86_64::backend::X86_64_BACKEND);
    let windows = crate::target::win_x86_64::code::Platform;
    for address in [false, true] {
        let mut imports: HashMap<String, String> = HashMap::new();
        let lowered = loop {
            match tls::gen_schannel::lower_tls_connect("t_conn_sch", &imports, &windows, address) {
                Ok(parts) => break Ok(parts),
                Err(e) => match e
                    .strip_prefix("runtime helper requires ")
                    .and_then(|r| r.strip_suffix(" import"))
                {
                    Some(name) => {
                        imports.insert(name.to_string(), "ws2_32.dll".to_string());
                    }
                    None => break Err(e),
                },
            }
        };
        check(Row {
            member: "tls::connect (Windows / Schannel)",
            symbol: "t_conn_sch",
            lowered,
            scanned: &["h"],
            early: &["sni_arg"],
            acquires: &[],
            before: &["h_cstr_nul_found"],
        });
    }
}
