//! A loopback TCP peer that tolerates foreign connections.
//!
//! Measured on this macOS host (python spy on a fresh `127.0.0.1:0` listener,
//! 25 s, `python3 -I /tmp/spy_probe.py`): 6 connections from another local
//! process (the T3 Code app) -- per port-discovery round a `GET / HTTP/1.1`, a
//! TLS ClientHello and a silent connect. A test peer that accepts exactly ONE
//! connection assumes "the program under test is the only connector"; the
//! probe wins that accept and the real client is refused (`77070003`).
//!
//! `serve_until_client` accepts for the life of the returned handle and runs
//! `handler` for every connection on its own thread (so a silent probe cannot
//! stall the next connection). The handler decides whether a connection is the
//! client's by what it *sent* (a request line the probe cannot produce), never
//! by arrival order or timing; it returns `Some(result)` for the client's
//! connection and `None` for anything else. The first `Some` is the result.

use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct ClientPeer<T> {
    stop: Arc<AtomicBool>,
    accept: Option<std::thread::JoinHandle<()>>,
    rx: Receiver<T>,
}

impl<T> ClientPeer<T> {
    /// The first result a handler produced for the client's connection, or
    /// `None` if none arrived within `timeout`.
    pub fn wait(&self, timeout: Duration) -> Option<T> {
        self.rx.recv_timeout(timeout).ok()
    }
}

impl<T> Drop for ClientPeer<T> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.accept.take() {
            let _ = handle.join();
        }
    }
}

pub fn serve_until_client<T, F>(listener: TcpListener, handler: F) -> ClientPeer<T>
where
    T: Send + 'static,
    F: Fn(TcpStream) -> Option<T> + Send + Sync + 'static,
{
    listener
        .set_nonblocking(true)
        .expect("nonblocking listener");
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel();
    let handler = Arc::new(handler);
    let stop_flag = Arc::clone(&stop);
    let accept = std::thread::spawn(move || {
        while !stop_flag.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((conn, _)) => {
                    // An accepted socket can inherit O_NONBLOCK from the listener.
                    let _ = conn.set_nonblocking(false);
                    let handler = Arc::clone(&handler);
                    let tx = tx.clone();
                    std::thread::spawn(move || {
                        if let Some(result) = handler(conn) {
                            let _ = tx.send(result);
                        }
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(err) => panic!("peer accept: {err}"),
            }
        }
    });
    ClientPeer {
        stop,
        accept: Some(accept),
        rx,
    }
}

/// Read until the `\r\n\r\n` head terminator, EOF, error or `timeout`. Returns
/// whatever arrived (empty for a silent probe that closes).
pub fn read_head(conn: &mut TcpStream, timeout: Duration) -> Vec<u8> {
    let deadline = Instant::now() + timeout;
    let mut got = Vec::new();
    let mut buf = [0u8; 4096];
    while !got.windows(4).any(|w| w == b"\r\n\r\n") {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || conn.set_read_timeout(Some(left)).is_err() {
            break;
        }
        match conn.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => got.extend_from_slice(&buf[..n]),
        }
    }
    got
}

/// The first line of `head`, lossily decoded.
pub fn request_line(head: &[u8]) -> String {
    String::from_utf8_lossy(head)
        .split("\r\n")
        .next()
        .unwrap_or_default()
        .to_string()
}
