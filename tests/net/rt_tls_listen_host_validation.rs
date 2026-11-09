//! bug-885: macOS `tls::listen` never validated `host`.
//!
//! `nw_endpoint_create_host(host, port)` was handed the caller's `host`
//! string verbatim. Network.framework treats anything that is not already a
//! usable local-bind endpoint — `"localhost"`, a typo, an IPv6 literal, a
//! link-local address with no scope id — as unusable for a LOCAL bind, and
//! silently listens on the WILDCARD address on an OS-chosen EPHEMERAL port
//! instead of failing. Measured (bug doc, `lsof`): `tls::listen("localhost",
//! 19571, ...)` reported `local localhost:54211` and bound `*:54211` — every
//! interface, a port the caller never asked for, with `tls::localAddress`
//! echoing the caller's string back so the program could not see what
//! happened. `tls::listen("fe80::1", ...)` never returned at all.
//!
//! The fix resolves a non-empty, non-numeric `host` with `getaddrinfo` under
//! an `AF_INET` hint before building the Network.framework endpoint — exactly
//! as `tcp::listen` resolves it — so `"localhost"` binds `127.0.0.1` on the
//! EXACT requested port, and anything that does not resolve to an IPv4
//! address (a malformed host, every IPv6-only literal, since the AF_INET
//! hint makes those unresolvable) raises `ErrAddressInvalid` (`77070001`)
//! promptly instead of binding anywhere or hanging.
//!
//! This test's two distinguishing, CI-safe observables (no LAN reachability
//! probe, which would need an unsafe/unavailable second interface):
//! 1. The port `tls::localAddress` reports after a successful `listen` is
//!    EXACTLY the port requested — under the bug, Network.framework silently
//!    substituted a totally different ephemeral port, so a mismatch is
//!    exactly what the unfixed build produces.
//! 2. A real TLS client (Python's `ssl`, not MFB) completes a handshake
//!    against `127.0.0.1:<that port>` and reads the byte the server wrote.
//!
//! And for the malformed-host cases, that `tls::listen` raises
//! `ErrAddressInvalid` within a short bounded wait (the unfixed build hung
//! indefinitely on `"fe80::1"`, measured: killed by a 4 s alarm, one run
//! stayed alive over 100 s).
//!
//! macOS only: this is the Network.framework-specific code path (bug-885).
//! `tcp::listen`/`udp::bind` and the Linux/Windows TLS backends already
//! resolve `host` correctly (measured in the bug doc) and are unaffected.

#![cfg(target_os = "macos")]

#[path = "../common/mod.rs"]
mod common;

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn write_cert(root: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let cert = root.join("cert.pem");
    let key = root.join("key.pem");
    let status = Command::new("openssl")
        .args([
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-keyout",
            key.to_str().unwrap(),
            "-out",
            cert.to_str().unwrap(),
            "-days",
            "2",
            "-nodes",
            "-subj",
            "/CN=127.0.0.1",
            "-addext",
            "subjectAltName=IP:127.0.0.1",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("run openssl req");
    assert!(
        status.success(),
        "openssl failed to generate a self-signed cert"
    );
    (cert, key)
}

fn build_server(root: &Path, cert: &Path, key: &Path) -> std::path::PathBuf {
    let source = format!(
        r#"IMPORT io
IMPORT tls
IMPORT net
IMPORT os
IMPORT collections

FUNC main AS Integer
  LET args AS List OF String = os::args()
  LET h AS String = collections::get(args, 0)
  LET p AS Integer = toInteger(collections::get(args, 1))
  RES l AS tls::Listener = tls::listen(h, p, "{cert}", "{key}") TRAP(e)
    io::print("listen ERR " & toString(e.code))
    RETURN 1
  END TRAP
  LET la AS net::Address = tls::localAddress(l)
  io::print("listen ok " & la.host & " " & toString(la.port))
  RES c = tls::accept(l, 20000) TRAP(e)
    io::print("accept ERR " & toString(e.code))
    RETURN 2
  END TRAP
  tls::write(c, "hi")
  tls::close(c)
  RETURN 0
END FUNC
"#,
        cert = common::mfb_path_literal(cert),
        key = common::mfb_path_literal(key),
    );
    let project = root.join("server");
    std::fs::create_dir_all(project.join("src")).expect("create src dir");
    std::fs::write(
        project.join("project.json"),
        "{\"name\":\"tlslistenhost\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"executable\",\"sources\":[{\"root\":\"src\",\"role\":\"main\",\"include\":[\"**/*.mfb\"]}],\"entry\":\"main\",\"targets\":[\"native\"]}\n",
    )
    .expect("write project.json");
    std::fs::write(project.join("src/main.mfb"), source).expect("write source");
    common::build_project(&project)
}

/// A one-shot TLS GET-nothing client: connect, handshake, read whatever the
/// server sends, return it as text. Python's `ssl`, not MFB.
const TLS_PEEK_CLIENT: &str = r#"
import socket, ssl, sys
port = int(sys.argv[1])
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
ctx.check_hostname = False
ctx.verify_mode = ssl.CERT_NONE
raw = socket.create_connection(("127.0.0.1", port), timeout=10)
s = ctx.wrap_socket(raw, server_hostname="127.0.0.1")
data = s.recv(64)
sys.stdout.write(data.decode(errors="replace"))
"#;

fn tls_peek(port: u16) -> String {
    let out = Command::new(common::python_exe())
        .args(["-c", TLS_PEEK_CLIENT, &port.to_string()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run python TLS client");
    if !out.stdout.is_empty() {
        String::from_utf8_lossy(&out.stdout).into_owned()
    } else {
        String::from_utf8_lossy(&out.stderr).into_owned()
    }
}

/// A port picked from the test's own PID so two runs of this test binary
/// rarely collide; this is a fixed REQUESTED port (not bind-then-release —
/// nothing else is handed this number), chosen deliberately because the bug
/// this test pins is specifically about whether the requested port is honored.
fn requested_port(tag: u16) -> u16 {
    20000 + ((std::process::id() as u16).wrapping_add(tag) % 9000)
}

fn have_openssl() -> bool {
    Command::new("openssl")
        .arg("version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[test]
fn localhost_binds_loopback_on_the_exact_requested_port() {
    if !have_openssl() {
        eprintln!("skipping: openssl not available");
        return;
    }
    let root = std::env::temp_dir().join(format!(
        "mfb_b885_localhost_{}_{}",
        std::process::id(),
        common::unique_nonce()
    ));
    std::fs::create_dir_all(&root).expect("create test root");
    let (cert, key) = write_cert(&root);
    let exe = build_server(&root, &cert, &key);
    let port = requested_port(1);

    let mut child = Command::new(&exe)
        .arg("localhost")
        .arg(port.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn mfb tls listen server");

    // Read the "listen ok <host> <port>" line, bounded.
    let mut stdout = child.stdout.take().expect("child stdout");
    let mut line = Vec::new();
    let mut buf = [0u8; 1];
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if stdout.read(&mut buf).unwrap_or(0) == 0 {
            break;
        }
        line.push(buf[0]);
        if buf[0] == b'\n' || Instant::now() > deadline {
            break;
        }
    }
    let said = String::from_utf8_lossy(&line).into_owned();
    assert!(
        said.starts_with("listen ok"),
        "listen must succeed for \"localhost\"; got:\n{said}"
    );
    let reported_port: u16 = said
        .trim()
        .rsplit(' ')
        .next()
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("could not parse reported port from {said:?}"));
    assert_eq!(
        reported_port, port,
        "the port actually bound must be the EXACT requested port, not a \
         substituted ephemeral one (the bug: Network.framework silently \
         fell back to `*:<ephemeral>` for a non-numeric host); got:\n{said:?}"
    );

    let peeked = tls_peek(port);
    let status = child.wait().expect("wait for server");
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(
        peeked, "hi",
        "a real TLS client must complete a handshake against 127.0.0.1:{port} \
         and read what the server wrote"
    );
    assert!(status.success(), "server must exit 0, not crash or hang");
}

#[test]
fn malformed_or_ipv6_hosts_raise_address_invalid_promptly() {
    if !have_openssl() {
        eprintln!("skipping: openssl not available");
        return;
    }
    let root = std::env::temp_dir().join(format!(
        "mfb_b885_bad_{}_{}",
        std::process::id(),
        common::unique_nonce()
    ));
    std::fs::create_dir_all(&root).expect("create test root");
    let (cert, key) = write_cert(&root);
    let exe = build_server(&root, &cert, &key);

    for (tag, host) in [
        (2u16, "not-an-ip"),
        (3, "999.1.1.1"),
        (4, "garbage::zz"),
        (5, "::1"),
        (6, "fe80::1"),
    ] {
        let port = requested_port(tag);
        let mut child = Command::new(&exe)
            .arg(host)
            .arg(port.to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn mfb tls listen server");

        // Bounded wait: the unfixed build hung forever on "fe80::1" (one
        // measured run stayed alive over 100 s under a 4 s alarm).
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.try_wait().expect("poll child") {
                break status;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "tls::listen({host:?}, ...) did not return within 10s \
                     (the bug-885 hang, e.g. for a link-local literal with no scope id)"
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        };

        let mut out = String::new();
        child
            .stdout
            .take()
            .expect("child stdout")
            .read_to_string(&mut out)
            .expect("read child stdout");

        assert!(
            out.contains("listen ERR 77070001"),
            "host {host:?} must raise ErrAddressInvalid (77070001); got stdout:\n{out:?}"
        );
        assert!(
            !status.success(),
            "host {host:?}: the program must report the error, not exit 0"
        );
    }

    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------------
// bug-885 review (coordinator): the fix's getaddrinfo/inet_ntop resolve path
// allocated a 64-byte scratch buffer (RESOLVEDCSTR) on every call and never
// freed it, nor balanced a successful `getaddrinfo` with `freeaddrinfo` on
// every exit. A numeric host (`"127.0.0.1"`) now skips that resolve path
// entirely (`inet_pton` short-circuit, so an already-bind-ready literal costs
// nothing extra), which means a numeric-host loop alone cannot exercise the
// code that leaked -- only a NAME host (`"localhost"`) reaches
// getaddrinfo/inet_ntop/RESOLVEDCSTR at all.
//
// bug-984 has since balanced the listener's close, so every allocation either
// host makes is freed: the test asserts allocs == frees and no live bytes for
// both, which also catches a reintroduced RESOLVEDCSTR leak (the NAME host
// alone would lose its balance).
//
// bug-1149: the property bug-885 protects -- a numeric host never reaches the
// resolve path -- is asserted RELATIVELY: a numeric host costs strictly fewer
// allocations per `tls::listen`+`tls::close` than a NAME host, whose only
// difference is that resolve path. It was an absolute cap of 6 (the whole of
// `tls::listen` before bug-864), which broke when bug-864 put the MFBASIC
// server-key classifier in front of every listen (owner ruling 2026-10-31:
// maintainability over speed for that helper; ~60 allocations, all freed).
// A relative assertion keeps measuring the resolver alone, whatever the rest
// of `tls::listen` costs.
// ---------------------------------------------------------------------------

/// Build with `--debug -O0`, run, and return the arena totals
/// `(alloc_calls, free_calls, live_bytes)` summed over every arena, parsed from the
/// `mfb.debug.begin`/`mfb.debug.end` report on STDERR (`.ai/testing-gates.md`:
/// a `--debug` build's report is always stderr; the program's own `io::print`
/// output is stdout).
fn host_listen_loop_arena_totals(
    root: &Path,
    cert: &Path,
    key: &Path,
    host: &str,
    n: u32,
) -> (u64, u64, u64) {
    let source = format!(
        r#"IMPORT tls
IMPORT io

FUNC main AS Integer
  MUT i AS Integer = 0
  WHILE i < {n}
    RES s AS tls::Listener = tls::listen("{host}", 0, "{cert}", "{key}")
    tls::close(s)
    i = i + 1
  END WHILE
  io::print("ok")
  RETURN 0
END FUNC
"#,
        cert = common::mfb_path_literal(cert),
        key = common::mfb_path_literal(key),
    );
    let project = root.join(format!("loop_{host}_{n}"));
    std::fs::create_dir_all(project.join("src")).expect("create src dir");
    std::fs::write(
        project.join("project.json"),
        "{\"name\":\"tlslistenloop\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"executable\",\"sources\":[{\"root\":\"src\",\"role\":\"main\",\"include\":[\"**/*.mfb\"]}],\"entry\":\"main\",\"targets\":[\"native\"]}\n",
    )
    .expect("write project.json");
    std::fs::write(project.join("src/main.mfb"), source).expect("write source");

    let out = Command::new(common::mfb_exe())
        .arg("build")
        .arg("--debug")
        .arg("-O0")
        .arg(&project)
        .output()
        .expect("run mfb build --debug");
    let build_stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "host={host} n={n}: build --debug failed:\n{build_stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let exe = build_stdout
        .lines()
        .find_map(|line| line.strip_prefix("Wrote executable to "))
        .expect("an executable path")
        .to_string();

    let run = Command::new(&exe).output().expect("run the built program");
    let report = String::from_utf8_lossy(&run.stderr).into_owned();
    assert!(
        run.status.success(),
        "host={host} n={n}: program failed:\n{}\n{report}",
        String::from_utf8_lossy(&run.stdout)
    );

    let sum = |key: &str| -> u64 {
        report
            .lines()
            .filter_map(|line| line.strip_prefix("arena."))
            .filter_map(|rest| rest.split_once(key))
            .filter(|(arena, _)| !arena.contains('.'))
            .map(|(_, v)| v.trim().parse::<u64>().expect("a count"))
            .sum()
    };
    (
        sum(".alloc_calls "),
        sum(".free_calls "),
        sum(".live_bytes "),
    )
}

#[test]
fn resolve_path_leaks_nothing_beyond_the_numeric_path() {
    if !have_openssl() {
        eprintln!("skipping: openssl not available");
        return;
    }
    let root = std::env::temp_dir().join(format!(
        "mfb_b885_arena_{}_{}",
        std::process::id(),
        common::unique_nonce()
    ));
    std::fs::create_dir_all(&root).expect("create test root");
    let (cert, key) = write_cert(&root);

    const N: u32 = 10;
    let numeric_n = host_listen_loop_arena_totals(&root, &cert, &key, "127.0.0.1", N);
    let numeric_2n = host_listen_loop_arena_totals(&root, &cert, &key, "127.0.0.1", 2 * N);
    let name_n = host_listen_loop_arena_totals(&root, &cert, &key, "localhost", N);
    let name_2n = host_listen_loop_arena_totals(&root, &cert, &key, "localhost", 2 * N);

    let _ = std::fs::remove_dir_all(&root);

    for (host, (alloc_n, free_n, live_n), (alloc_2n, free_2n, live_2n)) in [
        ("127.0.0.1", numeric_n, numeric_2n),
        ("localhost", name_n, name_2n),
    ] {
        // Linear scaling: no fixed per-call overhead hiding in a constant term.
        assert_eq!(
            alloc_2n,
            2 * alloc_n,
            "{host}: alloc_calls must scale linearly (N={N}: {alloc_n}, 2N: {alloc_2n})"
        );
        // Nothing leaks: every allocation is freed and nothing is left live.
        // A reintroduced RESOLVEDCSTR leak breaks this for `localhost` alone.
        for (n, alloc, free, live) in [
            (N, alloc_n, free_n, live_n),
            (2 * N, alloc_2n, free_2n, live_2n),
        ] {
            assert_eq!(
                (alloc, live),
                (free, 0),
                "{host}: {n} tls::listen+tls::close cycles must free every allocation and leave \
                 nothing live; got {alloc} allocs / {free} frees / {live} live bytes"
            );
        }
    }

    // bug-885's property, relatively (bug-1149): a numeric host skips the resolve
    // path (`inet_pton` short-circuit), so it costs strictly fewer allocations per
    // cycle than a NAME host, which differs only in reaching getaddrinfo/inet_ntop/
    // RESOLVEDCSTR. Whatever the rest of `tls::listen` costs (bug-864's key helper)
    // is common to both and cancels out.
    let numeric_per_iter = numeric_n.0 / u64::from(N);
    let name_per_iter = name_n.0 / u64::from(N);
    assert!(
        numeric_per_iter < name_per_iter,
        "127.0.0.1 must not take the resolve path: it must cost fewer allocations per \
         tls::listen+tls::close than localhost; got {numeric_per_iter} vs {name_per_iter}"
    );
}
