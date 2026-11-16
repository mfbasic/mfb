//! bug-1664: the http server writes no body bytes on a response that has no
//! body, and refuses a handler's `1xx` as a final response.
//!
//! - A reply to `HEAD` carries the head the `GET` would (its `Content-Length`
//!   included) and zero body bytes (RFC 9110 §9.3.2).
//! - A `204` carries no body and no `Content-Length` (RFC 9110 §15.3.5, §8.6).
//! - A `304` carries no body (RFC 9110 §15.4.5).
//! - A handler status in `100..199` is no final response (RFC 9110 §15.2): it is
//!   answered with the built-in `500`, like any other invalid status.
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

FUNC st(req AS http::Request) AS http::Response
  RETURN http::status(toInteger(collections::getOr(req.params, "code", "0"), 10), "msg")
END FUNC

FUNC echo(req AS http::Request) AS http::Response
  RETURN http::ok("method=" & req.method & " path=" & req.path)
END FUNC

' Another local process may connect to a new loopback listener (bug-1141), so
' the loop runs until `/stop` is served rather than counting calls.
FUNC stop(req AS http::Request) AS http::Response
  fs::writeTextAtomic("@MARKER@", "stop")
  RETURN http::ok("stopping")
END FUNC

FUNC main AS Integer
  MUT routes AS List OF http::Route = []
  routes = collections::append(routes, http::route("/st/:code", st))
  routes = collections::append(routes, http::route("/u/:id", echo))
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

/// One request with `Connection: close`; everything the server sent before it
/// closed, as raw bytes.
fn exchange(port: u16, method: &str, path: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to mfb http server");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("set read timeout");
    stream
        .write_all(
            format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .expect("send request");
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).expect("read reply");
    String::from_utf8_lossy(&reply).into_owned()
}

/// Build and start the server, which serves until `/stop` is answered;
/// returns the child, its port, the project directory and the stop marker.
fn start(
    tag: &str,
) -> (
    std::process::Child,
    u16,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let port_file = std::env::temp_dir().join(format!(
        "mfb_b1664_{tag}_port_{}_{}",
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
    let project = common::temp_project(&format!("b1664_{tag}"), &source);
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

fn split(reply: &str) -> (&str, &str) {
    reply
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("no head terminator in {reply:?}"))
}

#[test]
fn bodyless_responses_carry_no_body_and_a_handler_1xx_is_a_500() {
    let (mut server, port, project, marker) = start("all");
    let get = exchange(port, "GET", "/u/1");
    let head = exchange(port, "HEAD", "/u/1");
    let no_content = exchange(port, "GET", "/st/204");
    let not_modified = exchange(port, "GET", "/st/304");
    let cont = exchange(port, "GET", "/st/100");
    let switching = exchange(port, "GET", "/st/101");
    let early = exchange(port, "GET", "/st/103");
    let _ = exchange(port, "GET", "/stop");
    let _ = server.wait();
    let _ = std::fs::remove_dir_all(&project);
    let _ = std::fs::remove_file(&marker);

    // GET: the reference head and body.
    let (get_head, get_body) = split(&get);
    assert_eq!(get_body, "method=GET path=/u/1", "GET body; got {get:?}");
    assert!(
        get_head.contains("\r\nContent-Length: 20"),
        "GET Content-Length; got {get:?}"
    );

    // HEAD: the GET head's Content-Length for the HEAD body, and no body bytes.
    let (head_head, head_body) = split(&head);
    assert!(
        head_head.starts_with("HTTP/1.1 200 OK\r\n"),
        "HEAD status; got {head:?}"
    );
    assert!(
        head_head.contains("\r\nContent-Length: 21\r\n") || head_head.ends_with("\r\nContent-Length: 21"),
        "HEAD keeps the Content-Length the matching GET would send (`method=HEAD path=/u/1`, 21 bytes); got {head:?}"
    );
    assert_eq!(head_body, "", "HEAD carries no body bytes; got {head:?}");

    // 204: no body, no Content-Length.
    let (nc_head, nc_body) = split(&no_content);
    assert!(
        nc_head.starts_with("HTTP/1.1 204 No Content\r\n"),
        "204 status; got {no_content:?}"
    );
    assert!(
        !nc_head.to_ascii_lowercase().contains("content-length"),
        "204 carries no Content-Length; got {no_content:?}"
    );
    assert_eq!(nc_body, "", "204 carries no body; got {no_content:?}");

    // 304: no body.
    let (nm_head, nm_body) = split(&not_modified);
    assert!(
        nm_head.starts_with("HTTP/1.1 304 Not Modified\r\n"),
        "304 status; got {not_modified:?}"
    );
    assert_eq!(nm_body, "", "304 carries no body; got {not_modified:?}");

    // A handler's 1xx is never the final response: built-in 500.
    for (what, reply) in [("100", &cont), ("101", &switching), ("103", &early)] {
        assert!(
            reply.starts_with("HTTP/1.1 500 Internal Server Error\r\n"),
            "a handler status {what} is answered 500; got {reply:?}"
        );
        assert_eq!(
            reply.matches("HTTP/1.1 ").count(),
            1,
            "a handler status {what} yields exactly one response; got {reply:?}"
        );
    }
}
