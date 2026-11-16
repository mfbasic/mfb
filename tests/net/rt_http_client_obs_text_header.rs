//! bug-1666: a response header value holding a byte that is not UTF-8 (RFC
//! 9110 §5.5 `obs-text`, e.g. Latin-1 `é` = 0xE9) affects only that value: the
//! status line and the other fields parse, the body is framed by its
//! `Content-Length` like any other, and the value is decoded byte-per-scalar
//! as ISO-8859-1 (0xE9 -> U+00E9). A line that is valid UTF-8 is decoded as
//! UTF-8, as before.
//!
//! Each peer is a real `std::net::TcpListener` bound once (`127.0.0.1:0`) and
//! used directly; only the connection whose request line names `CLIENT_PATH`
//! is the client's (other local processes probe fresh loopback ports).

#[path = "../common/mod.rs"]
mod common;

use std::io::Write;
use std::net::TcpListener;
use std::time::Duration;

const CLIENT_PATH: &str = "/b1666";

/// Which client call drives the exchange.
#[derive(Clone, Copy)]
enum Call {
    Read,
    Drive,
}

/// Run one client `call` against a peer that writes each of `writes` (flushed,
/// with a short pause between them so they arrive as separate reads) and then
/// closes. Returns the program's stdout: `ok status=<n> reason=[..] headers=<n>
/// xname=<hex of the x-name value's UTF-8> bodyhex=<hex>` or `err <code> <message>`.
fn exchange(tag: &str, call: Call, writes: &'static [&'static [u8]]) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind peer");
    let port = listener.local_addr().expect("peer addr").port();
    let peer = common::loopback_peer::serve_until_client(listener, move |mut conn| {
        let head = common::loopback_peer::read_head(&mut conn, Duration::from_secs(20));
        if common::loopback_peer::request_line(&head) != format!("GET {CLIENT_PATH} HTTP/1.1") {
            return None;
        }
        for (i, bytes) in writes.iter().enumerate() {
            if i > 0 {
                std::thread::sleep(Duration::from_millis(50));
            }
            conn.write_all(bytes).expect("write reply");
            conn.flush().expect("flush reply");
        }
        Some(())
    });

    let request = match call {
        Call::Read => "  LET r AS http::Response = http::read(u) TRAP(e)\n\
                       \x20   RETURN \"err \" & toString(e.code) & \" \" & e.message\n\
                       \x20 END TRAP\n"
            .to_string(),
        Call::Drive => "  RES s AS http::Stream STATE http::PendingState = http::startRead(u)\n\
                        \x20 WHILE http::done(s) = FALSE\n\
                        \x20   IF http::ready(s) THEN\n\
                        \x20     http::pump(s)\n\
                        \x20   END IF\n\
                        \x20 END WHILE\n\
                        \x20 LET r AS http::Response = http::finish(s) TRAP(e)\n\
                        \x20   RETURN \"err \" & toString(e.code) & \" \" & e.message\n\
                        \x20 END TRAP\n"
            .to_string(),
    };
    let source = format!(
        "IMPORT http\nIMPORT net\nIMPORT io\nIMPORT encoding\nIMPORT collections\nIMPORT strings\n\n\
         FUNC attempt(u AS net::Url) AS String\n\
         {request}\
         \x20 RETURN \"ok status=\" & toString(r.status) & \" reason=[\" & r.reason & \"] headers=\" & toString(len(r.headers)) & \" xname=\" & encoding::hexEncode(strings::toBytes(collections::getOr(r.headers, \"x-name\", \"<none>\"))) & \" bodyhex=\" & encoding::hexEncode(r.body)\n\
         END FUNC\n\n\
         FUNC main AS Integer\n\
         \x20 io::print(attempt(net::toUrl(\"http://127.0.0.1:{port}{CLIENT_PATH}\")))\n\
         \x20 RETURN 0\n\
         END FUNC\n"
    );
    let project = common::temp_project(&format!("b1666_{tag}_{}", common::unique_nonce()), &source);
    let exe = common::build_project(&project);
    let out = std::process::Command::new(&exe)
        .output()
        .expect("run http client");
    let _ = std::fs::remove_dir_all(&project);
    peer.wait(Duration::from_secs(60))
        .expect("the client's request never reached the peer");
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert!(
        out.status.success(),
        "client failed:\nstdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

fn expect(headers: usize, xname: &str) -> String {
    format!(
        "ok status=200 reason=[OK] headers={headers} xname={} bodyhex={}",
        common::hex(xname.as_bytes()),
        common::hex(b"hello")
    )
}

#[test]
fn a_latin1_header_value_parses_and_is_decoded_as_latin1() {
    let got = exchange(
        "latin1",
        Call::Read,
        &[b"HTTP/1.1 200 OK\r\nX-Name: caf\xe9\r\nContent-Length: 5\r\n\r\nhello"],
    );
    assert_eq!(got, expect(2, "caf\u{e9}"), "one write");
}

#[test]
fn a_latin1_header_does_not_end_the_frame_before_its_body() {
    // The head arrives first, the body in a later write: the drive must frame
    // the response by its Content-Length, not stop at the head.
    let got = exchange(
        "latin1_split",
        Call::Drive,
        &[
            b"HTTP/1.1 200 OK\r\nX-Name: \xff\xfe\r\nContent-Length: 5\r\n\r\n",
            b"hello",
        ],
    );
    assert_eq!(got, expect(2, "\u{ff}\u{fe}"), "head, then body");
}

#[test]
fn only_the_line_holding_the_byte_is_decoded_as_latin1() {
    let got = exchange(
        "mixed",
        Call::Read,
        &[b"HTTP/1.1 200 OK\r\nX-Name: caf\xc3\xa9\r\nX-Other: \xe9\r\nContent-Length: 5\r\n\r\nhello"],
    );
    assert_eq!(got, expect(3, "caf\u{e9}"), "a UTF-8 line stays UTF-8");
}

#[test]
fn a_latin1_byte_in_an_interim_head_is_still_skipped() {
    let got = exchange(
        "interim",
        Call::Read,
        &[b"HTTP/1.1 103 Early Hints\r\nLink: </caf\xe9.css>\r\n\r\nHTTP/1.1 200 OK\r\nX-Name: a\r\nContent-Length: 5\r\n\r\nhello"],
    );
    assert_eq!(got, expect(2, "a"), "103 with obs-text, then 200");
}
