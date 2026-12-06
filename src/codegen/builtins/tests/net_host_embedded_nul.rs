//! bug-1981: a `host` String with an embedded NUL raises `ErrInvalidArgument` before the
//! resolver sees it. The check lives in the one marshalling every net/tcp/udp host String goes
//! through, `emit_cstring` (`codegen/os/socket/shared/mod.rs`), so each helper that marshals a
//! host must carry its scan and its exit. `getaddrinfo` stops at the first NUL, which is how
//! `"127.0.0.1\0garbage"` used to resolve, bind and connect as `127.0.0.1`.

use std::collections::HashMap;

use crate::codegen::builtins::net::gen_io::lower_net_lookup_helper;
use crate::codegen::builtins::net::gen_ping::lower_net_ping_helper;
use crate::codegen::builtins::udp::gen_io::{lower_net_bind_udp_helper, lower_net_send_to_helper};
use crate::codegen::engine::mir;
use crate::codegen::engine::tests::{has_label, TestPlatform};
use crate::codegen::engine::types::{CodeInstruction, CodeRelocation};
use crate::codegen::os::socket::shared::{
    lower_net_connect_tcp_helper, lower_net_listen_tcp_helper,
};

type Lowered = (Vec<CodeInstruction>, Vec<CodeRelocation>, usize);

fn assert_refuses_an_embedded_nul(member: &str, symbol: &str, lowered: Result<Lowered, String>) {
    let (ins, rel, _frame) = lowered.unwrap_or_else(|e| panic!("{member}: {e}"));
    assert!(
        has_label(&ins, &format!("{symbol}_host_cstr_nul_found")),
        "{member} must scan its host String for a NUL before marshalling it"
    );
    let raised = crate::codegen::registry::runtime_error_emission("ErrInvalidArgument")
        .expect("errorCode name")
        .1;
    assert!(
        rel.iter().any(|r| r.to == raised),
        "{member}'s NUL exit must raise ErrInvalidArgument"
    );
}

#[test]
fn every_host_marshalling_member_refuses_an_embedded_nul() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    let imports = HashMap::new();
    let p = &TestPlatform;
    assert_refuses_an_embedded_nul(
        "net::lookup",
        "t_lookup",
        lower_net_lookup_helper("t_lookup", &imports, p),
    );
    assert_refuses_an_embedded_nul(
        "net::ping",
        "t_ping",
        lower_net_ping_helper("t_ping", &imports, p, false),
    );
    assert_refuses_an_embedded_nul(
        "tcp::listen",
        "t_listen",
        lower_net_listen_tcp_helper("t_listen", &imports, p),
    );
    assert_refuses_an_embedded_nul(
        "tcp::connect",
        "t_connect",
        lower_net_connect_tcp_helper("t_connect", &imports, p),
    );
    assert_refuses_an_embedded_nul(
        "udp::bind",
        "t_bind",
        lower_net_bind_udp_helper("t_bind", &imports, p),
    );
    assert_refuses_an_embedded_nul(
        "udp::send",
        "t_send",
        lower_net_send_to_helper("t_send", &imports, p, false),
    );
}
