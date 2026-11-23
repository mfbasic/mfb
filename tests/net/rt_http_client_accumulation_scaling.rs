//! bug-1662: the http client's response accumulation must be linear in the response.
//!
//! `__http_pump` appends every 64 KiB read to `state.raw`, and `__http_done` asks
//! `__http_frameComplete` after each one. Two costs were O(n) per read, so O(n²) per
//! response: the `raw` append copied the whole buffer (the layout half, pinned
//! deterministically by `rt_res_state_inplace_mutation::http_pump_accumulates_raw_in_place`),
//! and a chunked response's framing was re-walked from the first chunk every call
//! (the cursor half, pinned here: many tiny chunks make the walk, not the copy,
//! the dominant cost).
//!
//! The measure is the RATIO of one run at `n` bytes to one at `SCALE * n`, never an
//! absolute time (the machine may be loaded): linear work gives at most `SCALE`,
//! quadratic gives `SCALE^2`, and `MAX_RATIO` sits between. A large run that finishes
//! inside `FLOOR` is too fast to be quadratic at a size chosen so the quadratic form
//! takes seconds.

#[path = "../common/mod.rs"]
mod common;

use std::io::Write;
use std::net::TcpListener;
use std::time::{Duration, Instant};

const CLIENT_PATH: &str = "/b1662";
const SMALL: usize = 1 << 20;
const SCALE: usize = 4;
const MAX_RATIO: f64 = 9.0;
const FLOOR: Duration = Duration::from_millis(1000);
/// Bytes per chunk. Tiny, so the chunk walk (not the copy) dominates the cost.
const CHUNK: usize = 8;

/// One chunked response of `n` payload bytes in `CHUNK`-byte chunks.
fn chunked_response(n: usize) -> Vec<u8> {
    let mut out = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    let mut left = n;
    while left > 0 {
        let size = left.min(CHUNK);
        out.extend_from_slice(format!("{size:x}\r\n").as_bytes());
        out.extend(std::iter::repeat_n(b'x', size));
        out.extend_from_slice(b"\r\n");
        left -= size;
    }
    out.extend_from_slice(b"0\r\n\r\n");
    out
}

/// Build the client for a peer serving `n` chunked bytes; return a closure that times one run.
fn timed_runs(n: usize) -> impl FnMut() -> Duration {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind peer");
    let port = listener.local_addr().expect("peer addr").port();
    let response = std::sync::Arc::new(chunked_response(n));
    let peer = common::loopback_peer::serve_until_client(listener, move |mut conn| {
        let head = common::loopback_peer::read_head(&mut conn, Duration::from_secs(20));
        if common::loopback_peer::request_line(&head) != format!("GET {CLIENT_PATH} HTTP/1.1") {
            return None;
        }
        conn.write_all(&response).expect("write response");
        Some(())
    });
    let source = format!(
        "IMPORT http\nIMPORT net\nIMPORT io\n\n\
         FUNC main AS Integer\n\
        \x20 LET u AS net::Url = net::toUrl(\"http://127.0.0.1:{port}{CLIENT_PATH}\")\n\
        \x20 LET r AS http::Response = http::read(u)\n\
        \x20 io::print(\"bodylen=\" & toString(len(r.body)))\n\
        \x20 RETURN 0\n\
         END FUNC\n"
    );
    let project = common::temp_project(&format!("b1662_{n}"), &source);
    let exe = common::build_project(&project);
    move || {
        let _keep = &peer;
        let start = Instant::now();
        let out = std::process::Command::new(&exe)
            .output()
            .expect("run http client");
        let elapsed = start.elapsed();
        assert!(
            out.status.success(),
            "client failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim_end(),
            format!("bodylen={n}"),
            "the speed check is only meaningful on a correct result"
        );
        elapsed
    }
}

#[test]
fn chunked_response_accumulation_is_linear() {
    let mut small = timed_runs(SMALL);
    let mut large = timed_runs(SMALL * SCALE);
    small();
    large();
    let small_time = (0..3).map(|_| small()).min().unwrap();
    let mut large_time = large();
    let over = |large: Duration| {
        large > FLOOR && large.as_secs_f64() > small_time.as_secs_f64() * MAX_RATIO
    };
    if over(large_time) {
        for _ in 0..2 {
            large_time = large_time.min(large());
        }
    }
    let ratio = large_time.as_secs_f64() / small_time.as_secs_f64();
    eprintln!(
        "n={SMALL}: {small_time:?}; n={}: {large_time:?}; x{ratio:.1}",
        SMALL * SCALE
    );
    assert!(
        !over(large_time),
        "bug-1662: {SMALL} chunked bytes took {small_time:?}, {} took {large_time:?}: \
         x{ratio:.1} for x{SCALE} the input. Linear is at most x{SCALE}; x{} is quadratic.",
        SMALL * SCALE,
        SCALE * SCALE
    );
}
