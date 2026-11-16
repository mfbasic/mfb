//! bug-1822: `http::handleRequest` answers `Expect: 100-continue` (RFC 9110
//! §10.1.1). When a request's head is complete, carries the expectation, and
//! its body has not all arrived, the server writes `HTTP/1.1 100 Continue`
//! once, before it waits for the body; the final response follows as usual.
//! A request whose body arrived with its head, or that has no body, or that
//! carries no expectation, gets no `100`. Plain TCP and TLS alike.
//!
//! Another local process may connect to any new loopback listener (bug-1141),
//! so the server does not count calls: it serves until a request to `/stop`
//! has been answered (its handler writes a marker file the loop checks).
//!
//! The server binds port 0 and publishes the host-assigned port through an
//! atomically-written file. macOS and Linux only: the TLS half mints its
//! certificate with `openssl req`, as the other TLS tests here do.

#![cfg(any(target_os = "macos", target_os = "linux"))]

#[path = "../common/mod.rs"]
mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const CONTINUE: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";

/// The server: one echo route, served over `tcp` (`tls` = false) or `tls`.
fn server_source(tls: bool, root: &Path, port_file: &Path, cert: &Path, key: &Path) -> String {
    let (import, listener) = if tls {
        (
            "IMPORT tls",
            format!(
                "RES s AS tls::Listener = http::serverSSL(0, \"{}\", \"{}\", \"127.0.0.1\")\n  LET at AS net::Address = tls::localAddress(s)",
                common::mfb_path_literal(cert),
                common::mfb_path_literal(key)
            ),
        )
    } else {
        (
            "IMPORT tcp",
            "RES s AS tcp::Listener = http::server(0, \"127.0.0.1\")\n  LET at AS net::Address = tcp::localAddress(s)".to_string(),
        )
    };
    format!(
        r#"IMPORT http
{import}
IMPORT net
IMPORT fs
IMPORT collections

FUNC echo(req AS http::Request) AS http::Response
  IF req.path = "/stop" THEN
    fs::writeTextAtomic("{marker}", "stop")
  END IF
  RETURN http::ok("path=" & req.path & " body=" & toString(req.body) & " expect=" & collections::getOr(req.headers, "expect", "<none>"))
END FUNC

FUNC main AS Integer
  {listener}
  fs::writeTextAtomic("{portfile}", toString(at.port))
  MUT rs AS List OF http::Route = []
  rs = collections::append(rs, http::route("/*", echo))
  DO
    http::handleRequest(s, rs) TRAP(e)
      RECOVER
    END TRAP
  LOOP UNTIL fs::exists("{marker}")
  RETURN 0
END FUNC
"#,
        marker = common::mfb_path_literal(&root.join("stop")),
        portfile = common::mfb_path_literal(port_file),
    )
}

fn write_cert(root: &Path) -> (PathBuf, PathBuf) {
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
            "-addext",
            "extendedKeyUsage=serverAuth",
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

/// Build and start the server; returns the child, its port, the test root and
/// the project directory.
fn start(tag: &str, tls: bool) -> (std::process::Child, u16, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!(
        "mfb_b1822_{tag}_{}_{}",
        std::process::id(),
        common::unique_nonce()
    ));
    std::fs::create_dir_all(&root).expect("create test root");
    let (cert, key) = if tls {
        write_cert(&root)
    } else {
        (root.join("unused-cert"), root.join("unused-key"))
    };
    let port_file = root.join("port.txt");
    let source = server_source(tls, &root, &port_file, &cert, &key);
    let project = common::temp_project(&format!("b1822_{tag}"), &source);
    let exe = common::build_project(&project);
    let mut server = Command::new(&exe)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn mfb http server");
    let deadline = Instant::now() + Duration::from_secs(20);
    let port = loop {
        if let Ok(text) = std::fs::read_to_string(&port_file) {
            if let Ok(port) = text.trim().parse::<u16>() {
                if port != 0 {
                    break port;
                }
            }
        }
        if Instant::now() > deadline {
            let _ = server.kill();
            let _ = server.wait();
            panic!("mfb http server never published its port to {port_file:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    (server, port, root, project)
}

/// What one plain-TCP exchange saw: the bytes that arrived before the body was
/// sent (`early`, read for up to 2 s), and everything after.
struct Seen {
    early: Vec<u8>,
    rest: Vec<u8>,
}

/// Send `head`, wait up to 2 s for bytes (stopping as soon as the `100` line
/// is complete), then send `body` and read to EOF.
fn tcp_exchange(port: u16, head: &str, body: &[u8]) -> Seen {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect to mfb http server");
    s.write_all(head.as_bytes()).expect("send head");
    let mut early = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(2);
    while early.len() < CONTINUE.len() && Instant::now() < deadline {
        s.set_read_timeout(Some(deadline - Instant::now() + Duration::from_millis(1)))
            .expect("set read timeout");
        let mut buf = [0u8; 256];
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => early.extend_from_slice(&buf[..n]),
            Err(_) => break,
        }
    }
    s.write_all(body).expect("send body");
    s.set_read_timeout(Some(Duration::from_secs(20)))
        .expect("set read timeout");
    let mut rest = Vec::new();
    s.read_to_end(&mut rest).expect("read the rest");
    Seen { early, rest }
}

fn stop_tcp(port: u16) {
    let _ = tcp_exchange(
        port,
        "GET /stop HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        b"",
    );
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn tcp_writes_100_continue_once_before_an_outstanding_body() {
    let (mut server, port, root, project) = start("tcp", false);

    // Content-Length body, expectation, body not sent yet: 100 first.
    let cl = tcp_exchange(
        port,
        "POST /cl HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nExpect: 100-continue\r\n\r\n",
        b"hello",
    );
    // Chunked body, and the expectation in another letter case.
    let chunked = tcp_exchange(
        port,
        "POST /ch HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\nExpect: 100-Continue\r\n\r\n",
        b"5\r\nhello\r\n0\r\n\r\n",
    );
    // The body arrived with the head: no 100.
    let mut whole = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    whole
        .write_all(b"POST /whole HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nExpect: 100-continue\r\n\r\nhello")
        .expect("send whole request");
    whole
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("set read timeout");
    let mut whole_reply = Vec::new();
    whole.read_to_end(&mut whole_reply).expect("read reply");
    // No expectation: no 100 while the body is outstanding.
    let plain = tcp_exchange(
        port,
        "POST /plain HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\n",
        b"hello",
    );
    // No body at all: no 100.
    let empty = tcp_exchange(
        port,
        "POST /empty HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nExpect: 100-continue\r\n\r\n",
        b"",
    );
    stop_tcp(port);
    let _ = server.wait();
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&project);

    for (what, seen, path) in [("Content-Length", &cl, "/cl"), ("chunked", &chunked, "/ch")] {
        assert_eq!(
            text(&seen.early),
            text(CONTINUE),
            "{what}: the 100 must arrive before the body is sent"
        );
        let rest = text(&seen.rest);
        assert!(
            rest.starts_with("HTTP/1.1 200 OK\r\n") && !rest.contains("100 Continue"),
            "{what}: one 100, then the final response; got {rest:?}"
        );
        assert!(
            rest.ends_with(&format!(
                "path={path} body=hello expect={}",
                if path == "/ch" {
                    "100-Continue"
                } else {
                    "100-continue"
                }
            )),
            "{what}: the handler saw the body and the header; got {rest:?}"
        );
    }
    let whole_reply = text(&whole_reply);
    assert!(
        whole_reply.starts_with("HTTP/1.1 200 OK\r\n"),
        "a body that arrived with its head gets no 100; got {whole_reply:?}"
    );
    for (what, seen) in [("no expectation", &plain), ("no body", &empty)] {
        let all = format!("{}{}", text(&seen.early), text(&seen.rest));
        assert!(
            all.starts_with("HTTP/1.1 200 OK\r\n") && !all.contains("100 Continue"),
            "{what}: no 100; got {all:?}"
        );
    }
}

/// A Python `ssl` client (not MFB): sends the head, waits up to 2 s for the
/// `100`, then the body, and prints `early=<hex> rest=<hex>`.
const TLS_CLIENT: &str = r#"
import socket, ssl, sys, time
port = int(sys.argv[1])
head = sys.argv[2].encode().decode('unicode_escape').encode()
body = sys.argv[3].encode()
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
ctx.check_hostname = False
ctx.verify_mode = ssl.CERT_NONE
raw = socket.create_connection(("127.0.0.1", port), timeout=20)
s = ctx.wrap_socket(raw, server_hostname="127.0.0.1")
s.sendall(head)
early = b""
want = b"HTTP/1.1 100 Continue\r\n\r\n"
deadline = time.monotonic() + 2.0
while len(early) < len(want) and time.monotonic() < deadline:
    s.settimeout(max(0.01, deadline - time.monotonic()))
    try:
        d = s.recv(256)
    except (socket.timeout, TimeoutError):
        break
    if not d:
        break
    early += d
s.settimeout(20)
s.sendall(body)
rest = b""
while True:
    try:
        d = s.recv(65536)
    except ssl.SSLError:
        break
    if not d:
        break
    rest += d
print("early=" + early.hex() + " rest=" + rest.hex())
"#;

fn tls_exchange(port: u16, head: &str, body: &str) -> (String, String) {
    let out = Command::new(common::python_exe())
        .args(["-c", TLS_CLIENT, &port.to_string(), head, body])
        .output()
        .expect("run python TLS client");
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let (early, rest) = stdout
        .strip_prefix("early=")
        .and_then(|s| s.split_once(" rest="))
        .unwrap_or_else(|| {
            panic!(
                "python TLS client failed: {stdout:?} {}",
                String::from_utf8_lossy(&out.stderr)
            )
        });
    let unhex = |h: &str| {
        let bytes: Vec<u8> = (0..h.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&h[i..i + 2], 16).expect("hex"))
            .collect();
        text(&bytes)
    };
    (unhex(early), unhex(rest))
}

#[test]
fn tls_writes_100_continue_once_before_an_outstanding_body() {
    if !Command::new("openssl")
        .arg("version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        eprintln!("skipping: openssl not available");
        return;
    }
    let (mut server, port, root, project) = start("tls", true);
    let (early, rest) = tls_exchange(
        port,
        "POST /cl HTTP/1.1\\r\\nHost: x\\r\\nContent-Length: 5\\r\\nExpect: 100-continue\\r\\n\\r\\n",
        "hello",
    );
    let (plain_early, plain_rest) = tls_exchange(
        port,
        "POST /plain HTTP/1.1\\r\\nHost: x\\r\\nContent-Length: 5\\r\\n\\r\\n",
        "hello",
    );
    let _ = tls_exchange(
        port,
        "GET /stop HTTP/1.1\\r\\nHost: x\\r\\nConnection: close\\r\\n\\r\\n",
        "",
    );
    let _ = server.wait();
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&project);

    assert_eq!(
        early,
        text(CONTINUE),
        "TLS: the 100 arrives before the body"
    );
    assert!(
        rest.starts_with("HTTP/1.1 200 OK\r\n")
            && rest.ends_with("path=/cl body=hello expect=100-continue"),
        "TLS: the final response follows; got {rest:?}"
    );
    let plain = format!("{plain_early}{plain_rest}");
    assert!(
        plain.starts_with("HTTP/1.1 200 OK\r\n") && !plain.contains("100 Continue"),
        "TLS without the expectation: no 100; got {plain:?}"
    );
}
