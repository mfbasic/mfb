//! bug-1668: the http server routes only a request line of the grammar RFC 9112 §3 gives:
//! `method SP request-target SP HTTP-version`, exactly two single spaces, a token method, an
//! origin-form target (it starts with `/` and carries no `#` fragment; `*` only for `OPTIONS`)
//! and a version `HTTP/` DIGIT `.` DIGIT. Every other line is answered `400 Bad Request` and
//! never reaches a route: before, `GET  /x HTTP/1.1` ran the `/` handler with an empty path and
//! `GET / HTTP/1.1 extra`, `GET /x FOO/9`, `GET x HTTP/1.1` and `GET /u/1#frag HTTP/1.1` were
//! all routed.
//!
//! The server binds port 0 and publishes the host-assigned port through an atomically-written
//! file (see `rt_http_server_bodyless_responses`), and serves until `/stop`.

#[path = "../common/mod.rs"]
mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

const SOURCE: &str = r#"IMPORT http
IMPORT tcp
IMPORT net
IMPORT fs
IMPORT collections

FUNC echo(req AS http::Request) AS http::Response
  RETURN http::ok("method=" & req.method & " path=" & req.path & " raw=" & req.rawPath & " id=" & collections::getOr(req.params, "id", "-"))
END FUNC

FUNC stop(req AS http::Request) AS http::Response
  fs::writeTextAtomic("@MARKER@", "stop")
  RETURN http::ok("stopping")
END FUNC

FUNC main AS Integer
  MUT routes AS List OF http::Route = []
  routes = collections::append(routes, http::route("/u/:id", echo))
  routes = collections::append(routes, http::route("/", echo))
  RES s AS tcp::Listener = http::server(0, "127.0.0.1")
  LET bound AS net::Address = tcp::localAddress(s)
  fs::writeTextAtomic("@PORTFILE@", toString(bound.port))
  routes = collections::append(routes, http::route("/stop", stop))
  DO
    http::handleRequest(s, routes)
  LOOP UNTIL fs::exists("@MARKER@")
  RETURN 0
END FUNC
"#;

/// The request `line` (verbatim, no CRLF) with `Connection: close`; everything the server sent.
fn exchange(port: u16, line: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to mfb http server");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("set read timeout");
    stream
        .write_all(format!("{line}\r\nHost: localhost\r\nConnection: close\r\n\r\n").as_bytes())
        .expect("send request");
    let mut reply = Vec::new();
    let _ = stream.read_to_end(&mut reply);
    String::from_utf8_lossy(&reply).into_owned()
}

fn start() -> (
    std::process::Child,
    u16,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let port_file = std::env::temp_dir().join(format!(
        "mfb_b1668_port_{}_{}",
        std::process::id(),
        common::unique_nonce()
    ));
    let _ = std::fs::remove_file(&port_file);
    let source = SOURCE
        .replace("@PORTFILE@", &common::mfb_path_literal(&port_file))
        .replace(
            "@MARKER@",
            &common::mfb_path_literal(&port_file.with_extension("stop")),
        );
    let project = common::temp_project("b1668_request_line", &source);
    let exe = common::build_project(&project);
    let mut server = std::process::Command::new(&exe)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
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
    let _ = std::fs::remove_file(&port_file);
    (server, port, project, port_file.with_extension("stop"))
}

/// Request lines the grammar refuses.
const MALFORMED: &[&str] = &[
    "GET  /x HTTP/1.1",        // two spaces: an empty target
    "GET /x  HTTP/1.1",        // two spaces before the version
    "GET / HTTP/1.1 extra",    // a trailing token
    "GET / HTTP/1.1 ",         // a trailing space
    "GET /x FOO/9",            // not an HTTP version
    "GET /x HTTP/11",          // version shape
    "GET /x HTTP/1.",          // version shape
    "GET /x http/1.1",         // `HTTP` is case-sensitive
    "GET /x",                  // no version
    "GET x HTTP/1.1",          // not origin-form
    "GET http://h/x HTTP/1.1", // absolute-form is a proxy's
    "GET * HTTP/1.1",          // `*` is for OPTIONS only
    "GET /u/1#frag HTTP/1.1",  // a fragment is never on the wire
    " / HTTP/1.1",             // an empty method
    "G@T / HTTP/1.1",          // a method is a token
    "GET /x\x01y HTTP/1.1",    // a control byte in the target
];

/// Request lines the grammar accepts, and the exact body the echo handler answers.
const WELL_FORMED: &[(&str, &str)] = &[
    ("GET / HTTP/1.1", "method=GET path=/ raw=/ id=-"),
    ("GET /u/7 HTTP/1.1", "method=GET path=/u/7 raw=/u/7 id=7"),
    (
        "GET /u/7?a=1&b=2 HTTP/1.1",
        "method=GET path=/u/7 raw=/u/7?a=1&b=2 id=7",
    ),
    ("get /u/8 HTTP/1.0", "method=GET path=/u/8 raw=/u/8 id=8"),
    ("POST /u/9 HTTP/2.0", "method=POST path=/u/9 raw=/u/9 id=9"),
];

#[test]
fn a_request_line_off_the_grammar_is_a_400_and_a_good_one_routes_as_before() {
    let (mut server, port, project, marker) = start();
    let bad: Vec<(&str, String)> = MALFORMED
        .iter()
        .map(|line| (*line, exchange(port, line)))
        .collect();
    let good: Vec<(&str, &str, String)> = WELL_FORMED
        .iter()
        .map(|(line, body)| (*line, *body, exchange(port, line)))
        .collect();
    let options = exchange(port, "OPTIONS * HTTP/1.1");
    let _ = exchange(port, "GET /stop HTTP/1.1");
    let _ = server.wait();
    let _ = std::fs::remove_dir_all(&project);
    let _ = std::fs::remove_file(&marker);

    for (line, reply) in &bad {
        assert!(
            reply.starts_with("HTTP/1.1 400 Bad Request\r\n"),
            "{line:?} must be answered 400; got {reply:?}"
        );
    }
    for (line, body, reply) in &good {
        assert!(
            reply.starts_with("HTTP/1.1 200 OK\r\n") && reply.ends_with(body),
            "{line:?} must route and echo {body:?}; got {reply:?}"
        );
    }
    // `OPTIONS *` is valid (RFC 9112 §3.2.4): no route matches it, so it is a 404, not a 400.
    assert!(
        options.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "`OPTIONS *` is a well-formed line no route matches; got {options:?}"
    );
}
