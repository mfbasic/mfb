//! bug-476: `http::handleRequest` must actually write the response it built.
//!
//! The documented server accepted a connection, parsed the request, dispatched it
//! and produced a correct `Response` — and then wrote nothing at all, closing the
//! socket so every client saw an empty reply (`curl`: "Empty reply from server").
//! Eight of the `http` page's 38 examples are server-shaped and all eight failed
//! on it.
//!
//! The cause was not in `http`: `tcp::write(sock, __http_serializeHead(resp))`
//! passes a String produced by a CALL, and the byte-vs-text code-form selection in
//! `builder_values::lower_runtime_helper_call` could not name a call result's
//! type, so it fell to the bytes lowering and marshalled the `String*` as a
//! collection. The write raised `ErrConnectionClosed` into `handleRequest`'s
//! silent early `RETURN`. See `rt_native_write_overload_call_argument.rs` for the
//! mechanism in isolation; this test pins the user-visible contract.
//!
//! The server binds port 0 and publishes the host-assigned port through an
//! atomically-written file, so it cannot collide with a concurrently running
//! sibling test.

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

FUNC home(req AS http::Request) AS http::Response
  RETURN http::ok("hello from " & req.path)
END FUNC

FUNC main AS Integer
  MUT routes AS List OF http::Route = []
  routes = collections::append(routes, http::route("/", home))
  RES s AS tcp::Listener = http::server(0)
  LET bound AS net::Address = tcp::localAddress(s)
  fs::writeTextAtomic("@PORTFILE@", toString(bound.port))
  http::handleRequest(s, routes)
  http::handleRequest(s, routes)
  RETURN 0
END FUNC
"#;

/// One request/response exchange with `Connection: close`, returning everything
/// the server sent before it closed.
fn exchange(port: u16, path: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to mfb http server");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("set read timeout");
    stream
        .write_all(
            format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .expect("send request");
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).expect("read reply");
    String::from_utf8_lossy(&reply).into_owned()
}

#[test]
fn handle_request_writes_the_response_it_built() {
    let port_file = std::env::temp_dir().join(format!(
        "mfb_b476_port_{}_{}",
        std::process::id(),
        common::unique_nonce()
    ));
    let _ = std::fs::remove_file(&port_file);
    let source = SOURCE.replace("@PORTFILE@", &common::mfb_path_literal(&port_file));
    let project = common::temp_project("b476_handle_request", &source);
    let exe = common::build_project(&project);

    let mut server = std::process::Command::new(&exe)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn mfb http server");

    // Wait for the server to publish its host-assigned port.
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

    let matched = exchange(port, "/");
    let unmatched = exchange(port, "/no-such-route");

    let _ = server.wait();
    let _ = std::fs::remove_file(&port_file);
    let _ = std::fs::remove_dir_all(&project);

    assert!(
        matched.starts_with("HTTP/1.1 200 OK\r\n"),
        "a matched route must be answered 200; got:\n{matched:?}"
    );
    assert!(
        matched.contains("Content-Length: 12\r\n") && matched.ends_with("hello from /"),
        "the handler's body must reach the wire; got:\n{matched:?}"
    );
    assert!(
        unmatched.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "a path matching no route must be answered 404; got:\n{unmatched:?}"
    );
}

/// bug-866: a `:name` route segment (and `:name?` when it binds) matches only a
/// NON-empty path segment (spec routing table: "one non-empty segment"). `//`
/// splits into an empty segment, which used to bind `id = ""`; it now matches
/// no route and falls through to `404`. `*` may still capture `""`.
const ROUTES_SOURCE: &str = r#"IMPORT http
IMPORT tcp
IMPORT net
IMPORT fs
IMPORT collections

FUNC show(req AS http::Request) AS http::Response
  MUT out AS String = req.path
  FOR EACH key IN ["id", "a", "b", "x", "*"]
    IF collections::hasKey(req.params, key) THEN
      out = out & " " & key & "=" & collections::getOr(req.params, key, "") & ";"
    END IF
  NEXT
  RETURN http::ok(out)
END FUNC

FUNC main AS Integer
  MUT routes AS List OF http::Route = []
  routes = collections::append(routes, http::route("/t/:id", show))
  routes = collections::append(routes, http::route("/m/:a/lit/:b", show))
  routes = collections::append(routes, http::route("/o/:x?", show))
  routes = collections::append(routes, http::route("/s/*", show))
  RES s AS tcp::Listener = http::server(0, "127.0.0.1")
  LET bound AS net::Address = tcp::localAddress(s)
  fs::writeTextAtomic("@PORTFILE@", toString(bound.port))
  MUT n AS Integer = 0
  WHILE n < 8
    http::handleRequest(s, routes)
    n = n + 1
  END WHILE
  RETURN 0
END FUNC
"#;

#[test]
fn a_name_segment_never_binds_an_empty_segment() {
    let port_file = std::env::temp_dir().join(format!(
        "mfb_b866_port_{}_{}",
        std::process::id(),
        common::unique_nonce()
    ));
    let _ = std::fs::remove_file(&port_file);
    let source = ROUTES_SOURCE.replace("@PORTFILE@", &common::mfb_path_literal(&port_file));
    let project = common::temp_project("b866_empty_segment", &source);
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
    let cases = [
        ("/t/42", "200 OK", Some("/t/42 id=42;")),
        ("/t//", "404 Not Found", None),
        ("/m//lit/b", "404 Not Found", None),
        ("/m/a/lit/b", "200 OK", Some("/m/a/lit/b a=a; b=b;")),
        ("/o", "200 OK", Some("/o")),
        ("/o/v", "200 OK", Some("/o/v x=v;")),
        ("/o//", "404 Not Found", None),
        ("/s", "200 OK", Some("/s *=;")),
    ];
    let replies: Vec<String> = cases
        .iter()
        .map(|(path, _, _)| exchange(port, path))
        .collect();
    let _ = server.wait();
    let _ = std::fs::remove_file(&port_file);
    let _ = std::fs::remove_dir_all(&project);
    for ((path, status, body), reply) in cases.iter().zip(&replies) {
        assert!(
            reply.starts_with(&format!("HTTP/1.1 {status}\r\n")),
            "{path} must be answered {status}; got:\n{reply:?}"
        );
        if let Some(body) = body {
            assert!(
                reply.ends_with(body),
                "{path} must bind {body:?}; got:\n{reply:?}"
            );
        }
    }
}
