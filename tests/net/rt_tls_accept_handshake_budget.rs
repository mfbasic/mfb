//! bug-736: `tls::accept(listener, timeoutMs)` bounds the wait for a connection
//! and the handshake SEPARATELY, each by the full `timeoutMs`.
//!
//! On macOS (Network.framework) `accept` used to compute one absolute deadline
//! when the call began and reuse it for the handshake. A client that connected
//! late in the wait inherited only what was left, so the server cancelled a
//! healthy handshake with `ErrTimeout` (`77050008`). Linux (OpenSSL) and Windows
//! (Schannel) never did this: they reload the raw `timeoutMs` for the handshake.
//! The fix computes a fresh deadline when the connection is taken off the
//! backlog, and `mfb man tls accept` now documents the two bounds.
//!
//! ## The shape: late connection, handshake past the first deadline
//!
//! A client that connects at 280 ms into a 300 ms accept reproduces the bug,
//! but only if its handshake takes longer than the time left, which depends on
//! the machine. This test uses wide margins instead, so the result does not
//! depend on timing:
//!
//! * the server calls `tls::accept(listener, ACCEPT_MS)` as soon as it has
//!   printed its port;
//! * the client (Python's `ssl`, so the peer is not MFB) opens the TCP
//!   connection `CONNECT_AT_MS` after it starts, well before `ACCEPT_MS`, and
//!   sends its ClientHello at `HELLO_AT_MS`, which is AFTER `ACCEPT_MS`.
//!
//! The client starts only after the server has printed its port, so its
//! ClientHello always goes out more than `ACCEPT_MS` after the accept began.
//! Under the old shared deadline that handshake cannot finish in time, so the
//! test fails on an unfixed build (measured: `late=FAILED 77050008`). Under a
//! fresh budget the handshake has until about `CONNECT_AT_MS + ACCEPT_MS`, which
//! leaves `CONNECT_AT_MS + ACCEPT_MS - HELLO_AT_MS` = 2.5 s of slack. The
//! connection itself has `ACCEPT_MS - CONNECT_AT_MS` = 1 s of slack against
//! client start-up delay. The test also asserts that the accept took longer
//! than `ACCEPT_MS`, which shows the handshake really ran past the first
//! deadline and the test is not passing without exercising the fix.
//!
//! ## `0` is still one immediate attempt, in each step
//!
//! The same program then calls `tls::accept(listener, 0)` twice. The first time
//! nothing is waiting, so the connection wait times out. The second time a raw
//! TCP connection that never sends a ClientHello is already queued, so the
//! connection is taken and the handshake step times out. Both must raise
//! `ErrTimeout` promptly; a `0` that blocked would hang on the silent peer.
//!
//! ## bug-739: the handshake bound covers the whole handshake
//!
//! On Linux and Windows the handshake bound used to be `SO_RCVTIMEO` on the
//! accepted socket, which limits each read, so a peer that sent its ClientHello
//! a few bytes at a time, each piece inside `timeoutMs`, held `accept` for as
//! long as it kept sending. `tls_accept_bounds_the_whole_handshake` sends the
//! ClientHello in pieces: quickly under a generous bound (the positive control,
//! which must succeed and which also covers a ClientHello that arrives in more
//! than one piece), then slowly under a short bound, which must raise
//! `ErrTimeout` near the bound instead of completing once the last piece
//! arrives. Measured on Linux (box 2226) against the unfixed compiler:
//! `trickle=OK` after the full trickle.
//!
//! ## bug-1141: foreign connections
//!
//! Another local process may connect to any new loopback listener (measured on
//! macOS: the T3 Code app sends a `GET /` and a ClientHello to every listening
//! port about every 16 s, on `127.0.0.1`, `::1` and `0.0.0.0` alike), so a
//! server that runs one `tls::accept` per step can spend it on that
//! connection. Each step therefore identifies the accept that served the
//! test's client, never by arrival order:
//!
//! * a completed handshake counts only if the client then sends `TOKEN`;
//! * the late client times its connect and ClientHello from the `armed` line
//!   the server prints before each accept, restarting the clock on each new
//!   `armed` until it has connected, and reports which one it used. A run is
//!   measured only if the accept that served the client is that same accept,
//!   so it began exactly `CONNECT_AT_MS` before the connection, as before;
//!   otherwise the run is repeated with a fresh client;
//! * a trickle accept that fails is the client's only if the client exits
//!   while the server waits after it (the client is cut off and notices);
//! * a `0` accept that returns promptly with a code other than `ErrTimeout`
//!   is repeated with a fresh queued connection.
//!
//! Every run also opens one plaintext connection of its own ahead of the
//! late and the control clients, so this handling runs every time.
//!
//! macOS and Linux only, like `rt_tls_listener_local_address.rs`: the
//! `openssl` CLI that mints the identity is not dependable on Windows.

#![cfg(any(target_os = "macos", target_os = "linux"))]

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

/// The server's accept bound for the late-client case, in milliseconds.
const ACCEPT_MS: u64 = 4000;
/// When the client opens its TCP connection, measured from the server's
/// `armed` line (its `go`).
const CONNECT_AT_MS: u64 = 3000;
/// When the client sends its ClientHello. It must be later than `ACCEPT_MS`.
const HELLO_AT_MS: u64 = 4500;
/// What the client sends once the handshake is done. A foreign connection
/// cannot produce it, so the server knows which accept served the client.
const TOKEN: &str = "bug1141-client";
/// What the server writes back to the token. The client must read it.
const PAYLOAD: &str = "handshake-budget-ok";
/// `ErrTimeout`.
const ERR_TIMEOUT: &str = "77050008";
/// Upper bound on a `timeoutMs = 0` accept. That call should return within a
/// few milliseconds; this only separates "returned" from "blocked".
const ZERO_BOUND_MS: u64 = 5000;
/// How many times a step may be re-run because a foreign connection took the
/// accept it was measuring. A real regression fails every run.
const ATTEMPTS: usize = 5;
/// A limit on each blocking step, so a hang fails with a named message.
/// It is not a performance check. It matches the 120 s the siblings use.
const DEADLINE: Duration = Duration::from_secs(120);
/// The plaintext request the foreign prober sends first (see the module doc).
const PROBE: &[u8] = b"GET / HTTP/1.1\r\nhost: 127.0.0.1\r\n\r\n";

/// The late client. It times its connect and ClientHello from the latest
/// `go N` on stdin (sent when the server prints `armed`), restarting the clock
/// on each `go` until it has connected, then prints `connected N` so the test
/// knows which accept it was timed against.
const CLIENT: &str = r#"
import os, select, socket, ssl, sys, time
port = int(sys.argv[1])
connect_at = float(sys.argv[2]) / 1000.0
hello_at = float(sys.argv[3]) / 1000.0
token = sys.argv[4].encode()
buf = b""
def next_go(wait):
    global buf
    while b"\n" not in buf:
        r, _, _ = select.select([0], [], [], wait)
        if not r:
            return None
        chunk = os.read(0, 256)
        if not chunk:
            sys.exit(0)
        buf += chunk
    line, buf = buf.split(b"\n", 1)
    return int(line.split()[1])
go = next_go(None)
t0 = time.monotonic()
while True:
    left = t0 + connect_at - time.monotonic()
    if left <= 0:
        break
    again = next_go(left)
    if again is not None:
        go, t0 = again, time.monotonic()
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
ctx.check_hostname = False
ctx.verify_mode = ssl.CERT_NONE
raw = socket.create_connection(("127.0.0.1", port), timeout=60)
print("connected %d" % go, flush=True)
time.sleep(max(0.0, t0 + hello_at - time.monotonic()))
try:
    s = ctx.wrap_socket(raw, server_hostname="127.0.0.1")
    s.sendall(token)
    data = b""
    while not data.endswith(b"\n"):
        chunk = s.recv(256)
        if not chunk:
            break
        data += chunk
    print("client=GOT " + data.decode(errors="replace").strip(), flush=True)
except Exception as e:
    print("client=FAILED %s: %s" % (type(e).__name__, e), flush=True)
"#;

/// bug-739 client: send the ClientHello in `pieces` pieces of `chunk` bytes,
/// `step_ms` apart, then the rest, then finish the handshake, send the token
/// and read a line. Between pieces it watches the socket, so it exits as soon
/// as the server cuts it off rather than at its next send.
const TRICKLE_CLIENT: &str = r#"
import select, socket, ssl, sys, time
port, step, pieces, chunk = int(sys.argv[1]), float(sys.argv[2]) / 1000.0, int(sys.argv[3]), int(sys.argv[4])
token = sys.argv[5].encode()
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
ctx.check_hostname = False
ctx.verify_mode = ssl.CERT_NONE
raw = socket.create_connection(("127.0.0.1", port), timeout=60)
def pause(step):
    end = time.monotonic() + step
    r, _, _ = select.select([raw], [], [], step)
    if r and not raw.recv(1, socket.MSG_PEEK):
        raise Exception("server closed the connection")
    time.sleep(max(0.0, end - time.monotonic()))
inc, out = ssl.MemoryBIO(), ssl.MemoryBIO()
obj = ctx.wrap_bio(inc, out, server_hostname="127.0.0.1")
try:
    try:
        obj.do_handshake()
    except ssl.SSLWantReadError:
        pass
    hello = out.read()
    for i in range(pieces):
        raw.sendall(hello[i * chunk:(i + 1) * chunk])
        pause(step)
    raw.sendall(hello[pieces * chunk:])
    while True:
        try:
            obj.do_handshake()
            break
        except ssl.SSLWantReadError:
            pending = out.read()
            if pending:
                raw.sendall(pending)
            data = raw.recv(65536)
            if not data:
                raise Exception("server closed the connection")
            inc.write(data)
    obj.write(token)
    pending = out.read()
    if pending:
        raw.sendall(pending)
    data = b""
    while not data.endswith(b"\n"):
        try:
            data += obj.read(256)
        except ssl.SSLWantReadError:
            got = raw.recv(65536)
            if not got:
                break
            inc.write(got)
    print("client=GOT " + data.decode(errors="replace").strip(), flush=True)
except Exception as e:
    print("client=FAILED %s: %s" % (type(e).__name__, e), flush=True)
"#;
/// The generous bound for the fast, fragmented control handshake.
const CONTROL_ACCEPT_MS: u64 = 20_000;
/// The short bound the slow trickle must be held to.
const TRICKLE_ACCEPT_MS: u64 = 1500;
/// The slow trickle: 20 pieces of 10 bytes, 400 ms apart, so it needs about
/// 8 s, more than five times `TRICKLE_ACCEPT_MS`, and every gap is well inside it.
const TRICKLE_STEP_MS: u64 = 400;
/// An expiry must land near `TRICKLE_ACCEPT_MS`; the trickle alone takes
/// about 8 s, so anything under this is the bound, not the peer finishing.
const TRICKLE_BOUND_MS: u64 = 6000;
/// How long the trickle client may take to exit after the accept that served
/// it returned. A cut-off client sees the close at once (it watches its
/// socket between pieces); a client still queued behind a foreign connection
/// does not exit while the server waits, so its accept is the next one. Kept
/// short because the queued client keeps trickling meanwhile: each foreign
/// accept costs it this much of its ~8 s ClientHello.
const CLIENT_EXIT_WAIT: Duration = Duration::from_millis(1000);

/// The MFB helpers both servers share. `timedAccept` reports `OK <ms>` only
/// for the connection that sent `TOKEN` after its handshake, `FOREIGN <ms>`
/// for a completed handshake that did not, and `FAILED <code> <ms>` for a
/// raised accept. `<ms>` is the accept's own duration, as before.
const SERVER_PRELUDE: &str =
    "IMPORT datetime\nIMPORT encoding\nIMPORT io\nIMPORT net\nIMPORT strings\nIMPORT tls\n\n\
     FUNC nowMs AS Integer\n\
    \x20 RETURN datetime::monotonicNanos() / 1000000\n\
     END FUNC\n\n\
     FUNC tokenOf(conn AS tls::Socket) AS String\n\
    \x20 tls::setReadTimeout(conn, 5000)\n\
    \x20 RETURN encoding::utf8Decode(tls::read(conn, 64))\n\
    \x20 TRAP(err)\n\
    \x20   RETURN \"\"\n\
    \x20 END TRAP\n\
     END FUNC\n\n";

fn timed_accept_source() -> String {
    format!(
        "FUNC timedAccept(listener AS tls::Listener, timeoutMs AS Integer, started AS Integer) AS String\n\
        \x20 RES conn = tls::accept(listener, timeoutMs)\n\
        \x20 LET took AS Integer = nowMs() - started\n\
        \x20 IF tokenOf(conn) <> \"{TOKEN}\" THEN\n\
        \x20   RETURN \"FOREIGN \" & toString(took)\n\
        \x20 END IF\n\
        \x20 tls::write(conn, \"{PAYLOAD}\" & toString([toByte(10)]))\n\
        \x20 tls::close(conn)\n\
        \x20 RETURN \"OK \" & toString(took)\n\
        \x20 TRAP(err)\n\
        \x20   RETURN \"FAILED \" & toString(err.code) & \" \" & toString(nowMs() - started)\n\
        \x20 END TRAP\n\
         END FUNC\n\n"
    )
}

fn have_tools() -> bool {
    let ok = |cmd: &str, arg: &str| {
        Command::new(cmd)
            .arg(arg)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    };
    ok("openssl", "version") && ok(common::python_exe(), "--version")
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

fn build(root: &Path, name: &str, main: &str) -> PathBuf {
    let source = format!("{SERVER_PRELUDE}{}{main}", timed_accept_source());
    let project = root.join(name);
    fs::create_dir_all(project.join("src")).expect("create src dir");
    fs::write(
        project.join("project.json"),
        format!("{{\"name\":\"{name}\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"executable\",\"sources\":[{{\"root\":\"src\",\"role\":\"main\",\"include\":[\"**/*.mfb\"]}}],\"entry\":\"main\",\"targets\":[\"native\"]}}\n"),
    )
    .expect("write project.json");
    fs::write(project.join("src/main.mfb"), source).expect("write source");
    common::build_project(&project)
}

fn listen_source(cert: &Path, key: &Path) -> String {
    format!(
        "\x20 RES listener = tls::listen(\"127.0.0.1\", 0, \"{cert}\", \"{key}\")\n\
        \x20 LET at AS net::Address = tls::localAddress(listener)\n\
        \x20 io::print(\"port=\" & toString(at.port))\n",
        cert = common::mfb_path_literal(cert),
        key = common::mfb_path_literal(key),
    )
}

/// The late-client server. Phase 1 accepts until the client's token arrives,
/// printing `armed` before each accept; after the client's accept it waits for
/// `next` (or `again`, to measure a fresh client). Phase 2 runs one
/// `timeoutMs = 0` accept per `empty` / `silent` command, until `done`.
fn build_server(root: &Path, cert: &Path, key: &Path) -> PathBuf {
    let main = format!(
        "FUNC main AS Integer\n{listen}\
        \x20 DO\n\
        \x20   io::print(\"armed\")\n\
        \x20   LET late AS String = timedAccept(listener, {ACCEPT_MS}, nowMs())\n\
        \x20   io::print(\"late=\" & late)\n\
        \x20   IF strings::startsWith(late, \"OK \") THEN\n\
        \x20     IF io::input() = \"next\" THEN\n\
        \x20       EXIT DO\n\
        \x20     END IF\n\
        \x20   END IF\n\
        \x20 LOOP UNTIL FALSE\n\
        \x20 DO\n\
        \x20   LET cmd AS String = io::input()\n\
        \x20   IF cmd = \"empty\" THEN\n\
        \x20     io::print(\"zero-empty=\" & timedAccept(listener, 0, nowMs()))\n\
        \x20   ELSEIF cmd = \"silent\" THEN\n\
        \x20     io::print(\"zero-silent=\" & timedAccept(listener, 0, nowMs()))\n\
        \x20   ELSE\n\
        \x20     EXIT DO\n\
        \x20   END IF\n\
        \x20 LOOP UNTIL FALSE\n\
        \x20 tls::close(listener)\n\
        \x20 RETURN 0\n\
         END FUNC\n",
        listen = listen_source(cert, key),
    );
    build(root, "tlsacceptbudget", &main)
}

/// The trickle server. The control accept repeats until the client's token
/// arrives; each trickle accept runs on an `accept` command, until `done`.
fn build_trickle_server(root: &Path, cert: &Path, key: &Path) -> PathBuf {
    let main = format!(
        "FUNC main AS Integer\n{listen}\
        \x20 DO\n\
        \x20   LET control AS String = timedAccept(listener, {CONTROL_ACCEPT_MS}, nowMs())\n\
        \x20   io::print(\"control=\" & control)\n\
        \x20   IF strings::startsWith(control, \"OK \") THEN\n\
        \x20     EXIT DO\n\
        \x20   END IF\n\
        \x20 LOOP UNTIL FALSE\n\
        \x20 DO\n\
        \x20   IF io::input() <> \"accept\" THEN\n\
        \x20     EXIT DO\n\
        \x20   END IF\n\
        \x20   io::print(\"trickle=\" & timedAccept(listener, {TRICKLE_ACCEPT_MS}, nowMs()))\n\
        \x20 LOOP UNTIL FALSE\n\
        \x20 tls::close(listener)\n\
        \x20 RETURN 0\n\
         END FUNC\n",
        listen = listen_source(cert, key),
    );
    build(root, "tlsaccepttrickle", &main)
}

/// One line from the server or the client, or the client's end of output.
enum Msg {
    Server(String),
    Client(String),
    ClientDone,
}

/// A running server, its stdin, and the one channel both its and the current
/// client's output arrive on.
struct Harness {
    root: PathBuf,
    server: Child,
    stdin: Option<ChildStdin>,
    pids: Vec<u32>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl Harness {
    fn start(root: PathBuf, exe: &Path) -> Harness {
        let mut server = Command::new(exe)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn mfb tls server");
        let (tx, rx) = mpsc::channel();
        let stdout = server.stdout.take().expect("server stdout");
        let server_tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if server_tx.send(Msg::Server(line)).is_err() {
                    break;
                }
            }
        });
        Harness {
            root,
            stdin: server.stdin.take(),
            pids: vec![server.id()],
            server,
            tx,
            rx,
        }
    }

    fn fail(&self, why: String) -> ! {
        fail(&self.pids, &self.root, why)
    }

    fn recv(&self, what: &str) -> Msg {
        self.rx
            .recv_timeout(DEADLINE)
            .unwrap_or_else(|_| self.fail(format!("nothing arrived while waiting for {what}")))
    }

    /// The next server line, which must start with `prefix`.
    fn server_line(&self, prefix: &str) -> String {
        match self.recv(prefix) {
            Msg::Server(line) => line
                .strip_prefix(prefix)
                .map(str::to_string)
                .unwrap_or_else(|| self.fail(format!("expected `{prefix}…`, got {line:?}"))),
            Msg::Client(line) => self.fail(format!("expected `{prefix}…`, client said {line:?}")),
            Msg::ClientDone => self.fail(format!("expected `{prefix}…`, the client exited")),
        }
    }

    fn command(&mut self, cmd: &str) {
        let stdin = self.stdin.as_mut().expect("server stdin");
        stdin
            .write_all(format!("{cmd}\n").as_bytes())
            .expect("write a server command");
        stdin.flush().expect("flush a server command");
    }

    /// Start a python client whose stdout lines arrive as `Msg::Client`.
    fn client(&mut self, script: &str, args: &[String]) -> (Child, ChildStdin) {
        let mut child = Command::new(common::python_exe())
            .arg("-c")
            .arg(script)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn python TLS client");
        self.pids.push(child.id());
        let stdout = child.stdout.take().expect("client stdout");
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let _ = tx.send(Msg::Client(line));
            }
            let _ = tx.send(Msg::ClientDone);
        });
        let stdin = child.stdin.take().expect("client stdin");
        (child, stdin)
    }

    /// Send `done`, wait for exit 0, and return the server's stderr.
    fn finish(mut self) -> String {
        self.command("done");
        let Harness {
            root,
            mut server,
            stdin,
            pids,
            ..
        } = self;
        drop(stdin);
        let (done_tx, done) = mpsc::channel();
        std::thread::spawn(move || {
            let status = server.wait();
            let mut err = String::new();
            if let Some(mut e) = server.stderr.take() {
                let _ = e.read_to_string(&mut err);
            }
            let _ = done_tx.send((status, err));
        });
        let (status, err) = done
            .recv_timeout(DEADLINE)
            .unwrap_or_else(|_| fail(&pids, &root, "server did not exit".to_string()));
        let _ = fs::remove_dir_all(&root);
        let status = status.expect("server wait");
        assert!(
            status.success(),
            "the server must exit 0: {}\nstderr:\n{err}",
            common::exit_description(&status)
        );
        err
    }
}

/// Kill whatever is still running and fail with `why`.
fn fail(pids: &[u32], root: &Path, why: String) -> ! {
    for pid in pids {
        let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
    }
    let _ = fs::remove_dir_all(root);
    panic!(
        "{why}\nNOTE: a CPU-starved run can print the same timeout; re-run this test ALONE \
         before treating a timeout as a TLS regression."
    );
}

/// Connect like the foreign prober does and send its plaintext request, so
/// every run exercises a foreign connection, not only the runs the prober hits.
fn probe(port: u16) {
    if let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) {
        let _ = s.write_all(PROBE);
    }
}

/// Parse `OK <ms>` / `FAILED <code> <ms>` into (outcome words, elapsed ms).
fn outcome(value: &str) -> (Vec<&str>, u64) {
    let words: Vec<&str> = value.split_whitespace().collect();
    let ms = words
        .last()
        .and_then(|w| w.parse::<u64>().ok())
        .unwrap_or_else(|| panic!("no elapsed-ms field in {value:?}"));
    (words[..words.len() - 1].to_vec(), ms)
}

/// One late-client measurement: the client's own words, the result of the
/// accept that served it and that accept's index, the index its clock started
/// from, and every accept result seen meanwhile.
struct LateRun {
    said: String,
    served: Option<(usize, String)>,
    timed_from: Option<usize>,
    log: Vec<(usize, String)>,
}

fn run_late_client(h: &mut Harness, port: u16, arms: &mut usize, first: bool) -> LateRun {
    let args = [
        port.to_string(),
        CONNECT_AT_MS.to_string(),
        HELLO_AT_MS.to_string(),
        TOKEN.to_string(),
    ];
    let (mut client, mut client_in) = h.client(CLIENT, &args);
    if first {
        // A foreign connection ahead of the client, every run.
        probe(port);
    } else {
        h.command("again");
    }
    let mut run = LateRun {
        said: String::new(),
        served: None,
        timed_from: None,
        log: Vec::new(),
    };
    let mut done = false;
    while !(done && (run.served.is_some() || !run.said.starts_with("client=GOT"))) {
        match h.recv("the late client's accept") {
            Msg::Server(line) if line == "armed" => {
                *arms += 1;
                if run.timed_from.is_none() {
                    let _ = client_in.write_all(format!("go {arms}\n").as_bytes());
                    let _ = client_in.flush();
                }
            }
            Msg::Server(line) => match line.strip_prefix("late=") {
                Some(value) => {
                    run.log.push((*arms, value.to_string()));
                    if value.starts_with("OK ") {
                        run.served = Some((*arms, value.to_string()));
                    }
                }
                None => h.fail(format!("expected `late=…` or `armed`, got {line:?}")),
            },
            Msg::Client(line) => match line.strip_prefix("connected ") {
                Some(go) => run.timed_from = go.parse().ok(),
                None => run.said = line,
            },
            Msg::ClientDone => done = true,
        }
    }
    let _ = client.wait();
    run
}

#[test]
fn tls_accept_gives_a_late_connection_a_full_handshake_budget() {
    if !have_tools() {
        eprintln!("skipping: the openssl CLI or python3 is not available");
        return;
    }
    let root = std::env::temp_dir().join(format!("mfb_bug736_{}", common::unique_nonce()));
    fs::create_dir_all(&root).expect("create temp root");
    let (cert, key) = write_cert(&root);
    let exe = build_server(&root, &cert, &key);
    let mut h = Harness::start(root, &exe);
    let port: u16 = {
        let value = h.server_line("port=");
        value
            .parse()
            .unwrap_or_else(|_| h.fail(format!("bad port {value:?}")))
    };

    // 1. The late client, timed from the `armed` of the accept that serves it.
    //    A run in which a foreign connection took that accept is re-run.
    let mut arms = 0usize;
    let mut measured = None;
    for attempt in 0..ATTEMPTS {
        let run = run_late_client(&mut h, port, &mut arms, attempt == 0);
        if run.said != format!("client=GOT {PAYLOAD}") {
            h.fail(format!(
                "a client that connects before the accept deadline must get a full handshake \
                 budget and read the server's payload; it said {:?}; its clock started at \
                 accept {:?}; the server's accepts (index, result) were {:?} (FAILED \
                 {ERR_TIMEOUT} = the handshake was cut off by the deadline the connection wait \
                 had used up)",
                run.said, run.timed_from, run.log
            ));
        }
        let (index, value) = run.served.clone().expect("the client's accept result");
        if Some(index) == run.timed_from {
            measured = Some(value);
            break;
        }
        eprintln!(
            "re-running: a foreign connection took accept {:?}, so the client was served by \
             accept {index}; accepts {:?}",
            run.timed_from, run.log
        );
    }
    let late = measured.unwrap_or_else(|| {
        h.fail(format!(
            "a foreign connection took the measured accept in all {ATTEMPTS} runs"
        ))
    });
    h.command("next");

    // 2. `0` with nothing queued: the connection wait gives up at once.
    // 3. `0` with a silent connection queued: the handshake gives up at once.
    //    Keep each stream open until the server has answered, so a blocking
    //    handshake would hang here instead of failing on our close. A step
    //    that returned promptly with another code is re-run (with a fresh
    //    silent connection): a foreign connection queued ahead of it was taken.
    let mut silent = Vec::new();
    let mut zero = |h: &mut Harness, cmd: &str, name: &str| -> String {
        let mut value = String::new();
        for _ in 0..ATTEMPTS {
            if cmd == "silent" {
                silent.push(
                    TcpStream::connect(("127.0.0.1", port))
                        .unwrap_or_else(|e| h.fail(format!("raw connect failed: {e}"))),
                );
                // Give the listener time to queue the connection before the server looks.
                std::thread::sleep(Duration::from_millis(500));
            }
            h.command(cmd);
            value = h.server_line(&format!("{name}="));
            let (words, ms) = outcome(&value);
            if words == ["FAILED", ERR_TIMEOUT] || ms >= ZERO_BOUND_MS {
                break;
            }
            eprintln!("re-running {name}: got {value:?}");
        }
        value
    };
    let zero_empty = zero(&mut h, "empty", "zero-empty");
    let zero_silent = zero(&mut h, "silent", "zero-silent");
    let server_err = h.finish();
    drop(silent);

    let (late_words, late_ms) = outcome(&late);
    assert_eq!(
        late_words,
        ["OK"],
        "the client's accept reported {late:?}\nserver stderr:\n{server_err}"
    );
    assert!(
        late_ms > ACCEPT_MS,
        "the late accept took {late_ms} ms, which is not more than {ACCEPT_MS} ms, so the \
         handshake did not run past the first deadline and this run did not test the fix"
    );

    for (name, value) in [("zero-empty", &zero_empty), ("zero-silent", &zero_silent)] {
        let (words, ms) = outcome(value);
        assert_eq!(
            words,
            ["FAILED", ERR_TIMEOUT],
            "`tls::accept(listener, 0)` ({name}) must raise ErrTimeout, got {value:?}"
        );
        assert!(
            ms < ZERO_BOUND_MS,
            "`tls::accept(listener, 0)` ({name}) took {ms} ms; `0` is one immediate attempt"
        );
    }
}

#[test]
fn tls_accept_bounds_the_whole_handshake() {
    if !have_tools() {
        eprintln!("skipping: the openssl CLI or python3 is not available");
        return;
    }
    let root = std::env::temp_dir().join(format!("mfb_bug739_{}", common::unique_nonce()));
    fs::create_dir_all(&root).expect("create temp root");
    let (cert, key) = write_cert(&root);
    let exe = build_trickle_server(&root, &cert, &key);
    let mut h = Harness::start(root, &exe);
    let port: u16 = {
        let value = h.server_line("port=");
        value
            .parse()
            .unwrap_or_else(|_| h.fail(format!("bad port {value:?}")))
    };
    let trickle_args = |step_ms: u64| {
        [
            port.to_string(),
            step_ms.to_string(),
            "20".to_string(),
            "10".to_string(),
            TOKEN.to_string(),
        ]
    };

    // 1. Positive control: the ClientHello arrives in 20 pieces 50 ms apart,
    //    under a generous bound, behind a foreign connection. The server
    //    accepts until the token arrives; the client must be served.
    probe(port);
    let (mut client, _client_in) = h.client(TRICKLE_CLIENT, &trickle_args(50));
    let (mut control, mut control_client, mut done) = (None, String::new(), false);
    let mut control_log = Vec::new();
    while !(done && (control.is_some() || !control_client.starts_with("client=GOT"))) {
        match h.recv("the control accept") {
            Msg::Server(line) => match line.strip_prefix("control=") {
                Some(value) => {
                    control_log.push(value.to_string());
                    if value.starts_with("OK ") {
                        control = Some(value.to_string());
                    }
                }
                None => h.fail(format!("expected `control=…`, got {line:?}")),
            },
            Msg::Client(line) => control_client = line,
            Msg::ClientDone => done = true,
        }
    }
    let _ = client.wait();
    assert_eq!(
        control_client,
        format!("client=GOT {PAYLOAD}"),
        "a ClientHello that arrives in pieces, quickly, must complete: server accepts \
         {control_log:?}"
    );

    // 2. The slow trickle under a short bound. The client connects at once and
    //    waits queued; the accept whose return the client's exit follows is
    //    the one that served it (the server is blocked on stdin meanwhile).
    //    Any earlier accept took a foreign connection, and the next is run.
    let (mut client, _client_in) = h.client(TRICKLE_CLIENT, &trickle_args(TRICKLE_STEP_MS));
    let (mut trickle, mut trickle_client, mut done) = (None, String::new(), false);
    let mut trickle_log = Vec::new();
    for _ in 0..ATTEMPTS * 2 {
        h.command("accept");
        let value = loop {
            match h.recv("the trickle accept") {
                Msg::Server(line) => match line.strip_prefix("trickle=") {
                    Some(value) => break value.to_string(),
                    None => h.fail(format!("expected `trickle=…`, got {line:?}")),
                },
                Msg::Client(line) => trickle_client = line,
                Msg::ClientDone => done = true,
            }
        };
        trickle_log.push(value.clone());
        let wait_until = Instant::now() + CLIENT_EXIT_WAIT;
        while !done {
            let left = wait_until.saturating_duration_since(Instant::now());
            match h.rx.recv_timeout(left) {
                Ok(Msg::Client(line)) => trickle_client = line,
                Ok(Msg::ClientDone) => done = true,
                Ok(Msg::Server(line)) => h.fail(format!("unexpected server line {line:?}")),
                Err(_) => break,
            }
        }
        if done {
            trickle = Some(value);
            break;
        }
    }
    let _ = client.wait();
    let trickle = trickle.unwrap_or_else(|| {
        h.fail(format!(
            "the trickle client was never served; accepts {trickle_log:?}"
        ))
    });
    let server_err = h.finish();

    let (control_words, _) = outcome(control.as_deref().expect("control result"));
    assert_eq!(control_words, ["OK"], "server stderr:\n{server_err}");

    let (trickle_words, trickle_ms) = outcome(&trickle);
    assert_eq!(
        trickle_words,
        ["FAILED", ERR_TIMEOUT],
        "a peer that trickles its ClientHello must not outlast the {TRICKLE_ACCEPT_MS} ms \
         handshake bound; the server reported {trickle:?} (OK = each piece reset a per-read \
         timeout), client said {trickle_client:?}; accepts {trickle_log:?}"
    );
    assert!(
        trickle_ms < TRICKLE_BOUND_MS,
        "the trickle was cut off after {trickle_ms} ms; the bound is {TRICKLE_ACCEPT_MS} ms"
    );
}
