//! bug-1660: the http client must not hand back a response the peer never
//! finished sending (RFC 9112 §8: an incomplete response is not complete).
//! A stream that ended (FIN or RST) while `__http_frameComplete` still says
//! the frame is incomplete — a body short of its `Content-Length`, a head
//! with no terminating blank line, a chunked body cut before its last chunk —
//! raises `ErrConnectionClosed` (`77070004`) from `http::read`, `http::write`
//! and the `startRead`/`pump`/`done`/`finish` drive alike. A close-delimited
//! response (no `Content-Length`, no chunked: RFC 9112 §6.3 rule 8) still
//! completes on EOF, and an exact `Content-Length` body still returns.
//!
//! Each peer is a real `std::net::TcpListener` bound once (`127.0.0.1:0`) and
//! used directly; only the connection whose request line names `CLIENT_PATH`
//! is the client's (other local processes probe fresh loopback ports).

#[path = "../common/mod.rs"]
mod common;

use std::io::Write;
use std::net::TcpListener;
use std::time::Duration;

const CLIENT_PATH: &str = "/b1660";
const ERR_CONNECTION_CLOSED: &str = "77070004";

/// How the peer ends the connection after writing its bytes.
#[derive(Clone, Copy)]
enum End {
    /// A clean close (FIN).
    Fin,
    /// A reset (`SO_LINGER {1, 0}` then close).
    Rst,
}

/// Which client call drives the exchange.
#[derive(Clone, Copy)]
enum Call {
    Read,
    Write,
    Drive,
}

/// Run one client `call` against a peer that answers with `reply` and then
/// ends the connection per `end`. Returns the program's stdout: either
/// `ok status=<n> bodyhex=<hex>` or `err <code> <message>`.
fn exchange(tag: &str, call: Call, reply: &'static [u8], end: End) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind peer");
    let port = listener.local_addr().expect("peer addr").port();
    let method = match call {
        Call::Write => "POST",
        Call::Read | Call::Drive => "GET",
    };
    let peer = common::loopback_peer::serve_until_client(listener, move |mut conn| {
        let head = common::loopback_peer::read_head(&mut conn, Duration::from_secs(20));
        if common::loopback_peer::request_line(&head) != format!("{method} {CLIENT_PATH} HTTP/1.1")
        {
            return None;
        }
        conn.write_all(reply).expect("write reply");
        conn.flush().expect("flush reply");
        if let End::Rst = end {
            set_linger_zero(&conn);
        }
        Some(())
    });

    let request = match call {
        Call::Read => "  LET r AS http::Response = http::read(u) TRAP(e)\n\
                       \x20   RETURN \"err \" & toString(e.code) & \" \" & e.message\n\
                       \x20 END TRAP\n"
            .to_string(),
        Call::Write => "  LET r AS http::Response = http::write(u, \"payload\") TRAP(e)\n\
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
        "IMPORT http\nIMPORT net\nIMPORT io\nIMPORT encoding\n\n\
         FUNC attempt(u AS net::Url) AS String\n\
         {request}\
         \x20 RETURN \"ok status=\" & toString(r.status) & \" bodyhex=\" & encoding::hexEncode(r.body)\n\
         END FUNC\n\n\
         FUNC main AS Integer\n\
         \x20 io::print(attempt(net::toUrl(\"http://127.0.0.1:{port}{CLIENT_PATH}\")))\n\
         \x20 RETURN 0\n\
         END FUNC\n"
    );
    let project = common::temp_project(&format!("b1660_{tag}_{}", common::unique_nonce()), &source);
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

#[cfg(unix)]
fn set_linger_zero(conn: &std::net::TcpStream) {
    use std::os::unix::io::AsRawFd;
    let linger = libc::linger {
        l_onoff: 1,
        l_linger: 0,
    };
    // SAFETY: a valid open socket fd and a correctly sized `linger` value.
    let rc = unsafe {
        libc::setsockopt(
            conn.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_LINGER,
            &linger as *const libc::linger as *const libc::c_void,
            std::mem::size_of::<libc::linger>() as libc::socklen_t,
        )
    };
    assert_eq!(rc, 0, "setsockopt(SO_LINGER)");
}

#[cfg(not(unix))]
fn set_linger_zero(_conn: &std::net::TcpStream) {
    panic!("the RST peer needs SO_LINGER, which this test sets through libc on unix only");
}

fn assert_closed(got: &str, what: &str) {
    assert!(
        got.starts_with(&format!("err {ERR_CONNECTION_CLOSED} ")),
        "{what}: expected ErrConnectionClosed ({ERR_CONNECTION_CLOSED}); got: {got}"
    );
}

const SHORT_BODY: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nhello";
const UNTERMINATED_HEAD: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n";
const STATUS_LINE_ONLY: &[u8] = b"HTTP/1.1 200";
const SHORT_CHUNKED: &[u8] = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n";

#[test]
fn read_of_a_body_short_of_its_content_length_raises_connection_closed() {
    assert_closed(
        &exchange("short_read", Call::Read, SHORT_BODY, End::Fin),
        "http::read, Content-Length 100, 5 bytes, FIN",
    );
}

#[test]
fn write_of_a_body_short_of_its_content_length_raises_connection_closed() {
    assert_closed(
        &exchange("short_write", Call::Write, SHORT_BODY, End::Fin),
        "http::write, Content-Length 100, 5 bytes, FIN",
    );
}

#[test]
fn finish_of_a_body_short_of_its_content_length_raises_connection_closed() {
    assert_closed(
        &exchange("short_drive", Call::Drive, SHORT_BODY, End::Fin),
        "startRead/finish, Content-Length 100, 5 bytes, FIN",
    );
}

#[test]
fn read_of_a_reset_mid_body_raises_connection_closed() {
    assert_closed(
        &exchange(
            "short_rst",
            Call::Read,
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nhel",
            End::Rst,
        ),
        "http::read, Content-Length 100, 3 bytes, RST",
    );
}

#[test]
fn read_of_a_head_without_its_blank_line_raises_connection_closed() {
    assert_closed(
        &exchange("head_open", Call::Read, UNTERMINATED_HEAD, End::Fin),
        "http::read, head without CRLF CRLF",
    );
    assert_closed(
        &exchange("status_only", Call::Read, STATUS_LINE_ONLY, End::Fin),
        "http::read, a bare status line",
    );
}

#[test]
fn read_of_a_chunked_body_cut_before_its_last_chunk_raises_connection_closed() {
    assert_closed(
        &exchange("chunk_short", Call::Read, SHORT_CHUNKED, End::Fin),
        "http::read, chunked body with no last chunk",
    );
}

#[test]
fn an_exact_content_length_body_and_a_close_delimited_body_still_complete() {
    let exact = exchange(
        "exact",
        Call::Read,
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello",
        End::Fin,
    );
    assert_eq!(
        exact,
        format!("ok status=200 bodyhex={}", common::hex(b"hello"))
    );
    let close_delimited = exchange(
        "close_delim",
        Call::Drive,
        b"HTTP/1.1 200 OK\r\nServer: x\r\n\r\nhello",
        End::Fin,
    );
    assert_eq!(
        close_delimited,
        format!("ok status=200 bodyhex={}", common::hex(b"hello"))
    );
}
