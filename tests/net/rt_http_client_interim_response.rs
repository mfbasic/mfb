//! bug-1661: the http client skips `1xx` interim responses (RFC 9110 §15.2: "A
//! client MUST be able to parse one or more 1xx responses received prior to a
//! final response, even if the client does not expect one"). A `100 Continue`
//! or `103 Early Hints` head before the final response is consumed and the
//! next head is the response `http::read` returns, with only the final
//! response's headers and body. `101 Switching Protocols` ends HTTP/1.1 on the
//! connection, so it is still returned as the final response.
//!
//! Each peer is a real `std::net::TcpListener` bound once (`127.0.0.1:0`) and
//! used directly; only the connection whose request line names `CLIENT_PATH`
//! is the client's (other local processes probe fresh loopback ports).

#[path = "../common/mod.rs"]
mod common;

use std::io::Write;
use std::net::TcpListener;
use std::time::Duration;

const CLIENT_PATH: &str = "/b1661";

/// Which client call drives the exchange.
#[derive(Clone, Copy)]
enum Call {
    Read,
    Drive,
}

/// Run one client `call` against a peer that writes each of `writes` (flushed,
/// with a short pause between them so they arrive as separate reads) and then
/// closes. Returns the program's stdout: `ok status=<n> reason=[..] headers=<n>
/// link=[..] bodyhex=<hex>` or `err <code> <message>`.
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
        "IMPORT http\nIMPORT net\nIMPORT io\nIMPORT encoding\nIMPORT collections\n\n\
         FUNC attempt(u AS net::Url) AS String\n\
         {request}\
         \x20 RETURN \"ok status=\" & toString(r.status) & \" reason=[\" & r.reason & \"] headers=\" & toString(len(r.headers)) & \" link=[\" & collections::getOr(r.headers, \"link\", \"\") & \"] bodyhex=\" & encoding::hexEncode(r.body)\n\
         END FUNC\n\n\
         FUNC main AS Integer\n\
         \x20 io::print(attempt(net::toUrl(\"http://127.0.0.1:{port}{CLIENT_PATH}\")))\n\
         \x20 RETURN 0\n\
         END FUNC\n"
    );
    let project = common::temp_project(&format!("b1661_{tag}_{}", common::unique_nonce()), &source);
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

fn final_hello(headers: usize) -> String {
    format!(
        "ok status=200 reason=[OK] headers={headers} link=[] bodyhex={}",
        common::hex(b"hello")
    )
}

#[test]
fn read_skips_an_early_hints_head_and_returns_the_final_response() {
    let got = exchange(
        "early_hints",
        Call::Read,
        &[b"HTTP/1.1 103 Early Hints\r\nLink: </s.css>\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello"],
    );
    assert_eq!(got, final_hello(1), "103 then 200 in one write");
}

#[test]
fn read_skips_a_continue_head_and_returns_the_final_response() {
    let got = exchange(
        "continue",
        Call::Read,
        &[b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello"],
    );
    assert_eq!(got, final_hello(1), "100 then 200 in one write");
}

#[test]
fn drive_waits_past_interim_heads_that_arrive_before_the_final_head() {
    // Two interim heads, each in its own write, then the final head and body:
    // `done` must stay FALSE at the end of each interim head.
    let got = exchange(
        "split",
        Call::Drive,
        &[
            b"HTTP/1.1 100 Continue\r\n\r\n",
            b"HTTP/1.1 103 Early Hints\r\nLink: </s.css>\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nX-Final: 1\r\n\r\nhello",
        ],
    );
    assert_eq!(got, final_hello(2), "100, 103, then 200, in three writes");
    let got = exchange(
        "split_read",
        Call::Read,
        &[
            b"HTTP/1.1 103 Early Hints\r\nLink: </s.css>\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
        ],
    );
    assert_eq!(
        got,
        final_hello(1),
        "103, then a chunked 200, in two writes"
    );
}

#[test]
fn switching_protocols_is_still_returned_as_the_final_response() {
    let got = exchange(
        "switching",
        Call::Read,
        &[b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: x\r\nConnection: Upgrade\r\n\r\nnot http"],
    );
    assert_eq!(
        got, "ok status=101 reason=[Switching Protocols] headers=2 link=[] bodyhex=",
        "101 ends HTTP/1.1 on the connection"
    );
}
