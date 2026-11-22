//! bug-1669: multipart parameters are parsed as MIME parameters (RFC 2045
//! §5.1, RFC 7578 §4.2, RFC 2046 §5.1.1): `;`-separated `name=value` pairs
//! whose value is a token or a quoted-string (a `;` inside the quotes is data,
//! the quotes are removed, a `\`-escaped character is taken literally), whose
//! names match case-insensitively and whole (`boundary` never inside
//! `xboundary`). One parser serves both the `Content-Type` boundary and the
//! part's `Content-Disposition` `name`/`filename`.
//!
//! bug-2190: a part head is decoded the way the client decodes a response head
//! (`__http_headText`): UTF-8 when a line is valid, else ISO-8859-1 per byte
//! (RFC 9110 §5.5 `obs-text`). One Latin-1 byte in a part's `filename` used to
//! empty the whole head, so the part was dropped without an error.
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

FUNC dump(req AS http::Request) AS http::Response
  MUT out AS String = "parts="
  FOR EACH entry IN req.parts
    out = out & entry.key & "(fn=" & entry.value.filename & ",ct=" & entry.value.contentType & ",len=" & toString(len(entry.value.body)) & ");"
  NEXT
  RETURN http::ok(out)
END FUNC

' Another local process may connect to a new loopback listener (bug-1141), so
' the loop runs until `/stop` is served rather than counting calls.
FUNC stop(req AS http::Request) AS http::Response
  fs::writeTextAtomic("@MARKER@", "stop")
  RETURN http::ok("stopping")
END FUNC

FUNC main AS Integer
  MUT routes AS List OF http::Route = []
  routes = collections::append(routes, http::route("/", dump))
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

/// One multipart POST with `Connection: close`; the response body.
fn post(port: u16, content_type: &str, body: &[u8]) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to mfb http server");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("set read timeout");
    let mut request = format!(
        "POST / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    request.extend_from_slice(body);
    stream.write_all(&request).expect("send request");
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).expect("read reply");
    let reply = String::from_utf8_lossy(&reply).into_owned();
    reply
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_else(|| panic!("no head terminator in {reply:?}"))
}

/// Ask the server to stop (`GET /stop`) and wait for its answer.
fn stop(port: u16) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to mfb http server");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("set read timeout");
    stream
        .write_all(b"GET /stop HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .expect("send stop");
    let mut reply = Vec::new();
    let _ = stream.read_to_end(&mut reply);
}

/// A one-part `multipart/form-data` body with boundary `XX` and the given
/// `Content-Disposition` value; the part's content is `v1`.
fn one_part(disposition: &str) -> Vec<u8> {
    format!("--XX\r\nContent-Disposition: {disposition}\r\n\r\nv1\r\n--XX--\r\n").into_bytes()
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
        "mfb_b1669_{tag}_port_{}_{}",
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
    let project = common::temp_project(&format!("b1669_{tag}"), &source);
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

#[test]
fn multipart_parameters_follow_mime_parameter_syntax() {
    let cases: Vec<(&str, &str, Vec<u8>, &str)> = vec![
        (
            "quoted semicolon",
            "multipart/form-data; boundary=XX",
            one_part("form-data; filename=\"x;y.txt\"; name=\"a\""),
            "parts=a(fn=x;y.txt,ct=,len=2);",
        ),
        (
            "whole-name boundary",
            "multipart/form-data; xboundary=YY; boundary=XX",
            one_part("form-data; name=\"a\""),
            "parts=a(fn=,ct=,len=2);",
        ),
        (
            "case-insensitive boundary",
            "multipart/form-data; BOUNDARY=XX",
            one_part("form-data; name=\"a\""),
            "parts=a(fn=,ct=,len=2);",
        ),
        (
            "case-insensitive name",
            "multipart/form-data; boundary=XX",
            one_part("form-data; NAME=\"a\"; FileName=f.bin"),
            "parts=a(fn=f.bin,ct=,len=2);",
        ),
        (
            "quoted-pair escape",
            "multipart/form-data; boundary=XX",
            one_part("form-data; name=\"a\"; filename=\"q\\\"x\\\\.txt\""),
            "parts=a(fn=q\"x\\.txt,ct=,len=2);",
        ),
        (
            "name is not filename",
            "multipart/form-data; boundary=XX",
            one_part("form-data; filename=\"f\""),
            "parts=",
        ),
        (
            "quoted boundary, more parameters (contrast)",
            "multipart/form-data; boundary=\"XX\"; charset=utf-8",
            one_part("form-data; name=\"a\""),
            "parts=a(fn=,ct=,len=2);",
        ),
    ];
    let (mut server, port, project, marker) = start("all");
    let got: Vec<String> = cases
        .iter()
        .map(|(_, ct, body, _)| post(port, ct, body))
        .collect();
    stop(port);
    let _ = server.wait();
    let _ = std::fs::remove_dir_all(&project);
    let _ = std::fs::remove_file(&marker);
    let wrong: Vec<String> = cases
        .iter()
        .zip(got.iter())
        .filter(|((_, _, _, want), got)| got != want)
        .map(|((what, _, _, want), got)| format!("{what}: got {got:?}, want {want:?}"))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// bug-2190: a non-UTF-8 byte in a part head keeps the part. The head is decoded
/// per line, so the byte changes only the line that holds it.
#[test]
fn a_part_head_with_a_non_utf8_byte_is_kept() {
    let latin1_filename =
        b"--XX\r\nContent-Disposition: form-data; name=\"a\"; filename=\"caf\xe9.txt\"\r\n\r\nv1\r\n--XX--\r\n"
            .to_vec();
    let latin1_name =
        b"--XX\r\nContent-Disposition: form-data; name=\"caf\xe9\"\r\n\r\nv1\r\n--XX--\r\n"
            .to_vec();
    // The byte sits in a different line from `Content-Disposition`: that line, and
    // the part's name, must decode as they would without it.
    let latin1_other_line = b"--XX\r\nContent-Disposition: form-data; name=\"a\"\r\nX-Note: caf\xe9\r\nContent-Type: text/plain\r\n\r\nv1\r\n--XX--\r\n".to_vec();
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        (
            "latin-1 filename",
            latin1_filename,
            "parts=a(fn=caf\u{e9}.txt,ct=,len=2);",
        ),
        (
            "latin-1 name",
            latin1_name,
            "parts=caf\u{e9}(fn=,ct=,len=2);",
        ),
        (
            "latin-1 byte on another line",
            latin1_other_line,
            "parts=a(fn=,ct=text/plain,len=2);",
        ),
        (
            "utf-8 filename (contrast)",
            one_part("form-data; name=\"a\"; filename=\"caf\u{e9}.txt\""),
            "parts=a(fn=caf\u{e9}.txt,ct=,len=2);",
        ),
    ];
    let (mut server, port, project, marker) = start("latin1");
    let got: Vec<String> = cases
        .iter()
        .map(|(_, body, _)| post(port, "multipart/form-data; boundary=XX", body))
        .collect();
    stop(port);
    let _ = server.wait();
    let _ = std::fs::remove_dir_all(&project);
    let _ = std::fs::remove_file(&marker);
    let wrong: Vec<String> = cases
        .iter()
        .zip(got.iter())
        .filter(|((_, _, want), got)| got != want)
        .map(|((what, _, want), got)| format!("{what}: got {got:?}, want {want:?}"))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
