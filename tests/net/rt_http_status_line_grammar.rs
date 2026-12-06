//! bug-1667: the http client accepts only a status line of the grammar RFC 9112 §4 gives
//! (`HTTP-version SP status-code [SP reason-phrase]`, `HTTP-version = "HTTP/" DIGIT "." DIGIT`,
//! `status-code = 3DIGIT`, here `100..599`), and everything else is `ErrInvalidFormat`
//! (`77050003`): status `99999`, `0`, `20`, `0200`, an empty or malformed version, and a reason
//! phrase holding a control byte (a bare LF in the status line of a head that does end). A
//! response framed with bare LF only never ends its head, so it stays bug-1660's
//! `ErrConnectionClosed` (`77070004`).
//!
//! One client program asks the peer for `/c0` .. `/cN`; the peer answers each with the canned
//! bytes below on its own connection and closes. The same grammar also decides whether a `1xx`
//! head is interim, so a malformed interim head is an error, not a skip (the last case).

#[path = "../common/mod.rs"]
mod common;

use std::io::Write;
use std::net::TcpListener;
use std::time::Duration;

/// What the client prints for a case that parsed: status, reason, version, header count, body size.
fn parsed(status: u16, reason: &str, version: &str, headers: usize, body: usize) -> String {
    format!("status={status} reason=[{reason}] version=[{version}] headers={headers} body={body}")
}

const BAD: &str = "ERR 77050003";
const CLOSED: &str = "ERR 77070004";

/// `(bytes the peer sends, what the client must print)`.
fn cases() -> Vec<(&'static [u8], String)> {
    vec![
        // Well formed: unchanged.
        (
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello",
            parsed(200, "OK", "1.1", 1, 5),
        ),
        (
            b"HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\n\r\n",
            parsed(404, "Not Found", "1.0", 1, 0),
        ),
        (
            b"HTTP/1.1 200\r\nContent-Length: 0\r\n\r\n",
            parsed(200, "", "1.1", 1, 0),
        ),
        (
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi",
            parsed(200, "OK", "1.1", 1, 2),
        ),
        // The status is not exactly three digits in 100..599.
        (
            b"HTTP/1.1 99999 X\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        (
            b"HTTP/1.1 20 X\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        (
            b"HTTP/1.1 0 Zero\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        (
            b"HTTP/1.1 0200 OK\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        (
            b"HTTP/1.1 099 X\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        (
            b"HTTP/1.1 600 X\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        (
            b"HTTP/1.1 +20 X\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        (
            b"HTTP/1.1 2x0 X\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        (
            b"HTTP/1.1  200 OK\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        // The version is not `HTTP/` DIGIT `.` DIGIT.
        (
            b"HTTP/ 200 OK\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        (
            b"HTTP/11 200 OK\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        (
            b"HTTP/1.1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        (
            b"HTTP/a.b 200 OK\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        (
            b"http/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        // A bare-LF response has no CRLF CRLF: the head never ends, so a peer that closes there
        // left a header block with no blank line (bug-1660's `ErrConnectionClosed`), not a
        // status line holding the whole message as its reason phrase.
        (
            b"HTTP/1.1 200 OK\nContent-Length: 5\n\nhello",
            CLOSED.into(),
        ),
        // A head that does end, whose status line carries a bare LF or CR or NUL: no reason
        // phrase holds a control byte.
        (
            b"HTTP/1.1 200 OK\nX: y\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        (
            b"HTTP/1.1 200 O\rK\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        (
            b"HTTP/1.1 200 O\0K\r\nContent-Length: 5\r\n\r\nhello",
            BAD.into(),
        ),
        // HTAB is legal in a reason phrase (RFC 9112 §4).
        (
            b"HTTP/1.1 200 O\tK\r\nContent-Length: 0\r\n\r\n",
            parsed(200, "O\tK", "1.1", 1, 0),
        ),
        // The same grammar decides interim heads: a malformed `100` is not skipped.
        (
            b"XTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi",
            BAD.into(),
        ),
        (
            b"HTTP/1.1 0100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi",
            BAD.into(),
        ),
    ]
}

fn client_source(port: u16, count: usize) -> String {
    format!(
        "IMPORT http\nIMPORT net\nIMPORT io\n\n\
         FUNC probe(i AS Integer) AS String\n\
        \x20 LET r AS http::Response = http::read(net::toUrl(\"http://127.0.0.1:{port}/c\" & toString(i)))\n\
        \x20 RETURN \"status=\" & toString(r.status) & \" reason=[\" & r.reason & \"] version=[\" & r.httpVersion & \"] headers=\" & toString(len(r.headers)) & \" body=\" & toString(len(r.body))\n\
        \x20 TRAP(err)\n\
        \x20   RETURN \"ERR \" & toString(err.code)\n\
        \x20 END TRAP\n\
         END FUNC\n\n\
         FUNC main AS Integer\n\
        \x20 MUT i AS Integer = 0\n\
        \x20 WHILE i < {count}\n\
        \x20   io::print(toString(i) & \": \" & probe(i))\n\
        \x20   i = i + 1\n\
        \x20 END WHILE\n\
        \x20 RETURN 0\n\
         END FUNC\n"
    )
}

#[test]
fn a_status_line_off_the_grammar_is_invalid_format_and_a_good_one_parses_as_before() {
    let table = cases();
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind peer");
    let port = listener.local_addr().expect("peer addr").port();
    let replies: Vec<&'static [u8]> = table.iter().map(|(bytes, _)| *bytes).collect();
    // The peer accepts for the whole test: another local process may probe a fresh loopback
    // port (see `common::loopback_peer`), so a connection is the client's only when its request
    // line is `GET /c<N> HTTP/1.1`.
    let _peer = common::loopback_peer::serve_until_client(listener, move |mut conn| {
        let head = common::loopback_peer::read_head(&mut conn, Duration::from_secs(20));
        let line = common::loopback_peer::request_line(&head);
        let index: usize = line
            .strip_prefix("GET /c")?
            .strip_suffix(" HTTP/1.1")?
            .parse()
            .ok()?;
        conn.write_all(replies.get(index)?).expect("write reply");
        conn.flush().expect("flush reply");
        Some(())
    });

    let project = common::temp_project("b1667_status_line", &client_source(port, table.len()));
    let exe = common::build_project(&project);
    let out = std::process::Command::new(&exe)
        .output()
        .expect("run http client");
    let _ = std::fs::remove_dir_all(&project);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "client failed:\nstdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let expected: String = table
        .iter()
        .enumerate()
        .map(|(i, (_, want))| format!("{i}: {want}\n"))
        .collect();
    assert_eq!(
        stdout,
        expected,
        "one line per case, in order; the cases were:\n{}",
        table
            .iter()
            .enumerate()
            .map(|(i, (bytes, _))| format!("{i}: {:?}\n", String::from_utf8_lossy(bytes)))
            .collect::<String>()
    );
}
